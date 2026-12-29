//! Where the system and its extensions come from, and who may sign them (docs/minos-command.md).
//!
//! The image carries one list, which a signed update therefore replaces, keys included. The user's
//! own repositories are in a second list on the state partition.

use crate::cas_fuse::fetch_upstream_object;
use crate::ext::validate_extension_name;
use crate::release::{PUBKEY_LEN, load_public_keys, parse_public_key_bytes};
use crate::repo::discover_hybrid_sources;
use crate::{BootError, atomic_write_json};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The image's list. Not under /etc/minos, which is kept on the state partition.
pub const IMAGE_LIST: &str = "/etc/minos-repositories.json";
/// The source that stands for the user's own devices.
pub const FABRIC: &str = "fabric:";
/// The repository of MinOS itself.
pub const MINOS: &str = "minos";
/// How a repository describes itself, at its root.
pub const DESCRIPTION: &str = "repository.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provides {
    System,
    Extensions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repository {
    pub name: String,
    /// `fabric:`, `https://` addresses or folders.
    #[serde(default)]
    pub sources: Vec<String>,
    pub provides: BTreeSet<Provides>,
    /// ML-DSA-65 public keys, in base64. They count for this repository only.
    pub keys: Vec<String>,
    /// Whether the list in the image has it.
    #[serde(skip)]
    pub from_image: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RepositoryList {
    repositories: Vec<Repository>,
}

impl Repository {
    pub fn validate(&self) -> Result<(), BootError> {
        validate_extension_name(&self.name)?;
        for source in &self.sources {
            if source != FABRIC && !source.starts_with("https://") && !source.starts_with('/') {
                return Err(BootError::ReleaseFormat(format!(
                    "repository {}: {source:?} is neither an https:// address nor a folder",
                    self.name
                )));
            }
        }
        self.public_keys().map(|_| ())
    }

    pub fn public_keys(&self) -> Result<Vec<[u8; PUBKEY_LEN]>, BootError> {
        self.keys
            .iter()
            .map(|k| parse_public_key_bytes(k.as_bytes()))
            .collect()
    }

    /// The addresses to try, the user's own devices first.
    pub fn resolve_sources(&self, uxp_root: Option<&Path>) -> Vec<String> {
        let fabric = self.sources.iter().any(|s| s == FABRIC);
        let others: Vec<String> = self.sources.iter().filter(|s| *s != FABRIC).cloned().collect();
        discover_hybrid_sources(uxp_root.filter(|_| fabric), &others)
    }
}

/// Short form of a key, for people to compare.
pub fn fingerprint(key: &[u8; PUBKEY_LEN]) -> String {
    let hash = crate::encode_hex(&blake3::hash(key).as_bytes()[..16]);
    let groups: Vec<&str> = (0..hash.len()).step_by(4).map(|i| &hash[i..i + 4]).collect();
    groups.join(" ")
}

#[derive(Debug, Clone, Default)]
pub struct Repositories(pub Vec<Repository>);

impl Repositories {
    /// Reads the image's list and the user's. A damaged list of the user must not stop system
    /// updates or the boot, so it is only reported.
    pub fn load(image_list: &Path, persist_dir: &Path) -> Result<Self, BootError> {
        let mut repositories = read_list(image_list)?;
        for r in &mut repositories {
            r.from_image = true;
        }
        with_installed_key(&mut repositories, &persist_dir.join("etc/minos/publisher.pub"));

        let local_path = local_list(persist_dir);
        let local = if crate::initrd::is_safely_owned(&local_path) {
            read_list(&local_path).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "ignoring the added repositories");
                Vec::new()
            })
        } else {
            Vec::new()
        };
        for r in local {
            if repositories.iter().any(|known| known.name == r.name) {
                tracing::warn!(name = %r.name, "ignoring an added repository: the name is taken");
            } else {
                repositories.push(r);
            }
        }
        Ok(Self(repositories))
    }

    pub fn get(&self, name: &str) -> Option<&Repository> {
        self.0.iter().find(|r| r.name == name)
    }

    pub fn providing(&self, what: Provides) -> impl Iterator<Item = &Repository> {
        self.0.iter().filter(move |r| r.provides.contains(&what))
    }

    /// Keys that may sign `what`, from every repository that provides it.
    pub fn keys_for(&self, what: Provides) -> Vec<[u8; PUBKEY_LEN]> {
        self.providing(what)
            .filter_map(|r| r.public_keys().ok())
            .flatten()
            .collect()
    }

    /// Keys that may sign an extension enabled from `repository`. Extensions enabled from a folder
    /// have none, and are signed like the system.
    pub fn extension_keys(&self, repository: Option<&str>) -> Vec<[u8; PUBKEY_LEN]> {
        match repository {
            None => self.keys_for(Provides::System),
            Some(name) => self
                .get(name)
                .filter(|r| r.provides.contains(&Provides::Extensions))
                .and_then(|r| r.public_keys().ok())
                .unwrap_or_default(),
        }
    }

    /// Where to look for system updates: the mount point of the user's devices, if they count, and
    /// the other sources.
    pub fn system_sources(&self, uxp_root: Option<&Path>) -> (Option<PathBuf>, Vec<String>) {
        let mut sources: Vec<String> = Vec::new();
        for s in self.providing(Provides::System).flat_map(|r| &r.sources) {
            if !sources.contains(s) {
                sources.push(s.clone());
            }
        }
        let before = sources.len();
        sources.retain(|s| s != FABRIC);
        let fabric = sources.len() != before;
        (uxp_root.filter(|_| fabric).map(Path::to_path_buf), sources)
    }
}

/// An image built without a system key trusts the one stored when it was installed.
fn with_installed_key(repositories: &mut Vec<Repository>, publisher_pub: &Path) {
    let has_key = repositories
        .iter()
        .any(|r| r.provides.contains(&Provides::System) && !r.keys.is_empty());
    if has_key || !crate::initrd::is_safely_owned(publisher_pub) {
        return;
    }
    let Ok(keys) = load_public_keys(&[publisher_pub.to_path_buf()]) else {
        return;
    };
    let keys = keys.iter().map(|k| encode_key(k)).collect();
    match repositories.iter_mut().find(|r| r.name == MINOS) {
        Some(r) => r.keys = keys,
        None => repositories.push(Repository {
            name: MINOS.into(),
            sources: vec![FABRIC.into()],
            provides: [Provides::System, Provides::Extensions].into(),
            keys,
            from_image: true,
        }),
    }
}

pub fn encode_key(key: &[u8; PUBKEY_LEN]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key)
}

pub fn local_list(persist_dir: &Path) -> PathBuf {
    persist_dir.join("etc/minos/repositories.json")
}

fn read_list(path: &Path) -> Result<Vec<Repository>, BootError> {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(BootError::io(path, e)),
    };
    let list: RepositoryList = serde_json::from_slice(&raw)
        .map_err(|e| BootError::ReleaseFormat(format!("{}: {e}", path.display())))?;
    for r in &list.repositories {
        r.validate()?;
    }
    Ok(list.repositories)
}

/// Reads how the repository at `location` describes itself. It is not yet trusted: the user
/// compares the fingerprint. The right to provide the system is never taken from it.
pub fn describe(location: &str, system: bool) -> Result<Repository, BootError> {
    let location = location.trim_end_matches('/');
    let raw = fetch_upstream_object(location, DESCRIPTION)?;
    let mut r: Repository = serde_json::from_slice(&raw)
        .map_err(|e| BootError::ReleaseFormat(format!("{location}/{DESCRIPTION}: {e}")))?;
    r.sources = vec![location.to_string()];
    if system {
        r.provides.insert(Provides::System);
    } else {
        r.provides = [Provides::Extensions].into();
    }
    if r.keys.is_empty() {
        return Err(BootError::ReleaseFormat(format!("repository {} has no key", r.name)));
    }
    r.validate()?;
    Ok(r)
}

/// Adds a repository to the user's list, or updates it there.
pub fn add(known: &Repositories, persist_dir: &Path, new: Repository) -> Result<(), BootError> {
    if known.get(&new.name).is_some_and(|r| r.from_image) {
        return Err(BootError::ReleaseFormat(format!(
            "the name {:?} belongs to a repository of MinOS",
            new.name
        )));
    }
    let path = local_list(persist_dir);
    let mut list = read_list(&path)?;
    list.retain(|r| r.name != new.name);
    list.push(new);
    atomic_write_json(&path, &RepositoryList { repositories: list })
}

pub fn remove(persist_dir: &Path, name: &str) -> Result<bool, BootError> {
    let path = local_list(persist_dir);
    let mut list = read_list(&path)?;
    let before = list.len();
    list.retain(|r| r.name != name);
    let removed = list.len() != before;
    if removed {
        atomic_write_json(&path, &RepositoryList { repositories: list })?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::public_key_from_seed;
    use tempfile::TempDir;

    fn key(seed: u8) -> [u8; PUBKEY_LEN] {
        public_key_from_seed(&[seed; 32])
    }

    fn repository(name: &str, provides: &[Provides], seed: u8) -> Repository {
        Repository {
            name: name.into(),
            sources: vec!["https://example.org/minos".into()],
            provides: provides.iter().copied().collect(),
            keys: vec![encode_key(&key(seed))],
            from_image: false,
        }
    }

    fn write(path: &Path, repositories: Vec<Repository>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        atomic_write_json(path, &RepositoryList { repositories }).unwrap();
    }

    #[test]
    fn keys_count_only_for_their_repository() {
        let tmp = TempDir::new().unwrap();
        let image = tmp.path().join("image.json");
        write(&image, vec![repository(MINOS, &[Provides::System, Provides::Extensions], 1)]);
        let persist = tmp.path().join("persist");
        let none = Repositories::load(&image, &persist).unwrap();
        add(&none, &persist, repository("friend", &[Provides::Extensions], 2)).unwrap();

        let all = Repositories::load(&image, &persist).unwrap();
        assert_eq!(all.keys_for(Provides::System), [key(1)]);
        assert_eq!(all.extension_keys(None), [key(1)]);
        assert_eq!(all.extension_keys(Some("friend")), [key(2)]);
        assert_eq!(all.extension_keys(Some("minos")), [key(1)]);
        assert!(all.extension_keys(Some("gone")).is_empty());

        assert!(remove(&persist, "friend").unwrap());
        assert!(!remove(&persist, "friend").unwrap());
    }

    #[test]
    fn the_users_list_cannot_replace_or_break_that_of_the_image() {
        let tmp = TempDir::new().unwrap();
        let image = tmp.path().join("image.json");
        write(&image, vec![repository(MINOS, &[Provides::System], 1)]);
        let persist = tmp.path().join("persist");
        let known = Repositories::load(&image, &persist).unwrap();
        assert!(add(&known, &persist, repository(MINOS, &[Provides::System], 2)).is_err());

        write(&local_list(&persist), vec![repository(MINOS, &[Provides::System], 2)]);
        let all = Repositories::load(&image, &persist).unwrap();
        assert_eq!(all.keys_for(Provides::System), [key(1)]);

        fs::write(local_list(&persist), "{").unwrap();
        assert_eq!(Repositories::load(&image, &persist).unwrap().0.len(), 1);
    }

    #[test]
    fn the_key_of_the_installation_counts_until_the_image_has_one() {
        let tmp = TempDir::new().unwrap();
        let persist = tmp.path().join("persist");
        fs::create_dir_all(persist.join("etc/minos")).unwrap();
        fs::write(persist.join("etc/minos/publisher.pub"), encode_key(&key(3))).unwrap();
        let image = tmp.path().join("image.json");

        let missing = Repositories::load(&image, &persist).unwrap();
        assert_eq!(missing.keys_for(Provides::System), [key(3)]);
        let mut without_key = repository(MINOS, &[Provides::System], 1);
        without_key.keys.clear();
        write(&image, vec![without_key]);
        let r = Repositories::load(&image, &persist).unwrap();
        assert_eq!(r.keys_for(Provides::System), [key(3)]);
        assert_eq!(r.get(MINOS).unwrap().sources, ["https://example.org/minos"]);

        write(&image, vec![repository(MINOS, &[Provides::System], 1)]);
        let r = Repositories::load(&image, &persist).unwrap();
        assert_eq!(r.keys_for(Provides::System), [key(1)]);
    }

    #[test]
    fn a_description_never_grants_the_system() {
        let tmp = TempDir::new().unwrap();
        let location = tmp.path().to_str().unwrap();
        let claims = repository("friend", &[Provides::System, Provides::Extensions], 2);
        atomic_write_json(&tmp.path().join(DESCRIPTION), &claims).unwrap();
        let r = describe(location, false).unwrap();
        assert_eq!(r.provides, [Provides::Extensions].into());
        assert_eq!(r.sources, [location]);
        assert!(describe(location, true).unwrap().provides.contains(&Provides::System));

        let mut bad = claims;
        bad.sources = vec!["http://example.org".into()];
        assert!(bad.validate().is_err());
    }
}

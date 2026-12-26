//! Publisher-signed, read-only EROFS System Extensions (`minos-ext`, Spec 3 of
//! `docs/machine-customization.md`).
//!
//! Security & reliability invariants:
//! - Signed by the same offline ML-DSA-65 `publisher.pub` key as OS releases under distinct
//!   domain separator `minos-os-extension-v1\0`.
//! - Cached per `(name, erofs_cid)` so revision N and revision N+1 coexist for coordinated
//!   updates and rollback.
//! - Anti-downgrade on both publish (`latest.json` monotonic) and enable (`revision >= current`).
//! - Export ownership: every exported `/nix/store/<drv>/...` path must belong to a store path
//!   committed in `ExtensionStatement.store_paths`.
//! - Systemd unit safety: rejects drop-in directories (`*.d`, `*.wants`, `*.requires`) and
//!   creates `multi-user.target.wants/<unit>` links for explicitly listed `enabled_units`.
//! - Initrd -> Stage-2 handoff: initrd writes the actually mounted extensions to
//!   `/run/uxp/active-extensions.json` so `minos-ext-generator` activates the exact same set.

use crate::erofs::{
    ErofsOptions, ManifestBlob, build_erofs_from_store_paths, extract_cas_redirect_cids,
    validate_erofs_superblock,
};
use crate::initrd::CasStore;
use crate::release::{PUBKEY_LEN, SEED_LEN, SIGNATURE_LEN};
use crate::{
    BootError, atomic_write_bytes, atomic_write_json, decode_hex_32, encode_hex, hex32_serde,
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64_URL;
use fips204::ml_dsa_65;
use fips204::traits::{KeyGen, SerDes, Signer, Verifier};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub const EXTENSION_DOMAIN: &[u8] = b"minos-os-extension-v1\0";
pub const EXTENSIONS_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_OS_ABI: &str = "26.05";
pub const ACTIVE_EXTENSIONS_FILENAME: &str = "active-extensions.json";

const ALLOWED_UNIT_SUFFIXES: &[&str] = &[
    ".service", ".socket", ".timer", ".path", ".target", ".mount",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExtensionAbi {
    /// Strictly pinned to an OS generation & kernel version (required for kmods / GPU drivers).
    Generation {
        os_generation: u64,
        kernel_uname: String,
    },
    /// Pure-userspace extension compatible across generations sharing `os_abi`.
    Userspace { os_abi: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionExports {
    #[serde(default)]
    pub bin: Vec<String>,
    #[serde(default)]
    pub systemd_units: Vec<String>,
    /// Unit filenames (must appear in `systemd_units`) to wire into `multi-user.target.wants/`.
    #[serde(default)]
    pub enabled_units: Vec<String>,
    #[serde(default)]
    pub udev_rules: Vec<String>,
    #[serde(default)]
    pub dbus_policies: Vec<String>,
    #[serde(default)]
    pub desktop_entries: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel_modules: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opengl_driver: Option<String>,
}

impl ExtensionExports {
    /// Validate that every exported path points strictly inside `/nix/store/` with no traversal,
    /// that systemd unit names are regular unit files (no `*.d` / `*.wants` drop-in shadowing),
    /// and that `enabled_units` only references units declared in `systemd_units`.
    pub fn validate_paths(&self, owned_store_basenames: &[String]) -> Result<(), BootError> {
        for p in self
            .bin
            .iter()
            .chain(&self.systemd_units)
            .chain(&self.udev_rules)
            .chain(&self.dbus_policies)
            .chain(&self.desktop_entries)
            .chain(self.firmware.iter())
            .chain(self.kernel_modules.iter())
            .chain(self.opengl_driver.iter())
        {
            validate_store_export_path(p, owned_store_basenames)?;
        }

        let mut declared_unit_names = BTreeSet::new();
        for unit_path in &self.systemd_units {
            let fname = Path::new(unit_path)
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| {
                    BootError::ReleaseFormat(format!("invalid systemd unit path {unit_path:?}"))
                })?;
            if fname.ends_with(".d")
                || fname.ends_with(".wants")
                || fname.ends_with(".requires")
                || !ALLOWED_UNIT_SUFFIXES.iter().any(|s| fname.ends_with(s))
            {
                return Err(BootError::ReleaseFormat(format!(
                    "systemd unit export {fname:?} must be a regular unit file (drop-in/wants directories are forbidden)"
                )));
            }
            declared_unit_names.insert(fname.to_string());
        }

        for enabled in &self.enabled_units {
            if !declared_unit_names.contains(enabled) {
                return Err(BootError::ReleaseFormat(format!(
                    "enabled_units entry {enabled:?} is not declared in systemd_units"
                )));
            }
        }

        Ok(())
    }
}

pub fn validate_extension_name(name: &str) -> Result<(), BootError> {
    if name.is_empty()
        || name.len() > 48
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        || name.starts_with('-')
        || name.starts_with('_')
    {
        return Err(BootError::ReleaseFormat(format!(
            "invalid extension name {name:?}: expected lowercase alphanumeric, '-' or '_'"
        )));
    }
    Ok(())
}

pub fn validate_store_export_path(
    raw: &str,
    owned_store_basenames: &[String],
) -> Result<(), BootError> {
    let Some(rest) = raw.strip_prefix("/nix/store/") else {
        return Err(BootError::ReleaseFormat(format!(
            "extension export path {raw:?} must be inside /nix/store/"
        )));
    };
    if rest.is_empty() {
        return Err(BootError::ReleaseFormat(format!(
            "extension export path {raw:?} must name a store entry"
        )));
    }
    if raw.chars().any(|c| c.is_control() || c == '\0') {
        return Err(BootError::ReleaseFormat(format!(
            "extension export path {raw:?} contains control characters"
        )));
    }
    let path = Path::new(raw);
    for comp in path.components() {
        if matches!(comp, Component::ParentDir | Component::CurDir) {
            return Err(BootError::ReleaseFormat(format!(
                "extension export path {raw:?} contains path traversal"
            )));
        }
    }
    if path.file_name().is_none() {
        return Err(BootError::ReleaseFormat(format!(
            "extension export path {raw:?} has no filename"
        )));
    }
    let top_drv = rest.split('/').next().unwrap_or("");
    if !owned_store_basenames.is_empty() && !owned_store_basenames.iter().any(|s| s == top_drv) {
        return Err(BootError::ReleaseFormat(format!(
            "extension export path {raw:?} references store path {top_drv:?} not owned by this extension"
        )));
    }
    Ok(())
}

/// Read the running kernel release (`uname -r`) via `libc::uname`.
pub fn current_kernel_uname() -> Option<String> {
    #[cfg(unix)]
    {
        // SAFETY: `utsname` is a plain C struct of fixed byte arrays.
        let mut uts: libc::utsname = unsafe { std::mem::zeroed() };
        if unsafe { libc::uname(&mut uts) } == 0 {
            let cstr = unsafe { std::ffi::CStr::from_ptr(uts.release.as_ptr()) };
            if let Ok(s) = cstr.to_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionStatement {
    pub name: String,
    pub revision: u64,
    pub arch: String,
    #[serde(with = "hex32_serde")]
    pub erofs_cid: [u8; 32],
    pub abi: ExtensionAbi,
    /// Top-level `/nix/store/<basename>` entries owned by this extension's EROFS.
    #[serde(default)]
    pub store_paths: Vec<String>,
    #[serde(default)]
    pub exports: ExtensionExports,
    pub timestamp: u64,
}

impl ExtensionStatement {
    /// Canonical domain-separated bytes signed by the ML-DSA-65 OS Release Publisher key.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, BootError> {
        let mut buf = Vec::with_capacity(EXTENSION_DOMAIN.len() + 256);
        buf.extend_from_slice(EXTENSION_DOMAIN);
        push_len_prefixed(&mut buf, self.name.as_bytes());
        buf.extend_from_slice(&self.revision.to_be_bytes());
        push_len_prefixed(&mut buf, self.arch.as_bytes());
        buf.extend_from_slice(&self.erofs_cid);
        let abi_json = serde_json::to_vec(&self.abi)
            .map_err(|e| BootError::ReleaseFormat(format!("serialize extension abi: {e}")))?;
        push_len_prefixed(&mut buf, &abi_json);
        let store_paths_json = serde_json::to_vec(&self.store_paths)
            .map_err(|e| BootError::ReleaseFormat(format!("serialize extension store_paths: {e}")))?;
        push_len_prefixed(&mut buf, &store_paths_json);
        let exports_json = serde_json::to_vec(&self.exports)
            .map_err(|e| BootError::ReleaseFormat(format!("serialize extension exports: {e}")))?;
        push_len_prefixed(&mut buf, &exports_json);
        buf.extend_from_slice(&self.timestamp.to_be_bytes());
        Ok(buf)
    }
}

fn push_len_prefixed(buf: &mut Vec<u8>, data: &[u8]) {
    buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
    buf.extend_from_slice(data);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedExtension {
    pub statement: ExtensionStatement,
    /// Base64url (unpadded) ML-DSA-65 publisher signature over `statement.signing_bytes()`.
    pub signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer_id: Option<String>,
}

impl SignedExtension {
    pub fn verify_against_keys(&self, trusted_keys: &[[u8; PUBKEY_LEN]]) -> Result<(), BootError> {
        if trusted_keys.is_empty() {
            return Err(BootError::InvalidSignature);
        }
        validate_extension_name(&self.statement.name)?;
        self.statement
            .exports
            .validate_paths(&self.statement.store_paths)?;

        let sig_raw = B64_URL
            .decode(self.signature.trim().trim_end_matches('='))
            .map_err(|e| BootError::ReleaseFormat(format!("invalid extension signature: {e}")))?;
        let sig: [u8; SIGNATURE_LEN] = sig_raw
            .try_into()
            .map_err(|_| BootError::ReleaseFormat("unexpected extension signature length".into()))?;
        let msg = self.statement.signing_bytes()?;

        for pk_bytes in trusted_keys {
            if let Ok(vk) = ml_dsa_65::PublicKey::try_from_bytes(*pk_bytes)
                && vk.verify(&msg, &sig, &[])
            {
                return Ok(());
            }
        }
        Err(BootError::InvalidSignature)
    }

    pub fn load_from_file(path: &Path) -> Result<Self, BootError> {
        let data = fs::read(path).map_err(|e| BootError::io(path, e))?;
        serde_json::from_slice(&data)
            .map_err(|e| BootError::ReleaseFormat(format!("invalid extension JSON: {e}")))
    }
}

/// Sign an `ExtensionStatement` using the same ML-DSA-65 publisher seed as OS releases.
pub fn sign_extension(
    statement: ExtensionStatement,
    seed: &[u8; SEED_LEN],
) -> Result<SignedExtension, BootError> {
    validate_extension_name(&statement.name)?;
    statement.exports.validate_paths(&statement.store_paths)?;

    let (pk, sk) = ml_dsa_65::KG::keygen_from_seed(seed);
    let mut rnd = [0u8; 32];
    getrandom::fill(&mut rnd)
        .map_err(|e| BootError::ReleaseFormat(format!("randomness unavailable: {e}")))?;
    let msg = statement.signing_bytes()?;
    let sig = sk
        .try_sign_with_seed(&rnd, &msg, &[])
        .map_err(|e| BootError::ReleaseFormat(format!("extension signing failed: {e}")))?;
    let pk_digest = blake3::hash(&pk.into_bytes());
    Ok(SignedExtension {
        statement,
        signature: B64_URL.encode(sig),
        signer_id: Some(encode_hex(&pk_digest.as_bytes()[..8])),
    })
}

/// Repo pointer (`extensions/<arch>/<name>/latest.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionHead {
    pub name: String,
    pub arch: String,
    pub latest_revision: u64,
    pub extension: SignedExtension,
}

/// Content-addressed blob inventory for one extension (`manifests/<erofs_cid>.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionManifest {
    pub name: String,
    pub revision: u64,
    pub arch: String,
    #[serde(with = "hex32_serde")]
    pub erofs_cid: [u8; 32],
    pub erofs_size: u64,
    pub total_logical_bytes: u64,
    pub total_inodes: u64,
    pub blobs: Vec<ManifestBlob>,
}

/// Machine-local enabled extensions list (`<state>/persist/current/etc/minos/extensions.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionsConfig {
    #[serde(default = "default_ext_schema")]
    pub schema: u32,
    #[serde(default)]
    pub enabled: Vec<EnabledExtensionEntry>,
}

fn default_ext_schema() -> u32 {
    EXTENSIONS_SCHEMA_VERSION
}

impl Default for ExtensionsConfig {
    fn default() -> Self {
        Self {
            schema: EXTENSIONS_SCHEMA_VERSION,
            enabled: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnabledExtensionEntry {
    pub name: String,
    pub revision: u64,
    pub erofs_cid: String,
}

/// Handoff record written by initrd to `/run/uxp/active-extensions.json` so `minos-ext-generator`
/// activates the exact set of verified extensions that initrd actually mounted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveExtensionsRecord {
    pub generation: u64,
    pub extensions: Vec<SignedExtension>,
}

pub fn extensions_config_path(state_dir: &Path) -> PathBuf {
    state_dir.join("persist/current/etc/minos/extensions.json")
}

/// Per-(name, erofs_cid) metadata cache path so revision N and N+1 coexist cleanly.
pub fn cached_extension_meta_path(state_dir: &Path, name: &str, erofs_cid_hex: &str) -> PathBuf {
    state_dir.join(format!(
        "cache/uxp/extensions/{name}-{}.json",
        erofs_cid_hex.to_ascii_lowercase()
    ))
}

pub fn cached_extension_erofs_path(state_dir: &Path, erofs_cid_hex: &str) -> PathBuf {
    state_dir.join(format!(
        "cache/uxp/images/{}.erofs",
        erofs_cid_hex.to_ascii_lowercase()
    ))
}

pub fn load_extensions_config_from_persist(persist_dir: &Path) -> Result<ExtensionsConfig, BootError> {
    let path = persist_dir.join("etc/minos/extensions.json");
    if !path.exists() {
        return Ok(ExtensionsConfig::default());
    }
    let raw = fs::read(&path).map_err(|e| BootError::io(&path, e))?;
    serde_json::from_slice(&raw)
        .map_err(|e| BootError::ReleaseFormat(format!("invalid extensions.json: {e}")))
}

pub fn load_extensions_config(state_dir: &Path) -> Result<ExtensionsConfig, BootError> {
    load_extensions_config_from_persist(&state_dir.join("persist/current"))
}

pub fn save_extensions_config(state_dir: &Path, cfg: &ExtensionsConfig) -> Result<(), BootError> {
    atomic_write_json(&extensions_config_path(state_dir), cfg)
}

pub struct PublishExtensionOptions {
    pub repo_dir: PathBuf,
    pub store_root: PathBuf,
    pub store_paths: Vec<PathBuf>,
    pub name: String,
    pub revision: u64,
    pub arch: String,
    pub abi: ExtensionAbi,
    pub exports: ExtensionExports,
    pub publisher_seed: [u8; SEED_LEN],
    pub timestamp: u64,
}

#[derive(Debug, Clone)]
pub struct PublishExtensionResult {
    pub name: String,
    pub revision: u64,
    pub erofs_cid_hex: String,
    pub blob_count: usize,
    pub erofs_size: u64,
    pub head_path: PathBuf,
}

/// Build and publish a signed EROFS system extension into a UXP fabric OS repository.
/// Refuses to regress `latest.json` to a lower revision than already published.
pub fn publish_extension(opts: &PublishExtensionOptions) -> Result<PublishExtensionResult, BootError> {
    validate_extension_name(&opts.name)?;

    let owned_store_basenames: Vec<String> = opts
        .store_paths
        .iter()
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_owned))
        .collect();
    opts.exports.validate_paths(&owned_store_basenames)?;

    let ext_dir = opts
        .repo_dir
        .join(format!("extensions/{}/{}", opts.arch, opts.name));
    let head_path = ext_dir.join("latest.json");
    if head_path.is_file() {
        let existing_raw = fs::read(&head_path).map_err(|e| BootError::io(&head_path, e))?;
        if let Ok(existing) = serde_json::from_slice::<ExtensionHead>(&existing_raw)
            && existing.latest_revision > opts.revision
        {
            return Err(BootError::ReleaseFormat(format!(
                "refusing to overwrite latest.json for {} (existing revision {} > new revision {})",
                opts.name, existing.latest_revision, opts.revision
            )));
        }
    }

    let cas = CasStore::new(opts.repo_dir.join("blobs"));
    let built = build_erofs_from_store_paths(
        &opts.store_root,
        &opts.store_paths,
        &cas,
        &ErofsOptions::default(),
    )?;
    let erofs_cid_hex = encode_hex(&built.root_cid);
    let erofs_size = built.erofs_bytes.len() as u64;

    let erofs_path = opts
        .repo_dir
        .join(format!("images/{erofs_cid_hex}.erofs"));
    atomic_write_bytes(&erofs_path, &built.erofs_bytes)?;

    let manifest = ExtensionManifest {
        name: opts.name.clone(),
        revision: opts.revision,
        arch: opts.arch.clone(),
        erofs_cid: built.root_cid,
        erofs_size,
        total_logical_bytes: built.total_logical_bytes,
        total_inodes: built.total_inodes,
        blobs: built.blobs.clone(),
    };
    let manifest_path = opts
        .repo_dir
        .join(format!("manifests/{erofs_cid_hex}.json"));
    atomic_write_json(&manifest_path, &manifest)?;

    let statement = ExtensionStatement {
        name: opts.name.clone(),
        revision: opts.revision,
        arch: opts.arch.clone(),
        erofs_cid: built.root_cid,
        abi: opts.abi.clone(),
        store_paths: owned_store_basenames,
        exports: opts.exports.clone(),
        timestamp: opts.timestamp,
    };
    let signed = sign_extension(statement, &opts.publisher_seed)?;

    let rev_path = ext_dir.join(format!("rev-{}.json", opts.revision));
    atomic_write_json(&rev_path, &signed)?;

    let head = ExtensionHead {
        name: opts.name.clone(),
        arch: opts.arch.clone(),
        latest_revision: opts.revision,
        extension: signed,
    };
    atomic_write_json(&head_path, &head)?;

    Ok(PublishExtensionResult {
        name: opts.name.clone(),
        revision: opts.revision,
        erofs_cid_hex,
        blob_count: built.blobs.len(),
        erofs_size,
        head_path,
    })
}

/// Fetch, verify (ML-DSA-65 + anti-downgrade + BLAKE3 EROFS + BLAKE3 CAS blobs), and enable an
/// extension from a local or mounted UXP fabric repository. Takes effect on next reboot.
pub fn enable_extension_from_repo(
    state_dir: &Path,
    repo_dir: &Path,
    name: &str,
    arch: &str,
    trusted_keys: &[[u8; PUBKEY_LEN]],
    allow_downgrade: bool,
) -> Result<SignedExtension, BootError> {
    validate_extension_name(name)?;

    let head_path = repo_dir.join(format!("extensions/{arch}/{name}/latest.json"));
    let head_raw = fs::read(&head_path).map_err(|e| BootError::io(&head_path, e))?;
    let head: ExtensionHead = serde_json::from_slice(&head_raw)
        .map_err(|e| BootError::ReleaseFormat(format!("invalid ExtensionHead JSON: {e}")))?;

    if head.name != name || head.extension.statement.name != name {
        return Err(BootError::ReleaseFormat(format!(
            "extension name mismatch: requested {name:?}, got {:?}",
            head.extension.statement.name
        )));
    }
    if head.latest_revision != head.extension.statement.revision {
        return Err(BootError::ReleaseFormat(format!(
            "extension head latest_revision ({}) mismatches signed revision ({})",
            head.latest_revision, head.extension.statement.revision
        )));
    }
    if head.extension.statement.arch != arch {
        return Err(BootError::ReleaseFormat(format!(
            "extension arch mismatch: expected {arch:?}, got {:?}",
            head.extension.statement.arch
        )));
    }

    head.extension.verify_against_keys(trusted_keys)?;

    // Anti-downgrade against currently enabled revision.
    let mut cfg = load_extensions_config(state_dir)?;
    if !allow_downgrade
        && let Some(existing) = cfg.enabled.iter().find(|e| e.name == name)
        && head.extension.statement.revision < existing.revision
    {
        return Err(BootError::RollbackRejected {
            generation: head.extension.statement.revision,
            watermark: existing.revision,
        });
    }

    let erofs_cid = head.extension.statement.erofs_cid;
    let erofs_cid_hex = encode_hex(&erofs_cid);
    let src_erofs = repo_dir.join(format!("images/{erofs_cid_hex}.erofs"));
    let erofs_bytes = fs::read(&src_erofs).map_err(|e| BootError::io(&src_erofs, e))?;
    if *blake3::hash(&erofs_bytes).as_bytes() != erofs_cid {
        return Err(BootError::IntegrityMismatch {
            cid: erofs_cid_hex,
        });
    }
    validate_erofs_superblock(&erofs_bytes)?;

    // Hydrate every CAS blob referenced by the EROFS image, verifying each BLAKE3 digest.
    let needed_cids = extract_cas_redirect_cids(&erofs_bytes)?;
    let cas = CasStore::new(state_dir.join("cache/uxp/blobs"));
    let repo_cas = CasStore::new(repo_dir.join("blobs"));
    for cid_hex in &needed_cids {
        let cid = decode_hex_32(cid_hex)?;
        if cas.read_verified_blob(&cid).is_ok() {
            continue;
        }
        let blob_bytes = repo_cas.read_verified_blob(&cid)?;
        cas.write_preverified_blob_unsynced(cid_hex, &blob_bytes)?;
    }
    if !needed_cids.is_empty() {
        cas.sync_store()?;
    }

    // Persist verified EROFS + per-CID SignedExtension in cache and enable in persist/current.
    atomic_write_bytes(
        &cached_extension_erofs_path(state_dir, &erofs_cid_hex),
        &erofs_bytes,
    )?;
    atomic_write_json(
        &cached_extension_meta_path(state_dir, name, &erofs_cid_hex),
        &head.extension,
    )?;

    cfg.enabled.retain(|e| e.name != name);
    cfg.enabled.push(EnabledExtensionEntry {
        name: name.to_string(),
        revision: head.extension.statement.revision,
        erofs_cid: erofs_cid_hex,
    });
    cfg.enabled.sort_by(|a, b| a.name.cmp(&b.name));
    save_extensions_config(state_dir, &cfg)?;

    Ok(head.extension)
}

/// Disable an extension in `extensions.json` (unmounted on next reboot).
pub fn disable_extension(state_dir: &Path, name: &str) -> Result<bool, BootError> {
    validate_extension_name(name)?;
    let mut cfg = load_extensions_config(state_dir)?;
    let before = cfg.enabled.len();
    cfg.enabled.retain(|e| e.name != name);
    let removed = cfg.enabled.len() != before;
    if removed {
        save_extensions_config(state_dir, &cfg)?;
    }
    Ok(removed)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedExtension {
    pub name: String,
    pub revision: u64,
    pub erofs_cid_hex: String,
    pub erofs_bytes: Vec<u8>,
    pub signed: SignedExtension,
}

/// Verify and resolve all enabled extensions from `persist_dir` compatible with
/// `(booting_gen, kernel_uname, os_abi)`.
///
/// Fails open to the base OS: any extension that is missing, fails ML-DSA-65 or BLAKE3
/// verification, mismatches the pinned `(revision, erofs_cid)`, or mismatches the booting
/// generation/kernel ABI is skipped with a warning so a bad extension never strands boot.
pub fn resolve_boot_extensions_from_persist(
    state_dir: &Path,
    persist_dir: &Path,
    booting_gen: u64,
    kernel_uname: Option<&str>,
    os_abi: &str,
    trusted_keys: &[[u8; PUBKEY_LEN]],
) -> Vec<ResolvedExtension> {
    let Ok(cfg) = load_extensions_config_from_persist(persist_dir) else {
        tracing::warn!("failed to read extensions.json; booting base OS without extensions");
        return Vec::new();
    };
    if cfg.enabled.is_empty() {
        return Vec::new();
    }

    let mut resolved = Vec::new();
    for entry in &cfg.enabled {
        if let Err(e) = validate_extension_name(&entry.name) {
            tracing::warn!(name = %entry.name, error = %e, "skipping extension with invalid name");
            continue;
        }
        let cid_lower = entry.erofs_cid.to_ascii_lowercase();
        let meta_path = cached_extension_meta_path(state_dir, &entry.name, &cid_lower);
        let signed = match SignedExtension::load_from_file(&meta_path) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(name = %entry.name, path = %meta_path.display(), error = %e, "skipping extension with unreadable metadata");
                continue;
            }
        };
        if let Err(e) = signed.verify_against_keys(trusted_keys) {
            tracing::warn!(name = %entry.name, error = %e, "skipping extension: signature verification failed");
            continue;
        }
        let signed_cid_hex = encode_hex(&signed.statement.erofs_cid);
        if signed.statement.name != entry.name
            || signed.statement.revision != entry.revision
            || signed_cid_hex != cid_lower
        {
            tracing::warn!(
                name = %entry.name,
                "skipping extension: cached metadata mismatches pinned (name, revision, erofs_cid)"
            );
            continue;
        }

        // ABI compatibility check.
        match &signed.statement.abi {
            ExtensionAbi::Generation {
                os_generation,
                kernel_uname: required_uname,
            } => {
                if *os_generation != booting_gen {
                    tracing::warn!(
                        name = %entry.name,
                        ext_gen = os_generation,
                        booting_gen,
                        "skipping generation-locked extension due to OS generation mismatch"
                    );
                    continue;
                }
                if let Some(running_uname) = kernel_uname
                    && !required_uname.is_empty()
                    && running_uname != required_uname
                {
                    tracing::warn!(
                        name = %entry.name,
                        required_uname,
                        running_uname,
                        "skipping generation-locked extension due to kernel uname mismatch"
                    );
                    continue;
                }
            }
            ExtensionAbi::Userspace { os_abi: ext_abi } => {
                if ext_abi != os_abi {
                    tracing::warn!(
                        name = %entry.name,
                        ext_abi,
                        os_abi,
                        "skipping userspace extension due to OS ABI mismatch"
                    );
                    continue;
                }
            }
        }

        let erofs_path = cached_extension_erofs_path(state_dir, &signed_cid_hex);
        let erofs_bytes = match fs::read(&erofs_path) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!(name = %entry.name, path = %erofs_path.display(), error = %e, "skipping extension: EROFS image missing");
                continue;
            }
        };
        if *blake3::hash(&erofs_bytes).as_bytes() != signed.statement.erofs_cid {
            tracing::warn!(name = %entry.name, "skipping extension: EROFS BLAKE3 digest mismatch");
            continue;
        }
        if let Err(e) = validate_erofs_superblock(&erofs_bytes) {
            tracing::warn!(name = %entry.name, error = %e, "skipping extension: invalid EROFS superblock");
            continue;
        }

        resolved.push(ResolvedExtension {
            name: entry.name.clone(),
            revision: signed.statement.revision,
            erofs_cid_hex: signed_cid_hex,
            erofs_bytes,
            signed,
        });
    }

    resolved
}

pub fn resolve_boot_extensions(
    state_dir: &Path,
    booting_gen: u64,
    kernel_uname: Option<&str>,
    os_abi: &str,
    trusted_keys: &[[u8; PUBKEY_LEN]],
) -> Vec<ResolvedExtension> {
    resolve_boot_extensions_from_persist(
        state_dir,
        &state_dir.join("persist/current"),
        booting_gen,
        kernel_uname,
        os_abi,
        trusted_keys,
    )
}

/// Write the initrd handoff record (`/run/uxp/active-extensions.json`).
pub fn write_active_extensions_record(
    run_dir: &Path,
    generation: u64,
    mounted: &[SignedExtension],
) -> Result<PathBuf, BootError> {
    let path = run_dir.join(ACTIVE_EXTENSIONS_FILENAME);
    let rec = ActiveExtensionsRecord {
        generation,
        extensions: mounted.to_vec(),
    };
    atomic_write_json(&path, &rec)?;
    Ok(path)
}

#[derive(Debug, Clone, Default)]
pub struct ActivateTargets {
    pub run_ext_dir: PathBuf,
    pub systemd_unit_dir: Option<PathBuf>,
    pub udev_rules_dir: Option<PathBuf>,
    pub dbus_policies_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivateSummary {
    pub active_extensions: Vec<String>,
    pub symlinks_created: usize,
}

/// Activate extensions from the initrd-written `/run/uxp/active-extensions.json` handoff record,
/// re-verifying signatures against `trusted_keys` if provided.
pub fn activate_from_initrd_record(
    active_file: &Path,
    trusted_keys: &[[u8; PUBKEY_LEN]],
    targets: &ActivateTargets,
) -> Result<ActivateSummary, BootError> {
    if !active_file.is_file() {
        return Ok(ActivateSummary::default());
    }
    let raw = fs::read(active_file).map_err(|e| BootError::io(active_file, e))?;
    let rec: ActiveExtensionsRecord = serde_json::from_slice(&raw)
        .map_err(|e| BootError::ReleaseFormat(format!("invalid active-extensions.json: {e}")))?;

    let mut verified = Vec::new();
    for ext in rec.extensions {
        if !trusted_keys.is_empty()
            && let Err(e) = ext.verify_against_keys(trusted_keys)
        {
            tracing::warn!(name = %ext.statement.name, error = %e, "skipping unverified extension in active-extensions.json");
            continue;
        }
        verified.push(ext);
    }
    activate_signed_extensions(&verified, targets)
}

/// Project verified extension exports into ephemeral `/run` directories (stage-2 generator).
/// Never shadows existing files in the target directories, and creates `multi-user.target.wants/`
/// links for units declared in `enabled_units`.
pub fn activate_signed_extensions(
    extensions: &[SignedExtension],
    targets: &ActivateTargets,
) -> Result<ActivateSummary, BootError> {
    let mut summary = ActivateSummary::default();
    fs::create_dir_all(&targets.run_ext_dir).map_err(|e| BootError::io(&targets.run_ext_dir, e))?;

    for ext in extensions {
        let exports = &ext.statement.exports;
        exports.validate_paths(&ext.statement.store_paths)?;

        let bin_dir = targets.run_ext_dir.join("bin");
        for store_path in &exports.bin {
            if project_symlink(Path::new(store_path), &bin_dir)? {
                summary.symlinks_created += 1;
            }
        }

        let desktop_dir = targets.run_ext_dir.join("share/applications");
        for store_path in &exports.desktop_entries {
            if project_symlink(Path::new(store_path), &desktop_dir)? {
                summary.symlinks_created += 1;
            }
        }

        if let Some(unit_dir) = &targets.systemd_unit_dir {
            for store_path in &exports.systemd_units {
                if project_symlink(Path::new(store_path), unit_dir)? {
                    summary.symlinks_created += 1;
                }
            }
            if !exports.enabled_units.is_empty() {
                let wants_dir = unit_dir.join("multi-user.target.wants");
                for unit_name in &exports.enabled_units {
                    let rel_target = PathBuf::from("..").join(unit_name);
                    if project_named_symlink(&rel_target, &wants_dir, unit_name)? {
                        summary.symlinks_created += 1;
                    }
                }
            }
        }

        if let Some(udev_dir) = &targets.udev_rules_dir {
            for store_path in &exports.udev_rules {
                if project_symlink(Path::new(store_path), udev_dir)? {
                    summary.symlinks_created += 1;
                }
            }
        }

        if let Some(dbus_dir) = &targets.dbus_policies_dir {
            for store_path in &exports.dbus_policies {
                if project_symlink(Path::new(store_path), dbus_dir)? {
                    summary.symlinks_created += 1;
                }
            }
        }

        if let Some(fw) = &exports.firmware {
            let fw_dir = targets.run_ext_dir.join("firmware");
            if project_named_symlink(Path::new(fw), &fw_dir, &ext.statement.name)? {
                summary.symlinks_created += 1;
            }
        }

        if let Some(mods) = &exports.kernel_modules {
            let mod_dir = targets.run_ext_dir.join("modules");
            if project_named_symlink(Path::new(mods), &mod_dir, &ext.statement.name)? {
                summary.symlinks_created += 1;
            }
        }

        if let Some(gl) = &exports.opengl_driver {
            let gl_dir = targets.run_ext_dir.join("opengl-driver");
            if project_named_symlink(Path::new(gl), &gl_dir, &ext.statement.name)? {
                summary.symlinks_created += 1;
            }
        }

        summary.active_extensions.push(ext.statement.name.clone());
    }

    Ok(summary)
}

fn project_symlink(store_target: &Path, dest_dir: &Path) -> Result<bool, BootError> {
    let Some(name) = store_target.file_name().and_then(|n| n.to_str()) else {
        return Ok(false);
    };
    project_named_symlink(store_target, dest_dir, name)
}

fn project_named_symlink(
    store_target: &Path,
    dest_dir: &Path,
    link_name: &str,
) -> Result<bool, BootError> {
    fs::create_dir_all(dest_dir).map_err(|e| BootError::io(dest_dir, e))?;
    let link_path = dest_dir.join(link_name);
    if fs::symlink_metadata(&link_path).is_ok() {
        return Ok(false);
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(store_target, &link_path)
        .map_err(|e| BootError::io(&link_path, e))?;
    Ok(true)
}

/// Return `(pinned_erofs_cids_hex, pinned_blob_cids_hex)` for all extensions enabled in
/// `persist/current` AND in every `persist/gen-*` rollback checkpoint so `uxp-boot gc` never
/// deletes images or blobs needed by a rollback.
pub fn collect_pinned_extension_objects(state_dir: &Path) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut erofs_cids = BTreeSet::new();
    let mut blob_cids = BTreeSet::new();

    let mut persist_dirs = vec![state_dir.join("persist/current")];
    let persist_root = state_dir.join("persist");
    if let Ok(entries) = fs::read_dir(&persist_root) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && name.starts_with("gen-")
                && entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
            {
                persist_dirs.push(entry.path());
            }
        }
    }

    for pdir in persist_dirs {
        let Ok(cfg) = load_extensions_config_from_persist(&pdir) else {
            continue;
        };
        for entry in &cfg.enabled {
            let cid_lower = entry.erofs_cid.to_ascii_lowercase();
            let erofs_path = cached_extension_erofs_path(state_dir, &cid_lower);
            if let Ok(bytes) = fs::read(&erofs_path) {
                erofs_cids.insert(cid_lower);
                if let Ok(cids) = extract_cas_redirect_cids(&bytes) {
                    for c in cids {
                        blob_cids.insert(c.to_ascii_lowercase());
                    }
                }
            }
        }
    }

    (erofs_cids, blob_cids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::public_key_from_seed;
    use tempfile::TempDir;

    #[test]
    fn publish_enable_anti_downgrade_per_cid_cache_and_generator_handoff() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("store");
        let drv = "00000000000000000000000000000000-tailscale-1.0";
        let pkg_dir = store.join(drv);
        fs::create_dir_all(pkg_dir.join("bin")).unwrap();
        fs::create_dir_all(pkg_dir.join("lib/systemd/system")).unwrap();
        fs::write(pkg_dir.join("bin/tailscale"), vec![b'T'; 4096]).unwrap();
        fs::write(
            pkg_dir.join("lib/systemd/system/tailscaled.service"),
            b"[Unit]\nDescription=Tailscale\n",
        )
        .unwrap();

        let repo = tmp.path().join("repo");
        let state = tmp.path().join("state");
        let seed = [0x5Au8; SEED_LEN];
        let pk = public_key_from_seed(&seed);

        let exports = ExtensionExports {
            bin: vec![format!("/nix/store/{drv}/bin/tailscale")],
            systemd_units: vec![format!("/nix/store/{drv}/lib/systemd/system/tailscaled.service")],
            enabled_units: vec!["tailscaled.service".into()],
            ..Default::default()
        };

        let pub2 = publish_extension(&PublishExtensionOptions {
            repo_dir: repo.clone(),
            store_root: store.clone(),
            store_paths: vec![pkg_dir.clone()],
            name: "tailscale".into(),
            revision: 2,
            arch: "x86_64-linux".into(),
            abi: ExtensionAbi::Userspace {
                os_abi: DEFAULT_OS_ABI.into(),
            },
            exports: exports.clone(),
            publisher_seed: seed,
            timestamp: 2000,
        })
        .unwrap();
        assert_eq!(pub2.revision, 2);

        // Publishing a lower revision must fail instead of regressing latest.json.
        assert!(
            publish_extension(&PublishExtensionOptions {
                repo_dir: repo.clone(),
                store_root: store.clone(),
                store_paths: vec![pkg_dir.clone()],
                name: "tailscale".into(),
                revision: 1,
                arch: "x86_64-linux".into(),
                abi: ExtensionAbi::Userspace {
                    os_abi: DEFAULT_OS_ABI.into(),
                },
                exports: exports.clone(),
                publisher_seed: seed,
                timestamp: 1000,
            })
            .is_err()
        );

        // Wrong publisher key is rejected.
        let wrong_pk = public_key_from_seed(&[0x99u8; SEED_LEN]);
        assert!(matches!(
            enable_extension_from_repo(&state, &repo, "tailscale", "x86_64-linux", &[wrong_pk], false),
            Err(BootError::InvalidSignature)
        ));

        // Valid enable succeeds and caches per-(name, erofs_cid).
        let enabled = enable_extension_from_repo(
            &state,
            &repo,
            "tailscale",
            "x86_64-linux",
            &[pk],
            false,
        )
        .unwrap();
        assert!(cached_extension_meta_path(&state, "tailscale", &pub2.erofs_cid_hex).is_file());

        // Initrd writes active-extensions.json; generator reads it and wires multi-user.target.wants.
        let run_uxp = tmp.path().join("run/uxp");
        let active_path = write_active_extensions_record(&run_uxp, 42, &[enabled]).unwrap();

        let run_ext = tmp.path().join("run/minos-ext");
        let run_units = tmp.path().join("run/systemd/system");
        let act = activate_from_initrd_record(
            &active_path,
            &[pk],
            &ActivateTargets {
                run_ext_dir: run_ext.clone(),
                systemd_unit_dir: Some(run_units.clone()),
                udev_rules_dir: None,
                dbus_policies_dir: None,
            },
        )
        .unwrap();
        assert_eq!(act.active_extensions, vec!["tailscale"]);
        assert!(run_ext.join("bin/tailscale").is_symlink());
        assert!(run_units.join("tailscaled.service").is_symlink());
        assert!(
            run_units
                .join("multi-user.target.wants/tailscaled.service")
                .is_symlink()
        );

        // Rollback checkpoint pinning: copy extensions.json to persist/gen-41, then disable in current.
        let ckpt = state.join("persist/gen-41/etc/minos");
        fs::create_dir_all(&ckpt).unwrap();
        fs::copy(
            extensions_config_path(&state),
            ckpt.join("extensions.json"),
        )
        .unwrap();
        disable_extension(&state, "tailscale").unwrap();

        let (pinned_erofs, pinned_blobs) = collect_pinned_extension_objects(&state);
        assert!(pinned_erofs.contains(&pub2.erofs_cid_hex));
        assert!(!pinned_blobs.is_empty());
    }

    #[test]
    fn rejects_unowned_exports_and_systemd_dropin_or_wants_shadowing() {
        let owned = vec!["aaa-myext-1.0".to_string()];
        assert!(validate_store_export_path("/etc/shadow", &owned).is_err());
        assert!(validate_store_export_path("/nix/store/../etc/passwd", &owned).is_err());
        assert!(validate_store_export_path("/nix/store/bbb-baseos-etc/foo", &owned).is_err());
        assert!(validate_store_export_path("/nix/store/aaa-myext-1.0/bin/tool", &owned).is_ok());

        let bad_dropin = ExtensionExports {
            systemd_units: vec!["/nix/store/aaa-myext-1.0/lib/systemd/system/sshd.service.d".into()],
            ..Default::default()
        };
        assert!(bad_dropin.validate_paths(&owned).is_err());

        let bad_wants = ExtensionExports {
            systemd_units: vec!["/nix/store/aaa-myext-1.0/lib/systemd/system/multi-user.target.wants".into()],
            ..Default::default()
        };
        assert!(bad_wants.validate_paths(&owned).is_err());
    }
}

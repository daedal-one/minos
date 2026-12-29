//! Publisher-signed, read-only EROFS System Extensions (`minos-ext`, Spec 3 of
//! `docs/machine-customization.md`).
//!
//! Security & reliability invariants:
//! - Signed with an ML-DSA-65 key of the repository it comes from (`repositories.rs`) under the
//!   domain separator `minos-os-extension-v2\0`. The signature covers the whole statement, and a
//!   statement with an unknown field is refused, so a client never ignores a requirement.
//! - `arch: any` is for data only: no commands, units, kernel modules, drivers or programs.
//! - The CPU level is checked on enable and again at boot (the disk can move to another computer).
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
use crate::cas_fuse::probe_upstream_object;
use crate::initrd::CasStore;
use crate::repo::{
    fetch_first_available_maybe_gzipped, fetch_verified_metadata_maybe_gzipped,
    gzip_compress_bytes, hydrate_manifest_blobs,
};
use crate::release::{PUBKEY_LEN, SEED_LEN, SIGNATURE_LEN};
use crate::{
    BootError, atomic_write_bytes, atomic_write_json, encode_hex, hex32_serde,
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64_URL;
use fips204::ml_dsa_65;
use fips204::traits::{KeyGen, SerDes, Signer, Verifier};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const EXTENSION_DOMAIN: &[u8] = b"minos-os-extension-v2\0";
pub const EXTENSIONS_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_OS_ABI: &str = "26.05";
/// `arch` of an extension that runs nothing and so fits every machine.
pub const ARCH_ANY: &str = "any";
/// Names of the extensions in a repository, by architecture directory.
pub const EXTENSION_INDEX: &str = "extensions/index.json";
/// Features the base image declares (`minos.features`), one per line, for `requires`.
pub const FEATURES_FILE: &str = "/etc/minos-features";
pub const ACTIVE_EXTENSIONS_FILENAME: &str = "active-extensions.json";

const ALLOWED_UNIT_SUFFIXES: &[&str] = &[
    ".service", ".socket", ".timer", ".path", ".target", ".mount",
];

/// x86-64 microarchitecture level (psABI), lowest first. ARM has no such agreed levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum IsaLevel {
    #[serde(rename = "x86-64-v2")]
    X86_64V2,
    #[serde(rename = "x86-64-v3")]
    X86_64V3,
    #[serde(rename = "x86-64-v4")]
    X86_64V4,
}

impl IsaLevel {
    const ALL: [Self; 3] = [Self::X86_64V2, Self::X86_64V3, Self::X86_64V4];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::X86_64V2 => "x86-64-v2",
            Self::X86_64V3 => "x86-64-v3",
            Self::X86_64V4 => "x86-64-v4",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, BootError> {
        Self::ALL
            .into_iter()
            .find(|l| l.as_str() == raw)
            .ok_or_else(|| {
                BootError::ReleaseFormat(format!(
                    "unknown ISA level {raw:?}: expected x86-64-v2, x86-64-v3 or x86-64-v4"
                ))
            })
    }
}

/// The highest level this CPU supports, or `None` for baseline x86-64 and other architectures.
pub fn current_isa_level() -> Option<IsaLevel> {
    #[cfg(target_arch = "x86_64")]
    {
        macro_rules! has {
            ($($f:tt),+) => { $(std::arch::is_x86_feature_detected!($f))&&+ };
        }
        if !has!("cmpxchg16b", "popcnt", "sse3", "ssse3", "sse4.1", "sse4.2") {
            None
        } else if !has!("avx", "avx2", "bmi1", "bmi2", "f16c", "fma", "lzcnt", "movbe") {
            Some(IsaLevel::X86_64V2)
        } else if !has!("avx512f", "avx512bw", "avx512cd", "avx512dq", "avx512vl") {
            Some(IsaLevel::X86_64V3)
        } else {
            Some(IsaLevel::X86_64V4)
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    None
}

/// Repository directory of one build: `x86_64-linux`, `x86_64-linux-v3` or `any`.
fn repo_arch_dir(arch: &str, isa_level: Option<IsaLevel>) -> String {
    match isa_level {
        Some(level) => format!("{arch}{}", level.as_str().trim_start_matches("x86-64")),
        None => arch.to_string(),
    }
}

/// What a person sees when choosing an extension, and what the base image must provide.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionInfo {
    /// Shown only; `revision` decides which build is newer.
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub homepage: String,
    /// SPDX expression.
    #[serde(default)]
    pub license: String,
    /// Features of the base image, not other extensions: there is no dependency solver.
    #[serde(default)]
    pub requires: Vec<String>,
}

impl ExtensionInfo {
    /// These strings are printed on a terminal: refuse control characters and essays.
    fn validate(&self) -> Result<(), BootError> {
        for text in [&self.version, &self.summary, &self.homepage, &self.license]
            .into_iter()
            .chain(&self.requires)
        {
            if text.len() > 1024 || text.chars().any(char::is_control) {
                return Err(BootError::ReleaseFormat(format!(
                    "extension metadata {text:?} is too long or contains control characters"
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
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
    /// Manual pages, each in its section directory (`.../man1/gcc.1.gz`).
    #[serde(default)]
    pub man: Vec<String>,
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
            .chain(&self.man)
            .chain(self.firmware.iter())
            .chain(self.kernel_modules.iter())
            .chain(self.opengl_driver.iter())
        {
            validate_store_export_path(p, owned_store_basenames)?;
        }

        for page in &self.man {
            if man_section_dir(Path::new(page)).is_none() {
                return Err(BootError::ReleaseFormat(format!(
                    "man export {page:?} must be a file in a section directory such as man1"
                )));
            }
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

/// The section directory (`man1`, `man3p`) that holds a manual page.
fn man_section_dir(page: &Path) -> Option<&str> {
    let dir = page.parent()?.file_name()?.to_str()?;
    let section = dir.strip_prefix("man")?;
    (!section.is_empty() && section.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(dir)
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
#[serde(deny_unknown_fields)]
pub struct ExtensionStatement {
    pub name: String,
    pub revision: u64,
    /// `x86_64-linux`, `aarch64-linux`, or `any` for data only.
    pub arch: String,
    /// The CPU level the programs need, if more than the baseline of `arch`.
    #[serde(default)]
    pub isa_level: Option<IsaLevel>,
    #[serde(default)]
    pub info: ExtensionInfo,
    /// Bytes of all files when installed.
    pub installed_size: u64,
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
    /// Domain-separated bytes signed by the ML-DSA-65 OS Release Publisher key: the whole
    /// statement as JSON, whose field order is that of the struct.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, BootError> {
        let mut buf = EXTENSION_DOMAIN.to_vec();
        serde_json::to_writer(&mut buf, self)
            .map_err(|e| BootError::ReleaseFormat(format!("serialize extension statement: {e}")))?;
        Ok(buf)
    }

    /// Everything that must hold for a statement to be signed or accepted.
    pub fn validate(&self) -> Result<(), BootError> {
        validate_extension_name(&self.name)?;
        self.info.validate()?;
        self.exports.validate_paths(&self.store_paths)?;
        if self.isa_level.is_some() && !self.arch.starts_with("x86_64-") {
            return Err(BootError::ReleaseFormat(format!(
                "an x86-64 ISA level does not apply to arch {:?}",
                self.arch
            )));
        }
        let e = &self.exports;
        if self.arch == ARCH_ANY
            && !(e.bin.is_empty()
                && e.systemd_units.is_empty()
                && e.kernel_modules.is_none()
                && e.opengl_driver.is_none())
        {
            return Err(BootError::ReleaseFormat(
                "an extension for any architecture cannot export commands, units, kernel modules \
                 or graphics drivers"
                    .into(),
            ));
        }
        Ok(())
    }

    /// The reason this CPU cannot run the extension, if any.
    pub fn cpu_mismatch(&self, cpu: Option<IsaLevel>) -> Option<String> {
        let needed = self.isa_level?;
        (cpu < Some(needed)).then(|| {
            format!(
                "it needs a CPU with {}, and this one has {}",
                needed.as_str(),
                cpu.map_or("less than x86-64-v2", IsaLevel::as_str)
            )
        })
    }
}

/// Refuse programs for PCs and ARM computers in an extension for any architecture. ELF files for
/// other processors are allowed: firmware often is one.
fn reject_native_programs(dir: &Path) -> Result<(), BootError> {
    const EM_386: u16 = 3;
    const EM_X86_64: u16 = 62;
    const EM_AARCH64: u16 = 183;

    let meta = fs::symlink_metadata(dir).map_err(|e| BootError::io(dir, e))?;
    if meta.is_dir() {
        for entry in fs::read_dir(dir).map_err(|e| BootError::io(dir, e))? {
            reject_native_programs(&entry.map_err(|e| BootError::io(dir, e))?.path())?;
        }
    } else if meta.is_file() {
        let mut head = [0u8; 20];
        let mut file = fs::File::open(dir).map_err(|e| BootError::io(dir, e))?;
        if meta.len() >= 20 {
            file.read_exact(&mut head)
                .map_err(|e| BootError::io(dir, e))?;
        }
        let machine = u16::from_le_bytes([head[18], head[19]]);
        if head.starts_with(b"\x7fELF") && [EM_386, EM_X86_64, EM_AARCH64].contains(&machine) {
            return Err(BootError::ReleaseFormat(format!(
                "{} is a program for one architecture; the extension cannot be for any",
                dir.display()
            )));
        }
    }
    Ok(())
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
        self.statement.validate()?;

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
    statement.validate()?;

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

/// Repo pointer (`extensions/<arch>[-v<level>]/<name>/latest.json`).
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
    /// The repository it came from, whose keys sign it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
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
    pub isa_level: Option<IsaLevel>,
    pub info: ExtensionInfo,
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
    // Refuse a bad statement before building anything; the image's facts are filled in below.
    let mut statement = ExtensionStatement {
        name: opts.name.clone(),
        revision: opts.revision,
        arch: opts.arch.clone(),
        isa_level: opts.isa_level,
        info: opts.info.clone(),
        installed_size: 0,
        erofs_cid: [0; 32],
        abi: opts.abi.clone(),
        store_paths: owned_store_basenames,
        exports: opts.exports.clone(),
        timestamp: opts.timestamp,
    };
    statement.validate()?;
    if opts.arch == ARCH_ANY {
        for path in &opts.store_paths {
            let name = path.file_name().unwrap_or_default();
            reject_native_programs(&opts.store_root.join(name))?;
        }
    }

    let ext_dir = opts.repo_dir.join(format!(
        "extensions/{}/{}",
        repo_arch_dir(&opts.arch, opts.isa_level),
        opts.name
    ));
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
    // Smaller copies for downloads.
    let manifest_json = serde_json::to_vec(&manifest)
        .map_err(|e| BootError::ReleaseFormat(format!("extension manifest: {e}")))?;
    for (path, bytes) in [
        (&erofs_path, built.erofs_bytes.as_slice()),
        (&manifest_path, manifest_json.as_slice()),
    ] {
        let mut gz = path.clone().into_os_string();
        gz.push(".gz");
        atomic_write_bytes(gz.as_ref(), &gzip_compress_bytes(bytes)?)?;
    }

    statement.erofs_cid = built.root_cid;
    statement.installed_size = built.total_logical_bytes;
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
    write_extension_index(&opts.repo_dir)?;

    Ok(PublishExtensionResult {
        name: opts.name.clone(),
        revision: opts.revision,
        erofs_cid_hex,
        blob_count: built.blobs.len(),
        erofs_size,
        head_path,
    })
}

fn free_bytes(dir: &Path) -> Result<u64, BootError> {
    use std::os::unix::ffi::OsStrExt;
    fs::create_dir_all(dir).map_err(|e| BootError::io(dir, e))?;
    let c_dir = std::ffi::CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| BootError::ReleaseFormat(format!("invalid path {dir:?}")))?;
    // SAFETY: `statvfs` is a plain C struct, and `c_dir` is a NUL-terminated string.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_dir.as_ptr(), &mut st) } != 0 {
        return Err(BootError::io(dir, std::io::Error::last_os_error()));
    }
    #[allow(clippy::unnecessary_cast)] // the field types differ between systems
    Ok(st.f_bavail as u64 * st.f_frsize as u64)
}

/// The builds of an extension that a machine could use, best first.
fn repo_arch_dirs(arch: &str, cpu: Option<IsaLevel>) -> Vec<(String, Option<IsaLevel>, String)> {
    let mut dirs = Vec::new();
    if arch.starts_with("x86_64-") {
        for level in IsaLevel::ALL.into_iter().rev().filter(|l| Some(*l) <= cpu) {
            dirs.push((arch.to_string(), Some(level), repo_arch_dir(arch, Some(level))));
        }
    }
    for a in [arch, ARCH_ANY] {
        dirs.push((a.to_string(), None, a.to_string()));
    }
    dirs
}

/// Where to look for extensions, and who may sign them there.
#[derive(Debug, Clone)]
pub struct ExtensionOrigin {
    /// A repository of [`crate::repositories`]; none for a folder the user named.
    pub repository: Option<String>,
    pub sources: Vec<String>,
    pub keys: Vec<[u8; PUBKEY_LEN]>,
}

impl ExtensionOrigin {
    pub fn folder(dir: &Path, keys: Vec<[u8; PUBKEY_LEN]>) -> Self {
        Self {
            repository: None,
            sources: vec![dir.to_string_lossy().into_owned()],
            keys,
        }
    }

    fn label(&self) -> String {
        match &self.repository {
            Some(name) => format!("repository {name}"),
            None => self.sources.join(", "),
        }
    }
}

/// Whether a source answered that it does not have the object.
fn is_absent(e: &BootError) -> bool {
    match e {
        BootError::Io { source, .. } => source.kind() == std::io::ErrorKind::NotFound,
        BootError::Command(message) => message.contains(" 404"),
        _ => false,
    }
}

/// Find the newest revision of an extension that this machine can run, and among builds of the
/// same revision the one for the highest CPU level. The signature is verified. A source may be out
/// of date or unreachable, so all are asked.
pub fn find_extension(
    origin: &ExtensionOrigin,
    name: &str,
    arch: &str,
    cpu: Option<IsaLevel>,
) -> Result<SignedExtension, BootError> {
    validate_extension_name(name)?;
    let mut best: Option<SignedExtension> = None;
    let mut problem = None;
    for (build_arch, isa_level, dir) in repo_arch_dirs(arch, cpu) {
        for source in &origin.sources {
            match fetch_extension_head(source, &dir, name, &build_arch, isa_level, &origin.keys) {
                Ok(found) => {
                    if best
                        .as_ref()
                        .is_none_or(|b| b.statement.revision < found.statement.revision)
                    {
                        best = Some(found);
                    }
                }
                Err(e) if is_absent(&e) => {}
                Err(e) => problem = Some(e),
            }
        }
    }
    match (best, problem) {
        (Some(found), _) => Ok(found),
        (None, Some(e)) => Err(e),
        (None, None) => Err(BootError::ReleaseFormat(format!(
            "no extension {name:?} for this computer in {}",
            origin.label()
        ))),
    }
}

fn fetch_extension_head(
    source: &str,
    dir: &str,
    name: &str,
    build_arch: &str,
    isa_level: Option<IsaLevel>,
    keys: &[[u8; PUBKEY_LEN]],
) -> Result<SignedExtension, BootError> {
    let path = format!("extensions/{dir}/{name}/latest.json");
    let head: ExtensionHead = serde_json::from_slice(&probe_upstream_object(source, &path)?)
        .map_err(|e| BootError::ReleaseFormat(format!("invalid ExtensionHead JSON: {e}")))?;
    let st = &head.extension.statement;
    if head.name != name
        || st.name != name
        || head.latest_revision != st.revision
        || st.arch != build_arch
        || st.isa_level != isa_level
    {
        return Err(BootError::ReleaseFormat(format!(
            "{source}/{path} does not match the extension it contains ({} rev {}, {})",
            st.name,
            st.revision,
            repo_arch_dir(&st.arch, st.isa_level)
        )));
    }
    head.extension.verify_against_keys(keys)?;
    Ok(head.extension)
}

/// Finds an extension among several repositories. A name that two of them offer is refused: which
/// one the user means decides whose software runs.
pub fn locate_extension<'a>(
    origins: &'a [ExtensionOrigin],
    name: &str,
    arch: &str,
    cpu: Option<IsaLevel>,
) -> Result<(&'a ExtensionOrigin, SignedExtension), BootError> {
    let mut found = Vec::new();
    let mut problem = None;
    for origin in origins {
        match find_extension(origin, name, arch, cpu) {
            Ok(extension) => found.push((origin, extension)),
            Err(e) => problem = Some(e),
        }
    }
    if found.len() > 1 {
        let choices: Vec<String> = found
            .iter()
            .filter_map(|(o, _)| Some(format!("{}/{name}", o.repository.as_ref()?)))
            .collect();
        return Err(BootError::ReleaseFormat(format!(
            "several repositories offer {name}: choose {}",
            choices.join(" or ")
        )));
    }
    found.pop().ok_or_else(|| {
        problem.unwrap_or_else(|| {
            BootError::ReleaseFormat("no repository provides extensions".into())
        })
    })
}

/// Names of all extensions that have a build this machine could use. The index is not signed: it
/// only says what to look for.
pub fn list_extensions(origin: &ExtensionOrigin, arch: &str, cpu: Option<IsaLevel>) -> Vec<String> {
    let mut names = BTreeSet::new();
    for source in &origin.sources {
        let index: BTreeMap<String, Vec<String>> = match probe_upstream_object(source, EXTENSION_INDEX)
            .and_then(|raw| {
                serde_json::from_slice(&raw)
                    .map_err(|e| BootError::ReleaseFormat(format!("{source}/{EXTENSION_INDEX}: {e}")))
            }) {
            Ok(index) => index,
            Err(e) => {
                if !is_absent(&e) {
                    tracing::warn!("{e}");
                }
                continue;
            }
        };
        for (_, _, dir) in repo_arch_dirs(arch, cpu) {
            names.extend(index.get(&dir).into_iter().flatten().cloned());
        }
    }
    names.retain(|n| validate_extension_name(n).is_ok());
    names.into_iter().collect()
}

/// Lists what the repository holds, for clients that cannot read its folders.
fn write_extension_index(repo_dir: &Path) -> Result<(), BootError> {
    let subdirs = |dir: &Path| -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        names
    };
    let root = repo_dir.join("extensions");
    let index: BTreeMap<String, Vec<String>> = subdirs(&root)
        .into_iter()
        .map(|arch| {
            let names = subdirs(&root.join(&arch));
            (arch, names)
        })
        .collect();
    atomic_write_json(&repo_dir.join(EXTENSION_INDEX), &index)
}

/// The features the running base image declares; none if the file is missing.
pub fn load_features(path: &Path) -> BTreeSet<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Fetch, verify (ML-DSA-65 + anti-downgrade + BLAKE3 EROFS + BLAKE3 CAS blobs), and enable an
/// extension from a local or mounted UXP fabric repository. Takes effect on next reboot.
pub fn enable_extension(
    state_dir: &Path,
    origin: &ExtensionOrigin,
    name: &str,
    arch: &str,
    cpu: Option<IsaLevel>,
    features: &BTreeSet<String>,
    allow_downgrade: bool,
) -> Result<SignedExtension, BootError> {
    let extension = find_extension(origin, name, arch, cpu)?;
    let statement = &extension.statement;
    if let Some(missing) = statement.info.requires.iter().find(|f| !features.contains(*f)) {
        return Err(BootError::ReleaseFormat(format!(
            "extension {name} needs {missing:?}, which this version of MinOS does not provide"
        )));
    }

    // Anti-downgrade against currently enabled revision.
    let mut cfg = load_extensions_config(state_dir)?;
    if !allow_downgrade
        && let Some(existing) = cfg.enabled.iter().find(|e| e.name == name)
        // Revisions of different repositories say nothing about each other.
        && existing.repository == origin.repository
        && statement.revision < existing.revision
    {
        return Err(BootError::RollbackRejected {
            generation: statement.revision,
            watermark: existing.revision,
        });
    }

    let erofs_cid = statement.erofs_cid;
    let erofs_cid_hex = encode_hex(&erofs_cid);
    let (erofs_bytes, _) = fetch_verified_metadata_maybe_gzipped(
        &origin.sources,
        &format!("images/{erofs_cid_hex}.erofs"),
        &erofs_cid,
        None,
    )?;
    validate_erofs_superblock(&erofs_bytes)?;

    // The manifest is not signed: the signed image decides which files there are.
    let (manifest, _) = fetch_first_available_maybe_gzipped(
        &origin.sources,
        &format!("manifests/{erofs_cid_hex}.json"),
        None,
    )?;
    let manifest: ExtensionManifest = serde_json::from_slice(&manifest)
        .map_err(|e| BootError::ReleaseFormat(format!("invalid extension manifest: {e}")))?;
    let listed: BTreeSet<String> = manifest.blobs.iter().map(|b| b.cid.clone()).collect();
    if listed != extract_cas_redirect_cids(&erofs_bytes)? {
        return Err(BootError::ReleaseFormat(format!(
            "the manifest of extension {name} does not match its signed image"
        )));
    }

    let cas = CasStore::new(state_dir.join("cache/uxp/blobs"));
    cas.ensure_shard_dirs()?;
    let missing_bytes: u64 = manifest
        .blobs
        .iter()
        .filter(|b| !cas.blob_path(&b.cid).is_file())
        .map(|b| b.size)
        .sum();
    let free = free_bytes(state_dir)?;
    if missing_bytes > free {
        return Err(BootError::ReleaseFormat(format!(
            "not enough disk space for extension {name}: it needs {} MB more and {} MB are free",
            missing_bytes / 1_000_000,
            free / 1_000_000
        )));
    }
    hydrate_manifest_blobs(&cas, &origin.sources, &manifest.blobs, &[], true)?;

    // Persist verified EROFS + per-CID SignedExtension in cache and enable in persist/current.
    atomic_write_bytes(
        &cached_extension_erofs_path(state_dir, &erofs_cid_hex),
        &erofs_bytes,
    )?;
    atomic_write_json(
        &cached_extension_meta_path(state_dir, name, &erofs_cid_hex),
        &extension,
    )?;

    cfg.enabled.retain(|e| e.name != name);
    cfg.enabled.push(EnabledExtensionEntry {
        name: name.to_string(),
        revision: statement.revision,
        erofs_cid: erofs_cid_hex,
        repository: origin.repository.clone(),
    });
    cfg.enabled.sort_by(|a, b| a.name.cmp(&b.name));
    save_extensions_config(state_dir, &cfg)?;

    Ok(extension)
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
/// `(booting_gen, kernel_uname, os_abi, cpu)`.
///
/// Fails open to the base OS: any extension that is missing, fails ML-DSA-65 or BLAKE3
/// verification, mismatches the pinned `(revision, erofs_cid)`, or mismatches the booting
/// generation/kernel ABI or the CPU is skipped with a warning so a bad extension never strands boot.
pub fn resolve_boot_extensions_from_persist(
    state_dir: &Path,
    persist_dir: &Path,
    booting_gen: u64,
    kernel_uname: Option<&str>,
    os_abi: &str,
    cpu: Option<IsaLevel>,
    keys_of: &dyn Fn(Option<&str>) -> Vec<[u8; PUBKEY_LEN]>,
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
        if let Err(e) = signed.verify_against_keys(&keys_of(entry.repository.as_deref())) {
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

        if let Some(reason) = signed.statement.cpu_mismatch(cpu) {
            tracing::warn!(name = %entry.name, reason, "skipping extension: unsupported CPU");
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
    cpu: Option<IsaLevel>,
    trusted_keys: &[[u8; PUBKEY_LEN]],
) -> Vec<ResolvedExtension> {
    resolve_boot_extensions_from_persist(
        state_dir,
        &state_dir.join("persist/current"),
        booting_gen,
        kernel_uname,
        os_abi,
        cpu,
        &|_| trusted_keys.to_vec(),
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

        // `man` finds these next to /run/minos-ext/bin.
        for page in &exports.man {
            let page = Path::new(page);
            if let Some(section) = man_section_dir(page)
                && project_symlink(page, &targets.run_ext_dir.join("share/man").join(section))?
            {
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
            isa_level: None,
            info: Default::default(),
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
                isa_level: None,
                info: Default::default(),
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
            enable_extension(&state, &ExtensionOrigin::folder(&repo, vec![wrong_pk]), "tailscale", "x86_64-linux", None, &Default::default(), false),
            Err(BootError::InvalidSignature)
        ));

        // Valid enable succeeds and caches per-(name, erofs_cid).
        let enabled = enable_extension(
            &state,
            &ExtensionOrigin::folder(&repo, vec![pk]),
            "tailscale",
            "x86_64-linux",
            None,
            &Default::default(),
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

    /// A store with one package holding `files`, and options to publish it.
    fn demo(root: &Path, files: &[(&str, &[u8])]) -> PublishExtensionOptions {
        let store = root.join("store");
        let pkg = store.join("00000000000000000000000000000000-demo-1.0");
        for (file, data) in files {
            let path = pkg.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }
        PublishExtensionOptions {
            repo_dir: root.join("repo"),
            store_root: store,
            store_paths: vec![pkg],
            name: "demo".into(),
            revision: 1,
            arch: "x86_64-linux".into(),
            isa_level: None,
            info: ExtensionInfo::default(),
            abi: ExtensionAbi::Userspace {
                os_abi: DEFAULT_OS_ABI.into(),
            },
            exports: ExtensionExports::default(),
            publisher_seed: [0x5A; SEED_LEN],
            timestamp: 1000,
        }
    }

    fn origin(root: &Path) -> ExtensionOrigin {
        ExtensionOrigin::folder(&root.join("repo"), vec![public_key_from_seed(&[0x5A; SEED_LEN])])
    }

    fn enable(root: &Path, arch: &str, cpu: Option<IsaLevel>) -> Result<SignedExtension, BootError> {
        enable_extension(
            &root.join("state"),
            &origin(root),
            "demo",
            arch,
            cpu,
            &BTreeSet::from(["containers".to_string()]),
            false,
        )
    }

    #[test]
    fn picks_the_best_build_for_the_cpu_and_skips_it_at_boot_on_an_older_one() {
        use IsaLevel::{X86_64V2, X86_64V3, X86_64V4};
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let pk = public_key_from_seed(&[0x5A; SEED_LEN]);
        let mut opts = demo(root, &[("share/doc/x", b"x")]);
        let boot = |cpu| {
            resolve_boot_extensions(&root.join("state"), 1, None, DEFAULT_OS_ABI, cpu, &[pk]).len()
        };

        opts.isa_level = Some(X86_64V3);
        publish_extension(&opts).unwrap();
        assert!(root.join("repo/extensions/x86_64-linux-v3/demo/latest.json").is_file());
        // Only a v3 build exists.
        assert!(enable(root, "x86_64-linux", Some(X86_64V2)).is_err());
        assert!(enable(root, "aarch64-linux", None).is_err());
        enable(root, "x86_64-linux", Some(X86_64V4)).unwrap();
        assert_eq!((boot(Some(X86_64V3)), boot(Some(X86_64V2)), boot(None)), (1, 0, 0));

        // Same revision: the higher level wins where it runs, the baseline elsewhere.
        opts.isa_level = None;
        publish_extension(&opts).unwrap();
        let level = |cpu| enable(root, "x86_64-linux", cpu).unwrap().statement.isa_level;
        assert_eq!(level(Some(X86_64V3)), Some(X86_64V3));
        assert_eq!(level(Some(X86_64V2)), None);
        assert_eq!(boot(None), 1);

        // A newer revision wins over a higher level.
        opts.revision = 2;
        publish_extension(&opts).unwrap();
        assert_eq!(level(Some(X86_64V3)), None);
        assert_eq!(
            list_extensions(&origin(root), "x86_64-linux", Some(X86_64V3)),
            ["demo"]
        );

        // A build copied to the directory of another level is refused.
        fs::copy(
            root.join("repo/extensions/x86_64-linux-v3/demo/latest.json"),
            root.join("repo/extensions/x86_64-linux/demo/latest.json"),
        )
        .unwrap();
        assert!(enable(root, "x86_64-linux", None).is_err());
    }

    #[test]
    fn a_name_in_two_repositories_must_be_chosen_and_its_keys_decide_at_boot() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        publish_extension(&demo(root, &[("share/doc/x", b"x")])).unwrap();
        let named = |name: &str| ExtensionOrigin { repository: Some(name.into()), ..origin(root) };
        let origins = [named("minos"), named("friend")];
        let arch = "x86_64-linux";
        let err = locate_extension(&origins, "demo", arch, None).unwrap_err().to_string();
        assert!(err.contains("minos/demo or friend/demo"), "{err}");
        assert!(locate_extension(&origins, "other", arch, None).is_err());
        // An unreachable source does not hide the others.
        let mut origin = named("friend");
        origin.sources.insert(0, root.join("offline").to_string_lossy().into_owned());
        let (found, _) = locate_extension(std::slice::from_ref(&origin), "demo", arch, None).unwrap();

        let state = root.join("state");
        enable_extension(&state, found, "demo", arch, None, &BTreeSet::new(), false).unwrap();
        let boots = |owner: &str| {
            let keys = |r: Option<&str>| {
                if r == Some(owner) { origin.keys.clone() } else { Vec::new() }
            };
            let persist = state.join("persist/current");
            resolve_boot_extensions_from_persist(&state, &persist, 1, None, DEFAULT_OS_ABI, None, &keys)
                .len()
        };
        assert_eq!((boots("friend"), boots("minos")), (1, 0));
    }

    #[test]
    fn extensions_for_any_architecture_hold_only_data() {
        let elf = |machine: u16| {
            let mut f = vec![0u8; 64];
            f[..4].copy_from_slice(b"\x7fELF");
            f[18..20].copy_from_slice(&machine.to_le_bytes());
            f
        };
        let tmp = TempDir::new().unwrap();
        let mut opts = demo(tmp.path(), &[("lib/firmware/dsp.elf", &elf(243)), ("short", b"x")]);
        opts.arch = ARCH_ANY.into();
        publish_extension(&opts).unwrap();
        for arch in ["x86_64-linux", "aarch64-linux"] {
            assert_eq!(enable(tmp.path(), arch, None).unwrap().statement.arch, ARCH_ANY);
        }

        opts.isa_level = Some(IsaLevel::X86_64V3);
        assert!(publish_extension(&opts).is_err());
        opts.isa_level = None;
        opts.exports.bin = vec!["/nix/store/00000000000000000000000000000000-demo-1.0/short".into()];
        assert!(publish_extension(&opts).is_err());

        for machine in [62, 183] {
            let tmp = TempDir::new().unwrap();
            let mut opts = demo(tmp.path(), &[("lib/x.so", &elf(machine))]);
            opts.arch = ARCH_ANY.into();
            assert!(publish_extension(&opts).is_err());
        }
    }

    #[test]
    fn signature_covers_metadata_and_unknown_fields_are_refused() {
        let tmp = TempDir::new().unwrap();
        let mut opts = demo(tmp.path(), &[("share/doc/x", b"x")]);
        opts.info.requires = vec!["containers".into()];
        opts.info.summary = "Demo".into();
        publish_extension(&opts).unwrap();
        let ext = enable(tmp.path(), "x86_64-linux", None).unwrap();
        assert_eq!(ext.statement.installed_size, 1);

        let pk = public_key_from_seed(&[0x5A; SEED_LEN]);
        let mut changed = ext.clone();
        changed.statement.info.requires.clear();
        assert!(changed.verify_against_keys(&[pk]).is_err());

        let mut json = serde_json::to_value(&ext).unwrap();
        json["statement"]["needs_something_new"] = true.into();
        assert!(serde_json::from_value::<SignedExtension>(json).is_err());

        opts.revision = 2;
        opts.info.requires = vec!["time-travel".into()];
        publish_extension(&opts).unwrap();
        let err = enable(tmp.path(), "x86_64-linux", None).unwrap_err().to_string();
        assert!(err.contains("time-travel"), "{err}");

        opts.info.summary = "\x1b[2J".into();
        assert!(publish_extension(&opts).is_err());
    }

    #[test]
    fn man_pages_are_projected_by_section() {
        let tmp = TempDir::new().unwrap();
        let base = "/nix/store/00000000000000000000000000000000-demo-1.0/share/man";
        let mut opts = demo(tmp.path(), &[("share/man/man1/demo.1.gz", b"x")]);
        opts.exports.man = vec![format!("{base}/man1/demo.1.gz")];
        publish_extension(&opts).unwrap();
        let ext = enable(tmp.path(), "x86_64-linux", None).unwrap();
        let run = tmp.path().join("run");
        let targets = ActivateTargets {
            run_ext_dir: run.clone(),
            ..Default::default()
        };
        activate_signed_extensions(&[ext], &targets).unwrap();
        assert!(run.join("share/man/man1/demo.1.gz").is_symlink());

        for bad in ["demo.1.gz", "man/demo.1.gz", "de/demo.1.gz"] {
            opts.exports.man = vec![format!("{base}/{bad}")];
            assert!(publish_extension(&opts).is_err(), "{bad}");
        }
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

//! Per-machine kernel parameters via locally PE-signed `systemd-stub` `.addon.efi` files
//! (Spec 2 of `docs/machine-customization.md`).
//!
//! Security & rollback invariants:
//! - Canonical config lives in `<state>/persist/current/etc/minos/kargs.json`.
//! - Parameters are normalized (quotes stripped, `-` mapped to `_`, split on `=`) and checked
//!   against a strict allowlist of hardware/driver quirk parameters plus a defense-in-depth
//!   denylist. Leading `@` is rejected so `ukify --cmdline=@...` can never read arbitrary files.
//! - Signing fails loudly if the machine's `db.key` / `db.crt` is missing (never silently stages
//!   an unsigned addon that enforcing Secure Boot would ignore).
//! - Rollback safety: when multiple OS generations exist on the ESP, local addons are staged ONLY
//!   onto the newest generation UKI, leaving the older blessed fallback UKI clean. `minos-rescue.efi`
//!   never receives local addons.
//! - Cached addons carry a BLAKE3 hash of `kargs.json` so a state rollback never re-applies stale
//!   kernel parameters.

use crate::{BootError, atomic_write_bytes, atomic_write_json, encode_hex, sync_dir};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const KARGS_SCHEMA_VERSION: u32 = 1;
pub const LOCAL_ADDON_FILENAME: &str = "minos-local.addon.efi";

/// Normalized (lowercase, `-` -> `_`, quotes stripped) parameter name prefixes explicitly allowed
/// for per-machine hardware quirks.
const ALLOWED_PREFIXES: &[&str] = &[
    // GPU / display / framebuffer
    "amdgpu.",
    "i915.",
    "xe.",
    "nouveau.",
    "nvidia.",
    "nvidia_drm.",
    "nvidia_modeset.",
    "radeon.",
    "drm.",
    "drm_kms_helper.",
    "fbcon",
    "video",
    // Power, ACPI, sleep, storage, PCIe
    "acpi_",
    "ec_sys.",
    "mem_sleep_default",
    "nvme.",
    "nvme_core.",
    "pcie_aspm",
    "pcie_port_pm",
    // USB / HID / audio / wireless / NICs
    "usbcore.",
    "usbhid.",
    "hid_",
    "snd_",
    "btusb.",
    "iwlwifi.",
    "iwlmvm.",
    "ath",
    "rtw",
    "mt79",
    "r8169.",
    "e1000e.",
    "igc.",
    // Platform / laptop vendor quirks
    "thinkpad_acpi.",
    "dell_",
    "asus_",
    "hp_",
    "apple_",
    "cros_",
    "framework_",
    // CPU / scheduler / memory tunables
    "processor.",
    "intel_pstate",
    "amd_pstate",
    "cpufreq.",
    "cpuidle.",
    "zswap.",
    "transparent_hugepage",
    "nmi_watchdog",
];

/// Exact normalized parameter names allowed without a value or suffix.
const ALLOWED_EXACT: &[&str] = &["nomodeset", "nowatchdog", "pcie_aspm"];

/// Defense-in-depth denylist checked on normalized parameter names (always rejected even if
/// an allowlist entry were ever broadened).
const DENIED_NORMALIZED_PREFIXES: &[&str] = &[
    "init",
    "rdinit",
    "root",
    "minos.",
    "rd.",
    "luks.",
    "selinux",
    "enforcing",
    "lsm",
    "security",
    "lockdown",
    "apparmor",
    "ima_",
    "mitigations",
    "iommu",
    "intel_iommu",
    "amd_iommu",
    "module_blacklist",
    "modprobe.",
    "module.",
    "systemd.",
    "break",
];

const DENIED_NORMALIZED_EXACT: &[&str] = &["single", "s", "1", "_b", "emergency", "rescue"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KargsConfig {
    #[serde(default = "default_schema")]
    pub schema: u32,
    #[serde(default)]
    pub params: Vec<String>,
}

fn default_schema() -> u32 {
    KARGS_SCHEMA_VERSION
}

impl Default for KargsConfig {
    fn default() -> Self {
        Self {
            schema: KARGS_SCHEMA_VERSION,
            params: Vec::new(),
        }
    }
}

pub fn kargs_config_path(state_dir: &Path) -> PathBuf {
    state_dir.join("persist/current/etc/minos/kargs.json")
}

pub fn cached_addon_path(state_dir: &Path) -> PathBuf {
    state_dir.join("cache/uxp/local.addon.efi")
}

pub fn cached_addon_hash_path(state_dir: &Path) -> PathBuf {
    state_dir.join("cache/uxp/local.addon.hash")
}

/// Deterministic digest of a `KargsConfig`'s parameter list so cached addons are bound to the
/// exact `kargs.json` content (and invalidated automatically on state rollback).
pub fn kargs_digest_hex(cfg: &KargsConfig) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"minos-kargs-v1\0");
    for p in &cfg.params {
        hasher.update(&(p.len() as u32).to_be_bytes());
        hasher.update(p.as_bytes());
    }
    encode_hex(hasher.finalize().as_bytes())
}

/// Normalize and validate a single kernel parameter against the allowlist + denylist.
pub fn validate_karg(raw: &str) -> Result<String, BootError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(BootError::Cmdline("kernel parameter must not be empty".into()));
    }
    if trimmed.starts_with('@') {
        return Err(BootError::Cmdline(format!(
            "kernel parameter {trimmed:?} must not start with '@' (ukify file-include syntax)"
        )));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(BootError::Cmdline(format!(
            "kernel parameter {trimmed:?} contains control characters"
        )));
    }

    let mut in_quotes = false;
    for ch in trimmed.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch.is_whitespace() && !in_quotes {
            return Err(BootError::Cmdline(format!(
                "kernel parameter {trimmed:?} contains unquoted whitespace"
            )));
        }
    }
    if in_quotes {
        return Err(BootError::Cmdline(format!(
            "kernel parameter {trimmed:?} has unbalanced quotes"
        )));
    }

    // Strip all quotes (matching Linux kernel's parse_args) before extracting parameter name.
    let unquoted: String = trimmed.chars().filter(|&c| c != '"').collect();
    if unquoted.is_empty() || unquoted.starts_with('@') {
        return Err(BootError::Cmdline(format!(
            "kernel parameter {trimmed:?} is invalid after unquoting"
        )));
    }

    let raw_key = unquoted.split_once('=').map_or(unquoted.as_str(), |(k, _)| k);
    let norm_key: String = raw_key
        .chars()
        .map(|c| {
            let lc = c.to_ascii_lowercase();
            if lc == '-' { '_' } else { lc }
        })
        .collect();

    if DENIED_NORMALIZED_EXACT.contains(&norm_key.as_str()) {
        return Err(BootError::Cmdline(format!(
            "kernel parameter {trimmed:?} is forbidden by MinOS security policy"
        )));
    }
    for &prefix in DENIED_NORMALIZED_PREFIXES {
        if norm_key == prefix.trim_end_matches('.')
            || norm_key.starts_with(prefix)
        {
            return Err(BootError::Cmdline(format!(
                "kernel parameter {trimmed:?} is forbidden by MinOS security policy"
            )));
        }
    }

    let allowed = ALLOWED_EXACT.contains(&norm_key.as_str())
        || ALLOWED_PREFIXES.iter().any(|&p| {
            if p.ends_with('.') || p.ends_with('_') {
                norm_key.starts_with(p)
            } else {
                norm_key == p
            }
        });
    if !allowed {
        return Err(BootError::Cmdline(format!(
            "kernel parameter {trimmed:?} (normalized key {norm_key:?}) is not in the MinOS hardware-quirk allowlist"
        )));
    }

    Ok(trimmed.to_string())
}

pub fn load_kargs(state_dir: &Path) -> Result<KargsConfig, BootError> {
    let path = kargs_config_path(state_dir);
    if !path.exists() {
        return Ok(KargsConfig::default());
    }
    let raw = fs::read(&path).map_err(|e| BootError::io(&path, e))?;
    let cfg: KargsConfig = serde_json::from_slice(&raw)
        .map_err(|e| BootError::Cmdline(format!("invalid kargs.json: {e}")))?;
    Ok(cfg)
}

pub fn save_kargs(state_dir: &Path, cfg: &KargsConfig) -> Result<(), BootError> {
    for p in &cfg.params {
        validate_karg(p)?;
    }
    atomic_write_json(&kargs_config_path(state_dir), cfg)
}

pub fn append_kargs(state_dir: &Path, additions: &[String]) -> Result<KargsConfig, BootError> {
    let mut cfg = load_kargs(state_dir)?;
    for raw in additions {
        let valid = validate_karg(raw)?;
        if !cfg.params.contains(&valid) {
            cfg.params.push(valid);
        }
    }
    save_kargs(state_dir, &cfg)?;
    Ok(cfg)
}

pub fn remove_kargs(state_dir: &Path, removals: &[String]) -> Result<KargsConfig, BootError> {
    let mut cfg = load_kargs(state_dir)?;
    cfg.params.retain(|p| !removals.iter().any(|r| r.trim() == p));
    save_kargs(state_dir, &cfg)?;
    Ok(cfg)
}

pub fn clear_kargs(state_dir: &Path) -> Result<KargsConfig, BootError> {
    let cfg = KargsConfig::default();
    save_kargs(state_dir, &cfg)?;
    Ok(cfg)
}

/// Build an unsigned PE `.addon.efi` image carrying `params` using `ukify` + `addon*.efi.stub`.
pub fn build_addon_efi_bytes(
    params: &[String],
    ukify_bin: Option<&Path>,
    stub_path: Option<&Path>,
) -> Result<Vec<u8>, BootError> {
    if params.is_empty() {
        return Err(BootError::Cmdline(
            "cannot build addon EFI with zero parameters".into(),
        ));
    }
    for p in params {
        validate_karg(p)?;
    }
    let cmdline = params.join(" ");

    let tmp_dir = std::env::temp_dir().join(format!(
        "minos-kargs-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&tmp_dir).map_err(|e| BootError::io(&tmp_dir, e))?;
    let out_path = tmp_dir.join(LOCAL_ADDON_FILENAME);

    let bin = ukify_bin.unwrap_or_else(|| Path::new("ukify"));
    let mut cmd = Command::new(bin);
    cmd.arg("build")
        .arg(format!("--cmdline={cmdline}"))
        .arg(format!("--output={}", out_path.display()));
    if let Some(stub) = stub_path {
        cmd.arg(format!("--stub={}", stub.display()));
    }

    let output = cmd
        .output()
        .map_err(|e| BootError::Command(format!("failed to invoke ukify ({}): {e}", bin.display())))?;
    if !output.status.success() {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(BootError::Command(format!(
            "ukify build addon failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    let bytes = fs::read(&out_path).map_err(|e| BootError::io(&out_path, e))?;
    let _ = fs::remove_dir_all(&tmp_dir);
    Ok(bytes)
}

/// Stage (or remove) `minos-local.addon.efi` on the ESP.
///
/// Rollback safety:
/// - Never stages onto `minos-rescue.efi` (and removes any stale rescue addon).
/// - When multiple OS generation UKIs exist on the ESP, stages ONLY onto the **highest**
///   generation UKI (and clears older fallback UKIs' local addons) so a bad kernel parameter
///   never breaks the previous blessed fallback generation.
/// - Stages into the canonical `minos-gen<N>.efi.extra.d` directory (and, if the UKI filename
///   currently carries a `+tries` boot counter, also mirrors into `<exact-uki>.extra.d`).
pub fn stage_addon_to_esp(
    esp_dir: &Path,
    signed_addon_bytes: Option<&[u8]>,
) -> Result<Vec<PathBuf>, BootError> {
    let efi_linux = esp_dir.join("EFI/Linux");
    if !efi_linux.exists() {
        return Ok(Vec::new());
    }

    // Ensure rescue UKI never carries local addons.
    let rescue_addon = efi_linux
        .join("minos-rescue.efi.extra.d")
        .join(LOCAL_ADDON_FILENAME);
    if rescue_addon.exists() {
        let _ = fs::remove_file(&rescue_addon);
    }

    // Discover all normal generation UKIs on the ESP.
    let mut gen_ukis: Vec<(u64, String)> = Vec::new();
    for entry in fs::read_dir(&efi_linux).map_err(|e| BootError::io(&efi_linux, e))? {
        let entry = entry.map_err(|e| BootError::io(&efi_linux, e))?;
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let Some(name_str) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Some((gen_id, _)) = crate::bless::parse_uki_filename(&name_str) {
            gen_ukis.push((gen_id, name_str));
        }
    }

    let target_gen = gen_ukis.iter().map(|(g, _)| *g).max();
    let mut staged_paths = Vec::new();

    for (gen_id, name_str) in &gen_ukis {
        let canonical_dir = efi_linux.join(format!("minos-gen{gen_id}.efi.extra.d"));
        let exact_dir = efi_linux.join(format!("{name_str}.extra.d"));

        let is_target = Some(*gen_id) == target_gen;
        match (signed_addon_bytes, is_target) {
            (Some(bytes), true) => {
                fs::create_dir_all(&canonical_dir).map_err(|e| BootError::io(&canonical_dir, e))?;
                let p1 = canonical_dir.join(LOCAL_ADDON_FILENAME);
                atomic_write_bytes(&p1, bytes)?;
                staged_paths.push(p1);

                if exact_dir != canonical_dir {
                    fs::create_dir_all(&exact_dir).map_err(|e| BootError::io(&exact_dir, e))?;
                    let p2 = exact_dir.join(LOCAL_ADDON_FILENAME);
                    atomic_write_bytes(&p2, bytes)?;
                    staged_paths.push(p2);
                }
            }
            _ => {
                for dir in [&canonical_dir, &exact_dir] {
                    let addon_path = dir.join(LOCAL_ADDON_FILENAME);
                    if addon_path.exists() {
                        fs::remove_file(&addon_path).map_err(|e| BootError::io(&addon_path, e))?;
                        let _ = sync_dir(dir);
                    }
                }
            }
        }
    }

    sync_dir(&efi_linux)?;
    Ok(staged_paths)
}

/// Rebuild, locally PE-sign with the device's `db.key` (failing loudly if missing unless
/// `allow_unsigned` is set), cache with its `kargs.json` hash, and stage onto the ESP.
pub fn sync_local_addon_for_esp(
    state_dir: &Path,
    esp_dir: &Path,
    ukify_bin: Option<&Path>,
    stub_path: Option<&Path>,
    allow_unsigned: bool,
) -> Result<Vec<PathBuf>, BootError> {
    let cfg = load_kargs(state_dir)?;
    let cache_path = cached_addon_path(state_dir);
    let hash_path = cached_addon_hash_path(state_dir);

    if cfg.params.is_empty() {
        let _ = fs::remove_file(&cache_path);
        let _ = fs::remove_file(&hash_path);
        return stage_addon_to_esp(esp_dir, None);
    }

    let sb_dir = crate::secure_boot::secure_boot_dir(state_dir);
    let db_key = sb_dir.join("db.key");
    let db_crt = sb_dir.join("db.crt");
    if !allow_unsigned && (!db_key.is_file() || !db_crt.is_file()) {
        return Err(BootError::Command(format!(
            "cannot sign local UKI addon: device Secure Boot key/cert missing in {} (refusing to stage an unsigned addon that Secure Boot would silently ignore)",
            sb_dir.display()
        )));
    }

    let raw_addon = build_addon_efi_bytes(&cfg.params, ukify_bin, stub_path)?;
    let signed_addon = if db_key.is_file() && db_crt.is_file() {
        crate::secure_boot::sign_efi_with_device_key_if_available(state_dir, &raw_addon)?
    } else {
        raw_addon
    };

    atomic_write_bytes(&cache_path, &signed_addon)?;
    atomic_write_bytes(&hash_path, format!("{}\n", kargs_digest_hex(&cfg)).as_bytes())?;
    stage_addon_to_esp(esp_dir, Some(&signed_addon))
}

/// Copy any cached locally-signed addon onto a freshly staged UKI ONLY if the cached addon's
/// `kargs.json` hash matches the current `kargs.json` (protecting against stale cache after rollback).
pub fn propagate_cached_addon_to_uki(
    state_dir: &Path,
    uki_dest_path: &Path,
) -> Result<Option<PathBuf>, BootError> {
    let cfg = load_kargs(state_dir)?;
    if cfg.params.is_empty() {
        return Ok(None);
    }
    let cache_path = cached_addon_path(state_dir);
    let hash_path = cached_addon_hash_path(state_dir);
    if !cache_path.is_file() || !hash_path.is_file() {
        return Ok(None);
    }
    let cached_hash = fs::read_to_string(&hash_path)
        .map_err(|e| BootError::io(&hash_path, e))?
        .trim()
        .to_string();
    if cached_hash != kargs_digest_hex(&cfg) {
        tracing::warn!("cached local.addon.efi hash mismatches current kargs.json; skipping stale addon");
        return Ok(None);
    }

    let Some(name_str) = uki_dest_path.file_name().and_then(|n| n.to_str()) else {
        return Ok(None);
    };
    let Some((gen_id, _)) = crate::bless::parse_uki_filename(name_str) else {
        return Ok(None);
    };

    let bytes = fs::read(&cache_path).map_err(|e| BootError::io(&cache_path, e))?;
    let parent = uki_dest_path.parent().unwrap_or_else(|| Path::new("."));

    let canonical_dir = parent.join(format!("minos-gen{gen_id}.efi.extra.d"));
    fs::create_dir_all(&canonical_dir).map_err(|e| BootError::io(&canonical_dir, e))?;
    let dest = canonical_dir.join(LOCAL_ADDON_FILENAME);
    atomic_write_bytes(&dest, &bytes)?;

    let exact_dir = parent.join(format!("{name_str}.extra.d"));
    if exact_dir != canonical_dir {
        fs::create_dir_all(&exact_dir).map_err(|e| BootError::io(&exact_dir, e))?;
        atomic_write_bytes(&exact_dir.join(LOCAL_ADDON_FILENAME), &bytes)?;
    }

    Ok(Some(dest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn allowlist_and_normalization_block_all_bypasses_and_allow_hardware_quirks() {
        for ok in [
            "amdgpu.sg_display=0",
            "i915.enable_psr=0",
            "mem_sleep_default=deep",
            "nvme_core.default_ps_max_latency_us=0",
            "acpi_osi=\"Windows 2020\"",
            "nomodeset",
            "thinkpad-acpi.fan_control=1",
        ] {
            assert!(validate_karg(ok).is_ok(), "expected allowed karg: {ok}");
        }

        for denied in [
            // Quote & @ bypass attempts
            "\"init=/bin/sh\"",
            "\"rd.break\"",
            "\"minos.state=/tmp/evil\"",
            "@/etc/shadow",
            "\"@/etc/shadow\"",
            // Dash/underscore bypasses
            "systemd.debug_shell=1",
            "systemd.confirm-spawn=1",
            "systemd.run=/bin/sh",
            "systemd.mount-extra=foo",
            "systemd.volatile=yes",
            "systemd.machine_id=deadbeef",
            // Security & boot-identity bypasses
            "-b",
            "init=/bin/sh",
            "rdinit=/bin/sh",
            "root=/dev/sda1",
            "minos.gen=1",
            "minos.cid=0000",
            "minos.rescue=1",
            "rd.systemd.unit=rescue.target",
            "luks.options=tpm2-device=none",
            "selinux=0",
            "enforcing=0",
            "security=none",
            "lsm=none",
            "lockdown=none",
            "module_blacklist=amdgpu",
            "modprobe.blacklist=amdgpu",
            "iommu=off",
            "intel_iommu=off,sm_on",
            "iommu.passthrough=1",
            "mitigations=off",
            "ima_appraise=off",
            "single",
            "emergency",
            "rescue",
            "break=premount",
            "foo\nbar",
            "unbalanced=\"quote",
        ] {
            assert!(validate_karg(denied).is_err(), "expected denied karg: {denied}");
        }
    }

    #[test]
    fn stages_addon_only_for_newest_uki_preserving_blessed_fallback_and_rescue() {
        let tmp = TempDir::new().unwrap();
        let esp = tmp.path().join("esp");
        let efi_linux = esp.join("EFI/Linux");
        fs::create_dir_all(&efi_linux).unwrap();

        fs::write(efi_linux.join("minos-gen42.efi"), b"uki42").unwrap();
        fs::write(efi_linux.join("minos-gen43+3.efi"), b"uki43").unwrap();
        fs::write(efi_linux.join("minos-rescue.efi"), b"rescue").unwrap();

        // Pre-plant stale addons on fallback gen42 and rescue to verify cleanup.
        let stale_fallback = efi_linux
            .join("minos-gen42.efi.extra.d")
            .join(LOCAL_ADDON_FILENAME);
        fs::create_dir_all(stale_fallback.parent().unwrap()).unwrap();
        fs::write(&stale_fallback, b"old").unwrap();

        let stale_rescue = efi_linux
            .join("minos-rescue.efi.extra.d")
            .join(LOCAL_ADDON_FILENAME);
        fs::create_dir_all(stale_rescue.parent().unwrap()).unwrap();
        fs::write(&stale_rescue, b"bad").unwrap();

        let staged = stage_addon_to_esp(&esp, Some(b"signed-addon-pe")).unwrap();
        assert_eq!(staged.len(), 2); // canonical + exact for gen43+3
        assert!(
            efi_linux
                .join("minos-gen43.efi.extra.d")
                .join(LOCAL_ADDON_FILENAME)
                .is_file()
        );
        assert!(
            efi_linux
                .join("minos-gen43+3.efi.extra.d")
                .join(LOCAL_ADDON_FILENAME)
                .is_file()
        );
        // Blessed fallback gen42 and rescue must NOT carry the local addon!
        assert!(!stale_fallback.exists());
        assert!(!stale_rescue.exists());
    }

    #[test]
    fn sync_fails_loudly_without_device_signing_key() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let esp = tmp.path().join("esp");
        append_kargs(&state, &["amdgpu.sg_display=0".into()]).unwrap();
        let err = sync_local_addon_for_esp(&state, &esp, None, None, false).unwrap_err();
        assert!(matches!(err, BootError::Command(_)));
    }

    #[test]
    fn propagate_skips_cached_addon_when_kargs_hash_mismatches_after_rollback() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let esp = tmp.path().join("esp");
        let uki = esp.join("EFI/Linux/minos-gen44+3.efi");
        fs::create_dir_all(uki.parent().unwrap()).unwrap();
        fs::write(&uki, b"uki44").unwrap();

        append_kargs(&state, &["amdgpu.sg_display=0".into()]).unwrap();
        atomic_write_bytes(&cached_addon_path(&state), b"stale-addon").unwrap();
        atomic_write_bytes(&cached_addon_hash_path(&state), b"wrong-hash\n").unwrap();

        assert!(propagate_cached_addon_to_uki(&state, &uki).unwrap().is_none());

        // Matching hash propagates cleanly.
        let cfg = load_kargs(&state).unwrap();
        atomic_write_bytes(
            &cached_addon_hash_path(&state),
            format!("{}\n", kargs_digest_hex(&cfg)).as_bytes(),
        )
        .unwrap();
        assert!(propagate_cached_addon_to_uki(&state, &uki).unwrap().is_some());
    }
}

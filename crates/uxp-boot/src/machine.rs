//! Per-machine persistent configuration (Spec 1 of `docs/machine-customization.md`):
//! - Auto-assigns a device-derived hostname on first boot (`persist/current/etc/hostname`),
//!   hashing `machine-id` with a domain-separated BLAKE3 digest instead of exposing raw bytes.
//! - Restores single-file `/etc` config (`hostname`, `localtime`, `locale.conf`, `vconsole.conf`)
//!   directly into `/sysroot/etc` in the initrd (before `switch-root` and PID 1) so `systemd`,
//!   `NetworkManager`, `systemd-vconsole-setup`, `systemd-hostnamed`, `systemd-timedated`, and
//!   `systemd-localed` see them from boot start and can atomically `rename()` them without `EBUSY`.
//! - Syncs runtime edits back from `/etc` to `<state>/persist/current/etc/` atomically.
//! - Projects root-owned drop-ins from `/etc/minos/{udev-rules.d,sysctl.d}` into
//!   `/run/udev/rules.d` and `/run/sysctl.d` without clobbering NixOS's `/etc/udev/rules.d` symlink.

use crate::{BootError, atomic_write_bytes, encode_hex, sync_dir};
use std::fs;
use std::path::Path;

/// Single-file `/etc` entries managed by initrd restore + stage-2 sync-back.
pub const SYNCED_ETC_FILES: &[&str] = &["hostname", "localtime", "locale.conf", "vconsole.conf"];

const HOSTNAME_HASH_DOMAIN: &[u8] = b"minos-hostname-v1\0";
const DEFAULT_LOCALE_CONF: &str = "LANG=en_US.UTF-8\n";
const DEFAULT_VCONSOLE_CONF: &str = "KEYMAP=us\n";
const DEFAULT_LOCALTIME_TARGET: &str = "/etc/zoneinfo/UTC";

const GENERIC_DMI_PLACEHOLDERS: &[&str] = &[
    "to be filled by o.e.m.",
    "to be filled by oem",
    "default string",
    "system product name",
    "system version",
    "standard pc",
    "none",
    "not specified",
    "unknown",
    "invalid",
    "empty",
    "virtualbox",
    "bochs",
    "qemu",
    "kvm",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreSummary {
    pub hostname: String,
    pub hostname_auto_assigned: bool,
    pub restored: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncSummary {
    pub synced: Vec<String>,
}

/// Validate a hostname against RFC 1123 single-label rules (1..=63 ASCII lowercase alnum or `-`,
/// no leading or trailing `-`). Ignores leading `#` comment lines and surrounding whitespace.
pub fn parse_valid_hostname(raw: &str) -> Option<String> {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))?;
    let lower = line.to_ascii_lowercase();
    if lower.is_empty()
        || lower.len() > 63
        || lower.starts_with('-')
        || lower.ends_with('-')
        || !lower
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    Some(lower)
}

/// Hash `machine-id` into an opaque lowercase hex tag so the raw `machine-id` is never leaked
/// into the network-visible hostname (DHCP/mDNS).
fn hashed_machine_tag(machine_id: Option<&str>) -> Option<String> {
    let clean: String = machine_id
        .unwrap_or("")
        .trim()
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if clean.is_empty() {
        return None;
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(HOSTNAME_HASH_DOMAIN);
    hasher.update(clean.as_bytes());
    let digest = hasher.finalize();
    Some(encode_hex(&digest.as_bytes()[..4]))
}

/// Derive a clean, RFC 1123 DNS-label hostname from hardware DMI product name and a
/// domain-separated hash of `machine-id`.
pub fn derive_device_hostname(product_name: Option<&str>, machine_id: Option<&str>) -> String {
    let tag = hashed_machine_tag(machine_id);

    let model_slug = product_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| {
            let lower = s.to_ascii_lowercase();
            !GENERIC_DMI_PLACEHOLDERS
                .iter()
                .any(|p| lower == *p || lower.starts_with(p))
        })
        .map(sanitize_dns_slug)
        .filter(|s| !s.is_empty());

    let raw = match (model_slug, tag.as_deref()) {
        (Some(slug), Some(t)) => {
            let suffix = &t[..4];
            // Reserve room for "minos-" (6) + "-" (1) + suffix (4) = 11 chars, max total 63.
            let max_slug = 63 - 11;
            let trimmed_slug = slug
                .chars()
                .take(max_slug)
                .collect::<String>()
                .trim_end_matches('-')
                .to_string();
            if trimmed_slug.is_empty() {
                format!("minos-{suffix}")
            } else {
                format!("minos-{trimmed_slug}-{suffix}")
            }
        }
        (Some(slug), None) => {
            let max_slug = 63 - 6;
            let trimmed_slug = slug
                .chars()
                .take(max_slug)
                .collect::<String>()
                .trim_end_matches('-')
                .to_string();
            if trimmed_slug.is_empty() {
                "minos".to_string()
            } else {
                format!("minos-{trimmed_slug}")
            }
        }
        (None, Some(t)) => format!("minos-{}", &t[..6]),
        (None, None) => "minos".to_string(),
    };

    raw.trim_matches('-').to_string()
}

fn sanitize_dns_slug(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_dash = true;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Read the host's hardware product name from Linux DMI or devicetree, if available.
pub fn read_host_dmi_product() -> Option<String> {
    for path in [
        "/sys/class/dmi/id/product_name",
        "/sys/class/dmi/id/board_name",
        "/sys/firmware/devicetree/base/model",
    ] {
        if let Ok(raw) = fs::read_to_string(path) {
            let cleaned = raw.trim_matches(|c: char| c.is_whitespace() || c == '\0');
            if !cleaned.is_empty() {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

/// Read `machine-id` from `<etc>/machine-id` or `<state>/persist/current/etc/machine-id`.
pub fn read_machine_id(state_dir: &Path, etc_dir: &Path) -> Option<String> {
    for path in [
        etc_dir.join("machine-id"),
        state_dir.join("persist/current/etc/machine-id"),
    ] {
        if let Ok(raw) = fs::read_to_string(&path) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Restore persisted machine `/etc` files from `<state>/persist/current/etc/` into `<etc>`.
/// On first boot (or if persisted hostname is invalid/empty), auto-assigns a device-derived
/// hostname and persists it immediately.
pub fn restore_machine_etc(
    state_dir: &Path,
    etc_dir: &Path,
    dmi_product: Option<&str>,
    machine_id: Option<&str>,
) -> Result<RestoreSummary, BootError> {
    let persist_etc = state_dir.join("persist/current/etc");
    fs::create_dir_all(&persist_etc).map_err(|e| BootError::io(&persist_etc, e))?;
    fs::create_dir_all(etc_dir).map_err(|e| BootError::io(etc_dir, e))?;

    let mut restored = Vec::new();

    // 1. Hostname: validate persisted value or auto-assign from device identity.
    let persist_hostname = persist_etc.join("hostname");
    let existing_hostname = fs::read_to_string(&persist_hostname)
        .ok()
        .and_then(|s| parse_valid_hostname(&s));

    let (hostname, hostname_auto_assigned) = match existing_hostname {
        Some(h) => (h, false),
        None => {
            let derived = derive_device_hostname(dmi_product, machine_id);
            atomic_write_bytes(&persist_hostname, format!("{derived}\n").as_bytes())?;
            (derived, true)
        }
    };
    atomic_write_bytes(&etc_dir.join("hostname"), format!("{hostname}\n").as_bytes())?;
    restored.push("hostname".to_string());

    // 2. Localtime: preserve symlink target if persisted, otherwise seed UTC symlink.
    let persist_localtime = persist_etc.join("localtime");
    let etc_localtime = etc_dir.join("localtime");
    if let Ok(meta) = fs::symlink_metadata(&persist_localtime) {
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&persist_localtime)
                .map_err(|e| BootError::io(&persist_localtime, e))?;
            replace_symlink(&etc_localtime, &target)?;
        } else if meta.file_type().is_file() {
            let bytes =
                fs::read(&persist_localtime).map_err(|e| BootError::io(&persist_localtime, e))?;
            atomic_write_bytes(&etc_localtime, &bytes)?;
        }
        restored.push("localtime".to_string());
    } else if fs::symlink_metadata(&etc_localtime).is_err() {
        replace_symlink(&etc_localtime, Path::new(DEFAULT_LOCALTIME_TARGET))?;
        restored.push("localtime".to_string());
    }

    // 3. locale.conf & vconsole.conf: restore if persisted, else seed sensible defaults.
    for (name, default_content) in [
        ("locale.conf", DEFAULT_LOCALE_CONF),
        ("vconsole.conf", DEFAULT_VCONSOLE_CONF),
    ] {
        let persist_path = persist_etc.join(name);
        let etc_path = etc_dir.join(name);
        if persist_path.is_file() {
            let bytes = fs::read(&persist_path).map_err(|e| BootError::io(&persist_path, e))?;
            atomic_write_bytes(&etc_path, &bytes)?;
            restored.push(name.to_string());
        } else if !etc_path.exists() {
            atomic_write_bytes(&etc_path, default_content.as_bytes())?;
            restored.push(name.to_string());
        }
    }

    Ok(RestoreSummary {
        hostname,
        hostname_auto_assigned,
        restored,
    })
}

/// Project user-added root-owned drop-in files from `<state>/persist/current/etc/minos/udev-rules.d`
/// and `sysctl.d` into `/run/udev/rules.d` and `/run/sysctl.d` so NixOS's `/etc/udev/rules.d` and
/// `/etc/sysctl.d` symlinks are never shadowed or clobbered.
pub fn project_machine_dropins(
    state_dir: &Path,
    run_udev_dir: &Path,
    run_sysctl_dir: &Path,
) -> Result<usize, BootError> {
    let minos_etc = state_dir.join("persist/current/etc/minos");
    let mut count = 0usize;
    count += project_dropin_dir(&minos_etc.join("udev-rules.d"), run_udev_dir, ".rules")?;
    count += project_dropin_dir(&minos_etc.join("sysctl.d"), run_sysctl_dir, ".conf")?;
    Ok(count)
}

fn project_dropin_dir(src_dir: &Path, dst_dir: &Path, suffix: &str) -> Result<usize, BootError> {
    if !src_dir.is_dir() {
        return Ok(0);
    }
    fs::create_dir_all(dst_dir).map_err(|e| BootError::io(dst_dir, e))?;
    let mut count = 0usize;
    for entry in fs::read_dir(src_dir).map_err(|e| BootError::io(src_dir, e))? {
        let entry = entry.map_err(|e| BootError::io(src_dir, e))?;
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !name.ends_with(suffix) || name.starts_with('.') {
            continue;
        }
        let dst = dst_dir.join(&name);
        if fs::symlink_metadata(&dst).is_ok() {
            continue;
        }
        let bytes = fs::read(&path).map_err(|e| BootError::io(&path, e))?;
        atomic_write_bytes(&dst, &bytes)?;
        count += 1;
    }
    Ok(count)
}

/// Sync modified runtime `/etc` files back to `<state>/persist/current/etc/` atomically.
/// Only writes when the persisted copy differs, preventing unnecessary writes or path-unit loops.
pub fn sync_machine_etc(etc_dir: &Path, state_dir: &Path) -> Result<SyncSummary, BootError> {
    let persist_etc = state_dir.join("persist/current/etc");
    fs::create_dir_all(&persist_etc).map_err(|e| BootError::io(&persist_etc, e))?;

    let mut summary = SyncSummary::default();

    for &name in SYNCED_ETC_FILES {
        let src = etc_dir.join(name);
        let dst = persist_etc.join(name);

        let Ok(src_meta) = fs::symlink_metadata(&src) else {
            continue;
        };

        if src_meta.file_type().is_symlink() {
            let target = fs::read_link(&src).map_err(|e| BootError::io(&src, e))?;
            let unchanged = fs::symlink_metadata(&dst)
                .ok()
                .filter(|m| m.file_type().is_symlink())
                .and_then(|_| fs::read_link(&dst).ok())
                .is_some_and(|existing| existing == target);
            if !unchanged {
                replace_symlink(&dst, &target)?;
                summary.synced.push(name.to_string());
            }
        } else if src_meta.file_type().is_file() {
            let bytes = fs::read(&src).map_err(|e| BootError::io(&src, e))?;
            if name == "hostname" {
                let Ok(text) = std::str::from_utf8(&bytes) else {
                    continue;
                };
                if parse_valid_hostname(text).is_none() {
                    continue;
                }
            }
            let unchanged = fs::symlink_metadata(&dst)
                .ok()
                .filter(|m| m.file_type().is_file())
                .and_then(|_| fs::read(&dst).ok())
                .is_some_and(|existing| existing == bytes);
            if !unchanged {
                atomic_write_bytes(&dst, &bytes)?;
                summary.synced.push(name.to_string());
            }
        }
    }

    Ok(summary)
}

/// Set the running Linux kernel hostname immediately via `sethostname(2)`.
pub fn apply_kernel_hostname(hostname: &str) -> Result<(), BootError> {
    #[cfg(target_os = "linux")]
    {
        let trimmed = hostname.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        // SAFETY: `trimmed.as_ptr()` is valid for `trimmed.len()` bytes.
        let rc = unsafe { libc::sethostname(trimmed.as_ptr().cast(), trimmed.len()) };
        if rc != 0 {
            return Err(BootError::io(
                std::path::PathBuf::from("/proc/sys/kernel/hostname"),
                std::io::Error::last_os_error(),
            ));
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = hostname;
    }
    Ok(())
}

fn replace_symlink(link_path: &Path, target: &Path) -> Result<(), BootError> {
    let parent = link_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| BootError::io(parent, e))?;

    let name = link_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("link");
    let tmp = parent.join(format!(".{name}.lnk.{}", std::process::id()));
    let _ = fs::remove_file(&tmp);

    #[cfg(unix)]
    std::os::unix::fs::symlink(target, &tmp).map_err(|e| BootError::io(&tmp, e))?;

    if let Err(e) = fs::rename(&tmp, link_path) {
        let _ = fs::remove_file(&tmp);
        return Err(BootError::io(link_path, e));
    }
    sync_dir(parent)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tempfile::TempDir;

    #[test]
    fn derives_device_hostname_with_hashed_machine_id_and_no_raw_prefix_leak() {
        let mid = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
        let derived = derive_device_hostname(Some("ThinkPad X1 Carbon Gen 12"), Some(mid));
        assert!(derived.starts_with("minos-thinkpad-x1-carbon-gen-12-"));
        assert!(
            !derived.ends_with("a1b2"),
            "hostname must hash machine-id rather than leaking its raw prefix: {derived}"
        );
        assert!(parse_valid_hostname(&derived).is_some());

        // Deterministic for the same inputs.
        assert_eq!(
            derived,
            derive_device_hostname(Some("ThinkPad X1 Carbon Gen 12"), Some(mid))
        );

        // Generic OEM placeholders fall back to minos-<6-hex-hash>.
        let oem = derive_device_hostname(Some("To Be Filled By O.E.M."), Some(mid));
        assert!(oem.starts_with("minos-"));
        assert_eq!(oem.len(), "minos-".len() + 6);
        assert!(!oem.contains("a1b2c3"));

        assert_eq!(derive_device_hostname(None, None), "minos");

        // Long product names stay within RFC 1123 63-char DNS label limit.
        let long = "Super Ultra Mega Workstation Laptop Enterprise Edition 2026 Pro Max Plus";
        let long_derived = derive_device_hostname(Some(long), Some("f00dbabe"));
        assert!(long_derived.len() <= 63, "hostname too long: {long_derived}");
        assert!(parse_valid_hostname(&long_derived).is_some());
    }

    #[test]
    fn validates_persisted_hostname_and_ignores_comments_or_invalid_values() {
        assert_eq!(
            parse_valid_hostname("# comment\n  My-Laptop \n"),
            Some("my-laptop".into())
        );
        assert_eq!(parse_valid_hostname("-leading-dash"), None);
        assert_eq!(parse_valid_hostname("trailing-dash-"), None);
        assert_eq!(parse_valid_hostname("bad host name"), None);
        assert_eq!(parse_valid_hostname(&"a".repeat(64)), None);
        assert_eq!(parse_valid_hostname(""), None);
    }

    #[test]
    fn restore_auto_assigns_hostname_on_first_boot_and_preserves_edits_on_next_boot() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let etc1 = tmp.path().join("etc-boot1");

        let s1 = restore_machine_etc(
            &state,
            &etc1,
            Some("Framework Laptop 13"),
            Some("99aabbccdd"),
        )
        .unwrap();
        assert!(s1.hostname_auto_assigned);
        assert!(s1.hostname.starts_with("minos-framework-laptop-13-"));
        assert_eq!(
            fs::read_to_string(etc1.join("hostname")).unwrap(),
            format!("{}\n", s1.hostname)
        );
        assert_eq!(
            fs::read_link(etc1.join("localtime")).unwrap(),
            PathBuf::from(DEFAULT_LOCALTIME_TARGET)
        );

        // User changes hostname, timezone, locale, and keymap via systemd-*d.
        atomic_write_bytes(&etc1.join("hostname"), b"carlo-laptop\n").unwrap();
        replace_symlink(&etc1.join("localtime"), Path::new("/etc/zoneinfo/Europe/Rome")).unwrap();
        atomic_write_bytes(&etc1.join("locale.conf"), b"LANG=it_IT.UTF-8\n").unwrap();
        atomic_write_bytes(&etc1.join("vconsole.conf"), b"KEYMAP=it\n").unwrap();

        let sync1 = sync_machine_etc(&etc1, &state).unwrap();
        assert_eq!(
            sync1.synced,
            vec!["hostname", "localtime", "locale.conf", "vconsole.conf"]
        );

        // Second sync with no changes is a no-op.
        assert!(sync_machine_etc(&etc1, &state).unwrap().synced.is_empty());

        // Simulated reboot with a fresh ephemeral `/etc`: all user edits are restored.
        let etc2 = tmp.path().join("etc-boot2");
        let s2 = restore_machine_etc(
            &state,
            &etc2,
            Some("Framework Laptop 13"),
            Some("99aabbccdd"),
        )
        .unwrap();
        assert!(!s2.hostname_auto_assigned);
        assert_eq!(s2.hostname, "carlo-laptop");
        assert_eq!(
            fs::read_link(etc2.join("localtime")).unwrap(),
            PathBuf::from("/etc/zoneinfo/Europe/Rome")
        );

        // Invalid persisted hostname triggers safe fallback to device-derived hostname.
        atomic_write_bytes(&state.join("persist/current/etc/hostname"), b"bad host!\n").unwrap();
        let etc3 = tmp.path().join("etc-boot3");
        let s3 = restore_machine_etc(
            &state,
            &etc3,
            Some("Framework Laptop 13"),
            Some("99aabbccdd"),
        )
        .unwrap();
        assert!(s3.hostname_auto_assigned);
        assert!(s3.hostname.starts_with("minos-framework-laptop-13-"));
    }

    #[test]
    fn projects_udev_and_sysctl_dropins_without_overwriting_existing_run_files() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let udev_src = state.join("persist/current/etc/minos/udev-rules.d");
        let sysctl_src = state.join("persist/current/etc/minos/sysctl.d");
        fs::create_dir_all(&udev_src).unwrap();
        fs::create_dir_all(&sysctl_src).unwrap();
        fs::write(udev_src.join("99-custom.rules"), b"SUBSYSTEM==\"usb\"\n").unwrap();
        fs::write(udev_src.join("README.txt"), b"ignored").unwrap();
        fs::write(sysctl_src.join("99-inotify.conf"), b"fs.inotify.max_user_watches=524288\n")
            .unwrap();

        let run_udev = tmp.path().join("run/udev/rules.d");
        let run_sysctl = tmp.path().join("run/sysctl.d");
        let n = project_machine_dropins(&state, &run_udev, &run_sysctl).unwrap();
        assert_eq!(n, 2);
        assert!(run_udev.join("99-custom.rules").is_file());
        assert!(!run_udev.join("README.txt").exists());
        assert!(run_sysctl.join("99-inotify.conf").is_file());
    }
}

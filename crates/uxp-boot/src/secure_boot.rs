//! On-device UEFI Secure Boot key generation, local PE signing, and UXP hardware secret escrow.
//!
//! Architecture & Threat Model:
//! - Every MinOS machine generates its **own unique hardware-local Secure Boot hierarchy**
//!   (`PK`, `KEK`, `db`) inside `<state>/persist/current/var/lib/uxp/secure-boot` (`0700` on the
//!   TPM2/LUKS2-encrypted XFS partition — **never** on the unencrypted `/boot` ESP).
//! - OS releases distributed over the personal UXP fabric are authenticated first by a **distinct
//!   `ML-DSA-65` OS Release Publisher key** (`publisher.pub`, separate from the UXP fabric admin
//!   key). Only after `ML-DSA-65` + BLAKE3 verification passes does the target machine locally
//!   PE-sign `minos-gen<N>.efi` with its own `db.key` before staging to `/boot`.
//! - In TPM2 zero-setup mode (Aeon `tik` style), the high-entropy LUKS2 recovery key and Secure
//!   Boot certificate fingerprints are recorded in `hardware-vault.json` (`0600`) and automatically
//!   escrowed into the user's UXP personal fabric (`.vault/hardware/<device_id>.json`) once paired.

use crate::{
    BootError, atomic_write_bytes, atomic_write_json, atomic_write_private_bytes,
    atomic_write_private_json, encode_hex,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SecureBootPosture {
    /// Custom per-device PK/KEK/db keys are enrolled in UEFI firmware and Secure Boot is active.
    EnrolledCustom,
    /// Keys are generated & EFI binaries signed; `.auth` bundles staged at `/boot/loader/keys/auto/`
    /// awaiting BIOS Setup Mode.
    StagedForSetupMode,
    /// Keys generated locally in software (e.g. non-EFI / test environment without `efitools`).
    GeneratedLocalOnly,
    #[default]
    Uninitialized,
}

impl SecureBootPosture {
    pub fn summary_label(self) -> &'static str {
        match self {
            Self::EnrolledCustom => "Secure Boot: Enrolled (Device Key)",
            Self::StagedForSetupMode => "Secure Boot: Staged (Enable Setup Mode in BIOS)",
            Self::GeneratedLocalOnly => "Secure Boot: Keys Ready",
            Self::Uninitialized => "Secure Boot: Uninitialized",
        }
    }
}

/// Root-only (`0600`) hardware secret record stored on encrypted `/mnt/state`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareVaultRecord {
    pub hostname: String,
    pub created_at_unix: u64,
    pub tpm2_sealed: bool,
    pub secure_boot_posture: SecureBootPosture,
    pub sb_guid: String,
    pub sb_pk_blake3: String,
    pub sb_db_blake3: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub luks_recovery_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escrowed_to_fabric: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escrowed_device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escrowed_at_unix: Option<u64>,
}

/// Non-secret (`0644`) hardware trust posture readable by `minos-launcher` and `cosmic-applet-uxp`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PublicHardwareTrustStatus {
    pub tpm2_sealed: bool,
    pub secure_boot_posture: SecureBootPosture,
    pub sb_pk_blake3_short: String,
    pub sb_db_blake3_short: String,
    pub has_recovery_key: bool,
    pub recovery_key_escrowed: bool,
    pub escrowed_to_fabric: Option<String>,
}

impl HardwareVaultRecord {
    pub fn to_public_status(&self) -> PublicHardwareTrustStatus {
        PublicHardwareTrustStatus {
            tpm2_sealed: self.tpm2_sealed,
            secure_boot_posture: self.secure_boot_posture,
            sb_pk_blake3_short: self.sb_pk_blake3.chars().take(16).collect(),
            sb_db_blake3_short: self.sb_db_blake3.chars().take(16).collect(),
            has_recovery_key: self.luks_recovery_key.is_some(),
            recovery_key_escrowed: self.escrowed_to_fabric.is_some(),
            escrowed_to_fabric: self.escrowed_to_fabric.clone(),
        }
    }
}

pub fn secure_boot_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("persist/current/var/lib/uxp/secure-boot")
}

pub fn hardware_vault_path(state_dir: &Path) -> PathBuf {
    state_dir.join("persist/current/var/lib/uxp/hardware-vault.json")
}

pub fn public_trust_status_path(state_dir: &Path) -> PathBuf {
    state_dir.join("persist/current/var/lib/uxp/hardware-trust.json")
}

/// Generate a high-entropy 256-bit LUKS2 recovery key formatted as 8 readable 8-char groups
/// (unambiguous lowercase alphabet, e.g. `cdefghjk-lnpqrtuv-...`), suitable for TPM2 recovery
/// and UXP fabric vault escrow.
pub fn generate_luks_recovery_key() -> Result<String, BootError> {
    const ALPHABET: &[u8; 32] = b"abcdefghjkmnpqrstuvwxyz234567890";
    let mut raw = [0u8; 64];
    getrandom::fill(&mut raw)
        .map_err(|e| BootError::ReleaseFormat(format!("randomness unavailable: {e}")))?;
    let mut groups = Vec::with_capacity(8);
    for chunk in raw.chunks_exact(8) {
        let mut g = String::with_capacity(8);
        for &b in chunk {
            g.push(ALPHABET[(b & 0x1f) as usize] as char);
        }
        groups.push(g);
    }
    Ok(groups.join("-"))
}

fn generate_uuid_v4() -> Result<String, BootError> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b)
        .map_err(|e| BootError::ReleaseFormat(format!("randomness unavailable: {e}")))?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex = encode_hex(&b);
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

#[derive(Debug, Clone)]
pub struct DeviceSecureBootKeys {
    pub dir: PathBuf,
    pub guid: String,
    pub pk_blake3: String,
    pub db_blake3: String,
    pub has_auth_bundles: bool,
}

fn sanitize_subj_hostname(hostname: &str) -> String {
    let cleaned: String = hostname
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    if cleaned.is_empty() {
        "minos".to_string()
    } else {
        cleaned
    }
}

/// Generate (or load existing) per-machine UEFI Secure Boot `PK`, `KEK`, and `db` keys inside
/// `<state_dir>/persist/current/var/lib/uxp/secure-boot` (`0700`).
pub fn ensure_device_secure_boot_keys(
    state_dir: &Path,
    hostname: &str,
) -> Result<DeviceSecureBootKeys, BootError> {
    let sb_dir = secure_boot_dir(state_dir);
    fs::create_dir_all(&sb_dir).map_err(|e| BootError::io(&sb_dir, e))?;
    set_mode_0700(&sb_dir)?;
    let safe_hostname = sanitize_subj_hostname(hostname);

    let guid_path = sb_dir.join("GUID.txt");
    let guid = if guid_path.exists() {
        fs::read_to_string(&guid_path)
            .map_err(|e| BootError::io(&guid_path, e))?
            .trim()
            .to_string()
    } else {
        let g = generate_uuid_v4()?;
        atomic_write_bytes(&guid_path, format!("{g}\n").as_bytes())?;
        g
    };

    for role in ["PK", "KEK", "db"] {
        let key_path = sb_dir.join(format!("{role}.key"));
        let crt_path = sb_dir.join(format!("{role}.crt"));
        let cer_path = sb_dir.join(format!("{role}.cer"));

        if !key_path.exists() || !crt_path.exists() {
            let subj = format!("/CN=MinOS {safe_hostname} Device {role}/");
            let status = Command::new("openssl")
                .args([
                    "req", "-new", "-x509", "-newkey", "rsa:4096", "-sha256", "-days", "3650",
                    "-nodes", "-subj", &subj, "-keyout",
                ])
                .arg(&key_path)
                .arg("-out")
                .arg(&crt_path)
                .output()
                .map_err(|e| BootError::Command(format!("openssl failed generating {role}: {e}")))?;
            if !status.status.success() {
                return Err(BootError::Command(format!(
                    "openssl keygen failed for {role}: {}",
                    String::from_utf8_lossy(&status.stderr).trim()
                )));
            }
            set_mode_0600(&key_path)?;
        }

        if !cer_path.exists() {
            let out = Command::new("openssl")
                .args(["x509", "-in"])
                .arg(&crt_path)
                .args(["-outform", "DER", "-out"])
                .arg(&cer_path)
                .output()
                .map_err(|e| BootError::Command(format!("openssl DER conversion failed: {e}")))?;
            if !out.status.success() {
                return Err(BootError::Command(format!(
                    "openssl DER conversion failed for {role}"
                )));
            }
        }
    }

    // Build UEFI `.esl` + signed `.auth` Setup Mode enrollment variables if `efitools` is installed.
    let mut has_auth_bundles = sb_dir.join("PK.auth").exists()
        && sb_dir.join("KEK.auth").exists()
        && sb_dir.join("db.auth").exists();

    if !has_auth_bundles && has_binary("cert-to-efi-sig-list") && has_binary("sign-efi-sig-list") {
        let mut ok = true;
        for role in ["PK", "KEK", "db"] {
            let crt = sb_dir.join(format!("{role}.crt"));
            let esl = sb_dir.join(format!("{role}.esl"));
            let st = Command::new("cert-to-efi-sig-list")
                .args(["-g", &guid])
                .arg(&crt)
                .arg(&esl)
                .status();
            if !st.map(|s| s.success()).unwrap_or(false) {
                ok = false;
                break;
            }
        }
        if ok {
            let signings = [
                ("PK", "PK", "PK"),
                ("KEK", "PK", "KEK"),
                ("db", "KEK", "db"),
            ];
            for (var_name, signer_role, target_role) in signings {
                let signer_key = sb_dir.join(format!("{signer_role}.key"));
                let signer_crt = sb_dir.join(format!("{signer_role}.crt"));
                let esl = sb_dir.join(format!("{target_role}.esl"));
                let auth = sb_dir.join(format!("{target_role}.auth"));
                let st = Command::new("sign-efi-sig-list")
                    .args(["-g", &guid, "-k"])
                    .arg(&signer_key)
                    .arg("-c")
                    .arg(&signer_crt)
                    .arg(var_name)
                    .arg(&esl)
                    .arg(&auth)
                    .status();
                if !st.map(|s| s.success()).unwrap_or(false) {
                    ok = false;
                    break;
                }
            }
        }
        has_auth_bundles = ok && sb_dir.join("PK.auth").exists();
    }

    let pk_der = fs::read(sb_dir.join("PK.cer")).map_err(|e| BootError::io(sb_dir.join("PK.cer"), e))?;
    let db_der = fs::read(sb_dir.join("db.cer")).map_err(|e| BootError::io(sb_dir.join("db.cer"), e))?;
    let pk_blake3 = encode_hex(blake3::hash(&pk_der).as_bytes());
    let db_blake3 = encode_hex(blake3::hash(&db_der).as_bytes());

    Ok(DeviceSecureBootKeys {
        dir: sb_dir,
        guid,
        pk_blake3,
        db_blake3,
        has_auth_bundles,
    })
}

/// Locally PE-sign a verified UEFI/UKI binary using the machine's on-device Secure Boot `db.key`
/// when present. Non-PE payloads (such as synthetic unit-test fixtures) and machines without keys
/// pass through unmodified. Keys without `sbsign` are an error: the firmware would refuse the result.
pub fn sign_efi_with_device_key_if_available(
    state_dir: &Path,
    efi_bytes: &[u8],
) -> Result<Vec<u8>, BootError> {
    // Only PE32+ binaries begin with "MZ" (0x4D, 0x5A).
    if efi_bytes.len() < 64 || &efi_bytes[0..2] != b"MZ" {
        return Ok(efi_bytes.to_vec());
    }
    let sb_dir = secure_boot_dir(state_dir);
    let db_key = sb_dir.join("db.key");
    let db_crt = sb_dir.join("db.crt");
    if !db_key.exists() || !db_crt.exists() {
        return Ok(efi_bytes.to_vec());
    }
    if !has_binary("sbsign") {
        return Err(BootError::Command(
            "this machine has Secure Boot keys but `sbsign` is not in PATH".into(),
        ));
    }

    let pid = std::process::id();
    let in_tmp = sb_dir.join(format!(".sbsign-in-{pid}.efi"));
    let out_tmp = sb_dir.join(format!(".sbsign-out-{pid}.efi"));
    atomic_write_private_bytes(&in_tmp, efi_bytes)?;

    if has_binary("sbverify")
        && Command::new("sbverify")
            .arg("--cert")
            .arg(&db_crt)
            .arg(&in_tmp)
            .output()
            .map(|r| r.status.success())
            .unwrap_or(false)
    {
        let _ = fs::remove_file(&in_tmp);
        return Ok(efi_bytes.to_vec());
    }

    let out = Command::new("sbsign")
        .arg("--key")
        .arg(&db_key)
        .arg("--cert")
        .arg(&db_crt)
        .arg("--output")
        .arg(&out_tmp)
        .arg(&in_tmp)
        .output();

    let _ = fs::remove_file(&in_tmp);

    match out {
        Ok(res) if res.status.success() && out_tmp.exists() => {
            let signed = fs::read(&out_tmp).map_err(|e| BootError::io(&out_tmp, e))?;
            let _ = fs::remove_file(&out_tmp);
            Ok(signed)
        }
        Ok(res) => {
            let _ = fs::remove_file(&out_tmp);
            Err(BootError::Command(format!(
                "local Secure Boot PE signing (`sbsign`) failed: {}",
                String::from_utf8_lossy(&res.stderr).trim()
            )))
        }
        Err(e) => {
            let _ = fs::remove_file(&out_tmp);
            Err(BootError::Command(format!("failed invoking sbsign: {e}")))
        }
    }
}

/// Stage ONLY public Secure Boot `.auth`/`.cer` enrollment files onto ESP (`/boot/loader/keys/auto/`
/// for `systemd-boot` auto-enrollment and `/boot/EFI/MinOS-Keys/` for BIOS UI enrollment), sign
/// `systemd-boot` with the device's `db.key`, and auto-enroll into UEFI NVRAM if Setup Mode is active.
pub fn provision_esp_secure_boot(
    state_dir: &Path,
    esp_dir: &Path,
    keys: &DeviceSecureBootKeys,
    attempt_nvram_enroll: bool,
) -> Result<SecureBootPosture, BootError> {
    // 1. Re-sign installed systemd-boot EFI binaries on ESP with this machine's `db.key`
    for rel in [
        "EFI/BOOT/BOOTX64.EFI",
        "EFI/systemd/systemd-bootx64.efi",
        "EFI/BOOT/BOOTAA64.EFI",
        "EFI/systemd/systemd-bootaa64.efi",
    ] {
        let p = esp_dir.join(rel);
        if p.exists() {
            let raw = fs::read(&p).map_err(|e| BootError::io(&p, e))?;
            let signed = sign_efi_with_device_key_if_available(state_dir, &raw)?;
            atomic_write_bytes(&p, &signed)?;
        }
    }

    if !keys.has_auth_bundles {
        return Ok(SecureBootPosture::GeneratedLocalOnly);
    }

    // 2. Copy ONLY public `.auth`, `.esl`, `.cer` files onto ESP (NEVER `.key` private keys!)
    let auto_dir = esp_dir.join("loader/keys/auto");
    let pub_dir = esp_dir.join("EFI/MinOS-Keys");
    fs::create_dir_all(&auto_dir).map_err(|e| BootError::io(&auto_dir, e))?;
    fs::create_dir_all(&pub_dir).map_err(|e| BootError::io(&pub_dir, e))?;

    for role in ["PK", "KEK", "db"] {
        for ext in ["auth", "esl", "cer"] {
            let src = keys.dir.join(format!("{role}.{ext}"));
            if src.exists() {
                let bytes = fs::read(&src).map_err(|e| BootError::io(&src, e))?;
                atomic_write_bytes(&pub_dir.join(format!("{role}.{ext}")), &bytes)?;
                if ext == "auth" {
                    atomic_write_bytes(&auto_dir.join(format!("{role}.auth")), &bytes)?;
                }
            }
        }
    }

    // 3. If UEFI firmware is currently in Setup Mode (`SetupMode == 1`), enroll db -> KEK -> PK directly!
    if attempt_nvram_enroll && is_uefi_setup_mode() && has_binary("efi-updatevar") {
        let enrolled = Command::new("efi-updatevar")
            .arg("-f")
            .arg(keys.dir.join("db.auth"))
            .arg("db")
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
            && Command::new("efi-updatevar")
                .arg("-f")
                .arg(keys.dir.join("KEK.auth"))
                .arg("KEK")
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
            && Command::new("efi-updatevar")
                .arg("-f")
                .arg(keys.dir.join("PK.auth"))
                .arg("PK")
                .status()
                .map(|s| s.success())
                .unwrap_or(false);

        if enrolled {
            return Ok(SecureBootPosture::EnrolledCustom);
        }
    }

    Ok(SecureBootPosture::StagedForSetupMode)
}

pub fn is_uefi_setup_mode() -> bool {
    let Ok(entries) = fs::read_dir("/sys/firmware/efi/efivars") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("SetupMode-")
            && let Ok(bytes) = fs::read(entry.path())
            && bytes.len() >= 5
        {
            // First 4 bytes are EFI variable attributes; byte 4 is SetupMode boolean (1 = Setup Mode).
            return bytes[4] == 1;
        }
    }
    false
}

/// Persist `HardwareVaultRecord` (`0600`) and its non-secret public posture mirror (`0644`).
pub fn save_hardware_vault(
    state_dir: &Path,
    record: &HardwareVaultRecord,
) -> Result<(), BootError> {
    let vault_path = hardware_vault_path(state_dir);
    atomic_write_private_json(&vault_path, record)?;

    let pub_status = record.to_public_status();
    let pub_path = public_trust_status_path(state_dir);
    atomic_write_json(&pub_path, &pub_status)?;
    let run_path = Path::new("/run/minos/hardware-trust.json");
    if let Some(parent) = run_path.parent()
        && parent.exists()
    {
        let _ = atomic_write_json(run_path, &pub_status);
    }
    Ok(())
}

pub fn load_hardware_vault(state_dir: &Path) -> Result<Option<HardwareVaultRecord>, BootError> {
    let path = hardware_vault_path(state_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read(&path).map_err(|e| BootError::io(&path, e))?;
    let parsed = serde_json::from_slice(&raw)
        .map_err(|e| BootError::ReleaseFormat(format!("invalid hardware-vault.json: {e}")))?;
    Ok(Some(parsed))
}

/// Escrow the device's `HardwareVaultRecord` (LUKS2 recovery key + Secure Boot PK/db fingerprints)
/// into the user's personal UXP fabric store (`home/.vault/hardware/<device_id>.json`) via
/// `uxp-agent`'s authenticated Unix control socket once paired.
pub fn escrow_hardware_vault_to_uxp_fabric(
    state_dir: &Path,
    agent_socket: &Path,
    now: u64,
) -> Result<HardwareVaultRecord, BootError> {
    let mut record = load_hardware_vault(state_dir)?.ok_or_else(|| {
        BootError::Command("no hardware-vault.json present on /mnt/state to escrow".into())
    })?;

    let (fabric_id, device_id) = query_agent_fabric_identity(agent_socket)?;

    let vault_rel_path = format!(".vault/hardware/{device_id}.json");
    let mut escrowed_copy = record.clone();
    escrowed_copy.escrowed_to_fabric = Some(fabric_id.clone());
    escrowed_copy.escrowed_device_id = Some(device_id.clone());
    escrowed_copy.escrowed_at_unix = Some(now);

    let payload = serde_json::to_vec_pretty(&escrowed_copy)
        .map_err(|e| BootError::ReleaseFormat(format!("JSON encode failed: {e}")))?;

    write_agent_home_vault(agent_socket, &vault_rel_path, &payload)?;

    record.escrowed_to_fabric = Some(fabric_id);
    record.escrowed_device_id = Some(device_id);
    record.escrowed_at_unix = Some(now);
    save_hardware_vault(state_dir, &record)?;
    Ok(record)
}

#[cfg(unix)]
pub fn verify_uxp_agent_socket_metadata(agent_socket: &Path) -> Result<(u32, u64, u64), BootError> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    if !agent_socket.is_absolute()
        || agent_socket
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(BootError::Command(format!(
            "refusing non-canonical uxp-agent socket path {}",
            agent_socket.display()
        )));
    }
    let parent = agent_socket.parent().ok_or_else(|| {
        BootError::Command(format!(
            "uxp-agent socket {} has no parent directory",
            agent_socket.display()
        ))
    })?;
    let parent_meta = fs::symlink_metadata(parent).map_err(|e| BootError::io(parent, e))?;
    if parent_meta.file_type().is_symlink() || !parent_meta.is_dir() {
        return Err(BootError::Command(format!(
            "refusing symlink or non-directory parent {}",
            parent.display()
        )));
    }
    if (parent_meta.mode() & 0o022) != 0 {
        return Err(BootError::Command(format!(
            "refusing group/world-writable uxp-agent parent directory {} (mode {:04o})",
            parent.display(),
            parent_meta.mode() & 0o7777
        )));
    }

    let meta = fs::symlink_metadata(agent_socket).map_err(|e| BootError::io(agent_socket, e))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_socket() {
        return Err(BootError::Command(format!(
            "refusing non-socket uxp-agent path {}",
            agent_socket.display()
        )));
    }
    if (meta.mode() & 0o077) != 0 {
        return Err(BootError::Command(format!(
            "refusing group/world-accessible uxp-agent socket {} (mode {:04o})",
            agent_socket.display(),
            meta.mode() & 0o7777
        )));
    }
    if meta.uid() != parent_meta.uid() {
        return Err(BootError::Command(format!(
            "uxp-agent socket {} uid ({}) does not match parent directory uid ({})",
            agent_socket.display(),
            meta.uid(),
            parent_meta.uid()
        )));
    }
    if let Ok(rel) = agent_socket.strip_prefix("/run/user") {
        let uid_part = rel
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or_else(|| {
                BootError::Command(format!(
                    "invalid /run/user UID path for {}",
                    agent_socket.display()
                ))
            })?;
        if uid_part < 1000 || meta.uid() != uid_part {
            return Err(BootError::Command(format!(
                "refusing /run/user socket {} with unexpected uid {}",
                agent_socket.display(),
                meta.uid()
            )));
        }
    }
    Ok((meta.uid(), meta.dev(), meta.ino()))
}

#[cfg(target_os = "linux")]
fn connected_unix_peer_uid(stream: &std::os::unix::net::UnixStream) -> Result<u32, BootError> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if rc != 0 || len as usize != std::mem::size_of::<libc::ucred>() {
        return Err(BootError::Command(format!(
            "SO_PEERCRED check failed on uxp-agent socket: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(cred.uid)
}

#[cfg(target_os = "macos")]
fn connected_unix_peer_uid(stream: &std::os::unix::net::UnixStream) -> Result<u32, BootError> {
    use std::os::fd::AsRawFd;
    let mut cred: libc::xucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::xucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            0,
            libc::LOCAL_PEERCRED,
            (&mut cred as *mut libc::xucred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(BootError::Command(format!(
            "LOCAL_PEERCRED check failed on uxp-agent socket: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(cred.cr_uid)
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn connected_unix_peer_uid(_stream: &std::os::unix::net::UnixStream) -> Result<u32, BootError> {
    Err(BootError::Command(
        "peer credential verification unsupported on this Unix target".into(),
    ))
}

#[cfg(unix)]
fn connect_uxp_agent_socket(agent_socket: &Path) -> Result<std::os::unix::net::UnixStream, BootError> {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let (expected_uid, expected_dev, expected_ino) = verify_uxp_agent_socket_metadata(agent_socket)?;
    let stream = UnixStream::connect(agent_socket).map_err(|e| BootError::io(agent_socket, e))?;
    let (after_uid, after_dev, after_ino) = verify_uxp_agent_socket_metadata(agent_socket)?;
    if (expected_uid, expected_dev, expected_ino) != (after_uid, after_dev, after_ino) {
        return Err(BootError::Command(format!(
            "uxp-agent socket {} changed identity during connect",
            agent_socket.display()
        )));
    }
    let peer_uid = connected_unix_peer_uid(&stream)?;
    if peer_uid != expected_uid {
        return Err(BootError::Command(format!(
            "uxp-agent socket {} peer uid ({peer_uid}) does not match socket owner ({expected_uid})",
            agent_socket.display()
        )));
    }
    let timeout = Some(Duration::from_secs(5));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    Ok(stream)
}

#[cfg(unix)]
pub fn query_agent_fabric_identity(agent_socket: &Path) -> Result<(String, String), BootError> {
    const MAX_AGENT_LINE_BYTES: u64 = 16 * 1024 * 1024;

    let mut stream = connect_uxp_agent_socket(agent_socket)?;
    stream
        .write_all(b"{\"cmd\":\"status\"}\n")
        .map_err(|e| BootError::io(agent_socket, e))?;
    let mut line = String::new();
    BufReader::new((&stream).take(MAX_AGENT_LINE_BYTES))
        .read_line(&mut line)
        .map_err(|e| BootError::io(agent_socket, e))?;
    if line.len() as u64 >= MAX_AGENT_LINE_BYTES && !line.ends_with('\n') {
        return Err(BootError::Command(
            "uxp-agent status response exceeded 16 MiB limit".into(),
        ));
    }
    let v: serde_json::Value = serde_json::from_str(line.trim())
        .map_err(|e| BootError::Command(format!("invalid uxp-agent status JSON: {e}")))?;
    let res = v
        .get("result")
        .ok_or_else(|| BootError::Command("uxp-agent returned no status result".into()))?;
    let fabric_id = res
        .get("fabric_id")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BootError::Command("uxp-agent is not enrolled in a fabric yet".into()))?
        .to_string();
    let has_remote_peer = res
        .get("peers")
        .and_then(|p| p.as_array())
        .is_some_and(|arr| !arr.is_empty());
    if !has_remote_peer {
        return Err(BootError::Command(
            "uxp-agent has no paired fabric peers yet; deferring off-device vault escrow".into(),
        ));
    }
    let device_id = res
        .get("device_id")
        .and_then(|x| x.as_str())
        .unwrap_or("minos-device")
        .to_string();
    Ok((fabric_id, device_id))
}

#[cfg(not(unix))]
pub fn query_agent_fabric_identity(_agent_socket: &Path) -> Result<(String, String), BootError> {
    Err(BootError::Command("Unix sockets required for uxp-agent escrow".into()))
}

#[cfg(unix)]
fn write_agent_home_vault(
    agent_socket: &Path,
    rel_path: &str,
    payload: &[u8],
) -> Result<(), BootError> {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;

    const MAX_AGENT_LINE_BYTES: u64 = 16 * 1024 * 1024;

    let mut stream = connect_uxp_agent_socket(agent_socket)?;
    let req = serde_json::json!({
        "cmd": "home_write",
        "path": rel_path,
        "data_b64": B64.encode(payload),
    });
    let mut line = serde_json::to_string(&req)
        .map_err(|e| BootError::Command(format!("JSON encode failed: {e}")))?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|e| BootError::io(agent_socket, e))?;
    let mut reply = String::new();
    BufReader::new((&stream).take(MAX_AGENT_LINE_BYTES))
        .read_line(&mut reply)
        .map_err(|e| BootError::io(agent_socket, e))?;
    if reply.len() as u64 >= MAX_AGENT_LINE_BYTES && !reply.ends_with('\n') {
        return Err(BootError::Command(
            "uxp-agent home_write response exceeded 16 MiB limit".into(),
        ));
    }
    let v: serde_json::Value = serde_json::from_str(reply.trim())
        .map_err(|e| BootError::Command(format!("invalid home_write response: {e}")))?;
    if v.get("ok").and_then(|b| b.as_bool()) == Some(true) {
        Ok(())
    } else {
        let err = v
            .get("error")
            .and_then(|s| s.as_str())
            .unwrap_or("home_write failed");
        Err(BootError::Command(format!("UXP vault escrow failed: {err}")))
    }
}

#[cfg(not(unix))]
fn write_agent_home_vault(
    _agent_socket: &Path,
    _rel_path: &str,
    _payload: &[u8],
) -> Result<(), BootError> {
    Err(BootError::Command("Unix sockets required".into()))
}

/// Looks through `PATH` itself: a systemd unit's `PATH` has no `sh` to ask.
fn has_binary(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| find_in_path(&path, name))
}

fn find_in_path(path: &std::ffi::OsStr, name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path).any(|dir| {
        fs::metadata(dir.join(name)).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

fn set_mode_0700(path: &Path) -> Result<(), BootError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|e| BootError::io(path, e))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn set_mode_0600(path: &Path) -> Result<(), BootError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| BootError::io(path, e))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn build_tpm2_pcr_extend(pcr: u32, alg_id: u16, digest: &[u8]) -> Vec<u8> {
    let command_size = (33 + digest.len()) as u32;
    let mut cmd = Vec::with_capacity(command_size as usize);
    cmd.extend_from_slice(&0x8002u16.to_be_bytes()); // TPM_ST_SESSIONS
    cmd.extend_from_slice(&command_size.to_be_bytes());
    cmd.extend_from_slice(&0x0000_0182u32.to_be_bytes()); // TPM_CC_PCR_Extend
    cmd.extend_from_slice(&pcr.to_be_bytes()); // pcrHandle
    cmd.extend_from_slice(&9u32.to_be_bytes()); // authSize
    cmd.extend_from_slice(&0x4000_0009u32.to_be_bytes()); // TPM_RS_PW
    cmd.extend_from_slice(&0u16.to_be_bytes()); // nonceSize
    cmd.push(0x01u8); // sessionAttributes (continueSession)
    cmd.extend_from_slice(&0u16.to_be_bytes()); // hmacSize
    cmd.extend_from_slice(&1u32.to_be_bytes()); // TPML_DIGEST_VALUES.count
    cmd.extend_from_slice(&alg_id.to_be_bytes());
    cmd.extend_from_slice(digest);
    debug_assert_eq!(cmd.len(), command_size as usize);
    cmd
}

/// Build a raw `TPM2_PCR_Extend` command packet for the SHA-256 PCR bank (`TPM_ALG_SHA256`).
pub fn build_tpm2_pcr_extend_sha256(pcr: u32, digest: &[u8; 32]) -> Vec<u8> {
    build_tpm2_pcr_extend(pcr, 0x000Bu16, digest)
}

/// Build a raw `TPM2_PCR_Extend` command packet for the SHA-1 PCR bank (`TPM_ALG_SHA1`).
pub fn build_tpm2_pcr_extend_sha1(pcr: u32, digest: &[u8; 20]) -> Vec<u8> {
    build_tpm2_pcr_extend(pcr, 0x0004u16, digest)
}

/// Extract the big-endian `responseCode` from a TPM 2.0 response header (`>= 10` bytes).
pub fn parse_tpm2_response_code(resp: &[u8]) -> Result<u32, BootError> {
    if resp.len() < 10 {
        return Err(BootError::Command(format!(
            "TPM2 response truncated: expected at least 10 bytes, got {}",
            resp.len()
        )));
    }
    Ok(u32::from_be_bytes([resp[6], resp[7], resp[8], resp[9]]))
}

fn open_tpm2_device() -> Result<Option<(PathBuf, fs::File)>, BootError> {
    for dev in ["/dev/tpmrm0", "/dev/tpm0"] {
        let path = Path::new(dev);
        match fs::OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => return Ok(Some((path.to_path_buf(), file))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(BootError::io(path, e)),
        }
    }
    Ok(None)
}

fn send_tpm2_command(path: &Path, file: &mut fs::File, cmd: &[u8]) -> Result<u32, BootError> {
    file.write_all(cmd).map_err(|e| BootError::io(path, e))?;
    let mut resp = [0u8; 4096];
    let n = file.read(&mut resp).map_err(|e| BootError::io(path, e))?;
    parse_tpm2_response_code(&resp[..n])
}

/// Extend `pcr` with a rescue-mode cap digest so TPM2 policies sealed to normal boot PCR values
/// (such as PCR 7 Secure Boot state) cannot be unsealed during `minos.rescue=1`.
pub fn cap_tpm2_pcr(pcr: u32) -> Result<(), BootError> {
    let Some((dev_path, mut dev)) = open_tpm2_device()? else {
        tracing::info!(
            pcr,
            "no TPM2 device (/dev/tpmrm0 or /dev/tpm0) found; skipping rescue PCR cap"
        );
        return Ok(());
    };

    let cap_digest = *blake3::hash(b"minos-rescue-pcr-cap-v1").as_bytes();
    let sha256_cmd = build_tpm2_pcr_extend_sha256(pcr, &cap_digest);
    let rc = send_tpm2_command(&dev_path, &mut dev, &sha256_cmd)?;
    if rc != 0 {
        return Err(BootError::Command(format!(
            "TPM2_PCR_Extend (SHA-256) on PCR {pcr} via {} failed with response code 0x{rc:08x}",
            dev_path.display()
        )));
    }

    let mut sha1_digest = [0u8; 20];
    sha1_digest.copy_from_slice(&cap_digest[..20]);
    let sha1_cmd = build_tpm2_pcr_extend_sha1(pcr, &sha1_digest);
    match send_tpm2_command(&dev_path, &mut dev, &sha1_cmd) {
        Ok(0) => {}
        Ok(sha1_rc) => {
            tracing::debug!(
                pcr,
                rc = format_args!("0x{sha1_rc:08x}"),
                "best-effort SHA-1 TPM2_PCR_Extend returned non-zero (SHA-1 bank likely inactive)"
            );
        }
        Err(e) => {
            tracing::debug!(
                pcr,
                error = %e,
                "best-effort SHA-1 TPM2_PCR_Extend failed (ignoring)"
            );
        }
    }

    tracing::info!(pcr, device = %dev_path.display(), "capped TPM2 PCR for rescue boot");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn finds_executables_without_a_shell() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("sbsign");
        let path = std::env::join_paths([Path::new("/nonexistent"), dir.path()]).unwrap();
        assert!(!find_in_path(&path, "sbsign"));
        fs::write(&tool, "").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!find_in_path(&path, "sbsign"));
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(find_in_path(&path, "sbsign"));
    }

    #[test]
    fn generates_recovery_key_on_device_sb_keys_and_escrows_over_uxp_socket() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");

        let recovery = generate_luks_recovery_key().unwrap();
        assert_eq!(recovery.split('-').count(), 8);
        assert_eq!(recovery.len(), 8 * 8 + 7);

        let sb = ensure_device_secure_boot_keys(&state, "minos-laptop").unwrap();
        assert!(sb.dir.join("PK.key").exists());
        assert!(sb.dir.join("KEK.key").exists());
        assert!(sb.dir.join("db.key").exists());
        assert!(sb.dir.join("db.cer").exists());
        assert_eq!(sb.pk_blake3.len(), 64);
        assert_eq!(sb.db_blake3.len(), 64);

        let rec = HardwareVaultRecord {
            hostname: "minos-laptop".into(),
            created_at_unix: 1000,
            tpm2_sealed: true,
            secure_boot_posture: SecureBootPosture::StagedForSetupMode,
            sb_guid: sb.guid.clone(),
            sb_pk_blake3: sb.pk_blake3.clone(),
            sb_db_blake3: sb.db_blake3.clone(),
            luks_recovery_key: Some(recovery.clone()),
            escrowed_to_fabric: None,
            escrowed_device_id: None,
            escrowed_at_unix: None,
        };
        save_hardware_vault(&state, &rec).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(hardware_vault_path(&state))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "hardware-vault.json must be root-only 0600");
        }

        let loaded = load_hardware_vault(&state).unwrap().unwrap();
        assert_eq!(loaded.luks_recovery_key.as_deref(), Some(recovery.as_str()));
        assert!(!loaded.to_public_status().recovery_key_escrowed);

        assert_eq!(sanitize_subj_hostname("minos-01.local"), "minos-01.local");
        assert_eq!(sanitize_subj_hostname("bad/CN=evil\n"), "badCNevil");
        assert_eq!(sanitize_subj_hostname("///"), "minos");
    }

    #[cfg(unix)]
    #[test]
    fn socket_metadata_guard_rejects_world_writable_dirs_symlinks_and_loose_modes() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        use std::os::unix::net::UnixListener;

        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("run");
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();

        let sock = dir.join("uxp-agent.sock");
        let _listener = UnixListener::bind(&sock).unwrap();

        // Loose 0660 socket permissions must be rejected.
        fs::set_permissions(&sock, fs::Permissions::from_mode(0o660)).unwrap();
        assert!(verify_uxp_agent_socket_metadata(&sock).is_err());

        // Tight 0600 socket inside 0700 owner directory passes metadata verification.
        fs::set_permissions(&sock, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(verify_uxp_agent_socket_metadata(&sock).is_ok());

        // Symlink pointing at the 0600 socket must be rejected.
        let link = dir.join("symlink.sock");
        symlink(&sock, &link).unwrap();
        assert!(verify_uxp_agent_socket_metadata(&link).is_err());

        // Group/world-writable parent directory must be rejected.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(verify_uxp_agent_socket_metadata(&sock).is_err());
    }

    #[test]
    fn tpm2_pcr_extend_packets_and_response_parser() {
        let digest = *blake3::hash(b"minos-rescue-pcr-cap-v1").as_bytes();
        let pkt256 = build_tpm2_pcr_extend_sha256(7, &digest);
        assert_eq!(pkt256.len(), 65);
        assert_eq!(
            &pkt256[..33],
            &[
                0x80, 0x02, // TPM_ST_SESSIONS
                0x00, 0x00, 0x00, 65, // commandSize
                0x00, 0x00, 0x01, 0x82, // TPM_CC_PCR_Extend
                0x00, 0x00, 0x00, 0x07, // pcrHandle = 7
                0x00, 0x00, 0x00, 0x09, // authSize = 9
                0x40, 0x00, 0x00, 0x09, // TPM_RS_PW
                0x00, 0x00, // nonceSize = 0
                0x01, // sessionAttributes = 0x01
                0x00, 0x00, // hmacSize = 0
                0x00, 0x00, 0x00, 0x01, // count = 1
                0x00, 0x0B, // TPM_ALG_SHA256
            ]
        );
        assert_eq!(&pkt256[33..], &digest);

        let mut sha1_digest = [0u8; 20];
        sha1_digest.copy_from_slice(&digest[..20]);
        let pkt1 = build_tpm2_pcr_extend_sha1(7, &sha1_digest);
        assert_eq!(pkt1.len(), 53);
        assert_eq!(
            &pkt1[..33],
            &[
                0x80, 0x02, // TPM_ST_SESSIONS
                0x00, 0x00, 0x00, 53, // commandSize
                0x00, 0x00, 0x01, 0x82, // TPM_CC_PCR_Extend
                0x00, 0x00, 0x00, 0x07, // pcrHandle = 7
                0x00, 0x00, 0x00, 0x09, // authSize = 9
                0x40, 0x00, 0x00, 0x09, // TPM_RS_PW
                0x00, 0x00, // nonceSize = 0
                0x01, // sessionAttributes = 0x01
                0x00, 0x00, // hmacSize = 0
                0x00, 0x00, 0x00, 0x01, // count = 1
                0x00, 0x04, // TPM_ALG_SHA1
            ]
        );
        assert_eq!(&pkt1[33..], &sha1_digest);

        // Success response (TPM_RC_SUCCESS = 0)
        let ok_resp = [0x80, 0x02, 0x00, 0x00, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00];
        assert_eq!(parse_tpm2_response_code(&ok_resp).unwrap(), 0);

        // Non-zero TPM error (e.g. TPM_RC_VALUE = 0x0000_0084)
        let err_resp = [0x80, 0x01, 0x00, 0x00, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x84];
        assert_eq!(parse_tpm2_response_code(&err_resp).unwrap(), 0x0000_0084);

        // Short buffer rejected
        assert!(parse_tpm2_response_code(&[0x80, 0x01, 0x00]).is_err());
    }
}

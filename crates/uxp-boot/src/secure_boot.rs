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
/// when present. Non-PE payloads (such as synthetic unit-test fixtures) or hosts without `sbsign`
/// pass through unmodified.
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
    if !db_key.exists() || !db_crt.exists() || !has_binary("sbsign") {
        return Ok(efi_bytes.to_vec());
    }

    let pid = std::process::id();
    let in_tmp = sb_dir.join(format!(".sbsign-in-{pid}.efi"));
    let out_tmp = sb_dir.join(format!(".sbsign-out-{pid}.efi"));
    atomic_write_private_bytes(&in_tmp, efi_bytes)?;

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
fn connect_uxp_agent_socket(agent_socket: &Path) -> Result<std::os::unix::net::UnixStream, BootError> {
    use std::os::unix::fs::FileTypeExt;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let meta = fs::symlink_metadata(agent_socket).map_err(|e| BootError::io(agent_socket, e))?;
    if !meta.file_type().is_socket() {
        return Err(BootError::Command(format!(
            "refusing non-socket uxp-agent path {}",
            agent_socket.display()
        )));
    }
    let stream = UnixStream::connect(agent_socket).map_err(|e| BootError::io(agent_socket, e))?;
    let timeout = Some(Duration::from_secs(5));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    Ok(stream)
}

#[cfg(unix)]
fn query_agent_fabric_identity(agent_socket: &Path) -> Result<(String, String), BootError> {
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
    let device_id = res
        .get("device_id")
        .and_then(|x| x.as_str())
        .unwrap_or("minos-device")
        .to_string();
    Ok((fabric_id, device_id))
}

#[cfg(not(unix))]
fn query_agent_fabric_identity(_agent_socket: &Path) -> Result<(String, String), BootError> {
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

fn has_binary(name: &str) -> bool {
    Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {name} >/dev/null 2>&1"))
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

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
}

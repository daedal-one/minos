//! TPM2 sealing policy and first-boot transition-key cleanup (`uxp-boot tpm2-seal`).
//!
//! The state volume is sealed to TPM2 PCR 7 only. PCR 7 records the Secure Boot policy, so with
//! Secure Boot off (or with someone else's keys) it does not stop another OS from being booted on
//! the same machine and unsealing the disk. MinOS therefore needs a TPM 2.0, and Secure Boot
//! enforcing with this machine's own `PK` and `db`. Nothing overrides this.
//!
//! The installer leaves a one-boot plaintext LUKS key on the ESP ([`TRANSITION_KEY_REL`]). Once the
//! disk is sealed, its keyslot is wiped and the file removed, but **never** before the recovery key
//! has been shown to open a keyslot. If sealing is not possible the file stays, the machine cannot
//! be set up, and the next boot retries.

use crate::secure_boot::{
    SecureBootPosture, load_hardware_vault, save_hardware_vault, secure_boot_dir,
};
use crate::{BootError, atomic_write_private_bytes};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Transition key location, relative to the ESP mount point.
pub const TRANSITION_KEY_REL: &str = "EFI/Linux/.firstboot-tpm2.key";

const EFI_GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
const EFI_IMAGE_SECURITY: &str = "d719b2cb-3d3a-4596-a3bc-dad00e67656f";

/// `EFI_CERT_X509_GUID` (`a5c059a1-94e4-4aa7-87b5-ab155c2bf072`) as stored in firmware.
const X509_GUID: [u8; 16] = [
    0xa1, 0x59, 0xc0, 0xa5, 0xe4, 0x94, 0xa7, 0x4a, 0x87, 0xb5, 0xab, 0x15, 0x5c, 0x2b, 0xf0, 0x72,
];

/// Raw `efivarfs` contents (4 attribute bytes followed by the value). `None` = not readable.
#[derive(Debug, Clone, Default)]
pub struct EfiVars {
    pub secure_boot: Option<Vec<u8>>,
    pub setup_mode: Option<Vec<u8>>,
    pub pk: Option<Vec<u8>>,
    pub db: Option<Vec<u8>>,
}

impl EfiVars {
    pub fn read(efivars: &Path) -> Self {
        let get = |name: &str, guid: &str| fs::read(efivars.join(format!("{name}-{guid}"))).ok();
        Self {
            secure_boot: get("SecureBoot", EFI_GLOBAL),
            setup_mode: get("SetupMode", EFI_GLOBAL),
            pk: get("PK", EFI_GLOBAL),
            db: get("db", EFI_IMAGE_SECURITY),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecureBootState {
    /// Enforcing, with this machine's `PK` and `db` certificate enrolled.
    EnforcingOwnKeys,
    /// Enforcing, but the enrolled keys are not this machine's.
    ForeignKeys,
    SetupMode,
    Disabled,
    /// Variables missing or malformed. Treated as not enforcing.
    Unknown,
}

impl SecureBootState {
    pub fn describe(self) -> &'static str {
        match self {
            Self::EnforcingOwnKeys => "Secure Boot is enforcing with this machine's keys",
            Self::ForeignKeys => "Secure Boot is on, but not with this machine's PK and db keys",
            Self::SetupMode => "Secure Boot is in Setup Mode (no keys enforced)",
            Self::Disabled => "Secure Boot is disabled",
            Self::Unknown => "Secure Boot state cannot be read (treated as not enforcing)",
        }
    }
}

fn efi_bool(var: Option<&[u8]>) -> Option<bool> {
    match var {
        Some([_, _, _, _, 0]) => Some(false),
        Some([_, _, _, _, 1]) => Some(true),
        _ => None,
    }
}

/// X.509 certificates in an `EFI_SIGNATURE_LIST` chain. `None` if malformed.
fn x509_certs(var: &[u8]) -> Option<Vec<&[u8]>> {
    let u32_at = |b: &[u8], at: usize| -> Option<usize> {
        Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
    };
    let mut rest = var.get(4..)?;
    let mut certs = Vec::new();
    while !rest.is_empty() {
        let list_size = u32_at(rest, 16)?;
        let header_size = u32_at(rest, 20)?;
        let sig_size = u32_at(rest, 24)?;
        let list = rest.get(..list_size)?;
        let body = list.get(28usize.checked_add(header_size)?..)?;
        if sig_size <= 16 || !body.len().is_multiple_of(sig_size) {
            return None;
        }
        if list[..16] == X509_GUID {
            certs.extend(body.chunks_exact(sig_size).map(|entry| &entry[16..]));
        }
        rest = &rest[list_size..];
    }
    Some(certs)
}

/// Classify the live firmware state against this machine's `PK` and `db` certificates (DER).
pub fn secure_boot_state(vars: &EfiVars, own: Option<(&[u8], &[u8])>) -> SecureBootState {
    let secure_boot = efi_bool(vars.secure_boot.as_deref());
    match (secure_boot, efi_bool(vars.setup_mode.as_deref())) {
        (_, Some(true)) => SecureBootState::SetupMode,
        (Some(false), _) => SecureBootState::Disabled,
        (Some(true), Some(false)) => {
            let pk = vars.pk.as_deref().and_then(x509_certs);
            let db = vars.db.as_deref().and_then(x509_certs);
            match (own, pk, db) {
                (Some((own_pk, own_db)), Some(pk), Some(db))
                    if pk == [own_pk] && db.contains(&own_db) =>
                {
                    SecureBootState::EnforcingOwnKeys
                }
                _ => SecureBootState::ForeignKeys,
            }
        }
        _ => SecureBootState::Unknown,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    AutoUnlockDisabled,
    RescueBoot,
    NoTpm,
    SecureBoot(SecureBootState),
}

impl SkipReason {
    pub fn describe(self) -> &'static str {
        match self {
            Self::AutoUnlockDisabled => "TPM2 auto-unlock is disabled in the system configuration",
            Self::RescueBoot => "this is a rescue boot",
            Self::NoTpm => "no TPM 2.0 device was found",
            Self::SecureBoot(state) => state.describe(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SealInputs {
    pub secure_boot: SecureBootState,
    pub tpm_present: bool,
    pub auto_unlock: bool,
    pub rescue: bool,
}

/// `EFI_OS_INDICATIONS_BOOT_TO_FW_UI` (`0x0000000000000001`) and standard NVRAM variable
/// attributes (`NV | BS | RT` = `0x07`).
const EFI_OS_INDICATIONS_BOOT_TO_FW_UI: u64 = 0x0000_0000_0000_0001;
const EFI_VAR_NV_BS_RT: u32 = 0x0000_0007;

#[cfg(target_os = "linux")]
fn clear_efivar_immutable_flag(path: &Path) {
    use std::os::unix::io::AsRawFd;
    const FS_IMMUTABLE_FL: libc::c_long = 0x0000_0010;
    // Linux `FS_IOC_GETFLAGS` (`_IOR('f', 1, long)`) and `FS_IOC_SETFLAGS` (`_IOW('f', 2, long)`)
    #[cfg(target_pointer_width = "64")]
    const FS_IOC_GETFLAGS: libc::c_ulong = 0x8008_6601;
    #[cfg(target_pointer_width = "64")]
    const FS_IOC_SETFLAGS: libc::c_ulong = 0x4008_6602;
    #[cfg(target_pointer_width = "32")]
    const FS_IOC_GETFLAGS: libc::c_ulong = 0x8004_6601;
    #[cfg(target_pointer_width = "32")]
    const FS_IOC_SETFLAGS: libc::c_ulong = 0x4004_6602;

    let Ok(file) = fs::OpenOptions::new().read(true).open(path) else {
        return;
    };
    let mut flags: libc::c_long = 0;
    let rc = unsafe { libc::ioctl(file.as_raw_fd(), FS_IOC_GETFLAGS as _, &mut flags) };
    if rc == 0 && (flags & FS_IMMUTABLE_FL) != 0 {
        let mut cleared = flags & !FS_IMMUTABLE_FL;
        unsafe {
            let _ = libc::ioctl(file.as_raw_fd(), FS_IOC_SETFLAGS as _, &mut cleared);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn clear_efivar_immutable_flag(_path: &Path) {}

/// Write `EFI_OS_INDICATIONS_BOOT_TO_FW_UI` (`0x01`) into UEFI `OsIndications` inside `efivars`
/// so the next reboot opens the UEFI Firmware Setup UI directly, even from `systemd-initrd` where
/// `systemd-logind` is not running and existing `efivarfs` entries carry `FS_IMMUTABLE_FL`.
///
/// Returns `Ok(true)` if `OsIndications` was written, or `Ok(false)` if firmware explicitly reports
/// `EFI_OS_INDICATIONS_BOOT_TO_FW_UI` unsupported in `OsIndicationsSupported`.
pub fn request_firmware_setup_on_next_boot(efivars: &Path) -> Result<bool, BootError> {
    let supported_path = efivars.join(format!("OsIndicationsSupported-{EFI_GLOBAL}"));
    if let Ok(raw) = fs::read(&supported_path)
        && raw.len() >= 12
    {
        let supported = u64::from_le_bytes(raw[4..12].try_into().unwrap());
        if (supported & EFI_OS_INDICATIONS_BOOT_TO_FW_UI) == 0 {
            return Ok(false);
        }
    }

    let ind_path = efivars.join(format!("OsIndications-{EFI_GLOBAL}"));
    let mut attrs = EFI_VAR_NV_BS_RT;
    let mut value: u64 = 0;
    if ind_path.exists() {
        if let Ok(existing) = fs::read(&ind_path)
            && existing.len() >= 12
        {
            let prev_attrs = u32::from_le_bytes(existing[0..4].try_into().unwrap());
            if prev_attrs != 0 {
                attrs = prev_attrs;
            }
            value = u64::from_le_bytes(existing[4..12].try_into().unwrap());
        }
        clear_efivar_immutable_flag(&ind_path);
    }
    value |= EFI_OS_INDICATIONS_BOOT_TO_FW_UI;

    let mut payload = [0u8; 12];
    payload[0..4].copy_from_slice(&attrs.to_le_bytes());
    payload[4..12].copy_from_slice(&value.to_le_bytes());

    // Linux `efivarfs` requires the entire 4-byte attribute header + value in a single `write(2)`.
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&ind_path)
        .map_err(|e| BootError::io(&ind_path, e))?;
    let written = file
        .write(&payload)
        .map_err(|e| BootError::io(&ind_path, e))?;
    if written != payload.len() {
        return Err(BootError::Command(format!(
            "short write to {}: {written}/12 bytes",
            ind_path.display()
        )));
    }
    let _ = file.sync_all();
    Ok(true)
}

/// What the firmware and the TPM offer, checked before the disk is written or unlocked.
/// `setup_mode`: for the installer, which needs the firmware ready to take new keys.
pub fn check_platform(vars: &EfiVars, tpm2: bool, setup_mode: bool) -> Result<(), &'static str> {
    if !tpm2 {
        return Err(
            "This computer has no TPM 2.0, or it is turned off in the firmware settings \
                    (often called TPM, PTT or fTPM).",
        );
    }
    // Whose keys they are is checked when sealing: this machine's own are on the encrypted disk.
    match (setup_mode, secure_boot_state(vars, None)) {
        (true, SecureBootState::SetupMode) => Ok(()),
        (true, SecureBootState::Unknown) => Err(
            "The firmware does not offer Secure Boot, or the installer was not started with UEFI.",
        ),
        (true, _) => Err(
            "The firmware is not in Secure Boot Setup Mode. Delete or reset the \
                          Secure Boot keys in the firmware settings, then start the installer again.",
        ),
        (false, SecureBootState::ForeignKeys | SecureBootState::EnforcingOwnKeys) => Ok(()),
        (false, _) => Err("Secure Boot is off. Turn it on in the firmware settings."),
    }
}

/// `Ok(())` = seal to PCR 7.
pub fn seal_decision(i: SealInputs) -> Result<(), SkipReason> {
    if !i.auto_unlock {
        Err(SkipReason::AutoUnlockDisabled)
    } else if i.rescue {
        Err(SkipReason::RescueBoot)
    } else if !i.tpm_present {
        Err(SkipReason::NoTpm)
    } else if i.secure_boot != SecureBootState::EnforcingOwnKeys {
        Err(SkipReason::SecureBoot(i.secure_boot))
    } else {
        Ok(())
    }
}

/// Operations on the LUKS2 state volume, injectable for tests.
pub trait Luks {
    /// Does this key file open a keyslot? `Err` = could not tell.
    fn opens(&mut self, key_file: &Path) -> Result<bool, BootError>;
    /// Replace any TPM2 slot with a PCR 7 one. Without `unlock` the user is prompted.
    fn enroll_tpm2(&mut self, unlock: Option<&Path>) -> Result<(), BootError>;
    /// Wipe the keyslot that this key file opens.
    fn remove_key(&mut self, key_file: &Path) -> Result<(), BootError>;
}

pub struct SystemLuks {
    pub device: PathBuf,
}

impl SystemLuks {
    fn run(cmd: &mut Command) -> Result<std::process::ExitStatus, BootError> {
        cmd.status()
            .map_err(|e| BootError::Command(format!("{:?}: {e}", cmd.get_program())))
    }
}

impl Luks for SystemLuks {
    fn opens(&mut self, key_file: &Path) -> Result<bool, BootError> {
        let status = Self::run(
            Command::new("cryptsetup")
                .args(["open", "--test-passphrase", "--batch-mode", "--key-file"])
                .arg(key_file)
                .arg(&self.device),
        )?;
        // cryptsetup(8): 0 = opened, 2 = no key available with this passphrase.
        match status.code() {
            Some(0) => Ok(true),
            Some(2) => Ok(false),
            _ => Err(BootError::Command(format!(
                "cryptsetup --test-passphrase failed: {status}"
            ))),
        }
    }

    fn enroll_tpm2(&mut self, unlock: Option<&Path>) -> Result<(), BootError> {
        let mut cmd = Command::new("systemd-cryptenroll");
        if let Some(key) = unlock {
            cmd.arg(format!("--unlock-key-file={}", key.display()));
        }
        cmd.args(["--wipe-slot=tpm2", "--tpm2-device=auto", "--tpm2-pcrs=7"])
            .arg(&self.device);
        let status = Self::run(&mut cmd)?;
        if status.success() {
            Ok(())
        } else {
            Err(BootError::Command(format!(
                "systemd-cryptenroll failed: {status}"
            )))
        }
    }

    fn remove_key(&mut self, key_file: &Path) -> Result<(), BootError> {
        let status = Self::run(
            Command::new("cryptsetup")
                .args(["luksRemoveKey", "--batch-mode"])
                .arg(&self.device)
                .arg(key_file),
        )?;
        if status.success() {
            Ok(())
        } else {
            Err(BootError::Command(format!(
                "cryptsetup luksRemoveKey failed: {status}"
            )))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKey {
    /// There was no key file on the ESP.
    Absent,
    /// Kept: the disk could not be sealed. Retried next boot.
    KeptNotSealed,
    /// Its keyslot is gone and the file has been removed.
    Removed,
    /// Kept: no other unlock method could be verified. Retried next boot.
    KeptNoVerifiedRecovery,
    /// Kept: a step failed. Retried next boot.
    KeptAfterError,
}

#[derive(Debug)]
pub struct SealReport {
    pub secure_boot: SecureBootState,
    /// `Ok(())` if a PCR 7 slot was enrolled.
    pub sealed: Result<(), SealFailure>,
    pub transition_key: TransitionKey,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SealFailure {
    Skipped(SkipReason),
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct SealOptions {
    pub state_dir: PathBuf,
    pub esp_dir: PathBuf,
    /// Volatile directory for the temporary copy of the recovery key.
    pub tmp_dir: PathBuf,
    pub tpm_present: bool,
    pub auto_unlock: bool,
    pub rescue: bool,
    /// Whether `systemd-cryptenroll` may prompt for a passphrase.
    pub interactive: bool,
}

fn own_certs(state_dir: &Path) -> Option<(Vec<u8>, Vec<u8>)> {
    let dir = secure_boot_dir(state_dir);
    Some((
        fs::read(dir.join("PK.cer")).ok()?,
        fs::read(dir.join("db.cer")).ok()?,
    ))
}

/// Overwrite (best effort on flash) and unlink, then sync the directory.
fn remove_key_file(path: &Path) -> std::io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.is_file()
        && let Ok(mut f) = fs::OpenOptions::new().write(true).open(path)
    {
        let _ = f.write_all(&vec![0u8; meta.len().min(4096) as usize]);
        let _ = f.sync_all();
    }
    fs::remove_file(path)?;
    if let Some(dir) = path.parent() {
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

fn retire_transition_key(
    luks: &mut dyn Luks,
    key: &Path,
    recovery: Option<&Path>,
) -> TransitionKey {
    let outcome = (|| -> Result<TransitionKey, BootError> {
        // Already wiped (e.g. power lost before the file was removed): only the file remains.
        if luks.opens(key)? {
            let Some(recovery) = recovery else {
                return Ok(TransitionKey::KeptNoVerifiedRecovery);
            };
            if !luks.opens(recovery)? {
                return Ok(TransitionKey::KeptNoVerifiedRecovery);
            }
            luks.remove_key(key)?;
            if luks.opens(key)? {
                return Ok(TransitionKey::KeptAfterError);
            }
        }
        remove_key_file(key).map_err(|e| BootError::io(key, e))?;
        Ok(TransitionKey::Removed)
    })();
    outcome.unwrap_or_else(|e| {
        tracing::warn!(error = %e, "could not retire the first-boot transition key");
        TransitionKey::KeptAfterError
    })
}

/// Seal, then retire the transition key.
pub fn run_tpm2_seal(
    opts: &SealOptions,
    vars: &EfiVars,
    luks: &mut dyn Luks,
) -> Result<SealReport, BootError> {
    let own = own_certs(&opts.state_dir);
    let secure_boot = secure_boot_state(
        vars,
        own.as_ref().map(|(pk, db)| (pk.as_slice(), db.as_slice())),
    );
    let decision = seal_decision(SealInputs {
        secure_boot,
        tpm_present: opts.tpm_present,
        auto_unlock: opts.auto_unlock,
        rescue: opts.rescue,
    });

    // A damaged vault must not stop the run: it only means the transition key is kept.
    let vault = load_hardware_vault(&opts.state_dir).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "cannot read hardware vault");
        None
    });
    let recovery_tmp = opts
        .tmp_dir
        .join(format!("minos-recovery-{}", std::process::id()));
    let recovery = match vault.as_ref().and_then(|v| v.luks_recovery_key.as_deref()) {
        Some(key) => {
            atomic_write_private_bytes(&recovery_tmp, key.as_bytes())?;
            Some(recovery_tmp.as_path())
        }
        None => None,
    };

    let key_path = opts.esp_dir.join(TRANSITION_KEY_REL);
    let has_key = fs::symlink_metadata(&key_path).is_ok();

    let sealed = match decision {
        Err(reason) => Err(SealFailure::Skipped(reason)),
        Ok(()) => {
            let unlock = if has_key && matches!(luks.opens(&key_path), Ok(true)) {
                Some(key_path.as_path())
            } else {
                recovery.filter(|r| matches!(luks.opens(r), Ok(true)))
            };
            if unlock.is_none() && !opts.interactive {
                Err(SealFailure::Failed(
                    "no key available to authorise enrolment".into(),
                ))
            } else {
                luks.enroll_tpm2(unlock)
                    .map_err(|e| SealFailure::Failed(e.to_string()))
            }
        }
    };

    let transition_key = if !has_key {
        TransitionKey::Absent
    } else if !matches!(
        sealed,
        Ok(()) | Err(SealFailure::Skipped(SkipReason::AutoUnlockDisabled))
    ) {
        TransitionKey::KeptNotSealed
    } else {
        retire_transition_key(luks, &key_path, recovery)
    };
    let _ = fs::remove_file(&recovery_tmp);

    if let Some(mut record) = vault {
        // A skipped reseal leaves any existing slot alone, so only a first boot clears the flag.
        if sealed.is_ok() {
            record.tpm2_sealed = true;
        } else if has_key {
            record.tpm2_sealed = false;
        }
        if secure_boot == SecureBootState::EnforcingOwnKeys {
            record.secure_boot_posture = SecureBootPosture::EnrolledCustom;
        }
        save_hardware_vault(&opts.state_dir, &record)?;
    }

    Ok(SealReport {
        secure_boot,
        sealed,
        transition_key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secure_boot::HardwareVaultRecord;
    use tempfile::TempDir;

    const PK: &[u8] = b"own-pk-der";
    const DB: &[u8] = b"own-db-der";
    const RECOVERY: &[u8] = b"recovery-key";
    const TRANSITION: &[u8] = b"transition-key";

    fn flag(v: u8) -> Option<Vec<u8>> {
        Some(vec![6, 0, 0, 0, v])
    }

    fn siglist(certs: &[&[u8]]) -> Option<Vec<u8>> {
        let mut var = vec![0x27, 0, 0, 0];
        for cert in certs {
            var.extend_from_slice(&X509_GUID);
            var.extend_from_slice(&(28 + 16 + cert.len() as u32).to_le_bytes());
            var.extend_from_slice(&0u32.to_le_bytes());
            var.extend_from_slice(&(16 + cert.len() as u32).to_le_bytes());
            var.extend_from_slice(&[0xab; 16]);
            var.extend_from_slice(cert);
        }
        Some(var)
    }

    fn enforcing() -> EfiVars {
        EfiVars {
            secure_boot: flag(1),
            setup_mode: flag(0),
            pk: siglist(&[PK]),
            db: siglist(&[DB]),
        }
    }

    fn state(vars: &EfiVars) -> SecureBootState {
        secure_boot_state(vars, Some((PK, DB)))
    }

    #[test]
    fn classifies_efi_variables() {
        assert_eq!(state(&enforcing()), SecureBootState::EnforcingOwnKeys);

        let mut v = enforcing();
        v.db = siglist(&[b"vendor-ca", DB]);
        assert_eq!(state(&v), SecureBootState::EnforcingOwnKeys);

        v = enforcing();
        v.secure_boot = flag(0);
        assert_eq!(state(&v), SecureBootState::Disabled);

        v = enforcing();
        v.setup_mode = flag(1);
        assert_eq!(state(&v), SecureBootState::SetupMode);

        for broken in [
            EfiVars::default(),
            EfiVars {
                secure_boot: None,
                ..enforcing()
            },
            EfiVars {
                setup_mode: None,
                ..enforcing()
            },
            EfiVars {
                secure_boot: Some(vec![1]),
                ..enforcing()
            },
        ] {
            assert_eq!(state(&broken), SecureBootState::Unknown);
        }

        for foreign in [
            EfiVars {
                pk: siglist(&[b"vendor-pk"]),
                ..enforcing()
            },
            EfiVars {
                db: siglist(&[b"vendor-ca"]),
                ..enforcing()
            },
            EfiVars {
                pk: None,
                ..enforcing()
            },
            EfiVars {
                db: Some(vec![0; 9]),
                ..enforcing()
            },
        ] {
            assert_eq!(state(&foreign), SecureBootState::ForeignKeys);
        }
        assert_eq!(
            secure_boot_state(&enforcing(), None),
            SecureBootState::ForeignKeys
        );
    }

    #[test]
    fn decision_requires_enforcing_secure_boot() {
        let base = SealInputs {
            secure_boot: SecureBootState::EnforcingOwnKeys,
            tpm_present: true,
            auto_unlock: true,
            rescue: false,
        };
        assert_eq!(seal_decision(base), Ok(()));
        for s in [
            SecureBootState::Disabled,
            SecureBootState::SetupMode,
            SecureBootState::Unknown,
            SecureBootState::ForeignKeys,
        ] {
            let i = SealInputs {
                secure_boot: s,
                ..base
            };
            assert_eq!(seal_decision(i), Err(SkipReason::SecureBoot(s)));
        }
        assert_eq!(
            seal_decision(SealInputs {
                tpm_present: false,
                ..base
            }),
            Err(SkipReason::NoTpm)
        );
        assert_eq!(
            seal_decision(SealInputs {
                rescue: true,
                ..base
            }),
            Err(SkipReason::RescueBoot)
        );
        assert_eq!(
            seal_decision(SealInputs {
                auto_unlock: false,
                ..base
            }),
            Err(SkipReason::AutoUnlockDisabled)
        );
    }

    /// Keyslots as raw key bytes; a key file opens a slot if its contents match.
    struct FakeLuks {
        slots: Vec<Vec<u8>>,
        tpm: bool,
        fail_test: bool,
        fail_enroll: bool,
        fail_remove: bool,
    }

    impl Luks for FakeLuks {
        fn opens(&mut self, key_file: &Path) -> Result<bool, BootError> {
            if self.fail_test {
                return Err(BootError::Command("device busy".into()));
            }
            Ok(self.slots.contains(&fs::read(key_file).unwrap()))
        }
        fn enroll_tpm2(&mut self, _unlock: Option<&Path>) -> Result<(), BootError> {
            if self.fail_enroll {
                return Err(BootError::Command("tpm error".into()));
            }
            self.tpm = true;
            Ok(())
        }
        fn remove_key(&mut self, key_file: &Path) -> Result<(), BootError> {
            if self.fail_remove {
                return Err(BootError::Command("io error".into()));
            }
            let key = fs::read(key_file).unwrap();
            self.slots.retain(|s| s != &key);
            Ok(())
        }
    }

    struct Fixture {
        _tmp: TempDir,
        opts: SealOptions,
        luks: FakeLuks,
    }

    impl Fixture {
        /// A freshly installed machine: recovery + transition slots, key file on the ESP.
        fn new() -> Self {
            let tmp = TempDir::new().unwrap();
            let opts = SealOptions {
                state_dir: tmp.path().join("state"),
                esp_dir: tmp.path().join("esp"),
                tmp_dir: tmp.path().to_path_buf(),
                tpm_present: true,
                auto_unlock: true,
                rescue: false,
                interactive: false,
            };
            let sb = secure_boot_dir(&opts.state_dir);
            fs::create_dir_all(&sb).unwrap();
            fs::write(sb.join("PK.cer"), PK).unwrap();
            fs::write(sb.join("db.cer"), DB).unwrap();
            fs::create_dir_all(opts.esp_dir.join("EFI/Linux")).unwrap();
            fs::write(opts.esp_dir.join(TRANSITION_KEY_REL), TRANSITION).unwrap();
            save_hardware_vault(
                &opts.state_dir,
                &HardwareVaultRecord {
                    hostname: "t".into(),
                    created_at_unix: 1,
                    tpm2_sealed: false,
                    secure_boot_posture: SecureBootPosture::StagedForSetupMode,
                    sb_guid: String::new(),
                    sb_pk_blake3: String::new(),
                    sb_db_blake3: String::new(),
                    luks_recovery_key: Some(String::from_utf8(RECOVERY.to_vec()).unwrap()),
                    escrowed_to_fabric: None,
                    escrowed_device_id: None,
                    escrowed_at_unix: None,
                },
            )
            .unwrap();
            Self {
                _tmp: tmp,
                opts,
                luks: FakeLuks {
                    slots: vec![RECOVERY.to_vec(), TRANSITION.to_vec()],
                    tpm: false,
                    fail_test: false,
                    fail_enroll: false,
                    fail_remove: false,
                },
            }
        }

        fn run(&mut self, vars: &EfiVars) -> SealReport {
            run_tpm2_seal(&self.opts, vars, &mut self.luks).unwrap()
        }

        fn key_exists(&self) -> bool {
            self.opts.esp_dir.join(TRANSITION_KEY_REL).exists()
        }

        fn vault(&self) -> HardwareVaultRecord {
            load_hardware_vault(&self.opts.state_dir).unwrap().unwrap()
        }

        fn assert_retired(&self) {
            assert!(!self.key_exists());
            assert_eq!(self.luks.slots, vec![RECOVERY.to_vec()]);
        }
    }

    #[test]
    fn enforcing_seals_and_retires_transition_key() {
        let mut f = Fixture::new();
        let r = f.run(&enforcing());
        assert_eq!(r.sealed, Ok(()));
        assert_eq!(r.transition_key, TransitionKey::Removed);
        assert!(f.luks.tpm);
        assert!(f.vault().tpm2_sealed);
        assert_eq!(
            f.vault().secure_boot_posture,
            SecureBootPosture::EnrolledCustom
        );
        f.assert_retired();
    }

    #[test]
    fn without_sealing_the_transition_key_waits_for_the_next_boot() {
        let mut f = Fixture::new();
        let r = f.run(&EfiVars::default());
        assert!(matches!(r.sealed, Err(SealFailure::Skipped(_))));
        assert_eq!(r.transition_key, TransitionKey::KeptNotSealed);
        assert!(!f.luks.tpm && !f.vault().tpm2_sealed && f.key_exists());

        f.luks.fail_enroll = true;
        let r = f.run(&enforcing());
        assert!(matches!(r.sealed, Err(SealFailure::Failed(_))));
        assert_eq!(r.transition_key, TransitionKey::KeptNotSealed);
        assert_eq!(f.luks.slots.len(), 2);

        f.luks.fail_enroll = false;
        assert_eq!(f.run(&enforcing()).sealed, Ok(()));
        f.assert_retired();
    }

    #[test]
    fn platform_needs_a_tpm_and_secure_boot() {
        let on = enforcing();
        let mut off = enforcing();
        off.secure_boot = flag(0);
        let mut setup = enforcing();
        setup.secure_boot = flag(0);
        setup.setup_mode = flag(1);
        let ok = |vars: &EfiVars, tpm, installing| check_platform(vars, tpm, installing).is_ok();
        assert!(ok(&on, true, false) && ok(&setup, true, true));
        assert!(!ok(&on, false, false) && !ok(&setup, false, true));
        for vars in [&off, &setup, &EfiVars::default()] {
            assert!(!ok(vars, true, false));
        }
        for vars in [&off, &on, &EfiVars::default()] {
            assert!(!ok(vars, true, true));
        }
    }

    #[test]
    fn keeps_transition_key_without_a_verified_recovery_slot() {
        // Recovery slot missing from the volume.
        let mut f = Fixture::new();
        f.luks.slots = vec![TRANSITION.to_vec()];
        let r = f.run(&enforcing());
        assert_eq!(r.transition_key, TransitionKey::KeptNoVerifiedRecovery);
        assert!(f.key_exists());
        assert_eq!(f.luks.slots, vec![TRANSITION.to_vec()]);

        // Vault unreadable, so there is no recovery key to verify.
        let mut f = Fixture::new();
        fs::write(
            crate::secure_boot::hardware_vault_path(&f.opts.state_dir),
            "{",
        )
        .unwrap();
        let r = f.run(&enforcing());
        assert_eq!(r.sealed, Ok(()));
        assert_eq!(r.transition_key, TransitionKey::KeptNoVerifiedRecovery);
        assert!(f.key_exists());
        assert_eq!(f.luks.slots.len(), 2);
    }

    #[test]
    fn errors_and_power_loss_are_retried_on_the_next_boot() {
        for break_test in [true, false] {
            let mut f = Fixture::new();
            f.luks.fail_test = break_test;
            f.luks.fail_remove = !break_test;
            let r = f.run(&enforcing());
            let expected = if break_test {
                TransitionKey::KeptNotSealed
            } else {
                TransitionKey::KeptAfterError
            };
            assert_eq!(r.transition_key, expected);
            assert!(f.key_exists());
            assert_eq!(f.luks.slots.len(), 2);

            f.luks.fail_test = false;
            f.luks.fail_remove = false;
            assert_eq!(f.run(&enforcing()).transition_key, TransitionKey::Removed);
            f.assert_retired();
        }

        // Power lost after the slot was wiped but before the file was removed.
        let mut f = Fixture::new();
        f.luks.slots = vec![RECOVERY.to_vec()];
        assert_eq!(f.run(&enforcing()).transition_key, TransitionKey::Removed);
        f.assert_retired();
    }

    #[test]
    fn reseal_without_secure_boot_changes_nothing() {
        let mut f = Fixture::new();
        f.run(&enforcing());
        f.luks.tpm = false;
        let mut vars = enforcing();
        vars.secure_boot = flag(0);
        let r = f.run(&vars);
        assert_eq!(
            r.sealed,
            Err(SealFailure::Skipped(SkipReason::SecureBoot(
                SecureBootState::Disabled
            )))
        );
        assert_eq!(r.transition_key, TransitionKey::Absent);
        assert!(!f.luks.tpm);
        assert!(f.vault().tpm2_sealed);
    }

    #[test]
    fn request_firmware_setup_writes_os_indications_and_preserves_existing_bits() {
        let dir = tempfile::tempdir().unwrap();
        let sup_path = dir
            .path()
            .join(format!("OsIndicationsSupported-{EFI_GLOBAL}"));
        let ind_path = dir.path().join(format!("OsIndications-{EFI_GLOBAL}"));

        // Firmware explicitly reports bit 0 unsupported -> returns Ok(false) without writing.
        let mut sup_zero = [0u8; 12];
        sup_zero[0..4].copy_from_slice(&EFI_VAR_NV_BS_RT.to_le_bytes());
        fs::write(&sup_path, sup_zero).unwrap();
        assert!(!request_firmware_setup_on_next_boot(dir.path()).unwrap());
        assert!(!ind_path.exists());

        // Firmware supports BOOT_TO_FW_UI (0x01) and already has bit 0x04 set in OsIndications.
        let mut sup_ok = [0u8; 12];
        sup_ok[0..4].copy_from_slice(&EFI_VAR_NV_BS_RT.to_le_bytes());
        sup_ok[4..12].copy_from_slice(&0x05u64.to_le_bytes());
        fs::write(&sup_path, sup_ok).unwrap();

        let mut prev_ind = [0u8; 12];
        prev_ind[0..4].copy_from_slice(&EFI_VAR_NV_BS_RT.to_le_bytes());
        prev_ind[4..12].copy_from_slice(&0x04u64.to_le_bytes());
        fs::write(&ind_path, prev_ind).unwrap();

        assert!(request_firmware_setup_on_next_boot(dir.path()).unwrap());
        let written = fs::read(&ind_path).unwrap();
        assert_eq!(written.len(), 12);
        assert_eq!(
            u32::from_le_bytes(written[0..4].try_into().unwrap()),
            EFI_VAR_NV_BS_RT
        );
        assert_eq!(
            u64::from_le_bytes(written[4..12].try_into().unwrap()),
            0x05u64
        );
    }
}

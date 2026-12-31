//! System operations for `minos-installer`: preflight checks, disk discovery,
//! recovery key generation, Steps 1–5 deployment with live progress events, and cleanup.

use serde::Deserialize;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

pub const INSTALL_LOG_PATH: &str = "/run/minos-install.log";
const MOUNT_STATE: &str = "/mnt/minos-install/state";
const MOUNT_ESP: &str = "/mnt/minos-install/esp";
const LUKS_NAME: &str = "minos-install-state";

#[derive(Clone, Debug)]
pub struct Config {
    pub disk: Option<String>,
    pub repo_dir: PathBuf,
    pub auto_reboot: bool,
    pub assume_yes: bool,
    pub efi_arch: String,
    pub system: String,
    pub systemd_boot_efi: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskInfo {
    pub dev: String,
    pub size: String,
    pub model: String,
    pub tran: String,
    pub excluded_reason: Option<String>,
}

#[derive(Clone, Debug)]
pub struct PreflightReport {
    pub ok: bool,
    pub tpm2_ok: bool,
    pub setup_mode_ok: bool,
    pub error_message: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct HydrateProgress {
    pub done_blobs: usize,
    pub total_blobs: usize,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub rate_bps: u64,
}

#[derive(Clone, Debug)]
pub enum InstallEvent {
    StepStarted { step: u8, title: String },
    StepSubProgress { label: String, pct: u8 },
    Hydrate(HydrateProgress),
    Log { tag: &'static str, msg: String },
    StepDone { msg: String },
    Finished,
    Failed(String),
}

pub struct TempKeyGuard {
    pub pass_file: PathBuf,
    pub firstboot_file: PathBuf,
    pub mounted: bool,
}

impl TempKeyGuard {
    pub fn new() -> Result<Self, String> {
        let mut rnd = [0u8; 6];
        let mut urandom = File::open("/dev/urandom").map_err(|e| format!("open /dev/urandom: {e}"))?;
        urandom
            .read_exact(&mut rnd)
            .map_err(|e| format!("read /dev/urandom: {e}"))?;
        let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
        let pass_file = PathBuf::from(format!("/run/minos-luks-{suffix}"));
        let firstboot_file = PathBuf::from(format!("/run/minos-fb-{suffix}"));
        for p in [&pass_file, &firstboot_file] {
            let f = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(p)
                .map_err(|e| format!("create {}: {e}", p.display()))?;
            let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
        }
        Ok(Self {
            pass_file,
            firstboot_file,
            mounted: false,
        })
    }

    pub fn cleanup_mounts(&mut self) {
        let _ = Command::new("umount").arg(MOUNT_ESP).status();
        let _ = Command::new("umount").arg(MOUNT_STATE).status();
        let _ = Command::new("cryptsetup").args(["close", LUKS_NAME]).status();
        self.mounted = false;
    }
}

impl Drop for TempKeyGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.pass_file);
        let _ = fs::remove_file(&self.firstboot_file);
        self.cleanup_mounts();
    }
}

pub fn check_preflight() -> PreflightReport {
    let tpm2_ok = fs::read_to_string("/sys/class/tpm/tpm0/tpm_version_major")
        .is_ok_and(|v| v.trim() == "2");
    let setup_mode_ok = fs::read("/sys/firmware/efi/efivars/SetupMode-8be4df61-93ca-11d2-aa0d-00e098032b8c")
        .is_ok_and(|b| b.len() >= 5 && b[4] == 1);

    match Command::new("uxp-boot")
        .args(["check-platform", "--setup-mode"])
        .output()
    {
        Ok(out) if out.status.success() => PreflightReport {
            ok: true,
            tpm2_ok: true,
            setup_mode_ok: true,
            error_message: String::new(),
        },
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let msg = if !stderr.is_empty() {
                stderr
            } else if !stdout.is_empty() {
                stdout
            } else {
                "MinOS needs a TPM 2.0 and Secure Boot Setup Mode.".to_string()
            };
            PreflightReport {
                ok: false,
                tpm2_ok,
                setup_mode_ok,
                error_message: msg,
            }
        }
        Err(e) => PreflightReport {
            ok: false,
            tpm2_ok,
            setup_mode_ok,
            error_message: format!("Failed to run uxp-boot check-platform: {e}"),
        },
    }
}

pub fn read_bundled_generation(repo_dir: &Path, system: &str) -> u64 {
    let path = repo_dir.join("channels").join(system).join("stable.json");
    let Ok(raw) = fs::read_to_string(path) else {
        return 1;
    };
    serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .and_then(|v| v.get("latest_generation")?.as_u64())
        .unwrap_or(1)
}

pub fn generate_recovery_key(pass_file: &Path) -> Result<String, String> {
    let out = Command::new("uxp-boot")
        .arg("gen-recovery-key")
        .arg("--out")
        .arg(pass_file)
        .output()
        .map_err(|e| format!("failed to run uxp-boot gen-recovery-key: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "uxp-boot gen-recovery-key failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let key = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if key.is_empty() {
        return Err("uxp-boot gen-recovery-key returned empty output".into());
    }
    Ok(key)
}

fn find_live_disk() -> Option<String> {
    for mp in ["/iso", "/nix/.ro-store", "/"] {
        let Ok(out) = Command::new("findmnt")
            .args(["-n", "-o", "SOURCE", mp])
            .output()
        else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let src = String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if src.is_empty() || !is_block_device(Path::new(&src)) {
            continue;
        }
        if let Ok(pk_out) = Command::new("lsblk")
            .args(["-ndo", "PKNAME", &src])
            .output()
        {
            let pk = String::from_utf8_lossy(&pk_out.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            if !pk.is_empty() {
                return Some(format!("/dev/{pk}"));
            }
        }
        return Some(src);
    }
    None
}

pub fn is_block_device(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.file_type().is_block_device())
}

pub fn partition_paths(disk: &str) -> (String, String) {
    if disk.contains("nvme") || disk.contains("mmcblk") || disk.contains("loop") {
        (format!("{disk}p1"), format!("{disk}p2"))
    } else {
        (format!("{disk}1"), format!("{disk}2"))
    }
}

/// Parse `lsblk -dn -p -P -o NAME,TRAN,RM,TYPE,SIZE,MODEL` output into `(candidates, excluded)`.
pub fn parse_lsblk_pairs(raw: &str, live_disk: Option<&str>) -> (Vec<DiskInfo>, Vec<DiskInfo>) {
    let mut primary = Vec::new();
    let mut fallback = Vec::new();
    let mut excluded = Vec::new();

    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let get = |key: &str| -> String {
            let needle = format!("{key}=\"");
            if let Some(start) = line.find(&needle) {
                let rest = &line[start + needle.len()..];
                if let Some(end) = rest.find('"') {
                    return rest[..end].trim().to_string();
                }
            }
            String::new()
        };
        let dev = get("NAME");
        let tran = get("TRAN");
        let rm = get("RM");
        let dtype = get("TYPE");
        let size = get("SIZE");
        let model = get("MODEL");

        if dtype != "disk" || dev.is_empty() {
            continue;
        }
        if dev.starts_with("/dev/loop")
            || dev.starts_with("/dev/ram")
            || dev.starts_with("/dev/zram")
            || dev.starts_with("/dev/sr")
            || dev.starts_with("/dev/fd")
        {
            continue;
        }

        let model_clean = if model.is_empty() {
            "Internal Disk".to_string()
        } else {
            model.split_whitespace().collect::<Vec<_>>().join(" ")
        };

        if live_disk == Some(dev.as_str()) {
            excluded.push(DiskInfo {
                dev,
                size,
                model: model_clean,
                tran,
                excluded_reason: Some("Live USB".to_string()),
            });
            continue;
        }

        let info = DiskInfo {
            dev,
            size,
            model: model_clean,
            tran: tran.clone(),
            excluded_reason: None,
        };
        fallback.push(info.clone());
        if tran == "usb" || rm == "1" {
            let mut ex = info;
            ex.excluded_reason = Some("Removable USB".to_string());
            excluded.push(ex);
        } else {
            primary.push(info);
        }
    }

    if !primary.is_empty() {
        (primary, excluded)
    } else {
        // Fallback for test VMs / external enclosures where RM=1 or no standard transport
        let excluded_live_only = excluded
            .into_iter()
            .filter(|d| d.excluded_reason.as_deref() == Some("Live USB"))
            .collect();
        (fallback, excluded_live_only)
    }
}

pub fn discover_disks() -> (Vec<DiskInfo>, Vec<DiskInfo>) {
    let live = find_live_disk();
    let Ok(out) = Command::new("lsblk")
        .args(["-dn", "-p", "-P", "-o", "NAME,TRAN,RM,TYPE,SIZE,MODEL"])
        .output()
    else {
        return (Vec::new(), Vec::new());
    };
    let raw = String::from_utf8_lossy(&out.stdout);
    parse_lsblk_pairs(&raw, live.as_deref())
}

pub fn describe_disk(disk: &str) -> DiskInfo {
    let Ok(out) = Command::new("lsblk")
        .args(["-dn", "-p", "-P", "-o", "NAME,TRAN,RM,TYPE,SIZE,MODEL", disk])
        .output()
    else {
        return DiskInfo {
            dev: disk.to_string(),
            size: "?".into(),
            model: disk.to_string(),
            tran: String::new(),
            excluded_reason: None,
        };
    };
    let (mut found, _) = parse_lsblk_pairs(&String::from_utf8_lossy(&out.stdout), None);
    found.pop().unwrap_or_else(|| DiskInfo {
        dev: disk.to_string(),
        size: "?".into(),
        model: disk.to_string(),
        tran: String::new(),
        excluded_reason: None,
    })
}

pub fn reboot_now() {
    let sysrq_reboot = || {
        let _ = fs::write("/proc/sysrq-trigger", b"s\n");
        let _ = fs::write("/proc/sysrq-trigger", b"u\n");
        let _ = fs::write("/proc/sysrq-trigger", b"b\n");
    };
    let can_exec_systemctl = File::open("/run/current-system/sw/bin/systemctl")
        .and_then(|mut f| {
            let mut b = [0u8; 1];
            f.read_exact(&mut b)
        })
        .is_ok();
    if can_exec_systemctl {
        if !Command::new("systemctl")
            .arg("reboot")
            .status()
            .is_ok_and(|s| s.success())
        {
            sysrq_reboot();
        }
    } else {
        sysrq_reboot();
    }
}

pub fn reboot_to_firmware_setup() {
    if Command::new("uxp-boot")
        .arg("prepare-firmware-setup")
        .status()
        .is_ok_and(|s| s.success())
    {
        let _ = Command::new("systemctl").arg("reboot").status();
    } else {
        let _ = Command::new("systemctl")
            .args(["reboot", "--firmware-setup"])
            .status();
    }
}

fn append_log(log_file: &mut File, line: &str) {
    let _ = writeln!(log_file, "{line}");
    let _ = log_file.flush();
}

/// Runs `uxp-boot seed-install` and passes on the progress it reports on stderr.
fn run_seed_install(
    cmd: &mut Command,
    log_file: &mut File,
    emit: &dyn Fn(InstallEvent),
) -> Result<(), String> {
    // Its warnings go to stdout. Straight into the log: a pipe that nobody reads until the end
    // fills up, and the installation then waits forever.
    let stdout = log_file
        .try_clone()
        .map_err(|e| format!("open the log for uxp-boot seed-install: {e}"))?;
    let mut child = cmd
        .stdout(stdout)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn uxp-boot seed-install: {e}"))?;

    let stderr = child.stderr.take().expect("stderr piped");
    let mut err_tail: Vec<String> = Vec::new();
    let reader = BufReader::new(stderr);
    let mut last_log_emit = Instant::now();
    for line in reader.lines().map_while(Result::ok) {
        if let Some(prog) = parse_progress_json_line(&line) {
            emit(InstallEvent::Hydrate(prog));
        } else if !line.trim().is_empty() {
            append_log(log_file, &line);
            err_tail.push(line.clone());
            if err_tail.len() > 12 {
                err_tail.remove(0);
            }
            if last_log_emit.elapsed() >= Duration::from_millis(200) {
                emit(InstallEvent::Log {
                    tag: "SEED",
                    msg: line,
                });
                last_log_emit = Instant::now();
            }
        }
    }

    let status = child
        .wait()
        .map_err(|e| format!("wait uxp-boot seed-install: {e}"))?;
    if !status.success() {
        return Err(format!(
            "uxp-boot seed-install failed (exit {}): {}",
            status.code().unwrap_or(-1),
            err_tail.join(" | ")
        ));
    }
    Ok(())
}

fn run_cmd_logged(
    prog: &str,
    args: &[&str],
    log_file: &mut File,
    tx: Option<&Sender<InstallEvent>>,
) -> Result<String, String> {
    let cmd_str = format!("{prog} {}", args.join(" "));
    append_log(log_file, &format!("$ {cmd_str}"));
    if let Some(tx) = tx {
        let _ = tx.send(InstallEvent::Log {
            tag: "RUN",
            msg: cmd_str.clone(),
        });
    }
    let out = Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| format!("failed to execute {prog}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !stdout.trim().is_empty() {
        append_log(log_file, stdout.trim_end());
    }
    if !stderr.trim().is_empty() {
        append_log(log_file, stderr.trim_end());
    }
    if !out.status.success() {
        let detail = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        return Err(format!(
            "{prog} exited with {}: {detail}",
            out.status.code().unwrap_or(-1)
        ));
    }
    Ok(format!("{stdout}\n{stderr}"))
}

pub fn parse_progress_json_line(line: &str) -> Option<HydrateProgress> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return None;
    }
    serde_json::from_str::<HydrateProgress>(trimmed).ok()
}

/// Run Steps 1–5 of the MinOS installation. Emits live `InstallEvent`s if `tx` is `Some`.
pub fn execute_install(
    cfg: &Config,
    disk: &str,
    keys: &mut TempKeyGuard,
    tx: Option<&Sender<InstallEvent>>,
) -> Result<String, String> {
    let mut log_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(INSTALL_LOG_PATH)
        .map_err(|e| format!("open {INSTALL_LOG_PATH}: {e}"))?;

    let emit = |ev: InstallEvent| {
        if let Some(tx) = tx {
            let _ = tx.send(ev);
        }
    };

    // -------------------------------------------------------------------------
    // Step 1: Partition target disk
    // -------------------------------------------------------------------------
    emit(InstallEvent::StepStarted {
        step: 1,
        title: format!("Partitioning {disk} (1 GiB ESP + LUKS2/XFS state)"),
    });
    run_cmd_logged("wipefs", &["-af", disk], &mut log_file, tx)?;
    run_cmd_logged("sgdisk", &["--zap-all", disk], &mut log_file, tx)?;
    run_cmd_logged(
        "parted",
        &[
            "-s",
            disk,
            "mklabel",
            "gpt",
            "mkpart",
            "MINOS-ESP",
            "fat32",
            "1MiB",
            "1025MiB",
            "set",
            "1",
            "esp",
            "on",
            "mkpart",
            "MINOS-STATE",
            "1025MiB",
            "100%",
        ],
        &mut log_file,
        tx,
    )?;
    let _ = Command::new("udevadm")
        .args(["settle", "--timeout=10"])
        .status();

    let (esp_part, state_part) = partition_paths(disk);
    for _ in 0..5 {
        if is_block_device(Path::new(&esp_part)) && is_block_device(Path::new(&state_part)) {
            break;
        }
        let _ = Command::new("partprobe").arg(disk).status();
        std::thread::sleep(Duration::from_secs(1));
    }
    run_cmd_logged(
        "mkfs.vfat",
        &["-F", "32", "-n", "MINOS-ESP", &esp_part],
        &mut log_file,
        tx,
    )?;
    emit(InstallEvent::StepDone {
        msg: format!("GPT layout created ({esp_part} + {state_part})"),
    });

    // -------------------------------------------------------------------------
    // Step 2: Format LUKS2 container + XFS (reflink=1)
    // -------------------------------------------------------------------------
    emit(InstallEvent::StepStarted {
        step: 2,
        title: format!("Formatting LUKS2 container + XFS (reflink=1) on {state_part}"),
    });
    emit(InstallEvent::StepSubProgress {
        label: "LUKS2 Argon2id key derivation...".into(),
        pct: 15,
    });
    let pass_str = keys.pass_file.to_string_lossy().to_string();
    let fb_str = keys.firstboot_file.to_string_lossy().to_string();

    run_cmd_logged(
        "cryptsetup",
        &[
            "luksFormat",
            "--type",
            "luks2",
            "--batch-mode",
            "--label",
            "MINOS-STATE",
            "--pbkdf",
            "argon2id",
            "--key-file",
            &pass_str,
            &state_part,
        ],
        &mut log_file,
        tx,
    )?;

    emit(InstallEvent::StepSubProgress {
        label: "Adding one-boot TPM2 transition keyslot...".into(),
        pct: 55,
    });
    let mut rnd = [0u8; 64];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut rnd))
        .map_err(|e| format!("read /dev/urandom: {e}"))?;
    let hex_key: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    fs::write(&keys.firstboot_file, hex_key.as_bytes())
        .map_err(|e| format!("write {}: {e}", keys.firstboot_file.display()))?;

    run_cmd_logged(
        "cryptsetup",
        &[
            "luksAddKey",
            "--batch-mode",
            "--key-file",
            &pass_str,
            &state_part,
            &fb_str,
        ],
        &mut log_file,
        tx,
    )?;
    run_cmd_logged(
        "cryptsetup",
        &["open", "--key-file", &pass_str, &state_part, LUKS_NAME],
        &mut log_file,
        tx,
    )?;
    keys.mounted = true;

    emit(InstallEvent::StepSubProgress {
        label: "mkfs.xfs (reflink=1) & mounting filesystems...".into(),
        pct: 82,
    });
    let mapper = format!("/dev/mapper/{LUKS_NAME}");
    run_cmd_logged(
        "mkfs.xfs",
        &["-f", "-m", "reflink=1", "-L", "MINOS-STATE", &mapper],
        &mut log_file,
        tx,
    )?;
    fs::create_dir_all(MOUNT_STATE).map_err(|e| format!("mkdir {MOUNT_STATE}: {e}"))?;
    fs::create_dir_all(MOUNT_ESP).map_err(|e| format!("mkdir {MOUNT_ESP}: {e}"))?;
    run_cmd_logged(
        "mount",
        &["-t", "xfs", "-o", "noatime", &mapper, MOUNT_STATE],
        &mut log_file,
        tx,
    )?;
    run_cmd_logged(
        "mount",
        &["-t", "vfat", "-o", "umask=0077", &esp_part, MOUNT_ESP],
        &mut log_file,
        tx,
    )?;
    emit(InstallEvent::StepDone {
        msg: "Encrypted LUKS2 + XFS state mounted".into(),
    });

    // -------------------------------------------------------------------------
    // Step 3: Generate on-device UEFI Secure Boot PK/KEK/db keys
    // -------------------------------------------------------------------------
    emit(InstallEvent::StepStarted {
        step: 3,
        title: "Generating unique on-device UEFI Secure Boot keys".into(),
    });
    for sub in ["EFI/BOOT", "EFI/systemd", "EFI/Linux", "loader"] {
        fs::create_dir_all(Path::new(MOUNT_ESP).join(sub))
            .map_err(|e| format!("mkdir {MOUNT_ESP}/{sub}: {e}"))?;
    }
    let efi_upper = cfg.efi_arch.to_uppercase();
    let repo_boot_efi = cfg
        .repo_dir
        .join("ukis")
        .join(format!("systemd-boot{}.efi", cfg.efi_arch));
    let boot_efi = if repo_boot_efi.is_file() {
        repo_boot_efi
    } else if let Some(ref fallback) = cfg.systemd_boot_efi {
        fallback.clone()
    } else {
        return Err(format!(
            "missing systemd-boot EFI binary at {}",
            repo_boot_efi.display()
        ));
    };

    let dst_boot = Path::new(MOUNT_ESP).join(format!("EFI/BOOT/BOOT{efi_upper}.EFI"));
    let dst_sd = Path::new(MOUNT_ESP).join(format!("EFI/systemd/systemd-boot{}.efi", cfg.efi_arch));
    fs::copy(&boot_efi, &dst_boot)
        .map_err(|e| format!("copy {} -> {}: {e}", boot_efi.display(), dst_boot.display()))?;
    fs::copy(&boot_efi, &dst_sd)
        .map_err(|e| format!("copy {} -> {}: {e}", boot_efi.display(), dst_sd.display()))?;

    if Path::new("/sys/firmware/efi/efivars").is_dir() {
        let _ = Command::new("bootctl")
            .args([
                &format!("--esp-path={MOUNT_ESP}"),
                "--no-variables",
                "install",
            ])
            .status();
        let _ = fs::copy(&boot_efi, &dst_boot);
        let _ = fs::copy(&boot_efi, &dst_sd);
        let loader_arg = format!("\\EFI\\systemd\\systemd-boot{}.efi", cfg.efi_arch);
        let _ = Command::new("efibootmgr")
            .args([
                "--create",
                "--disk",
                disk,
                "--part",
                "1",
                "--label",
                "MinOS",
                "--loader",
                &loader_arg,
            ])
            .output();
    }

    let sb_out = run_cmd_logged(
        "uxp-boot",
        &[
            "init-device-sb",
            "--state",
            MOUNT_STATE,
            "--esp",
            MOUNT_ESP,
            "--hostname",
            "minos",
            "--recovery-key-file",
            &pass_str,
        ],
        &mut log_file,
        tx,
    )?;
    let sb_posture = parse_sb_posture(&sb_out);
    emit(InstallEvent::StepDone {
        msg: if sb_posture.is_empty() {
            "Device PK/KEK/db generated".into()
        } else {
            format!("Device PK/KEK/db generated ({sb_posture})")
        },
    });

    // -------------------------------------------------------------------------
    // Step 4: Verify ML-DSA-65 release & hydrate Generation blobs (live progress!)
    // -------------------------------------------------------------------------
    emit(InstallEvent::StepStarted {
        step: 4,
        title: "Verifying OS Publisher ML-DSA-65 release & hydrating OS".into(),
    });
    let repo_str = cfg.repo_dir.to_string_lossy().to_string();
    let pubkey_str = cfg
        .repo_dir
        .join("publisher.pub")
        .to_string_lossy()
        .to_string();
    append_log(
        &mut log_file,
        &format!(
            "$ uxp-boot seed-install --repo {repo_str} --state {MOUNT_STATE} --esp {MOUNT_ESP} --pubkey {pubkey_str}"
        ),
    );
    emit(InstallEvent::Log {
        tag: "RUN",
        msg: format!("uxp-boot seed-install --repo {repo_str}"),
    });

    let mut seed = Command::new("uxp-boot");
    seed.args([
        "seed-install",
        "--repo",
        &repo_str,
        "--state",
        MOUNT_STATE,
        "--esp",
        MOUNT_ESP,
        "--pubkey",
        &pubkey_str,
    ])
    .env("UXP_BOOT_PROGRESS_JSON", "1");
    run_seed_install(&mut seed, &mut log_file, &emit)?;

    let fb_dst = Path::new(MOUNT_ESP).join("EFI/Linux/.firstboot-tpm2.key");
    fs::copy(&keys.firstboot_file, &fb_dst)
        .map_err(|e| format!("install {}: {e}", fb_dst.display()))?;
    let _ = fs::set_permissions(&fb_dst, fs::Permissions::from_mode(0o600));
    emit(InstallEvent::StepDone {
        msg: "Release verified, blobs hydrated, UKI & rescue UKI signed".into(),
    });

    // -------------------------------------------------------------------------
    // Step 5: Enroll Secure Boot keys into UEFI NVRAM & sync
    // -------------------------------------------------------------------------
    emit(InstallEvent::StepStarted {
        step: 5,
        title: "Enrolling Secure Boot keys into UEFI NVRAM & syncing".into(),
    });
    let sb_final = run_cmd_logged(
        "uxp-boot",
        &[
            "init-device-sb",
            "--state",
            MOUNT_STATE,
            "--esp",
            MOUNT_ESP,
            "--hostname",
            "minos",
            "--recovery-key-file",
            &pass_str,
            "--enroll-nvram",
        ],
        &mut log_file,
        tx,
    )?;
    let final_posture = parse_sb_posture(&sb_final);
    // Unmount and close the installed NVMe filesystems *before* prompting so the target disk is
    // 100% flushed and clean even if the user unplugs the USB stick or powers off immediately.
    run_cmd_logged("sync", &[], &mut log_file, tx)?;
    keys.cleanup_mounts();
    let _ = fs::remove_file(&keys.pass_file);
    let _ = fs::remove_file(&keys.firstboot_file);
    let _ = Command::new("sync").status();
    let _ = fs::write("/proc/sys/kernel/sysrq", b"1\n");
    emit(InstallEvent::StepDone {
        msg: "Secure Boot enrolled & target disk cleanly unmounted".into(),
    });
    emit(InstallEvent::Finished);
    Ok(final_posture)
}

fn parse_sb_posture(out: &str) -> String {
    for line in out.lines().rev() {
        if let Some(rest) = line.strip_prefix("secure_boot_posture=") {
            return rest.split_whitespace().next().unwrap_or("").to_string();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_warnings_do_not_stall_the_installation() {
        let path = std::env::temp_dir().join(format!("minos-installer-test-{}.log", std::process::id()));
        let mut log = OpenOptions::new().create(true).append(true).open(&path).unwrap();
        // More on stdout than a pipe holds, before the progress line.
        let script = r#"
            i=0; while [ $i -lt 4000 ]; do echo "WARN a file is missing, taking another one instead ($i)"; i=$((i+1)); done
            echo '{"phase":"hydrate","done_blobs":1,"total_blobs":1,"done_bytes":5,"total_bytes":5,"rate_bps":1}' >&2"#;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let progress = std::cell::Cell::new(0);
            let res = run_seed_install(Command::new("sh").args(["-c", script]), &mut log, &|ev| {
                if let InstallEvent::Hydrate(h) = ev {
                    progress.set(h.done_blobs);
                }
            });
            let _ = tx.send((res, progress.get()));
        });
        let got = rx.recv_timeout(Duration::from_secs(20)).expect("stalled");
        let logged = fs::read_to_string(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(got, (Ok(()), 1));
        assert!(logged.contains("(3999)"));
    }

    #[test]
    fn parses_lsblk_excluding_live_usb_and_removable() {
        let sample = r#"
NAME="/dev/sda" TRAN="usb" RM="1" TYPE="disk" SIZE="32G" MODEL="SanDisk Ultra"
NAME="/dev/nvme0n1" TRAN="nvme" RM="0" TYPE="disk" SIZE="953.9G" MODEL="Samsung PM9A1"
NAME="/dev/nvme1n1" TRAN="nvme" RM="0" TYPE="disk" SIZE="1.8T" MODEL="WD Black SN850X"
NAME="/dev/loop0" TRAN="" RM="0" TYPE="disk" SIZE="1G" MODEL=""
"#;
        let (cands, excl) = parse_lsblk_pairs(sample, Some("/dev/sda"));
        assert_eq!(cands.len(), 2);
        assert_eq!(cands[0].dev, "/dev/nvme0n1");
        assert_eq!(cands[1].dev, "/dev/nvme1n1");
        assert_eq!(excl.len(), 1);
        assert_eq!(excl[0].dev, "/dev/sda");
        assert_eq!(excl[0].excluded_reason.as_deref(), Some("Live USB"));
    }

    #[test]
    fn parses_progress_json_line() {
        let line = r#"{"phase":"hydrate","done_blobs":441,"total_blobs":648,"done_bytes":1342177280,"total_bytes":1975684956,"rate_bps":224395264}"#;
        let p = parse_progress_json_line(line).unwrap();
        assert_eq!(p.done_blobs, 441);
        assert_eq!(p.total_blobs, 648);
        assert_eq!(p.rate_bps, 224395264);
        assert!(parse_progress_json_line("normal log line").is_none());
    }

    #[test]
    fn partition_paths_handles_nvme_and_virtio() {
        assert_eq!(
            partition_paths("/dev/nvme0n1"),
            ("/dev/nvme0n1p1".into(), "/dev/nvme0n1p2".into())
        );
        assert_eq!(
            partition_paths("/dev/vdb"),
            ("/dev/vdb1".into(), "/dev/vdb2".into())
        );
    }
}

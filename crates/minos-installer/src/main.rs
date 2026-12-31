//! `minos-installer` — Frameless `tty1` TUI & non-interactive headless installer for MinOS.

mod qr;
mod sys;
mod term;
mod touch;
mod ui;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use sys::{Config, TempKeyGuard};
use ui::TuiOutcome;

const HELP_TEXT: &str = "\
minos-install — Aeon-style zero-setup MinOS physical appliance installer

USAGE:
  minos-install [OPTIONS] [TARGET_DISK]

When invoked with no TARGET_DISK (as `minos-tik` does automatically on tty1), auto-detects
internal non-USB storage, sets up TPM2 zero-setup encryption, generates hardware-local
Secure Boot keys on-device, verifies & locally PE-signs Generation 1, and prepares
graphical first-boot onboarding.

OPTIONS:
  --disk <DEV>             Explicit target block device (e.g. /dev/nvme0n1)
  --repo <DIR>             Bundled signed release repository (default: /etc/minos-installer/repo)
  --reboot                 Offer to reboot at completion
  --yes, -y                Non-interactive mode (wipes target disk without confirmation prompt)
  -h, --help               Show this help message

MinOS needs a TPM 2.0, and firmware in Secure Boot Setup Mode. There is no way around either.
";

fn parse_args(args: &[String]) -> Result<Option<Config>, String> {
    let mut cfg = Config {
        disk: None,
        repo_dir: PathBuf::from("/etc/minos-installer/repo"),
        auto_reboot: false,
        assume_yes: false,
        efi_arch: env::var("MINOS_EFI_ARCH").unwrap_or_else(|_| "x64".to_string()),
        system: env::var("MINOS_SYSTEM").unwrap_or_else(|_| "x86_64-linux".to_string()),
        systemd_boot_efi: env::var_os("MINOS_SYSTEMD_BOOT_EFI").map(PathBuf::from),
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--disk" => {
                i += 1;
                cfg.disk = Some(
                    args.get(i)
                        .ok_or_else(|| "--disk requires an argument".to_string())?
                        .clone(),
                );
            }
            "--repo" => {
                i += 1;
                cfg.repo_dir = PathBuf::from(
                    args.get(i)
                        .ok_or_else(|| "--repo requires an argument".to_string())?,
                );
            }
            "--efi-arch" => {
                i += 1;
                cfg.efi_arch = args
                    .get(i)
                    .ok_or_else(|| "--efi-arch requires an argument".to_string())?
                    .clone();
            }
            "--system" => {
                i += 1;
                cfg.system = args
                    .get(i)
                    .ok_or_else(|| "--system requires an argument".to_string())?
                    .clone();
            }
            "--systemd-boot-efi" => {
                i += 1;
                cfg.systemd_boot_efi = Some(PathBuf::from(
                    args.get(i)
                        .ok_or_else(|| "--systemd-boot-efi requires an argument".to_string())?,
                ));
            }
            "--reboot" => cfg.auto_reboot = true,
            "--yes" | "-y" => cfg.assume_yes = true,
            "-h" | "--help" => {
                print!("{HELP_TEXT}");
                return Ok(None);
            }
            other if other.starts_with('-') => {
                return Err(format!("Unknown option: {other}"));
            }
            positional => {
                cfg.disk = Some(positional.to_string());
            }
        }
        i += 1;
    }

    Ok(Some(cfg))
}

fn run_headless(cfg: &Config) -> Result<(), String> {
    let preflight = sys::check_preflight();
    if !preflight.ok {
        return Err(preflight.error_message);
    }

    if !cfg.repo_dir.join("publisher.pub").is_file() {
        return Err(format!(
            "Error: missing OS Release Publisher key {}/publisher.pub.",
            cfg.repo_dir.display()
        ));
    }

    let disk = if let Some(ref d) = cfg.disk {
        if !sys::is_block_device(Path::new(d)) {
            return Err(format!("Error: {d} is not a block device."));
        }
        d.clone()
    } else {
        let (cands, _) = sys::discover_disks();
        match cands.len() {
            0 => return Err("No target internal disk detected.".into()),
            1 => cands[0].dev.clone(),
            _ => {
                let list: Vec<&str> = cands.iter().map(|d| d.dev.as_str()).collect();
                return Err(format!(
                    "Multiple internal disks detected ({}); pass --disk <DEV> with --yes.",
                    list.join(" ")
                ));
            }
        }
    };

    let generation = sys::read_bundled_generation(&cfg.repo_dir, &cfg.system);
    let mut keys = TempKeyGuard::new()?;
    let recovery_key = sys::generate_recovery_key(&keys.pass_file)?;

    println!("MinOS Zero-Setup Appliance Installer · Generation {generation}");
    println!("Target Disk  : {disk}");
    println!("Recovery Key : {recovery_key}");

    term::set_signals_locked(true);
    let res = sys::execute_install(cfg, &disk, &mut keys, None);
    term::set_signals_locked(false);
    res?;

    println!("[OK] MinOS Generation {generation} deployed to {disk}!");
    println!("LUKS2 Recovery Key: {recovery_key}");
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let cfg = match parse_args(&args) {
        Ok(Some(c)) => c,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            eprintln!("{HELP_TEXT}");
            return ExitCode::from(2);
        }
    };

    if unsafe { libc::geteuid() } != 0 {
        eprintln!("minos-install must run as root.");
        return ExitCode::FAILURE;
    }

    let use_tui = !cfg.assume_yes && term::is_interactive_tty();
    if use_tui {
        match ui::run_tui(cfg) {
            Ok(TuiOutcome::Reboot) => {
                sys::reboot_now();
                ExitCode::SUCCESS
            }
            Ok(TuiOutcome::RebootFirmware) => {
                sys::reboot_to_firmware_setup();
                ExitCode::SUCCESS
            }
            Ok(TuiOutcome::DropToShell) => {
                println!("Dropped to root shell. Run 'minos-tik' to launch the installer again.");
                ExitCode::SUCCESS
            }
            Ok(TuiOutcome::Failed) => {
                eprintln!(
                    "Installer failed. Inspect {} for details.",
                    sys::INSTALL_LOG_PATH
                );
                ExitCode::FAILURE
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        }
    } else {
        match run_headless(&cfg) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_flags_and_positional_disk() {
        let args: Vec<String> = ["--yes", "--repo", "/run/repo/g1", "/dev/vdb"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let cfg = parse_args(&args).unwrap().unwrap();
        assert!(cfg.assume_yes);
        assert_eq!(cfg.repo_dir, PathBuf::from("/run/repo/g1"));
        assert_eq!(cfg.disk.as_deref(), Some("/dev/vdb"));
    }
}

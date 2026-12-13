//! CLI entrypoint for `uxp-boot` and `@uxp-casd`.

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};
use uxp_boot::BootError;
use uxp_boot::bless::{BlessOptions, bless_generation};
use uxp_boot::cmdline::{DEFAULT_STATE_DIR, PROC_CMDLINE_PATH, parse_cmdline_file};
use uxp_boot::initrd::{
    DEFAULT_RUN_DIR, DEFAULT_SYSROOT, InitrdMountOptions, execute_initrd_mount, run_casd,
    should_run_as_casd,
};
use uxp_boot::release::{SignedRelease, load_public_keys};
use uxp_boot::stage::{StageUpdateOptions, stage_update};

const HELP_TEXT: &str = "\
uxp-boot — MinOS boot verification, atomic update staging, and store mounting

USAGE:
  uxp-boot <COMMAND> [OPTIONS]
  @uxp-casd [OPTIONS]

COMMANDS:
  initrd-mount    Verify booted generation, start store cache daemon, and mount /sysroot
  stage-update    Verify release signature, checkpoint state, and stage next boot image
  bless           Mark the running generation permanent and clean up older snapshots
  verify-release  Verify a signed release manifest against trusted publisher keys
  --casd          Run as the verified local store cache daemon

OPTIONS (common):
  --state <DIR>     Persistent state root (default: /mnt/state)
  --esp <DIR>       EFI System Partition mount point (default: /boot)
  --pubkey <FILE>   Trusted publisher public key file (repeatable)
  -h, --help        Show this help message
";

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let args: Vec<String> = env::args().collect();
    if should_run_as_casd(&args) {
        return match run_casd(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("uxp-casd error: {e}");
                ExitCode::FAILURE
            }
        };
    }

    match run_cli(&args[1..]) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("uxp-boot error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_cli(args: &[String]) -> Result<(), BootError> {
    let Some(sub) = args.first().map(String::as_str) else {
        print!("{HELP_TEXT}");
        return Ok(());
    };

    match sub {
        "-h" | "--help" | "help" => {
            print!("{HELP_TEXT}");
            Ok(())
        }
        "initrd-mount" => cmd_initrd_mount(&args[1..]),
        "stage-update" => cmd_stage_update(&args[1..]),
        "bless" => cmd_bless(&args[1..]),
        "verify-release" => cmd_verify_release(&args[1..]),
        other => Err(BootError::Cmdline(format!(
            "unknown command {other:?} (run `uxp-boot --help`)"
        ))),
    }
}

fn next_arg<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, BootError> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| BootError::Cmdline(format!("{flag} requires an argument")))
}

fn cmd_initrd_mount(args: &[String]) -> Result<(), BootError> {
    let mut opts = InitrdMountOptions {
        now: now_unix(),
        ..Default::default()
    };
    let mut pubkey_paths = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--cmdline" => opts.cmdline_path = PathBuf::from(next_arg(args, &mut i, "--cmdline")?),
            "--sysroot" => opts.sysroot = PathBuf::from(next_arg(args, &mut i, "--sysroot")?),
            "--run-dir" => opts.run_dir = PathBuf::from(next_arg(args, &mut i, "--run-dir")?),
            "--release" => {
                opts.release_path = Some(PathBuf::from(next_arg(args, &mut i, "--release")?))
            }
            "--pubkey" => pubkey_paths.push(PathBuf::from(next_arg(args, &mut i, "--pubkey")?)),
            "--dry-run" => opts.dry_run = true,
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot initrd-mount [--cmdline PATH] [--sysroot DIR] [--run-dir DIR] [--release FILE] [--pubkey FILE]... [--dry-run]"
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown initrd-mount flag {other:?}"
                )));
            }
        }
        i += 1;
    }
    opts.trusted_keys = load_public_keys(&pubkey_paths)?;
    let plan = execute_initrd_mount(&opts)?;
    tracing::info!(
        generation = plan.generation,
        root_cid = %plan.root_cid,
        sysroot = %plan.sysroot.display(),
        "prepared MinOS store mount"
    );
    if opts.dry_run {
        println!(
            "generation={} cid={} overlay={} arg0={}",
            plan.generation, plan.root_cid, plan.overlay_options, plan.casd_arg0
        );
    }
    Ok(())
}

fn cmd_stage_update(args: &[String]) -> Result<(), BootError> {
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut esp_dir = PathBuf::from("/boot");
    let mut release_path: Option<PathBuf> = None;
    let mut uki_path: Option<PathBuf> = None;
    let mut pubkey_paths = Vec::new();
    let mut current_generation: Option<u64> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "--esp" => esp_dir = PathBuf::from(next_arg(args, &mut i, "--esp")?),
            "--release" => release_path = Some(PathBuf::from(next_arg(args, &mut i, "--release")?)),
            "--uki" => uki_path = Some(PathBuf::from(next_arg(args, &mut i, "--uki")?)),
            "--pubkey" => pubkey_paths.push(PathBuf::from(next_arg(args, &mut i, "--pubkey")?)),
            "--current-gen" => {
                let raw = next_arg(args, &mut i, "--current-gen")?;
                current_generation = Some(
                    raw.parse::<u64>()
                        .map_err(|_| BootError::Cmdline("invalid --current-gen".into()))?,
                );
            }
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot stage-update --release FILE --uki FILE --pubkey FILE... [--state DIR] [--esp DIR] [--current-gen N]"
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown stage-update flag {other:?}"
                )));
            }
        }
        i += 1;
    }

    let release_path =
        release_path.ok_or_else(|| BootError::Cmdline("--release is required".into()))?;
    let uki_path = uki_path.ok_or_else(|| BootError::Cmdline("--uki is required".into()))?;
    let release = SignedRelease::load_from_file(&release_path)?;
    let uki_bytes = std::fs::read(&uki_path).map_err(|e| BootError::io(&uki_path, e))?;
    let trusted_keys = load_public_keys(&pubkey_paths)?;

    let res = stage_update(&StageUpdateOptions {
        state_dir,
        esp_dir,
        release,
        uki_bytes,
        trusted_keys,
        current_generation,
        now: now_unix(),
    })?;

    println!(
        "staged generation={} uki={} watermark={}",
        res.staged_generation,
        res.uki_dest_path.display(),
        res.watermark
    );
    Ok(())
}

fn cmd_bless(args: &[String]) -> Result<(), BootError> {
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut esp_dir = PathBuf::from("/boot");
    let mut cmdline_path = PathBuf::from(PROC_CMDLINE_PATH);
    let mut generation: Option<u64> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "--esp" => esp_dir = PathBuf::from(next_arg(args, &mut i, "--esp")?),
            "--cmdline" => cmdline_path = PathBuf::from(next_arg(args, &mut i, "--cmdline")?),
            "--gen" => {
                let raw = next_arg(args, &mut i, "--gen")?;
                generation = Some(
                    raw.parse::<u64>()
                        .map_err(|_| BootError::Cmdline("invalid --gen".into()))?,
                );
            }
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot bless [--gen N] [--cmdline PATH] [--state DIR] [--esp DIR]"
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!("unknown bless flag {other:?}")));
            }
        }
        i += 1;
    }

    let gen_id = match generation {
        Some(g) => g,
        None => {
            let cmd = parse_cmdline_file(&cmdline_path)?;
            state_dir = cmd.state_dir;
            cmd.generation
        }
    };

    let res = bless_generation(&BlessOptions {
        state_dir,
        esp_dir,
        generation: gen_id,
    })?;

    println!(
        "blessed generation={} uki={} unpinned={:?}",
        res.blessed_generation,
        res.blessed_uki.display(),
        res.unpinned_generations
    );
    Ok(())
}

fn cmd_verify_release(args: &[String]) -> Result<(), BootError> {
    let mut release_path: Option<PathBuf> = None;
    let mut pubkey_paths = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--release" => release_path = Some(PathBuf::from(next_arg(args, &mut i, "--release")?)),
            "--pubkey" => pubkey_paths.push(PathBuf::from(next_arg(args, &mut i, "--pubkey")?)),
            "-h" | "--help" => {
                println!("Usage: uxp-boot verify-release --release FILE --pubkey FILE...");
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown verify-release flag {other:?}"
                )));
            }
        }
        i += 1;
    }

    let release_path =
        release_path.ok_or_else(|| BootError::Cmdline("--release is required".into()))?;
    let release = SignedRelease::load_from_file(&release_path)?;
    let keys = load_public_keys(&pubkey_paths)?;
    release.verify_against_keys(&keys)?;
    println!("verified generation={}", release.statement.generation);
    Ok(())
}

#[allow(dead_code)]
fn _defaults_check() {
    let _ = (DEFAULT_SYSROOT, DEFAULT_RUN_DIR);
}

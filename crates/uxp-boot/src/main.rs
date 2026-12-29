//! CLI entrypoint for `uxp-boot` and `@uxp-casd`.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};
use uxp_boot::bless::{BlessOptions, bless_generation};
use uxp_boot::cmdline::{DEFAULT_STATE_DIR, PROC_CMDLINE_PATH, parse_cmdline_file};
use uxp_boot::erofs::{ErofsOptions, build_erofs_from_store_paths};
use uxp_boot::firstboot::run_firstboot_setupd;
use uxp_boot::initrd::{
    CasStore, InitrdMountOptions, execute_initrd_mount, run_casd, should_run_as_casd,
};
use uxp_boot::install::{SeedInstallOptions, default_install_arch, seed_initial_install};
use uxp_boot::release::{SignedRelease, load_public_keys};
use uxp_boot::repo::{
    DEFAULT_CHANNEL, PublishOptions, PullUpdateOptions, check_for_updates, current_arch,
    gc_unpinned_store_objects, generate_publisher_keypair, load_publisher_seed, publish_release,
    pull_and_stage_update,
};
use uxp_boot::secure_boot::{
    HardwareVaultRecord, cap_tpm2_pcr, ensure_device_secure_boot_keys,
    escrow_hardware_vault_to_uxp_fabric, generate_luks_recovery_key, load_hardware_vault,
    provision_esp_secure_boot, save_hardware_vault,
};
use uxp_boot::repositories::{self, Provides, Repositories};
use uxp_boot::stage::{StageUpdateOptions, stage_update};
use uxp_boot::tpm_seal::{
    EfiVars, SealFailure, SealOptions, SkipReason, SystemLuks, TransitionKey, check_platform,
    request_firmware_setup_on_next_boot, run_tpm2_seal,
};
use uxp_boot::{BootError, atomic_write_bytes, atomic_write_private_bytes, encode_hex};

const HELP_TEXT: &str = "\
uxp-boot — MinOS boot verification, hybrid OTA update client/publisher, and store mounting

USAGE:
  uxp-boot <COMMAND> [OPTIONS]
  @uxp-casd [OPTIONS]

BOOT & LIFECYCLE COMMANDS:
  initrd-mount      Verify booted generation, start @uxp-casd FUSE daemon, and mount /sysroot
  bless             Mark the running generation permanent and GC retired snapshots & blobs
  seed-install      Seed a freshly partitioned ESP + XFS state disk from a Gen 1 release repo
  init-device-sb    Generate on-device Secure Boot keys, sign ESP loader, and record hardware vault
  gen-recovery-key  Generate a high-entropy 8x8-char LUKS2 recovery key for TPM2 zero-setup install
  escrow-secrets    Escrow local hardware-vault.json (LUKS2 recovery + SB keys) to personal UXP fabric
  firstboot-setupd  Run one-time graphical first-boot systemd-homed account provisioning socket
  tpm2-seal         Seal the state volume to TPM2 PCR 7 and retire the first-boot key
  check-platform    Fail unless there is a TPM 2.0 and Secure Boot is on
  prepare-firmware-setup  Set UEFI OsIndications so the next reboot enters UEFI Firmware Settings
  cap-tpm2-pcr      Extend a TPM2 PCR with a rescue-mode cap digest (blocks PCR-sealed unlock)
  gc                Garbage-collect unpinned CAS blobs and EROFS images
  machine-config    Restore or sync per-machine /etc config (hostname, localtime, locale, keymap)
  kargs             Manage locally PE-signed .addon.efi kernel parameters (list/append/remove/clear/sync)
  ext               Manage publisher-signed EROFS system extensions (publish/info/enable/disable/list/status/activate)
  repo              Manage where the system and extensions come from (list/add/remove/create)

HYBRID OTA UPDATE COMMANDS:
  check-update    Query LAN UXP peers (/uxp/dev/*/fs/os) and HTTPS channels for updates
  pull-update     Delta-fetch verified blobs/EROFS/UKI and atomically stage next boot image
  stage-update    Verify local release + UKI files, checkpoint /persist, and stage onto ESP
  verify-release  Verify a signed release manifest against trusted ML-DSA-65 publisher keys

RELEASE PUBLISHER COMMANDS:
  keygen          Generate an offline ML-DSA-65 publisher seed and public key
  build-erofs     Build a deterministic composefs EROFS image + CAS blobs from store paths
  publish         Publish a NixOS closure + UKI into a static content-addressed update repo

OPTIONS (common):
  --state <DIR>     Persistent state root (default: /mnt/state)
  --esp <DIR>       EFI System Partition mount point (default: /boot)
  --pubkey <FILE>   Trusted ML-DSA-65 publisher public key file (repeatable)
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
        "keygen" => cmd_keygen(&args[1..]),
        "build-erofs" => cmd_build_erofs(&args[1..]),
        "publish" => cmd_publish(&args[1..]),
        "check-update" => cmd_check_update(&args[1..]),
        "pull-update" => cmd_pull_update(&args[1..]),
        "seed-install" => cmd_seed_install(&args[1..]),
        "init-device-sb" => cmd_init_device_sb(&args[1..]),
        "gen-recovery-key" => cmd_gen_recovery_key(&args[1..]),
        "escrow-secrets" => cmd_escrow_secrets(&args[1..]),
        "firstboot-setupd" => cmd_firstboot_setupd(&args[1..]),
        "cap-tpm2-pcr" => cmd_cap_tpm2_pcr(&args[1..]),
        "tpm2-seal" => cmd_tpm2_seal(&args[1..]),
        "check-platform" => cmd_check_platform(&args[1..]),
        "prepare-firmware-setup" => cmd_prepare_firmware_setup(&args[1..]),
        "gc" => cmd_gc(&args[1..]),
        "machine-config" => cmd_machine_config(&args[1..]),
        "kargs" => cmd_kargs(&args[1..]),
        "ext" => cmd_ext(&args[1..]),
        "repo" => cmd_repo(&args[1..]),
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

fn read_store_paths_file(path: &PathBuf) -> Result<Vec<PathBuf>, BootError> {
    let raw = fs::read_to_string(path).map_err(|e| BootError::io(path, e))?;
    Ok(raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect())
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
            "--repositories" => {
                opts.repositories = PathBuf::from(next_arg(args, &mut i, "--repositories")?)
            }
            "--upstream" => opts
                .upstreams
                .push(next_arg(args, &mut i, "--upstream")?.to_string()),
            "--dry-run" => opts.dry_run = true,
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot initrd-mount [--cmdline PATH] [--sysroot DIR] [--run-dir DIR] [--release FILE] [--pubkey FILE]... [--repositories FILE] [--upstream SRC]... [--dry-run]"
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
            "--release" => {
                release_path = Some(PathBuf::from(next_arg(args, &mut i, "--release")?))
            }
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
    let uki_bytes = fs::read(&uki_path).map_err(|e| BootError::io(&uki_path, e))?;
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
    let mut state_dir: Option<PathBuf> = None;
    let mut esp_dir = PathBuf::from("/boot");
    let mut cmdline_path = PathBuf::from(PROC_CMDLINE_PATH);
    let mut generation: Option<u64> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = Some(PathBuf::from(next_arg(args, &mut i, "--state")?)),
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

    let (gen_id, resolved_state_dir) = match generation {
        Some(g) => (
            g,
            state_dir.unwrap_or_else(|| PathBuf::from(DEFAULT_STATE_DIR)),
        ),
        None => {
            let cmd = parse_cmdline_file(&cmdline_path)?;
            (cmd.generation, state_dir.unwrap_or(cmd.state_dir))
        }
    };

    let res = bless_generation(&BlessOptions {
        state_dir: resolved_state_dir,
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
            "--release" => {
                release_path = Some(PathBuf::from(next_arg(args, &mut i, "--release")?))
            }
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

fn cmd_keygen(args: &[String]) -> Result<(), BootError> {
    let mut out_dir: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => out_dir = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "-h" | "--help" => {
                println!("Usage: uxp-boot keygen --out DIR");
                return Ok(());
            }
            other => return Err(BootError::Cmdline(format!("unknown keygen flag {other:?}"))),
        }
        i += 1;
    }
    let out_dir = out_dir.ok_or_else(|| BootError::Cmdline("--out is required".into()))?;
    let (seed_path, pub_path) = generate_publisher_keypair(&out_dir)?;
    println!(
        "generated ML-DSA-65 publisher keypair:\n  seed={}\n  pubkey={}",
        seed_path.display(),
        pub_path.display()
    );
    Ok(())
}

fn cmd_build_erofs(args: &[String]) -> Result<(), BootError> {
    let mut store_root = PathBuf::from("/nix/store");
    let mut paths_file: Option<PathBuf> = None;
    let mut store_paths: Vec<PathBuf> = Vec::new();
    let mut blobs_dir: Option<PathBuf> = None;
    let mut out_erofs: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--store-root" => {
                store_root = PathBuf::from(next_arg(args, &mut i, "--store-root")?)
            }
            "--paths-file" => {
                paths_file = Some(PathBuf::from(next_arg(args, &mut i, "--paths-file")?))
            }
            "--path" => store_paths.push(PathBuf::from(next_arg(args, &mut i, "--path")?)),
            "--blobs" => blobs_dir = Some(PathBuf::from(next_arg(args, &mut i, "--blobs")?)),
            "--out" => out_erofs = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot build-erofs (--paths-file FILE | --path PATH...) --blobs DIR --out FILE.erofs [--store-root /nix/store]"
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown build-erofs flag {other:?}"
                )));
            }
        }
        i += 1;
    }

    if let Some(pf) = paths_file {
        store_paths.extend(read_store_paths_file(&pf)?);
    }
    if store_paths.is_empty() {
        return Err(BootError::Cmdline(
            "provide at least one store path via --paths-file or --path".into(),
        ));
    }
    let blobs_dir = blobs_dir.ok_or_else(|| BootError::Cmdline("--blobs is required".into()))?;
    let out_erofs = out_erofs.ok_or_else(|| BootError::Cmdline("--out is required".into()))?;

    let cas = CasStore::new(blobs_dir);
    let built =
        build_erofs_from_store_paths(&store_root, &store_paths, &cas, &ErofsOptions::default())?;
    atomic_write_bytes(&out_erofs, &built.erofs_bytes)?;
    println!("{}", encode_hex(&built.root_cid));
    Ok(())
}

fn cmd_publish(args: &[String]) -> Result<(), BootError> {
    let mut repo_dir: Option<PathBuf> = None;
    let mut store_root = PathBuf::from("/nix/store");
    let mut paths_file: Option<PathBuf> = None;
    let mut store_paths: Vec<PathBuf> = Vec::new();
    let mut uki_path: Option<PathBuf> = None;
    let mut rescue_uki_path: Option<PathBuf> = None;
    let mut generation: Option<u64> = None;
    let mut channel = DEFAULT_CHANNEL.to_string();
    let mut arch = current_arch().to_string();
    let mut seed_path: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--repo" => repo_dir = Some(PathBuf::from(next_arg(args, &mut i, "--repo")?)),
            "--store-root" => {
                store_root = PathBuf::from(next_arg(args, &mut i, "--store-root")?)
            }
            "--paths-file" => {
                paths_file = Some(PathBuf::from(next_arg(args, &mut i, "--paths-file")?))
            }
            "--path" => store_paths.push(PathBuf::from(next_arg(args, &mut i, "--path")?)),
            "--uki" => uki_path = Some(PathBuf::from(next_arg(args, &mut i, "--uki")?)),
            "--rescue-uki" => {
                rescue_uki_path = Some(PathBuf::from(next_arg(args, &mut i, "--rescue-uki")?))
            }
            "--gen" => {
                generation = Some(
                    next_arg(args, &mut i, "--gen")?
                        .parse::<u64>()
                        .map_err(|_| BootError::Cmdline("invalid --gen".into()))?,
                );
            }
            "--channel" => channel = next_arg(args, &mut i, "--channel")?.to_string(),
            "--arch" => arch = next_arg(args, &mut i, "--arch")?.to_string(),
            "--seed" => seed_path = Some(PathBuf::from(next_arg(args, &mut i, "--seed")?)),
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot publish --repo DIR (--paths-file FILE | --path PATH...) --uki FILE --gen N --seed FILE [--rescue-uki FILE] [--channel stable] [--arch x86_64-linux] [--store-root /nix/store]"
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown publish flag {other:?}"
                )));
            }
        }
        i += 1;
    }

    if let Some(pf) = paths_file {
        store_paths.extend(read_store_paths_file(&pf)?);
    }
    let repo_dir = repo_dir.ok_or_else(|| BootError::Cmdline("--repo is required".into()))?;
    let uki_path = uki_path.ok_or_else(|| BootError::Cmdline("--uki is required".into()))?;
    let generation = generation.ok_or_else(|| BootError::Cmdline("--gen is required".into()))?;
    let seed_path = seed_path.ok_or_else(|| BootError::Cmdline("--seed is required".into()))?;
    if store_paths.is_empty() {
        return Err(BootError::Cmdline(
            "provide store closure paths via --paths-file or --path".into(),
        ));
    }

    let publisher_seed = load_publisher_seed(&seed_path)?;
    let res = publish_release(&PublishOptions {
        repo_dir,
        store_root,
        store_paths,
        uki_path,
        rescue_uki_path,
        generation,
        channel,
        arch,
        publisher_seed,
        timestamp: now_unix(),
    })?;

    println!(
        "published generation={} cid={} uki_hash={} blobs={} erofs_bytes={} channel={}",
        res.generation,
        res.root_cid_hex,
        res.uki_hash_hex,
        res.blob_count,
        res.erofs_size,
        res.channel_path.display()
    );
    Ok(())
}

fn cmd_check_update(args: &[String]) -> Result<(), BootError> {
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut uxp_root: Option<PathBuf> = Some(PathBuf::from("/uxp"));
    let mut sources: Vec<String> = Vec::new();
    let mut channel = DEFAULT_CHANNEL.to_string();
    let mut arch = current_arch().to_string();
    let mut pubkey_paths: Vec<PathBuf> = Vec::new();
    let mut image_list: Option<PathBuf> = None;
    let mut json_out = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "--uxp-root" => {
                let raw = next_arg(args, &mut i, "--uxp-root")?;
                uxp_root = if raw.is_empty() || raw == "none" {
                    None
                } else {
                    Some(PathBuf::from(raw))
                };
            }
            "--source" => sources.push(next_arg(args, &mut i, "--source")?.to_string()),
            "--channel" => channel = next_arg(args, &mut i, "--channel")?.to_string(),
            "--arch" => arch = next_arg(args, &mut i, "--arch")?.to_string(),
            "--pubkey" => pubkey_paths.push(PathBuf::from(next_arg(args, &mut i, "--pubkey")?)),
            "--json" => json_out = true,
            "--repositories" => {
                image_list = Some(PathBuf::from(next_arg(args, &mut i, "--repositories")?))
            }
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot check-update [--repositories FILE] [--pubkey FILE]... [--source URL_OR_DIR]... [--uxp-root /uxp] [--channel stable] [--arch ARCH] [--state DIR] [--json]"
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown check-update flag {other:?}"
                )));
            }
        }
        i += 1;
    }

    let mut trusted_keys = load_public_keys(&pubkey_paths)?;
    if let Some(list) = image_list {
        let known = Repositories::load(&list, &state_dir.join("persist/current"))?;
        trusted_keys.extend(known.keys_for(Provides::System));
        let (fabric, listed) = known.system_sources(uxp_root.as_deref());
        uxp_root = fabric;
        sources.extend(listed);
    }
    let found = check_for_updates(
        &state_dir,
        uxp_root.as_deref(),
        &sources,
        &channel,
        &arch,
        &trusted_keys,
        now_unix(),
    )?;

    if let Some(d) = found {
        if json_out {
            println!(
                "{}",
                serde_json::json!({
                    "update_available": d.is_newer,
                    "remote_generation": d.head.latest_generation,
                    "current_watermark": d.current_watermark,
                    "blessed_generation": d.blessed_generation,
                    "staged_generation": d.staged_generation,
                    "source": d.source,
                })
            );
        } else {
            let blessed = d
                .blessed_generation
                .map(|g| g.to_string())
                .unwrap_or_else(|| "none".into());
            let staged = d
                .staged_generation
                .map(|g| g.to_string())
                .unwrap_or_else(|| "none".into());
            println!(
                "update_available={} remote_gen={} current_watermark={} blessed_gen={} staged_gen={} source={}",
                d.is_newer,
                d.head.latest_generation,
                d.current_watermark,
                blessed,
                staged,
                d.source
            );
        }
    } else if json_out {
        println!("{}", serde_json::json!({ "update_available": false }));
    } else {
        println!("update_available=false");
    }
    Ok(())
}

fn cmd_pull_update(args: &[String]) -> Result<(), BootError> {
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut esp_dir = PathBuf::from("/boot");
    let mut uxp_root: Option<PathBuf> = Some(PathBuf::from("/uxp"));
    let mut sources: Vec<String> = Vec::new();
    let mut channel = DEFAULT_CHANNEL.to_string();
    let mut arch = current_arch().to_string();
    let mut pubkey_paths: Vec<PathBuf> = Vec::new();
    let mut image_list: Option<PathBuf> = None;
    let mut current_generation: Option<u64> = None;
    let mut hydrate_all_blobs = true;
    let mut verify_cached_blobs = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "--esp" => esp_dir = PathBuf::from(next_arg(args, &mut i, "--esp")?),
            "--uxp-root" => {
                let raw = next_arg(args, &mut i, "--uxp-root")?;
                uxp_root = if raw.is_empty() || raw == "none" {
                    None
                } else {
                    Some(PathBuf::from(raw))
                };
            }
            "--source" => sources.push(next_arg(args, &mut i, "--source")?.to_string()),
            "--channel" => channel = next_arg(args, &mut i, "--channel")?.to_string(),
            "--arch" => arch = next_arg(args, &mut i, "--arch")?.to_string(),
            "--pubkey" => pubkey_paths.push(PathBuf::from(next_arg(args, &mut i, "--pubkey")?)),
            "--current-gen" => {
                current_generation = Some(
                    next_arg(args, &mut i, "--current-gen")?
                        .parse::<u64>()
                        .map_err(|_| BootError::Cmdline("invalid --current-gen".into()))?,
                );
            }
            "--lazy-blobs" => hydrate_all_blobs = false,
            "--verify-cache" => verify_cached_blobs = true,
            "--repositories" => {
                image_list = Some(PathBuf::from(next_arg(args, &mut i, "--repositories")?))
            }
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot pull-update [--repositories FILE] [--pubkey FILE]... [--source URL_OR_DIR]... [--uxp-root /uxp] [--channel stable] [--arch ARCH] [--state DIR] [--esp DIR] [--lazy-blobs] [--verify-cache]"
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown pull-update flag {other:?}"
                )));
            }
        }
        i += 1;
    }

    let mut trusted_keys = load_public_keys(&pubkey_paths)?;
    if let Some(list) = image_list {
        let known = Repositories::load(&list, &state_dir.join("persist/current"))?;
        trusted_keys.extend(known.keys_for(Provides::System));
        let (fabric, listed) = known.system_sources(uxp_root.as_deref());
        uxp_root = fabric;
        sources.extend(listed);
    }
    let res = pull_and_stage_update(&PullUpdateOptions {
        state_dir,
        esp_dir,
        uxp_root,
        sources,
        channel,
        arch,
        trusted_keys,
        current_generation,
        hydrate_all_blobs,
        verify_cached_blobs,
        now: now_unix(),
    })?;

    match res.staged {
        Some(staged) => println!(
            "staged generation={} uki={} source={} fetched_blobs={} reused_blobs={} fetched_bytes={}",
            staged.staged_generation,
            staged.uki_dest_path.display(),
            res.source_used,
            res.delta_blobs_fetched,
            res.reused_blobs,
            res.delta_bytes_fetched
        ),
        None => println!(
            "up-to-date generation={} source={}",
            res.checked_generation, res.source_used
        ),
    }
    Ok(())
}

fn cmd_seed_install(args: &[String]) -> Result<(), BootError> {
    let mut repo_dir: Option<PathBuf> = None;
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut esp_dir = PathBuf::from("/boot");
    let mut channel = DEFAULT_CHANNEL.to_string();
    let mut arch = default_install_arch();
    let mut pubkey_paths: Vec<PathBuf> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--repo" => repo_dir = Some(PathBuf::from(next_arg(args, &mut i, "--repo")?)),
            "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "--esp" => esp_dir = PathBuf::from(next_arg(args, &mut i, "--esp")?),
            "--channel" => channel = next_arg(args, &mut i, "--channel")?.to_string(),
            "--arch" => arch = next_arg(args, &mut i, "--arch")?.to_string(),
            "--pubkey" => pubkey_paths.push(PathBuf::from(next_arg(args, &mut i, "--pubkey")?)),
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot seed-install --repo DIR --state DIR --esp DIR --pubkey FILE... [--channel stable] [--arch x86_64-linux]"
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown seed-install flag {other:?}"
                )));
            }
        }
        i += 1;
    }

    let repo_dir = repo_dir.ok_or_else(|| BootError::Cmdline("--repo is required".into()))?;
    let trusted_keys = load_public_keys(&pubkey_paths)?;
    let res = seed_initial_install(&SeedInstallOptions {
        repo_dir,
        state_dir,
        esp_dir,
        channel,
        arch,
        trusted_keys,
        now: now_unix(),
    })?;

    println!(
        "installed generation={} uki={} blobs={} bytes={}",
        res.installed_generation,
        res.blessed_uki_path.display(),
        res.blobs_seeded,
        res.bytes_seeded
    );
    Ok(())
}

fn cmd_gc(args: &[String]) -> Result<(), BootError> {
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "-h" | "--help" => {
                println!("Usage: uxp-boot gc [--state DIR]");
                return Ok(());
            }
            other => return Err(BootError::Cmdline(format!("unknown gc flag {other:?}"))),
        }
        i += 1;
    }
    let (removed, freed) = gc_unpinned_store_objects(&state_dir)?;
    println!("gc removed_objects={removed} freed_bytes={freed}");
    Ok(())
}

fn cmd_gen_recovery_key(args: &[String]) -> Result<(), BootError> {
    let mut out_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => out_path = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "-h" | "--help" => {
                println!("Usage: uxp-boot gen-recovery-key [--out FILE]");
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown gen-recovery-key flag {other:?}"
                )));
            }
        }
        i += 1;
    }
    let key = generate_luks_recovery_key()?;
    if let Some(p) = out_path {
        atomic_write_private_bytes(&p, key.as_bytes())?;
    }
    println!("{key}");
    Ok(())
}

fn cmd_init_device_sb(args: &[String]) -> Result<(), BootError> {
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut esp_dir = PathBuf::from("/boot");
    let mut hostname = String::from("minos");
    let mut tpm2_sealed = false;
    let mut enroll_nvram = false;
    let mut recovery_key_file: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "--esp" => esp_dir = PathBuf::from(next_arg(args, &mut i, "--esp")?),
            "--hostname" => hostname = next_arg(args, &mut i, "--hostname")?.to_string(),
            "--tpm2-sealed" => tpm2_sealed = true,
            "--enroll-nvram" => enroll_nvram = true,
            "--recovery-key-file" => {
                recovery_key_file = Some(PathBuf::from(next_arg(
                    args,
                    &mut i,
                    "--recovery-key-file",
                )?))
            }
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot init-device-sb [--state DIR] [--esp DIR] [--hostname NAME] [--tpm2-sealed] [--recovery-key-file FILE] [--enroll-nvram]"
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown init-device-sb flag {other:?}"
                )));
            }
        }
        i += 1;
    }

    let luks_recovery_key = if let Some(path) = recovery_key_file {
        let raw = fs::read_to_string(&path).map_err(|e| BootError::io(&path, e))?;
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    } else {
        load_hardware_vault(&state_dir)?
            .and_then(|existing| existing.luks_recovery_key)
    };

    let keys = ensure_device_secure_boot_keys(&state_dir, &hostname)?;
    let posture = provision_esp_secure_boot(&state_dir, &esp_dir, &keys, enroll_nvram)?;

    let existing = load_hardware_vault(&state_dir)?;
    let record = HardwareVaultRecord {
        hostname,
        created_at_unix: existing
            .as_ref()
            .map(|r| r.created_at_unix)
            .unwrap_or_else(now_unix),
        tpm2_sealed: tpm2_sealed
            || existing
                .as_ref()
                .map(|r| r.tpm2_sealed)
                .unwrap_or(false),
        secure_boot_posture: posture,
        sb_guid: keys.guid.clone(),
        sb_pk_blake3: keys.pk_blake3.clone(),
        sb_db_blake3: keys.db_blake3.clone(),
        luks_recovery_key,
        escrowed_to_fabric: existing.as_ref().and_then(|r| r.escrowed_to_fabric.clone()),
        escrowed_device_id: existing.as_ref().and_then(|r| r.escrowed_device_id.clone()),
        escrowed_at_unix: existing.as_ref().and_then(|r| r.escrowed_at_unix),
    };
    save_hardware_vault(&state_dir, &record)?;

    println!(
        "secure_boot_posture={:?} guid={} pk_blake3={} db_blake3={}",
        posture,
        keys.guid,
        &keys.pk_blake3[..16],
        &keys.db_blake3[..16]
    );
    Ok(())
}

#[cfg(unix)]
fn is_valid_agent_socket(path: &std::path::Path) -> bool {
    uxp_boot::secure_boot::verify_uxp_agent_socket_metadata(path).is_ok()
}

#[cfg(not(unix))]
fn is_valid_agent_socket(_path: &std::path::Path) -> bool {
    false
}

#[cfg(unix)]
fn lookup_provisioned_owner_uid(state_dir: &std::path::Path) -> Option<u32> {
    use std::ffi::CString;
    let setup_complete = state_dir.join("persist/current/var/lib/minos/setup-complete");
    let raw = fs::read_to_string(setup_complete).ok()?;
    let owner = raw.lines().next()?.trim();
    if owner.is_empty()
        || owner.len() > 31
        || !owner
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return None;
    }
    let c_name = CString::new(owner).ok()?;
    let pw = unsafe { libc::getpwnam(c_name.as_ptr()) };
    if pw.is_null() {
        return None;
    }
    let uid = unsafe { (*pw).pw_uid };
    (uid >= 1000).then_some(uid)
}

#[cfg(not(unix))]
fn lookup_provisioned_owner_uid(_state_dir: &std::path::Path) -> Option<u32> {
    None
}

fn discover_active_uxp_agent_sockets(state_dir: &std::path::Path) -> Vec<PathBuf> {
    let mut socks = Vec::new();
    if let Ok(sock) = env::var("UXP_AGENT_SOCKET") {
        let p = PathBuf::from(sock);
        if is_valid_agent_socket(&p) {
            socks.push(p);
        }
    }
    if let Ok(xdg) = env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(xdg).join("uxp-agent.sock");
        if is_valid_agent_socket(&p) && !socks.contains(&p) {
            socks.push(p);
        }
    }

    // When `setup-complete` names the provisioned primary owner, restrict `/run/user`
    // discovery strictly to that owner's runtime directory and disallow `/run/minos-setup`.
    if let Some(owner_uid) = lookup_provisioned_owner_uid(state_dir) {
        let p = PathBuf::from(format!("/run/user/{owner_uid}/uxp-agent.sock"));
        if is_valid_agent_socket(&p) && !socks.contains(&p) {
            socks.push(p);
        }
        return socks;
    }

    if let Ok(entries) = fs::read_dir("/run/user") {
        let mut uid_dirs: Vec<(u32, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let uid = e.file_name().to_str()?.parse::<u32>().ok()?;
                (uid >= 1000).then(|| (uid, e.path().join("uxp-agent.sock")))
            })
            .collect();
        uid_dirs.sort_by_key(|(uid, _)| *uid);
        for (_, p) in uid_dirs {
            if is_valid_agent_socket(&p) && !socks.contains(&p) {
                socks.push(p);
            }
        }
    }
    let setup_exists = state_dir
        .join("persist/current/var/lib/minos/setup-complete")
        .exists();
    if !setup_exists {
        let setup_sock = PathBuf::from("/run/minos-setup/home/uxp/uxp-agent.sock");
        if is_valid_agent_socket(&setup_sock) && !socks.contains(&setup_sock) {
            socks.push(setup_sock);
        }
    }
    socks
}

fn cmd_escrow_secrets(args: &[String]) -> Result<(), BootError> {
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut agent_socket: Option<PathBuf> = None;
    let mut force = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "--agent-socket" => {
                agent_socket = Some(PathBuf::from(next_arg(args, &mut i, "--agent-socket")?))
            }
            "--force" => force = true,
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot escrow-secrets [--state /mnt/state] [--agent-socket /run/user/UID/uxp-agent.sock] [--force]"
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown escrow-secrets flag {other:?}"
                )));
            }
        }
        i += 1;
    }

    let Some(existing) = load_hardware_vault(&state_dir)? else {
        println!("escrow=skipped reason=no_hardware_vault");
        return Ok(());
    };

    // Never re-escrow automatically once `escrowed_to_fabric` is recorded; changing or
    // repeating escrow after initial enrollment requires explicit `--force`.
    if !force {
        if let Some(fab) = existing.escrowed_to_fabric {
            println!("escrow=already_complete fabric={fab}");
            return Ok(());
        }
    }

    let candidates = match agent_socket {
        Some(s) => vec![s],
        None => discover_active_uxp_agent_sockets(&state_dir),
    };
    if candidates.is_empty() {
        return Err(BootError::Command(
            "no active uxp-agent.sock found under /run/user".into(),
        ));
    }

    let mut last_err = None;
    for sock in candidates {
        match escrow_hardware_vault_to_uxp_fabric(&state_dir, &sock, now_unix()) {
            Ok(rec) => {
                println!(
                    "escrow=ok fabric={} device={}",
                    rec.escrowed_to_fabric.unwrap_or_default(),
                    rec.escrowed_device_id.unwrap_or_default()
                );
                return Ok(());
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| BootError::Command("UXP vault escrow failed".into())))
}

fn cmd_firstboot_setupd(args: &[String]) -> Result<(), BootError> {
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut socket_path = PathBuf::from("/run/minos-setup/setup.sock");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "--socket" => socket_path = PathBuf::from(next_arg(args, &mut i, "--socket")?),
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot firstboot-setupd [--socket /run/minos-setup/setup.sock] [--state /mnt/state]"
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown firstboot-setupd flag {other:?}"
                )));
            }
        }
        i += 1;
    }
    run_firstboot_setupd(&socket_path, &state_dir)
}

/// Waits a little: the driver may still be starting.
fn has_tpm2() -> bool {
    (0..20).any(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        fs::read_to_string("/sys/class/tpm/tpm0/tpm_version_major").is_ok_and(|v| v.trim() == "2")
    })
}

fn cmd_check_platform(args: &[String]) -> Result<(), BootError> {
    let setup_mode = match args {
        [] => false,
        [a] if a == "--setup-mode" => true,
        _ => {
            return Err(BootError::Cmdline(
                "usage: check-platform [--setup-mode]".into(),
            ));
        }
    };
    let vars = EfiVars::read(std::path::Path::new("/sys/firmware/efi/efivars"));
    check_platform(&vars, has_tpm2(), setup_mode)
        .map_err(|why| BootError::Command(format!("MinOS needs a TPM 2.0 and Secure Boot. {why}")))
}

fn cmd_tpm2_seal(args: &[String]) -> Result<(), BootError> {
    let mut opts = SealOptions {
        state_dir: PathBuf::from(DEFAULT_STATE_DIR),
        esp_dir: PathBuf::from("/boot"),
        tmp_dir: PathBuf::from("/run"),
        tpm_present: has_tpm2(),
        auto_unlock: true,
        rescue: fs::read_to_string(PROC_CMDLINE_PATH)
            .is_ok_and(|c| c.split_whitespace().any(|a| a == "minos.rescue=1")),
        interactive: true,
    };
    let mut device = PathBuf::from("/dev/disk/by-partlabel/MINOS-STATE");

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => opts.state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "--esp" => opts.esp_dir = PathBuf::from(next_arg(args, &mut i, "--esp")?),
            "--device" => device = PathBuf::from(next_arg(args, &mut i, "--device")?),
            "--first-boot" => opts.interactive = false,
            "--no-auto-unlock" => opts.auto_unlock = false,
            "-h" | "--help" => {
                println!(
                    "Usage: uxp-boot tpm2-seal [--state DIR] [--esp DIR] [--device DEV] [--first-boot] [--no-auto-unlock]\n\n\
                     Seals to PCR 7. Needs Secure Boot enforcing with this machine's keys."
                );
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown tpm2-seal flag {other:?}"
                )));
            }
        }
        i += 1;
    }

    let vars = EfiVars::read(std::path::Path::new("/sys/firmware/efi/efivars"));
    let report = run_tpm2_seal(&opts, &vars, &mut SystemLuks { device })?;

    let mut problem = None;
    match &report.sealed {
        Ok(()) => println!("TPM 2.0 PCR 7 sealed ({}).", report.secure_boot.describe()),
        Err(failure) => {
            let why = match failure {
                SealFailure::Skipped(reason) => reason.describe(),
                SealFailure::Failed(e) => e.as_str(),
            };
            println!("The disk is NOT sealed to the TPM: {why}.");
            if !matches!(
                failure,
                SealFailure::Skipped(SkipReason::AutoUnlockDisabled)
            ) {
                println!(
                    "MinOS needs Secure Boot with this machine's own keys. Reset the Secure Boot keys \
                     in the firmware settings (Setup Mode), turn Secure Boot on, and start again."
                );
                problem = Some("the disk is not sealed to the TPM");
            }
        }
    }
    match report.transition_key {
        TransitionKey::Absent | TransitionKey::KeptNotSealed => {}
        TransitionKey::Removed => println!("First-boot transition key wiped."),
        TransitionKey::KeptNoVerifiedRecovery => {
            problem = Some(
                "kept the first-boot key on the ESP: no recovery key could be verified, \
                 and removing it could lock you out",
            )
        }
        TransitionKey::KeptAfterError => {
            problem = Some("could not wipe the first-boot key; it will be retried next boot")
        }
    }
    match problem {
        Some(p) => Err(BootError::Command(p.into())),
        None => Ok(()),
    }
}

fn cmd_prepare_firmware_setup(args: &[String]) -> Result<(), BootError> {
    let mut efivars = PathBuf::from("/sys/firmware/efi/efivars");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--efivars" => efivars = PathBuf::from(next_arg(args, &mut i, "--efivars")?),
            "-h" | "--help" => {
                println!("Usage: uxp-boot prepare-firmware-setup [--efivars DIR]");
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown prepare-firmware-setup flag {other:?}"
                )));
            }
        }
        i += 1;
    }
    if !request_firmware_setup_on_next_boot(&efivars)? {
        return Err(BootError::Command(
            "UEFI firmware reports OsIndications boot-to-firmware-UI unsupported".into(),
        ));
    }
    Ok(())
}

fn cmd_cap_tpm2_pcr(args: &[String]) -> Result<(), BootError> {
    let mut pcr: u32 = 7;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--pcr" => {
                let raw = next_arg(args, &mut i, "--pcr")?;
                pcr = raw
                    .parse::<u32>()
                    .map_err(|_| BootError::Cmdline(format!("invalid --pcr {raw:?}")))?;
            }
            "-h" | "--help" => {
                println!("Usage: uxp-boot cap-tpm2-pcr [--pcr <N>]");
                return Ok(());
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown cap-tpm2-pcr flag {other:?}"
                )));
            }
        }
        i += 1;
    }
    cap_tpm2_pcr(pcr)
}

fn cmd_machine_config(args: &[String]) -> Result<(), BootError> {
    let Some(action) = args.first().map(String::as_str) else {
        return Err(BootError::Cmdline(
            "usage: uxp-boot machine-config <restore|sync> [--state <DIR>] [--etc <DIR>]".into(),
        ));
    };
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut etc_dir = PathBuf::from("/etc");
    let mut apply_hostname = true;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "--etc" => etc_dir = PathBuf::from(next_arg(args, &mut i, "--etc")?),
            "--no-apply-hostname" => apply_hostname = false,
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown machine-config argument {other:?}"
                )));
            }
        }
        i += 1;
    }

    match action {
        "restore" => {
            let product = uxp_boot::machine::read_host_dmi_product();
            let machine_id = uxp_boot::machine::read_machine_id(&state_dir, &etc_dir);
            let summary = uxp_boot::machine::restore_machine_etc(
                &state_dir,
                &etc_dir,
                product.as_deref(),
                machine_id.as_deref(),
            )?;
            if apply_hostname {
                let _ = uxp_boot::machine::apply_kernel_hostname(&summary.hostname);
            }
            println!(
                "hostname={} auto_assigned={} restored={}",
                summary.hostname,
                summary.hostname_auto_assigned,
                summary.restored.join(",")
            );
            Ok(())
        }
        "sync" => {
            let summary = uxp_boot::machine::sync_machine_etc(&etc_dir, &state_dir)?;
            if !summary.synced.is_empty() {
                println!("synced={}", summary.synced.join(","));
            }
            Ok(())
        }
        other => Err(BootError::Cmdline(format!(
            "unknown machine-config action {other:?}: expected restore or sync"
        ))),
    }
}

fn cmd_kargs(args: &[String]) -> Result<(), BootError> {
    let Some(action) = args.first().map(String::as_str) else {
        return Err(BootError::Cmdline(
            "usage: uxp-boot kargs <list|append|remove|clear|sync> [--state <DIR>] [--esp <DIR>] [PARAM...]"
                .into(),
        ));
    };
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut esp_dir = PathBuf::from("/boot");
    let mut ukify_bin: Option<PathBuf> = None;
    let mut stub_path: Option<PathBuf> = None;
    let mut allow_unsigned = false;
    let mut params: Vec<String> = Vec::new();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
            "--esp" => esp_dir = PathBuf::from(next_arg(args, &mut i, "--esp")?),
            "--ukify" => ukify_bin = Some(PathBuf::from(next_arg(args, &mut i, "--ukify")?)),
            "--stub" => stub_path = Some(PathBuf::from(next_arg(args, &mut i, "--stub")?)),
            "--allow-unsigned" => allow_unsigned = true,
            "--" => {
                params.extend(args[i + 1..].iter().cloned());
                break;
            }
            other => params.push(other.to_string()),
        }
        i += 1;
    }

    match action {
        "list" => {
            let cfg = uxp_boot::kargs::load_kargs(&state_dir)?;
            println!("Persisted local kernel parameters:");
            if cfg.params.is_empty() {
                println!("  (none)");
            } else {
                for p in &cfg.params {
                    println!("  {p}");
                }
            }
            if let Ok(booted) = fs::read_to_string(PROC_CMDLINE_PATH) {
                println!("Booted /proc/cmdline:\n  {}", booted.trim());
            }
            Ok(())
        }
        "append" => {
            if params.is_empty() {
                return Err(BootError::Cmdline(
                    "kargs append requires at least one parameter".into(),
                ));
            }
            let cfg = uxp_boot::kargs::append_kargs(&state_dir, &params)?;
            let staged = uxp_boot::kargs::sync_local_addon_for_esp(
                &state_dir,
                &esp_dir,
                ukify_bin.as_deref(),
                stub_path.as_deref(),
                allow_unsigned,
            )?;
            println!(
                "kargs updated ({} param(s)), staged {} addon(s); reboot to apply",
                cfg.params.len(),
                staged.len()
            );
            Ok(())
        }
        "remove" => {
            if params.is_empty() {
                return Err(BootError::Cmdline(
                    "kargs remove requires at least one parameter".into(),
                ));
            }
            let cfg = uxp_boot::kargs::remove_kargs(&state_dir, &params)?;
            let staged = uxp_boot::kargs::sync_local_addon_for_esp(
                &state_dir,
                &esp_dir,
                ukify_bin.as_deref(),
                stub_path.as_deref(),
                allow_unsigned,
            )?;
            println!(
                "kargs updated ({} param(s)), staged {} addon(s); reboot to apply",
                cfg.params.len(),
                staged.len()
            );
            Ok(())
        }
        "clear" => {
            uxp_boot::kargs::clear_kargs(&state_dir)?;
            uxp_boot::kargs::sync_local_addon_for_esp(
                &state_dir,
                &esp_dir,
                ukify_bin.as_deref(),
                stub_path.as_deref(),
                allow_unsigned,
            )?;
            println!("kargs cleared; reboot to apply");
            Ok(())
        }
        "sync" => {
            let staged = uxp_boot::kargs::sync_local_addon_for_esp(
                &state_dir,
                &esp_dir,
                ukify_bin.as_deref(),
                stub_path.as_deref(),
                allow_unsigned,
            )?;
            println!("staged {} addon(s)", staged.len());
            Ok(())
        }
        other => Err(BootError::Cmdline(format!(
            "unknown kargs action {other:?}: expected list, append, remove, clear, or sync"
        ))),
    }
}

fn read_json_or_default<T: Default + serde::de::DeserializeOwned>(
    path: Option<PathBuf>,
) -> Result<T, BootError> {
    let Some(path) = path else {
        return Ok(T::default());
    };
    let raw = fs::read(&path).map_err(|e| BootError::io(&path, e))?;
    serde_json::from_slice(&raw)
        .map_err(|e| BootError::ReleaseFormat(format!("invalid JSON in {}: {e}", path.display())))
}

fn print_extension(st: &uxp_boot::ext::ExtensionStatement) {
    let cpu = st
        .isa_level
        .map_or(String::new(), |l| format!(" ({})", l.as_str()));
    println!("{} rev={}", st.name, st.revision);
    for (label, value) in [
        ("Summary", st.info.summary.clone()),
        ("Version", st.info.version.clone()),
        ("Homepage", st.info.homepage.clone()),
        ("License", st.info.license.clone()),
        ("Architecture", format!("{}{cpu}", st.arch)),
        ("Installed size", format!("{} MB", st.installed_size / 1_000_000)),
        ("Requires", st.info.requires.join(", ")),
        ("Commands", st.exports.bin.len().to_string()),
    ] {
        if !value.is_empty() {
            println!("  {label}: {value}");
        }
    }
}

/// Options that say where extensions come from.
struct ExtensionOptions {
    state_dir: PathBuf,
    image_list: PathBuf,
    uxp_root: PathBuf,
    arch: String,
    folder: Option<PathBuf>,
    pubkey_paths: Vec<PathBuf>,
}

impl Default for ExtensionOptions {
    fn default() -> Self {
        Self {
            state_dir: DEFAULT_STATE_DIR.into(),
            image_list: repositories::IMAGE_LIST.into(),
            uxp_root: "/uxp".into(),
            arch: current_arch().into(),
            folder: None,
            pubkey_paths: Vec::new(),
        }
    }
}

impl ExtensionOptions {
    /// Takes the option at `i`, if it is one of these.
    fn parse(&mut self, args: &[String], i: &mut usize) -> Result<bool, BootError> {
        match args[*i].as_str() {
            "--state" => self.state_dir = next_arg(args, i, "--state")?.into(),
            "--repositories" => self.image_list = next_arg(args, i, "--repositories")?.into(),
            "--uxp-root" => self.uxp_root = next_arg(args, i, "--uxp-root")?.into(),
            "--arch" => self.arch = next_arg(args, i, "--arch")?.into(),
            "--repo" => self.folder = Some(next_arg(args, i, "--repo")?.into()),
            "--pubkey" => self.pubkey_paths.push(next_arg(args, i, "--pubkey")?.into()),
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The folder given with `--repo`, or every repository that has extensions.
    fn origins(&self) -> Result<Vec<uxp_boot::ext::ExtensionOrigin>, BootError> {
        let known = Repositories::load(&self.image_list, &self.state_dir.join("persist/current"))?;
        if let Some(folder) = &self.folder {
            let mut keys = load_public_keys(&self.pubkey_paths)?;
            keys.extend(known.extension_keys(None));
            return Ok(vec![uxp_boot::ext::ExtensionOrigin::folder(folder, keys)]);
        }
        Ok(known
            .providing(Provides::Extensions)
            .map(|r| uxp_boot::ext::ExtensionOrigin {
                repository: Some(r.name.clone()),
                sources: r.resolve_sources(Some(&self.uxp_root)),
                keys: known.extension_keys(Some(&r.name)),
            })
            .collect())
    }
}

fn print_repository(r: &repositories::Repository) -> Result<(), BootError> {
    let provides: Vec<&str> = r
        .provides
        .iter()
        .map(|p| match p {
            Provides::System => "system updates",
            Provides::Extensions => "extensions",
        })
        .collect();
    println!("{}{}", r.name, if r.from_image { " (part of MinOS)" } else { "" });
    println!("  Provides: {}", provides.join(", "));
    for s in &r.sources {
        let own = s == repositories::FABRIC;
        println!("  Source: {}", if own { "your own devices" } else { s });
    }
    for key in r.public_keys()? {
        println!("  Key: {}", repositories::fingerprint(&key));
    }
    Ok(())
}

fn cmd_repo(args: &[String]) -> Result<(), BootError> {
    let usage = || {
        BootError::Cmdline(
            "usage: uxp-boot repo <list | add ADDRESS [--system] [--yes] | remove NAME | create --repo DIR --name NAME --seed FILE>".into(),
        )
    };
    let action = args.first().map(String::as_str).ok_or_else(usage)?;
    let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
    let mut image_list = PathBuf::from(repositories::IMAGE_LIST);
    let (mut system, mut yes) = (false, false);
    let (mut repo_dir, mut name, mut seed_file) = (None, None, None);
    let mut target: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => state_dir = next_arg(args, &mut i, "--state")?.into(),
            "--repositories" => image_list = next_arg(args, &mut i, "--repositories")?.into(),
            "--system" => system = true,
            "--yes" => yes = true,
            "--repo" => repo_dir = Some(PathBuf::from(next_arg(args, &mut i, "--repo")?)),
            "--name" => name = Some(next_arg(args, &mut i, "--name")?.to_string()),
            "--seed" => seed_file = Some(PathBuf::from(next_arg(args, &mut i, "--seed")?)),
            other if target.is_none() && !other.starts_with('-') => target = Some(other.into()),
            _ => return Err(usage()),
        }
        i += 1;
    }
    let persist = state_dir.join("persist/current");
    let known = Repositories::load(&image_list, &persist)?;
    match action {
        "list" => {
            for r in &known.0 {
                print_repository(r)?;
            }
        }
        "add" => {
            let new = repositories::describe(&target.ok_or_else(usage)?, system)?;
            print_repository(&new)?;
            if !yes {
                use std::io::{BufRead, IsTerminal};
                let stdin = std::io::stdin();
                if !stdin.is_terminal() {
                    return Err(BootError::Cmdline("confirm with --yes".into()));
                }
                println!("\nIts software runs with full access to this computer.");
                println!("Compare the key with the one its publisher shows. Add it? [y/N]");
                let mut answer = String::new();
                let _ = stdin.lock().read_line(&mut answer);
                if !answer.trim().eq_ignore_ascii_case("y") {
                    return Err(BootError::Cmdline("not added".into()));
                }
            }
            repositories::add(&known, &persist, new)?;
            println!("added");
        }
        "remove" => {
            let name = target.ok_or_else(usage)?;
            if known.get(&name).is_some_and(|r| r.from_image) {
                return Err(BootError::Cmdline(format!("{name} is part of MinOS")));
            }
            if !repositories::remove(&persist, &name)? {
                return Err(BootError::Cmdline(format!("there is no repository {name:?}")));
            }
            println!("removed {name}; its extensions are not loaded after a restart");
        }
        "create" => {
            let (Some(dir), Some(name), Some(seed)) = (repo_dir, name, seed_file) else {
                return Err(usage());
            };
            let key = uxp_boot::release::public_key_from_seed(&load_publisher_seed(&seed)?);
            let r = repositories::Repository {
                name,
                sources: Vec::new(),
                provides: [Provides::Extensions].into(),
                keys: vec![repositories::encode_key(&key)],
                from_image: false,
            };
            r.validate()?;
            uxp_boot::atomic_write_json(&dir.join(repositories::DESCRIPTION), &r)?;
            print_repository(&r)?;
        }
        _ => return Err(usage()),
    }
    Ok(())
}

fn cmd_ext(args: &[String]) -> Result<(), BootError> {
    let Some(action) = args.first().map(String::as_str) else {
        return Err(BootError::Cmdline(
            "usage: uxp-boot ext <publish|info|enable|disable|list|status|activate> [OPTIONS]".into(),
        ));
    };

    match action {
        "publish" => {
            let mut repo_dir: Option<PathBuf> = None;
            let mut store_root = PathBuf::from("/nix/store");
            let mut paths_file: Option<PathBuf> = None;
            let mut name: Option<String> = None;
            let mut revision: Option<u64> = None;
            let mut arch = current_arch().to_string();
            let mut os_gen: Option<u64> = None;
            let mut kernel_uname = String::new();
            let mut os_abi = uxp_boot::ext::DEFAULT_OS_ABI.to_string();
            let mut exports_file: Option<PathBuf> = None;
            let mut metadata_file: Option<PathBuf> = None;
            let mut isa_level = None;
            let mut seed_file: Option<PathBuf> = None;

            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--repo" => repo_dir = Some(PathBuf::from(next_arg(args, &mut i, "--repo")?)),
                    "--store-root" => {
                        store_root = PathBuf::from(next_arg(args, &mut i, "--store-root")?)
                    }
                    "--paths-file" => {
                        paths_file = Some(PathBuf::from(next_arg(args, &mut i, "--paths-file")?))
                    }
                    "--name" => name = Some(next_arg(args, &mut i, "--name")?.to_string()),
                    "--revision" => {
                        revision = Some(
                            next_arg(args, &mut i, "--revision")?
                                .parse::<u64>()
                                .map_err(|_| BootError::Cmdline("invalid --revision".into()))?,
                        )
                    }
                    "--arch" => arch = next_arg(args, &mut i, "--arch")?.to_string(),
                    "--os-generation" => {
                        os_gen = Some(
                            next_arg(args, &mut i, "--os-generation")?
                                .parse::<u64>()
                                .map_err(|_| {
                                    BootError::Cmdline("invalid --os-generation".into())
                                })?,
                        )
                    }
                    "--kernel-uname" => {
                        kernel_uname = next_arg(args, &mut i, "--kernel-uname")?.to_string()
                    }
                    "--os-abi" => os_abi = next_arg(args, &mut i, "--os-abi")?.to_string(),
                    "--exports" => {
                        exports_file = Some(PathBuf::from(next_arg(args, &mut i, "--exports")?))
                    }
                    "--metadata" => {
                        metadata_file =
                            Some(PathBuf::from(next_arg(args, &mut i, "--metadata")?))
                    }
                    "--isa-level" => {
                        isa_level = Some(uxp_boot::ext::IsaLevel::parse(next_arg(
                            args,
                            &mut i,
                            "--isa-level",
                        )?)?)
                    }
                    "--seed" => seed_file = Some(PathBuf::from(next_arg(args, &mut i, "--seed")?)),
                    other => {
                        return Err(BootError::Cmdline(format!(
                            "unknown ext publish argument {other:?}"
                        )));
                    }
                }
                i += 1;
            }

            let repo_dir =
                repo_dir.ok_or_else(|| BootError::Cmdline("--repo is required".into()))?;
            let paths_file =
                paths_file.ok_or_else(|| BootError::Cmdline("--paths-file is required".into()))?;
            let name = name.ok_or_else(|| BootError::Cmdline("--name is required".into()))?;
            let revision =
                revision.ok_or_else(|| BootError::Cmdline("--revision is required".into()))?;
            let seed_file =
                seed_file.ok_or_else(|| BootError::Cmdline("--seed is required".into()))?;

            let store_paths = read_store_paths_file(&paths_file)?;
            let publisher_seed = load_publisher_seed(&seed_file)?;
            let exports = read_json_or_default(exports_file)?;
            let info = read_json_or_default(metadata_file)?;
            let abi = match os_gen {
                Some(os_generation) => uxp_boot::ext::ExtensionAbi::Generation {
                    os_generation,
                    kernel_uname,
                },
                None => uxp_boot::ext::ExtensionAbi::Userspace { os_abi },
            };

            let res = uxp_boot::ext::publish_extension(&uxp_boot::ext::PublishExtensionOptions {
                repo_dir,
                store_root,
                store_paths,
                name,
                revision,
                arch,
                isa_level,
                info,
                abi,
                exports,
                publisher_seed,
                timestamp: now_unix(),
            })?;
            println!(
                "published extension {} rev={} cid={} blobs={}",
                res.name, res.revision, res.erofs_cid_hex, res.blob_count
            );
            Ok(())
        }
        "enable" | "info" => {
            let mut from = ExtensionOptions::default();
            let mut wanted: Option<String> = None;
            let mut allow_downgrade = false;

            let mut i = 1;
            while i < args.len() {
                if !from.parse(args, &mut i)? {
                    match args[i].as_str() {
                        "--allow-downgrade" => allow_downgrade = true,
                        other if wanted.is_none() && !other.starts_with('-') => {
                            wanted = Some(other.to_string())
                        }
                        other => {
                            return Err(BootError::Cmdline(format!(
                                "unknown ext {action} argument {other:?}"
                            )));
                        }
                    }
                }
                i += 1;
            }
            let wanted =
                wanted.ok_or_else(|| BootError::Cmdline(format!("ext {action} requires <name>")))?;
            let mut origins = from.origins()?;
            let (repository, name) = match wanted.split_once('/') {
                Some((repository, name)) => (Some(repository.to_string()), name.to_string()),
                // An enabled extension stays with its repository.
                None => (
                    uxp_boot::ext::load_extensions_config(&from.state_dir)?
                        .enabled
                        .into_iter()
                        .find(|e| e.name == wanted)
                        .and_then(|e| e.repository),
                    wanted,
                ),
            };
            if from.folder.is_none()
                && let Some(repository) = repository
            {
                origins.retain(|o| o.repository.as_ref() == Some(&repository));
                if origins.is_empty() {
                    return Err(BootError::Cmdline(format!(
                        "there is no repository {repository:?} with extensions (see `minos repo list`)"
                    )));
                }
            }
            let cpu = uxp_boot::ext::current_isa_level();
            let (origin, found) = uxp_boot::ext::locate_extension(&origins, &name, &from.arch, cpu)?;
            if action == "info" {
                print_extension(&found.statement);
                if let Some(repository) = &origin.repository {
                    println!("  Repository: {repository}");
                }
                return Ok(());
            }
            let signed = uxp_boot::ext::enable_extension(
                &from.state_dir,
                origin,
                &name,
                &from.arch,
                cpu,
                &uxp_boot::ext::load_features(uxp_boot::ext::FEATURES_FILE.as_ref()),
                allow_downgrade,
            )?;
            println!(
                "enabled extension {} rev={}{} (reboot to activate)",
                signed.statement.name,
                signed.statement.revision,
                origin
                    .repository
                    .as_ref()
                    .map_or(String::new(), |r| format!(" from {r}"))
            );
            Ok(())
        }
        "disable" => {
            let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
            let mut name: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
                    other if name.is_none() => name = Some(other.to_string()),
                    other => {
                        return Err(BootError::Cmdline(format!(
                            "unknown ext disable argument {other:?}"
                        )));
                    }
                }
                i += 1;
            }
            let name =
                name.ok_or_else(|| BootError::Cmdline("ext disable requires <name>".into()))?;
            let removed = uxp_boot::ext::disable_extension(&state_dir, &name)?;
            if removed {
                println!("disabled extension {name} (reboot to unmount)");
            } else {
                println!("extension {name} was not enabled");
            }
            Ok(())
        }
        "list" | "status" => {
            let mut from = ExtensionOptions::default();
            let mut available = action == "list";
            let mut i = 1;
            while i < args.len() {
                if !from.parse(args, &mut i)? {
                    match args[i].as_str() {
                        "--enabled" => available = false,
                        other => {
                            return Err(BootError::Cmdline(format!(
                                "unknown ext {action} argument {other:?}"
                            )));
                        }
                    }
                }
                i += 1;
            }
            let cfg = uxp_boot::ext::load_extensions_config(&from.state_dir)?;
            if cfg.enabled.is_empty() {
                println!("(no system extensions enabled)");
            } else {
                for e in &cfg.enabled {
                    println!(
                        "{} rev={} cid={}{}",
                        e.name,
                        e.revision,
                        &e.erofs_cid[..16.min(e.erofs_cid.len())],
                        e.repository
                            .as_ref()
                            .map_or(String::new(), |r| format!(" from {r}"))
                    );
                }
            }
            if available {
                let cpu = uxp_boot::ext::current_isa_level();
                for origin in from.origins()? {
                    let place = origin.repository.clone();
                    println!("\nAvailable in {}:", place.unwrap_or(origin.sources.join(", ")));
                    let names = uxp_boot::ext::list_extensions(&origin, &from.arch, cpu);
                    if names.is_empty() {
                        println!("(nothing for this computer)");
                    }
                    for name in names {
                        match uxp_boot::ext::find_extension(&origin, &name, &from.arch, cpu) {
                            Ok(ext) => println!(
                                "{name} rev={} ({} MB) {}",
                                ext.statement.revision,
                                ext.statement.installed_size / 1_000_000,
                                ext.statement.info.summary
                            ),
                            Err(e) => println!("{name} cannot be used: {e}"),
                        }
                    }
                }
            }
            Ok(())
        }
        "activate" => {
            let mut state_dir = PathBuf::from(DEFAULT_STATE_DIR);
            let mut active_file = PathBuf::from("/run/uxp/active-extensions.json");
            let mut run_ext_dir = PathBuf::from("/run/minos-ext");
            let mut systemd_unit_dir: Option<PathBuf> = Some(PathBuf::from("/run/systemd/system"));
            let mut udev_rules_dir: Option<PathBuf> = Some(PathBuf::from("/run/udev/rules.d"));
            let mut dbus_policies_dir: Option<PathBuf> = Some(PathBuf::from("/run/dbus-1/system.d"));
            let mut pubkey_paths: Vec<PathBuf> = Vec::new();
            let mut image_list = PathBuf::from(repositories::IMAGE_LIST);

            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--state" => state_dir = PathBuf::from(next_arg(args, &mut i, "--state")?),
                    "--active-file" => {
                        active_file = PathBuf::from(next_arg(args, &mut i, "--active-file")?)
                    }
                    "--run-ext-dir" => {
                        run_ext_dir = PathBuf::from(next_arg(args, &mut i, "--run-ext-dir")?)
                    }
                    "--systemd-unit-dir" => {
                        systemd_unit_dir =
                            Some(PathBuf::from(next_arg(args, &mut i, "--systemd-unit-dir")?))
                    }
                    "--udev-rules-dir" => {
                        udev_rules_dir =
                            Some(PathBuf::from(next_arg(args, &mut i, "--udev-rules-dir")?))
                    }
                    "--dbus-policies-dir" => {
                        dbus_policies_dir =
                            Some(PathBuf::from(next_arg(args, &mut i, "--dbus-policies-dir")?))
                    }
                    "--repositories" => {
                        image_list = PathBuf::from(next_arg(args, &mut i, "--repositories")?)
                    }
                    "--pubkey" => {
                        pubkey_paths.push(PathBuf::from(next_arg(args, &mut i, "--pubkey")?))
                    }
                    other => {
                        return Err(BootError::Cmdline(format!(
                            "unknown ext activate argument {other:?}"
                        )));
                    }
                }
                i += 1;
            }

            // The initrd has checked each extension against the keys of its own repository.
            let mut trusted_keys = load_public_keys(&pubkey_paths)?;
            let known = Repositories::load(&image_list, &state_dir.join("persist/current"))?;
            for what in [Provides::System, Provides::Extensions] {
                trusted_keys.extend(known.keys_for(what));
            }
            let summary = uxp_boot::ext::activate_from_initrd_record(
                &active_file,
                &trusted_keys,
                &uxp_boot::ext::ActivateTargets {
                    run_ext_dir,
                    systemd_unit_dir,
                    udev_rules_dir,
                    dbus_policies_dir,
                },
            )?;
            println!(
                "activated={} symlinks={}",
                summary.active_extensions.join(","),
                summary.symlinks_created
            );
            Ok(())
        }
        other => Err(BootError::Cmdline(format!(
            "unknown ext action {other:?}: expected publish, info, enable, disable, list, status, or activate"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use uxp_boot::atomic_write_bytes;
    use uxp_boot::release::{
        ReleaseStatement, RollbackWatermark, public_key_from_seed, sign_release,
    };

    #[test]
    fn cmd_bless_preserves_explicit_state_when_gen_omitted() {
        let tmp = TempDir::new().unwrap();
        let explicit_state = tmp.path().join("explicit-state");
        let cmdline_state = tmp.path().join("cmdline-state");
        let esp = tmp.path().join("esp");
        let cmdline_path = tmp.path().join("cmdline");

        let seed = [0x33; 32];
        let pk = public_key_from_seed(&seed);
        let root_cid = *blake3::hash(b"root").as_bytes();
        let rel = sign_release(
            ReleaseStatement {
                generation: 7,
                root_cid,
                uki_hash: *blake3::hash(b"uki").as_bytes(),
                rescue_uki_hash: None,
                timestamp: 1000,
            },
            &seed,
        )
        .unwrap();

        let mut wm = RollbackWatermark::default();
        wm.admit_remote_release(&rel, &[pk], 1000).unwrap();
        wm.save(&explicit_state).unwrap();

        atomic_write_bytes(&esp.join("EFI/Linux/minos-gen7+3.efi"), b"uki7").unwrap();
        fs::write(
            &cmdline_path,
            format!(
                "minos.gen=7 minos.cid={} minos.state={}",
                encode_hex(&root_cid),
                cmdline_state.display()
            ),
        )
        .unwrap();

        let args = vec![
            "--state".to_string(),
            explicit_state.to_string_lossy().into_owned(),
            "--esp".to_string(),
            esp.to_string_lossy().into_owned(),
            "--cmdline".to_string(),
            cmdline_path.to_string_lossy().into_owned(),
        ];
        cmd_bless(&args).unwrap();

        let wm_after = RollbackWatermark::load_or_init(&explicit_state).unwrap();
        assert_eq!(wm_after.blessed_generation, Some(7));
        assert!(!cmdline_state.exists());
    }
}

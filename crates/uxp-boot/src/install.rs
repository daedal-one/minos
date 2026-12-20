//! Physical-device Generation 1 seeding (`uxp-boot seed-install`) from a bundled release repository.
//!
//! Invoked by `minos-install` on the bootable USB installer after partitioning and mounting the
//! target machine's FAT32 ESP (`/mnt/install-esp`) and LUKS2-encrypted XFS state partition
//! (`/mnt/install-state`). Verifies all `ML-DSA-65` and BLAKE3 digests before populating disk state.

use crate::bless::{BlessOptions, bless_generation};
use crate::release::PUBKEY_LEN;
use crate::repo::{PullUpdateOptions, current_arch, pull_and_stage_update};
use crate::{BootError, atomic_write_bytes, ensure_state_layout};
use std::fs;
use std::path::{Path, PathBuf};

pub struct SeedInstallOptions {
    pub repo_dir: PathBuf,
    pub state_dir: PathBuf,
    pub esp_dir: PathBuf,
    pub channel: String,
    pub arch: String,
    pub trusted_keys: Vec<[u8; PUBKEY_LEN]>,
    pub now: u64,
}

#[derive(Debug, Clone)]
pub struct SeedInstallResult {
    pub installed_generation: u64,
    pub blessed_uki_path: PathBuf,
    pub rescue_uki_path: Option<PathBuf>,
    pub blobs_seeded: usize,
    pub bytes_seeded: u64,
}

/// Seed a freshly formatted ESP + XFS state partition from a verified release repository,
/// blessing the initial generation and writing hardened `loader/loader.conf`.
pub fn seed_initial_install(opts: &SeedInstallOptions) -> Result<SeedInstallResult, BootError> {
    ensure_state_layout(&opts.state_dir)?;

    // Ensure baseline `/persist/current` directories and a fresh 128-bit `/etc/machine-id` exist.
    let persist_cur = opts.state_dir.join("persist/current");
    for dir in [
        "etc",
        "etc/minos",
        "etc/NetworkManager/system-connections",
        "var/lib/minos",
        "var/lib/uxp",
        "var/lib/systemd",
    ] {
        let p = persist_cur.join(dir);
        fs::create_dir_all(&p).map_err(|e| BootError::io(&p, e))?;
    }

    // Persist the distinct ML-DSA-65 OS Release Publisher public key so initrd and minos-updater
    // always verify future updates over the UXP fabric against the OS publisher key (separate from
    // the UXP fabric admin key).
    let persisted_pubkey = persist_cur.join("etc/minos/publisher.pub");
    if !persisted_pubkey.exists()
        && let Some(pk) = opts.trusted_keys.first()
    {
        use base64::Engine;
        let encoded = format!(
            "{}\n",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(pk)
        );
        atomic_write_bytes(&persisted_pubkey, encoded.as_bytes())?;
    }

    let machine_id_path = persist_cur.join("etc/machine-id");
    if !machine_id_path.exists() {
        let mut id_bytes = [0u8; 16];
        getrandom::fill(&mut id_bytes)
            .map_err(|e| BootError::ReleaseFormat(format!("randomness unavailable: {e}")))?;
        let line = format!("{}\n", crate::encode_hex(&id_bytes));
        atomic_write_bytes(&machine_id_path, line.as_bytes())?;
    }

    // Pull, BLAKE3-verify every blob + EROFS + UKI, and stage onto ESP
    let pulled = pull_and_stage_update(&PullUpdateOptions {
        state_dir: opts.state_dir.clone(),
        esp_dir: opts.esp_dir.clone(),
        uxp_root: None,
        sources: vec![opts.repo_dir.to_string_lossy().into_owned()],
        channel: opts.channel.clone(),
        arch: opts.arch.clone(),
        trusted_keys: opts.trusted_keys.clone(),
        current_generation: None,
        hydrate_all_blobs: true,
        now: opts.now,
    })?;

    let staged = pulled
        .staged
        .ok_or_else(|| BootError::Command("repository already matches target watermark".into()))?;

    // Immediately bless the initial installed generation so first boot requires no fallback counter
    let blessed = bless_generation(&BlessOptions {
        state_dir: opts.state_dir.clone(),
        esp_dir: opts.esp_dir.clone(),
        generation: staged.staged_generation,
    })?;

    // Copy rescue UKI if bundled in the repository (`ukis/minos-rescue.efi`), locally PE-signing
    // with this machine's on-device Secure Boot `db.key` before writing to ESP.
    let repo_rescue = opts.repo_dir.join("ukis/minos-rescue.efi");
    let rescue_uki_path = if repo_rescue.exists() {
        let rescue_bytes = fs::read(&repo_rescue).map_err(|e| BootError::io(&repo_rescue, e))?;
        let signed_rescue = crate::secure_boot::sign_efi_with_device_key_if_available(
            &opts.state_dir,
            &rescue_bytes,
        )?;
        let dst = opts.esp_dir.join("EFI/Linux/minos-rescue.efi");
        atomic_write_bytes(&dst, &signed_rescue)?;
        Some(dst)
    } else {
        None
    };

    // Write hardened systemd-boot configuration (`editor no` blocks interactive cmdline tampering)
    write_hardened_loader_conf(&opts.esp_dir)?;

    Ok(SeedInstallResult {
        installed_generation: blessed.blessed_generation,
        blessed_uki_path: blessed.blessed_uki,
        rescue_uki_path,
        blobs_seeded: pulled.delta_blobs_fetched,
        bytes_seeded: pulled.delta_bytes_fetched,
    })
}

pub fn write_hardened_loader_conf(esp_dir: &Path) -> Result<(), BootError> {
    let loader_conf = esp_dir.join("loader/loader.conf");
    let content = "\
default minos-gen*
timeout 0
editor no
auto-entries 1
auto-firmware 1
console-mode max
";
    atomic_write_bytes(&loader_conf, content.as_bytes())
}

pub fn default_install_arch() -> String {
    current_arch().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::public_key_from_seed;
    use crate::repo::{PublishOptions, publish_release};
    use tempfile::TempDir;

    #[test]
    fn seeds_fresh_install_with_blessed_uki_rescue_uki_machine_id_and_loader_conf() {
        let tmp = TempDir::new().unwrap();
        let store_root = tmp.path().join("nix/store");
        let repo_dir = tmp.path().join("repo");
        let state_dir = tmp.path().join("target-state");
        let esp_dir = tmp.path().join("target-esp");

        let seed = [0x99; 32];
        let pubkey = public_key_from_seed(&seed);

        let pkg = store_root.join("aaa-minos-system-1.0");
        fs::create_dir_all(pkg.join("bin")).unwrap();
        fs::write(pkg.join("bin/init"), vec![0x55; 4096]).unwrap();

        let uki = tmp.path().join("minos-gen1.efi");
        let rescue = tmp.path().join("minos-rescue.efi");
        fs::write(&uki, b"gen1-signed-uki").unwrap();
        fs::write(&rescue, b"rescue-signed-uki").unwrap();

        publish_release(&PublishOptions {
            repo_dir: repo_dir.clone(),
            store_root,
            store_paths: vec![pkg],
            uki_path: uki,
            rescue_uki_path: Some(rescue),
            generation: 1,
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            publisher_seed: seed,
            timestamp: 1000,
        })
        .unwrap();

        let res = seed_initial_install(&SeedInstallOptions {
            repo_dir,
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            now: 1005,
        })
        .unwrap();

        assert_eq!(res.installed_generation, 1);
        assert_eq!(res.blobs_seeded, 1);
        assert!(esp_dir.join("EFI/Linux/minos-gen1.efi").exists());
        assert!(!esp_dir.join("EFI/Linux/minos-gen1+3.efi").exists());
        assert!(esp_dir.join("EFI/Linux/minos-rescue.efi").exists());

        let loader = fs::read_to_string(esp_dir.join("loader/loader.conf")).unwrap();
        assert!(loader.contains("default minos-gen*"));
        assert!(loader.contains("editor no"));

        let machine_id = fs::read_to_string(state_dir.join("persist/current/etc/machine-id")).unwrap();
        assert_eq!(machine_id.trim().len(), 32);
    }
}

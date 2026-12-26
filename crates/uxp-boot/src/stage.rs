//! Atomic OS update staging: signature verification, watermark advance, XFS reflink checkpoint, and FAT32 UKI staging.

use crate::release::{PUBKEY_LEN, RollbackWatermark, SignedRelease};
use crate::{BootError, atomic_write_bytes, sync_dir, sync_filesystem};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static CKPT_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct StageUpdateOptions {
    pub state_dir: PathBuf,
    pub esp_dir: PathBuf,
    pub release: SignedRelease,
    pub uki_bytes: Vec<u8>,
    pub trusted_keys: Vec<[u8; PUBKEY_LEN]>,
    pub current_generation: Option<u64>,
    pub now: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageUpdateResult {
    pub staged_generation: u64,
    pub uki_dest_path: PathBuf,
    pub persist_checkpoint: Option<PathBuf>,
    pub watermark: u64,
}

/// Verify and atomically stage a candidate OS update onto ESP and persistent state.
///
/// Guarantees:
/// 1. Publisher signature + UKI BLAKE3 digest + monotonic watermark (`gen > watermark`) are verified first.
/// 2. `<state>/persist/current` is checkpointed to `<state>/persist/gen-<N>` via XFS reflink
///    (`cp -a --reflink=always`, with recursive copy fallback when reflinks are unsupported).
/// 3. Candidate UKI is staged atomically (`<esp>/.staging/minos-gen<N+1>.tmp` -> `fsync` ->
///    `rename` -> `<esp>/EFI/Linux/minos-gen<N+1>+3.efi` -> `fsync(EFI/Linux)`), never modifying
///    or deleting the blessed `minos-gen<N>.efi`.
/// 4. Watermark is persisted ONLY after checkpointing, optional `sbsign`, and ESP UKI staging succeed.
pub fn stage_update(opts: &StageUpdateOptions) -> Result<StageUpdateResult, BootError> {
    let actual_uki_hash = *blake3::hash(&opts.uki_bytes).as_bytes();
    if actual_uki_hash != opts.release.statement.uki_hash {
        return Err(BootError::UkiHashMismatch);
    }

    let mut wm = RollbackWatermark::load_or_init(&opts.state_dir)?;
    let prev_gen = opts
        .current_generation
        .or(wm.blessed_generation)
        .or_else(|| {
            wm.pinned
                .iter()
                .filter(|p| p.generation < opts.release.statement.generation)
                .map(|p| p.generation)
                .max()
        });

    wm.admit_remote_release(&opts.release, &opts.trusted_keys, opts.now)?;

    let new_gen = opts.release.statement.generation;
    let persist_current = opts.state_dir.join("persist/current");
    let persist_checkpoint = match prev_gen {
        Some(prev) if persist_current.exists() => {
            let dst = opts.state_dir.join(format!("persist/gen-{prev}"));
            checkpoint_persist_dir(&persist_current, &dst)?;
            Some(dst)
        }
        _ => None,
    };

    // Only AFTER verifying the publisher's ML-DSA-65 signature and canonical UKI BLAKE3 digest,
    // PE-sign the UKI locally with this machine's hardware-local Secure Boot `db.key` (if present).
    let signed_uki_bytes =
        crate::secure_boot::sign_efi_with_device_key_if_available(&opts.state_dir, &opts.uki_bytes)?;
    let uki_dest_path = stage_uki_atomically(&opts.esp_dir, new_gen, &signed_uki_bytes)?;
    let _ = crate::kargs::propagate_cached_addon_to_uki(&opts.state_dir, &uki_dest_path);

    // Persist watermark ONLY after checkpoint + optional sbsign + ESP UKI staging all succeed,
    // preventing permanent rollback-watermark lockout if /boot is unmounted or full.
    wm.save(&opts.state_dir)?;

    Ok(StageUpdateResult {
        staged_generation: new_gen,
        uki_dest_path,
        persist_checkpoint,
        watermark: wm.watermark,
    })
}

/// Stage candidate UKI atomically on FAT32 ESP:
/// `<esp>/.staging/minos-gen<gen>.tmp` -> `sync_all` -> `rename` -> `<esp>/EFI/Linux/minos-gen<gen>+3.efi` -> `sync_dir`.
pub fn stage_uki_atomically(
    esp_dir: &Path,
    generation: u64,
    uki_bytes: &[u8],
) -> Result<PathBuf, BootError> {
    let staging_dir = esp_dir.join(".staging");
    let efi_linux_dir = esp_dir.join("EFI/Linux");
    fs::create_dir_all(&staging_dir).map_err(|e| BootError::io(&staging_dir, e))?;
    fs::create_dir_all(&efi_linux_dir).map_err(|e| BootError::io(&efi_linux_dir, e))?;

    let tmp_path = staging_dir.join(format!("minos-gen{generation}.tmp"));
    let dest_path = efi_linux_dir.join(format!("minos-gen{generation}+3.efi"));

    {
        let mut file = File::create(&tmp_path).map_err(|e| BootError::io(&tmp_path, e))?;
        file.write_all(uki_bytes)
            .map_err(|e| BootError::io(&tmp_path, e))?;
        file.sync_all().map_err(|e| BootError::io(&tmp_path, e))?;
    }

    fs::rename(&tmp_path, &dest_path).map_err(|e| BootError::io(&dest_path, e))?;
    sync_dir(&efi_linux_dir)?;
    Ok(dest_path)
}

/// Checkpoint `src` (`<state>/persist/current`) to `dst` (`<state>/persist/gen-<N>`).
/// Uses `cp -a --reflink=always` on XFS and falls back to recursive copy when reflinks are unsupported.
pub fn checkpoint_persist_dir(src: &Path, dst: &Path) -> Result<(), BootError> {
    let parent = dst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| BootError::io(parent, e))?;

    let name = dst.file_name().and_then(|n| n.to_str()).unwrap_or("gen");
    let seq = CKPT_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp_dst = parent.join(format!(".{name}.tmp.{pid}.{seq}"));
    let backup_dst = parent.join(format!(".{name}.bak.{pid}.{seq}"));
    if fs::symlink_metadata(&tmp_dst).is_ok() {
        fs::remove_dir_all(&tmp_dst).map_err(|e| BootError::io(&tmp_dst, e))?;
    }
    if fs::symlink_metadata(&backup_dst).is_ok() {
        fs::remove_dir_all(&backup_dst).map_err(|e| BootError::io(&backup_dst, e))?;
    }
    fs::create_dir_all(&tmp_dst).map_err(|e| BootError::io(&tmp_dst, e))?;

    let src_dot = format!("{}/.", src.display());
    let cp_ok = Command::new("cp")
        .arg("-a")
        .arg("--reflink=always")
        .arg(&src_dot)
        .arg(&tmp_dst)
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false);

    if !cp_ok {
        if fs::symlink_metadata(&tmp_dst).is_ok() {
            fs::remove_dir_all(&tmp_dst).map_err(|e| BootError::io(&tmp_dst, e))?;
        }
        if let Err(e) = copy_dir_recursive(src, &tmp_dst) {
            let _ = fs::remove_dir_all(&tmp_dst);
            return Err(e);
        }
    }

    // `cp` does not fsync; the copy must be durable before it takes the destination name.
    sync_filesystem(&tmp_dst)?;

    let had_existing = fs::symlink_metadata(dst).is_ok();
    if had_existing {
        fs::rename(dst, &backup_dst).map_err(|e| {
            let _ = fs::remove_dir_all(&tmp_dst);
            BootError::io(dst, e)
        })?;
    }
    if let Err(e) = fs::rename(&tmp_dst, dst) {
        if had_existing {
            let _ = fs::rename(&backup_dst, dst);
        }
        let _ = fs::remove_dir_all(&tmp_dst);
        return Err(BootError::io(dst, e));
    }
    sync_dir(parent)?;
    if had_existing {
        let _ = fs::remove_dir_all(&backup_dst);
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), BootError> {
    let meta = fs::symlink_metadata(src).map_err(|e| BootError::io(src, e))?;
    fs::create_dir_all(dst).map_err(|e| BootError::io(dst, e))?;

    for entry in fs::read_dir(src).map_err(|e| BootError::io(src, e))? {
        let entry = entry.map_err(|e| BootError::io(src, e))?;
        let entry_path = entry.path();
        let target_path = dst.join(entry.file_name());
        let file_type = entry.file_type().map_err(|e| BootError::io(&entry_path, e))?;

        if file_type.is_dir() {
            copy_dir_recursive(&entry_path, &target_path)?;
        } else if file_type.is_symlink() {
            #[cfg(unix)]
            {
                let link_target = fs::read_link(&entry_path).map_err(|e| BootError::io(&entry_path, e))?;
                std::os::unix::fs::symlink(&link_target, &target_path)
                    .map_err(|e| BootError::io(&target_path, e))?;
            }
            #[cfg(not(unix))]
            {
                let data = fs::read(&entry_path).map_err(|e| BootError::io(&entry_path, e))?;
                atomic_write_bytes(&target_path, &data)?;
            }
        } else if file_type.is_file() {
            let data = fs::read(&entry_path).map_err(|e| BootError::io(&entry_path, e))?;
            atomic_write_bytes(&target_path, &data)?;
            let emeta = fs::symlink_metadata(&entry_path).map_err(|e| BootError::io(&entry_path, e))?;
            fs::set_permissions(&target_path, emeta.permissions())
                .map_err(|e| BootError::io(&target_path, e))?;
        } else {
            tracing::warn!(
                path = %entry_path.display(),
                "skipping special non-regular file during persist checkpoint"
            );
        }
    }
    fs::set_permissions(dst, meta.permissions()).map_err(|e| BootError::io(dst, e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::{ReleaseStatement, public_key_from_seed, sign_release};
    use tempfile::TempDir;

    fn digest(tag: u8) -> [u8; 32] {
        *blake3::hash(&[tag; 12]).as_bytes()
    }

    #[test]
    fn stages_candidate_uki_checkpoint_and_preserves_blessed_uki() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let esp = tmp.path().join("esp");
        let seed = [0x21; 32];
        let pk = public_key_from_seed(&seed);

        // Seed blessed gen 42 + /persist/current state
        let uki42 = b"blessed-uki-42";
        let rel42 = sign_release(
            ReleaseStatement {
                generation: 42,
                root_cid: digest(42),
                uki_hash: *blake3::hash(uki42).as_bytes(),
                rescue_uki_hash: None,
                timestamp: 1000,
            },
            &seed,
        )
        .unwrap();
        let mut wm = RollbackWatermark::default();
        wm.admit_remote_release(&rel42, &[pk], 1000).unwrap();
        wm.blessed_generation = Some(42);
        wm.pinned[0].blessed = true;
        wm.save(&state).unwrap();

        let blessed_path = esp.join("EFI/Linux/minos-gen42.efi");
        atomic_write_bytes(&blessed_path, uki42).unwrap();

        let current_dir = state.join("persist/current");
        atomic_write_bytes(&current_dir.join("etc/machine-id"), b"abc123\n").unwrap();
        atomic_write_bytes(&current_dir.join("var/lib/uxp/node.json"), b"{\"id\":1}\n").unwrap();

        // Stage gen 43
        let uki43 = b"candidate-uki-43-payload";
        let rel43 = sign_release(
            ReleaseStatement {
                generation: 43,
                root_cid: digest(43),
                uki_hash: *blake3::hash(uki43).as_bytes(),
                rescue_uki_hash: None,
                timestamp: 2000,
            },
            &seed,
        )
        .unwrap();

        let res = stage_update(&StageUpdateOptions {
            state_dir: state.clone(),
            esp_dir: esp.clone(),
            release: rel43,
            uki_bytes: uki43.to_vec(),
            trusted_keys: vec![pk],
            current_generation: None,
            now: 2000,
        })
        .unwrap();

        assert_eq!(res.staged_generation, 43);
        assert_eq!(res.watermark, 43);
        assert_eq!(res.uki_dest_path, esp.join("EFI/Linux/minos-gen43+3.efi"));
        assert_eq!(fs::read(&res.uki_dest_path).unwrap(), uki43);
        assert!(!esp.join(".staging/minos-gen43.tmp").exists());

        // Blessed gen 42 UKI was untouched
        assert_eq!(fs::read(&blessed_path).unwrap(), uki42);

        // /persist/gen-42 checkpoint matches /persist/current
        let ckpt = res.persist_checkpoint.expect("should create persist checkpoint");
        assert_eq!(ckpt, state.join("persist/gen-42"));
        assert_eq!(fs::read(ckpt.join("etc/machine-id")).unwrap(), b"abc123\n");
        assert_eq!(
            fs::read(ckpt.join("var/lib/uxp/node.json")).unwrap(),
            b"{\"id\":1}\n"
        );

        // Both gen 42 and gen 43 remain pinned in watermark
        let wm_after = RollbackWatermark::load_or_init(&state).unwrap();
        assert!(wm_after.is_locally_pinned(42, &digest(42)));
        assert!(wm_after.is_locally_pinned(43, &digest(43)));
    }

    #[test]
    fn rejects_uki_hash_mismatch_without_touching_esp() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let esp = tmp.path().join("esp");
        let seed = [0x22; 32];
        let pk = public_key_from_seed(&seed);

        let rel = sign_release(
            ReleaseStatement {
                generation: 10,
                root_cid: digest(10),
                uki_hash: digest(99),
                rescue_uki_hash: None,
                timestamp: 1000,
            },
            &seed,
        )
        .unwrap();

        let err = stage_update(&StageUpdateOptions {
            state_dir: state.clone(),
            esp_dir: esp.clone(),
            release: rel,
            uki_bytes: b"different-uki".to_vec(),
            trusted_keys: vec![pk],
            current_generation: None,
            now: 1000,
        })
        .unwrap_err();

        assert!(matches!(err, BootError::UkiHashMismatch));
        assert!(!esp.join("EFI/Linux/minos-gen10+3.efi").exists());
    }

    #[test]
    fn stage_update_does_not_advance_watermark_when_esp_staging_fails() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        // Make ESP path a regular file so directory creation / atomic UKI staging fails.
        let invalid_esp = tmp.path().join("not-a-dir-esp");
        fs::write(&invalid_esp, b"unmounted-esp-marker").unwrap();

        let seed = [0x23; 32];
        let pk = public_key_from_seed(&seed);

        let uki1 = b"blessed-uki-1";
        let rel1 = sign_release(
            ReleaseStatement {
                generation: 1,
                root_cid: digest(1),
                uki_hash: *blake3::hash(uki1).as_bytes(),
                rescue_uki_hash: None,
                timestamp: 1000,
            },
            &seed,
        )
        .unwrap();
        let mut wm = RollbackWatermark::default();
        wm.admit_remote_release(&rel1, &[pk], 1000).unwrap();
        wm.blessed_generation = Some(1);
        wm.pinned[0].blessed = true;
        wm.save(&state).unwrap();

        let uki2 = b"candidate-uki-2";
        let rel2 = sign_release(
            ReleaseStatement {
                generation: 2,
                root_cid: digest(2),
                uki_hash: *blake3::hash(uki2).as_bytes(),
                rescue_uki_hash: None,
                timestamp: 2000,
            },
            &seed,
        )
        .unwrap();

        let err = stage_update(&StageUpdateOptions {
            state_dir: state.clone(),
            esp_dir: invalid_esp,
            release: rel2,
            uki_bytes: uki2.to_vec(),
            trusted_keys: vec![pk],
            current_generation: Some(1),
            now: 2000,
        })
        .unwrap_err();
        assert!(matches!(err, BootError::Io { .. }));

        let wm_after = RollbackWatermark::load_or_init(&state).unwrap();
        assert_eq!(wm_after.watermark, 1);
        assert_eq!(wm_after.pinned.len(), 1);
    }
}

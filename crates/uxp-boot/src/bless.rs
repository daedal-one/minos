//! Boot blessing and garbage collection (`uxp-boot bless`).
//!
//! Marks the currently booted generation as blessed, renames its `+tries` UKI
//! to `minos-gen<N>.efi`, retains `N` and the last good generation before it, and prunes
//! every other older pin, its ESP UKIs, `<state>/persist/gen-<old>` checkpoints, and surplus `persist/failed-<N>` states.

use crate::release::RollbackWatermark;
use crate::{BootError, sync_dir};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct BlessOptions {
    pub state_dir: PathBuf,
    pub esp_dir: PathBuf,
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlessResult {
    pub blessed_generation: u64,
    pub blessed_uki: PathBuf,
    pub unpinned_generations: Vec<u64>,
    pub pruned_ukis: Vec<PathBuf>,
    pub pruned_checkpoints: Vec<PathBuf>,
}

/// Bless `opts.generation`, keep the newest older generation that was itself blessed as the fallback,
/// and unpin and prune all other older generations, including any that failed or never ran.
pub fn bless_generation(opts: &BlessOptions) -> Result<BlessResult, BootError> {
    let mut wm = RollbackWatermark::load_or_init(&opts.state_dir)?;
    if wm.find_pinned(opts.generation).is_none() {
        return Err(BootError::NotAdmitted {
            generation: opts.generation,
        });
    }

    let efi_linux_dir = opts.esp_dir.join("EFI/Linux");
    let blessed_uki = bless_esp_uki(&efi_linux_dir, opts.generation)?;

    // A deliberate boot of an older generation than the blessed one must not unpin the newer
    // one (still the default boot entry) or forget that it succeeded.
    if wm.blessed_generation.is_some_and(|b| b > opts.generation) {
        update_status_snapshot(&opts.state_dir, opts.generation);
        return Ok(BlessResult {
            blessed_generation: opts.generation,
            blessed_uki,
            unpinned_generations: Vec::new(),
            pruned_ukis: Vec::new(),
            pruned_checkpoints: Vec::new(),
        });
    }

    wm.blessed_generation = Some(opts.generation);
    for p in &mut wm.pinned {
        // Older generations keep their flag: it records that they once booted healthy.
        p.blessed |= p.generation == opts.generation;
    }

    // Retain the current generation and one fallback. Falling back does not re-bless the older
    // entry, so a failed candidate can still be pinned here and must not displace the last good
    // one. State written before the flag was kept has no blessed predecessor: use the newest pin.
    let mut retained = BTreeSet::new();
    retained.insert(opts.generation);
    if let Some(prev) = wm
        .pinned
        .iter()
        .filter(|p| p.generation < opts.generation)
        .max_by_key(|p| (p.blessed, p.generation))
        .map(|p| p.generation)
    {
        retained.insert(prev);
    }

    let mut unpinned_generations = Vec::new();
    wm.pinned.retain(|p| {
        if retained.contains(&p.generation) {
            true
        } else {
            unpinned_generations.push(p.generation);
            false
        }
    });
    wm.save(&opts.state_dir)?;

    let pruned_ukis = prune_old_ukis(&efi_linux_dir, opts.generation, &retained)?;
    let pruned_checkpoints =
        prune_old_checkpoints(&opts.state_dir.join("persist"), opts.generation, &retained)?;
    crate::persist::prune_failed_states(&opts.state_dir.join("persist"))?;

    // Reclaim unreferenced CAS blobs/EROFS images once manifests exist, and update status snapshot.
    let _ = crate::repo::gc_unpinned_store_objects(&opts.state_dir);
    update_status_snapshot(&opts.state_dir, opts.generation);

    Ok(BlessResult {
        blessed_generation: opts.generation,
        blessed_uki,
        unpinned_generations,
        pruned_ukis,
        pruned_checkpoints,
    })
}

fn update_status_snapshot(state_dir: &Path, generation: u64) {
    let status_path = crate::repo::update_status_path(state_dir);
    if let Ok(raw) = fs::read(&status_path)
        && let Ok(mut snap) = serde_json::from_slice::<crate::repo::UpdateStatusSnapshot>(&raw)
    {
        snap.current_generation = Some(generation);
        if snap.staged_generation == Some(generation) {
            snap.staged_generation = None;
        }
        let _ = crate::repo::write_update_status(state_dir, &snap);
    }
}

fn bless_esp_uki(efi_linux_dir: &Path, generation: u64) -> Result<PathBuf, BootError> {
    let blessed_path = efi_linux_dir.join(format!("minos-gen{generation}.efi"));
    if !efi_linux_dir.exists() {
        return Ok(blessed_path);
    }

    let mut candidate: Option<PathBuf> = None;
    for entry in fs::read_dir(efi_linux_dir).map_err(|e| BootError::io(efi_linux_dir, e))? {
        let entry = entry.map_err(|e| BootError::io(efi_linux_dir, e))?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if let Some((gen_id, has_tries)) = parse_uki_filename(name_str)
            && gen_id == generation
            && has_tries
        {
            candidate = Some(entry.path());
            break;
        }
    }

    if let Some(cand) = candidate {
        fs::rename(&cand, &blessed_path).map_err(|e| BootError::io(&blessed_path, e))?;
        consolidate_blessed_extra_dirs(efi_linux_dir, generation);
        sync_dir(efi_linux_dir)?;
    }

    Ok(blessed_path)
}

/// Consolidate any `minos-gen<N>+*.efi.extra.d` directories into `minos-gen<N>.efi.extra.d`
/// regardless of how many boot-count renames (`+3` -> `+2-1`) `systemd-boot` performed.
fn consolidate_blessed_extra_dirs(efi_linux_dir: &Path, generation: u64) {
    let canonical_name = format!("minos-gen{generation}.efi.extra.d");
    let canonical_path = efi_linux_dir.join(&canonical_name);
    let Ok(entries) = fs::read_dir(efi_linux_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(name_str) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(uki_name) = name_str.strip_suffix(".extra.d") else {
            continue;
        };
        if let Some((gen_id, has_tries)) = parse_uki_filename(uki_name)
            && gen_id == generation
            && has_tries
        {
            let counted_dir = entry.path();
            if !canonical_path.exists() {
                let _ = fs::rename(&counted_dir, &canonical_path);
            } else {
                let _ = fs::remove_dir_all(&counted_dir);
            }
        }
    }
}

fn prune_old_ukis(
    efi_linux_dir: &Path,
    current_gen: u64,
    retained: &BTreeSet<u64>,
) -> Result<Vec<PathBuf>, BootError> {
    let mut pruned = Vec::new();
    if !efi_linux_dir.exists() {
        return Ok(pruned);
    }

    for entry in fs::read_dir(efi_linux_dir).map_err(|e| BootError::io(efi_linux_dir, e))? {
        let entry = entry.map_err(|e| BootError::io(efi_linux_dir, e))?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if let Some(uki_name) = name_str.strip_suffix(".extra.d") {
            if let Some((gen_id, _)) = parse_uki_filename(uki_name)
                && gen_id < current_gen
                && !retained.contains(&gen_id)
                && entry.path().is_dir()
            {
                let _ = fs::remove_dir_all(entry.path());
            }
            continue;
        }
        let Some((gen_id, _)) = parse_uki_filename(name_str) else {
            // Never remove minos-rescue.efi or unrelated EFI files.
            continue;
        };
        if gen_id < current_gen && !retained.contains(&gen_id) {
            let path = entry.path();
            fs::remove_file(&path).map_err(|e| BootError::io(&path, e))?;
            let extra_dir = efi_linux_dir.join(format!("{name_str}.extra.d"));
            if extra_dir.is_dir() {
                let _ = fs::remove_dir_all(&extra_dir);
            }
            pruned.push(path);
        }
    }
    if !pruned.is_empty() {
        sync_dir(efi_linux_dir)?;
    }
    Ok(pruned)
}

fn prune_old_checkpoints(
    persist_dir: &Path,
    current_gen: u64,
    retained: &BTreeSet<u64>,
) -> Result<Vec<PathBuf>, BootError> {
    let mut pruned = Vec::new();
    if !persist_dir.exists() {
        return Ok(pruned);
    }

    for entry in fs::read_dir(persist_dir).map_err(|e| BootError::io(persist_dir, e))? {
        let entry = entry.map_err(|e| BootError::io(persist_dir, e))?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(gen_id) = name_str.strip_prefix("gen-").and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        if gen_id < current_gen && !retained.contains(&gen_id) {
            let file_type = entry
                .file_type()
                .map_err(|e| BootError::io(entry.path(), e))?;
            if file_type.is_dir() {
                let path = entry.path();
                fs::remove_dir_all(&path).map_err(|e| BootError::io(&path, e))?;
                pruned.push(path);
            }
        }
    }
    if !pruned.is_empty() {
        sync_dir(persist_dir)?;
    }
    Ok(pruned)
}

fn is_valid_boot_counter(counter: &str) -> bool {
    if let Some((left, right)) = counter.split_once('-') {
        !left.is_empty()
            && left.bytes().all(|b| b.is_ascii_digit())
            && !right.is_empty()
            && right.bytes().all(|b| b.is_ascii_digit())
    } else {
        !counter.is_empty() && counter.bytes().all(|b| b.is_ascii_digit())
    }
}

/// Parse `minos-gen<N>.efi` -> `Some((N, false))` or `minos-gen<N>+<tries>.efi` -> `Some((N, true))`
/// (case-insensitive `.efi` suffix for FAT32).
pub fn parse_uki_filename(name: &str) -> Option<(u64, bool)> {
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with(".efi") {
        return None;
    }
    let stem = &name[..name.len() - 4];
    let rest = stem.strip_prefix("minos-gen")?;
    if let Some((gen_str, tries)) = rest.split_once('+') {
        if gen_str.is_empty()
            || !gen_str.bytes().all(|b| b.is_ascii_digit())
            || !is_valid_boot_counter(tries)
        {
            return None;
        }
        let gen_id = gen_str.parse::<u64>().ok()?;
        Some((gen_id, true))
    } else {
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let gen_id = rest.parse::<u64>().ok()?;
        Some((gen_id, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomic_write_bytes;
    use crate::release::{ReleaseStatement, public_key_from_seed, sign_release};
    use tempfile::TempDir;

    fn digest(tag: u8) -> [u8; 32] {
        *blake3::hash(&[tag; 10]).as_bytes()
    }

    #[test]
    fn bless_marks_current_unpins_n_minus_2_and_prunes_old_artifacts() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let esp = tmp.path().join("esp");
        let seed = [0x61; 32];
        let pk = public_key_from_seed(&seed);

        let mut wm = RollbackWatermark::default();
        for g in [41u64, 42, 43] {
            let rel = sign_release(
                ReleaseStatement {
                    generation: g,
                    root_cid: digest(g as u8),
                    uki_hash: digest((g + 100) as u8),
                    rescue_uki_hash: None,
                    timestamp: 1000 + g,
                },
                &seed,
            )
            .unwrap();
            wm.admit_remote_release(&rel, &[pk], 1000 + g).unwrap();
        }
        wm.blessed_generation = Some(42);
        wm.pinned[1].blessed = true;
        wm.save(&state).unwrap();

        let efi_linux = esp.join("EFI/Linux");
        atomic_write_bytes(&efi_linux.join("minos-gen41.efi"), b"uki41").unwrap();
        atomic_write_bytes(&efi_linux.join("minos-gen42.efi"), b"uki42").unwrap();
        atomic_write_bytes(&efi_linux.join("minos-gen43+2-1.efi"), b"uki43").unwrap();
        atomic_write_bytes(&efi_linux.join("minos-rescue.efi"), b"rescue").unwrap();

        atomic_write_bytes(&state.join("persist/gen-41/marker"), b"41").unwrap();
        atomic_write_bytes(&state.join("persist/gen-42/marker"), b"42").unwrap();
        atomic_write_bytes(&state.join("persist/current/marker"), b"43").unwrap();

        let res = bless_generation(&BlessOptions {
            state_dir: state.clone(),
            esp_dir: esp.clone(),
            generation: 43,
        })
        .unwrap();

        assert_eq!(res.blessed_generation, 43);
        assert_eq!(res.blessed_uki, efi_linux.join("minos-gen43.efi"));
        assert!(res.blessed_uki.exists());
        assert!(!efi_linux.join("minos-gen43+2-1.efi").exists());
        assert_eq!(res.unpinned_generations, vec![41]);
        assert_eq!(res.pruned_ukis, vec![efi_linux.join("minos-gen41.efi")]);
        assert_eq!(res.pruned_checkpoints, vec![state.join("persist/gen-41")]);

        // 42, 43, rescue, and current remain intact
        assert!(efi_linux.join("minos-gen42.efi").exists());
        assert!(efi_linux.join("minos-rescue.efi").exists());
        assert!(state.join("persist/gen-42/marker").exists());
        assert!(state.join("persist/current/marker").exists());

        let wm_after = RollbackWatermark::load_or_init(&state).unwrap();
        assert_eq!(wm_after.blessed_generation, Some(43));
        assert!(wm_after.find_pinned(41).is_none());
        assert!(wm_after.find_pinned(42).is_some());
        assert!(wm_after.find_pinned(43).unwrap().blessed);
    }

    /// 41 is blessed, 42 was staged but never blessed, 43 is up for blessing.
    fn unblessed_42_between_good_41_and_43(tmp: &TempDir) -> (PathBuf, PathBuf) {
        let state = tmp.path().join("state");
        let esp = tmp.path().join("esp");
        let seed = [0x62; 32];
        let pk = public_key_from_seed(&seed);
        let mut wm = RollbackWatermark::default();
        for g in [41u64, 42, 43] {
            let rel = sign_release(
                ReleaseStatement {
                    generation: g,
                    root_cid: digest(g as u8),
                    uki_hash: digest((g + 100) as u8),
                    rescue_uki_hash: None,
                    timestamp: 1000 + g,
                },
                &seed,
            )
            .unwrap();
            wm.admit_remote_release(&rel, &[pk], 1000 + g).unwrap();
        }
        wm.blessed_generation = Some(41);
        wm.pinned[0].blessed = true;
        wm.save(&state).unwrap();

        let efi_linux = esp.join("EFI/Linux");
        atomic_write_bytes(&efi_linux.join("minos-gen41.efi"), b"uki41").unwrap();
        atomic_write_bytes(&efi_linux.join("minos-gen42+0-3.efi"), b"uki42").unwrap();
        atomic_write_bytes(&efi_linux.join("minos-gen43+2-1.efi"), b"uki43").unwrap();
        atomic_write_bytes(&state.join("persist/gen-41/marker"), b"41").unwrap();
        (state, esp)
    }

    #[test]
    fn bless_keeps_last_good_generation_instead_of_a_failed_one() {
        let tmp = TempDir::new().unwrap();
        let (state, esp) = unblessed_42_between_good_41_and_43(&tmp);
        let efi_linux = esp.join("EFI/Linux");
        let opts = BlessOptions {
            state_dir: state.clone(),
            esp_dir: esp.clone(),
            generation: 43,
        };

        let res = bless_generation(&opts).unwrap();
        assert_eq!(res.unpinned_generations, vec![42]);
        assert_eq!(res.pruned_ukis, vec![efi_linux.join("minos-gen42+0-3.efi")]);
        assert!(res.pruned_checkpoints.is_empty());

        // Blessing 43 again must not forget that 41 is the fallback.
        assert!(bless_generation(&opts).unwrap().unpinned_generations.is_empty());

        assert!(efi_linux.join("minos-gen41.efi").exists());
        assert!(efi_linux.join("minos-gen43.efi").exists());
        assert!(state.join("persist/gen-41/marker").exists());
        let wm = RollbackWatermark::load_or_init(&state).unwrap();
        assert_eq!(wm.blessed_generation, Some(43));
        assert!(wm.find_pinned(41).unwrap().blessed);
        assert!(wm.find_pinned(42).is_none());
        assert!(wm.find_pinned(43).unwrap().blessed);
    }

    #[test]
    fn bless_without_a_blessed_predecessor_keeps_the_newest_pin() {
        let tmp = TempDir::new().unwrap();
        let (state, esp) = unblessed_42_between_good_41_and_43(&tmp);
        // Older versions cleared the flag on every generation but the current one.
        let mut wm = RollbackWatermark::load_or_init(&state).unwrap();
        wm.pinned[0].blessed = false;
        wm.save(&state).unwrap();

        let res = bless_generation(&BlessOptions {
            state_dir: state.clone(),
            esp_dir: esp,
            generation: 43,
        })
        .unwrap();
        assert_eq!(res.unpinned_generations, vec![41]);
    }

    #[test]
    fn parse_uki_filename_handles_fat32_case_and_validates_tries() {
        assert_eq!(parse_uki_filename("minos-gen42.EFI"), Some((42, false)));
        assert_eq!(parse_uki_filename("minos-gen43+3.Efi"), Some((43, true)));
        assert_eq!(parse_uki_filename("minos-gen43+2-1.efi"), Some((43, true)));
        assert_eq!(parse_uki_filename("minos-gen43+abc.efi"), None);
        assert_eq!(parse_uki_filename("minos-gen43+.efi"), None);
        assert_eq!(parse_uki_filename("minos-gen+43.efi"), None);
        assert_eq!(parse_uki_filename("minos-rescue.efi"), None);
    }

    #[cfg(unix)]
    #[test]
    fn prune_old_checkpoints_ignores_symlinks() {
        let tmp = TempDir::new().unwrap();
        let persist = tmp.path().join("persist");
        let external_dir = tmp.path().join("do-not-delete");
        fs::create_dir_all(&persist).unwrap();
        fs::create_dir_all(&external_dir).unwrap();
        atomic_write_bytes(&external_dir.join("keep.txt"), b"important").unwrap();

        std::os::unix::fs::symlink(&external_dir, persist.join("gen-1")).unwrap();
        let retained = BTreeSet::from([2u64, 3u64]);
        let pruned = prune_old_checkpoints(&persist, 3, &retained).unwrap();

        assert!(pruned.is_empty());
        assert!(external_dir.join("keep.txt").exists());
    }
}

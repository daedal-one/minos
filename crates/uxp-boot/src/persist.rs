//! Rollback of `<state>/persist/current` after a failed update.
//!
//! `persist/current/state-generation.json` records the generation that last ran on the state and
//! the generation whose `persist/gen-<N>` snapshot it can be rolled back to. It lives inside the
//! directory it describes, so replacing the directory replaces the record in the same rename.
//!
//! The restore is driven only by this record, never by the rollback watermark (which stays
//! advanced after a failed update and would otherwise restore on every boot).

use crate::stage::checkpoint_persist_dir;
use crate::{BootError, atomic_write_json, sync_dir, sync_filesystem};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const MARKER_FILE: &str = "state-generation.json";
/// A complete restored copy, about to replace `current`.
const RESTORE_READY: &str = ".restore-ready";
/// A restored copy still being written; always safe to delete.
const RESTORE_STAGING: &str = ".restore-staging";
/// Number of displaced `failed-<N>` states kept by garbage collection.
const RETAINED_FAILED_STATES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateGeneration {
    /// Generation that last mounted `persist/current`.
    pub generation: u64,
    /// Last blessed generation that ran on the state before a newer one took it over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback_to: Option<u64>,
}

/// Points between two durable steps of a restore, used to simulate power loss.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Copied,
    Ready,
    Displaced,
}

pub fn marker_path(state_dir: &Path) -> PathBuf {
    state_dir.join("persist/current").join(MARKER_FILE)
}

/// `None` when the record is missing or unusable; callers must then leave the state alone.
fn read_marker(state_dir: &Path) -> Option<StateGeneration> {
    let path = marker_path(state_dir);
    let parsed = match fs::read(&path) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            tracing::info!(path = %path.display(), "no state generation record; keeping state");
            return None;
        }
        Err(e) => Err(e.to_string()),
    };
    parsed
        .inspect_err(|error| {
            tracing::warn!(path = %path.display(), %error, "unusable state generation record; keeping state");
        })
        .ok()
}

/// The snapshot to restore before `booting` runs, if any.
///
/// Only a newer generation that was never blessed counts as failed. A blessed one proves its
/// state is good, so deliberately booting an older generation keeps the current state.
fn restore_source(
    state_dir: &Path,
    marker: &StateGeneration,
    booting: u64,
    blessed: Option<u64>,
) -> Option<PathBuf> {
    if booting >= marker.generation || blessed.is_some_and(|b| b >= marker.generation) {
        return None;
    }
    let rollback_to = marker.rollback_to.filter(|&r| r <= booting)?;
    let snapshot = state_dir.join(format!("persist/gen-{rollback_to}"));
    fs::symlink_metadata(&snapshot)
        .is_ok_and(|m| m.is_dir())
        .then_some(snapshot)
}

/// Read-only preview of the restore [`enter_generation`] would perform.
pub fn pending_restore(state_dir: &Path, booting: u64, blessed: Option<u64>) -> Option<PathBuf> {
    restore_source(state_dir, &read_marker(state_dir)?, booting, blessed)
}

/// Prepare `persist/current` for `booting` and record it as the state's generation. Must run
/// before the state is exposed to the booting system. Returns the snapshot restored, if any.
pub fn enter_generation(
    state_dir: &Path,
    booting: u64,
    blessed: Option<u64>,
) -> Result<Option<PathBuf>, BootError> {
    enter_with_hook(state_dir, booting, blessed, &mut |_| Ok(()))
}

fn enter_with_hook(
    state_dir: &Path,
    booting: u64,
    blessed: Option<u64>,
    hook: &mut dyn FnMut(Step) -> Result<(), BootError>,
) -> Result<Option<PathBuf>, BootError> {
    recover_interrupted_restore(state_dir)?;
    let persist = state_dir.join("persist");
    let current = persist.join("current");
    fs::create_dir_all(&current).map_err(|e| BootError::io(&current, e))?;

    let record = |rollback_to| StateGeneration {
        generation: booting,
        rollback_to,
    };
    let Some(marker) = read_marker(state_dir) else {
        atomic_write_json(&marker_path(state_dir), &record(None))?;
        return Ok(None);
    };
    if booting == marker.generation {
        return Ok(None);
    }

    if booting > marker.generation {
        let rollback_to = if blessed.is_some_and(|b| b >= marker.generation) {
            // Snapshot exactly what the outgoing generation left behind; it supersedes the
            // one taken when the update was staged.
            let snapshot = persist.join(format!("gen-{}", marker.generation));
            checkpoint_persist_dir(&current, &snapshot)?;
            Some(marker.generation)
        } else {
            // The outgoing generation never proved itself; its state is not worth snapshotting.
            marker.rollback_to
        };
        atomic_write_json(&marker_path(state_dir), &record(rollback_to))?;
        return Ok(None);
    }

    let Some(source) = restore_source(state_dir, &marker, booting, blessed) else {
        tracing::info!(
            booting,
            last = marker.generation,
            "booting an older generation; keeping current state"
        );
        atomic_write_json(&marker_path(state_dir), &record(None))?;
        return Ok(None);
    };

    let staging = persist.join(RESTORE_STAGING);
    let ready = persist.join(RESTORE_READY);
    let rollback_to = marker.rollback_to.filter(|&r| r < booting);
    if let Err(error) = checkpoint_persist_dir(&source, &staging) {
        // `booting` is the generation known to work: running it on the failed generation's
        // state beats not booting at all (e.g. when the disk is full).
        tracing::error!(%error, "cannot roll persistent state back; keeping current state");
        let _ = fs::remove_dir_all(&staging);
        if let Err(error) = atomic_write_json(&marker_path(state_dir), &record(rollback_to)) {
            tracing::error!(%error, "cannot record the state generation");
        }
        return Ok(None);
    }
    hook(Step::Copied)?;
    atomic_write_json(&staging.join(MARKER_FILE), &record(rollback_to))?;
    sync_filesystem(&persist)?;
    fs::rename(&staging, &ready).map_err(|e| BootError::io(&ready, e))?;
    sync_dir(&persist)?;
    hook(Step::Ready)?;

    let displaced = unused_failed_path(&persist, marker.generation);
    fs::rename(&current, &displaced).map_err(|e| BootError::io(&displaced, e))?;
    sync_dir(&persist)?;
    hook(Step::Displaced)?;
    fs::rename(&ready, &current).map_err(|e| BootError::io(&current, e))?;
    sync_dir(&persist)?;

    tracing::warn!(
        booting,
        failed = marker.generation,
        kept = %displaced.display(),
        "rolled persistent state back after a failed update"
    );
    Ok(Some(source))
}

/// Finish or discard a restore cut short by power loss. Must run before anything creates an
/// empty `persist/current`.
pub fn recover_interrupted_restore(state_dir: &Path) -> Result<(), BootError> {
    let persist = state_dir.join("persist");
    let current = persist.join("current");
    let ready = persist.join(RESTORE_READY);
    if fs::symlink_metadata(&ready).is_ok() {
        if fs::symlink_metadata(&current).is_ok() {
            // Nothing was displaced yet; the decision is taken again from the record.
            fs::remove_dir_all(&ready).map_err(|e| BootError::io(&ready, e))?;
        } else {
            fs::rename(&ready, &current).map_err(|e| BootError::io(&current, e))?;
        }
        sync_dir(&persist)?;
    }
    let staging = persist.join(RESTORE_STAGING);
    if fs::symlink_metadata(&staging).is_ok() {
        fs::remove_dir_all(&staging).map_err(|e| BootError::io(&staging, e))?;
    }
    Ok(())
}

/// `failed-<N>`, or `failed-<N>-<k>` if generation `N` has already been displaced before.
fn unused_failed_path(persist: &Path, generation: u64) -> PathBuf {
    let mut path = persist.join(format!("failed-{generation}"));
    let mut attempt = 1u32;
    while fs::symlink_metadata(&path).is_ok() {
        attempt += 1;
        path = persist.join(format!("failed-{generation}-{attempt}"));
    }
    path
}

fn parse_failed_name(name: &str) -> Option<(u64, u32)> {
    let rest = name.strip_prefix("failed-")?;
    match rest.split_once('-') {
        Some((generation, attempt)) => Some((generation.parse().ok()?, attempt.parse().ok()?)),
        None => Some((rest.parse().ok()?, 1)),
    }
}

/// Remove all but the newest [`RETAINED_FAILED_STATES`] displaced states.
pub fn prune_failed_states(persist: &Path) -> Result<Vec<PathBuf>, BootError> {
    if !persist.exists() {
        return Ok(Vec::new());
    }
    let mut failed = Vec::new();
    for entry in fs::read_dir(persist).map_err(|e| BootError::io(persist, e))? {
        let entry = entry.map_err(|e| BootError::io(persist, e))?;
        let Some(key) = entry.file_name().to_str().and_then(parse_failed_name) else {
            continue;
        };
        if entry
            .file_type()
            .map_err(|e| BootError::io(entry.path(), e))?
            .is_dir()
        {
            failed.push((key, entry.path()));
        }
    }
    failed.sort();
    failed.truncate(failed.len().saturating_sub(RETAINED_FAILED_STATES));
    let mut pruned = Vec::new();
    for (_, path) in failed {
        fs::remove_dir_all(&path).map_err(|e| BootError::io(&path, e))?;
        pruned.push(path);
    }
    if !pruned.is_empty() {
        sync_dir(persist)?;
    }
    Ok(pruned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bless::{BlessOptions, bless_generation};
    use crate::initrd::{InitrdMountOptions, prepare_initrd_plan};
    use crate::release::{
        PUBKEY_LEN, ReleaseStatement, RollbackWatermark, public_key_from_seed, sign_release,
    };
    use crate::{encode_hex, ensure_state_layout};
    use tempfile::TempDir;

    const SEED: [u8; 32] = [0x5a; 32];

    struct Machine {
        tmp: TempDir,
        state: PathBuf,
        pk: [u8; PUBKEY_LEN],
    }

    fn image(generation: u64) -> Vec<u8> {
        let mut img = vec![0u8; 4096];
        img[1024..1028].copy_from_slice(&0xE0F5_E1E2u32.to_le_bytes());
        img[1036] = 12;
        img[1060] = 1;
        img[2048..2056].copy_from_slice(&generation.to_le_bytes());
        img
    }

    impl Machine {
        /// A fresh install of generation 1: admitted and blessed, never booted.
        fn install() -> Self {
            let tmp = TempDir::new().unwrap();
            let state = tmp.path().join("state");
            ensure_state_layout(&state).unwrap();
            let m = Self {
                tmp,
                state,
                pk: public_key_from_seed(&SEED),
            };
            m.admit(1);
            m.bless(1);
            m
        }

        fn admit(&self, generation: u64) {
            let release = sign_release(
                ReleaseStatement {
                    generation,
                    root_cid: *blake3::hash(&image(generation)).as_bytes(),
                    uki_hash: [generation as u8; 32],
                    rescue_uki_hash: None,
                    timestamp: generation,
                },
                &SEED,
            )
            .unwrap();
            let mut wm = RollbackWatermark::load_or_init(&self.state).unwrap();
            wm.admit_remote_release(&release, &[self.pk], generation)
                .unwrap();
            wm.save(&self.state).unwrap();
        }

        /// Admit `generation` and checkpoint the state for `running`, as `stage_update` does.
        fn stage(&self, running: u64, generation: u64) {
            self.admit(generation);
            let persist = self.state.join("persist");
            checkpoint_persist_dir(
                &persist.join("current"),
                &persist.join(format!("gen-{running}")),
            )
            .unwrap();
        }

        /// The initrd up to the point where state would be bind-mounted.
        fn boot(&self, generation: u64) -> Option<PathBuf> {
            let cid = *blake3::hash(&image(generation)).as_bytes();
            let hex = encode_hex(&cid);
            let images = self.state.join("cache/uxp/images");
            fs::create_dir_all(&images).unwrap();
            fs::write(images.join(format!("{hex}.erofs")), image(generation)).unwrap();
            let cmdline = self.tmp.path().join("cmdline");
            fs::write(
                &cmdline,
                format!(
                    "minos.gen={generation} minos.cid={hex} minos.state={}",
                    self.state.display()
                ),
            )
            .unwrap();
            let plan = prepare_initrd_plan(&InitrdMountOptions {
                cmdline_path: cmdline,
                sysroot: self.tmp.path().join("sysroot"),
                run_dir: self.tmp.path().join("run"),
                ..Default::default()
            })
            .unwrap();
            let restored =
                enter_generation(&plan.state_dir, plan.generation, plan.blessed_generation)
                    .unwrap();
            assert_eq!(plan.restored_persist_from, restored);
            restored
        }

        fn bless(&self, generation: u64) {
            bless_generation(&BlessOptions {
                state_dir: self.state.clone(),
                esp_dir: self.tmp.path().join("esp"),
                generation,
            })
            .unwrap();
        }

        fn boot_ok(&self, generation: u64) -> Option<PathBuf> {
            let restored = self.boot(generation);
            self.bless(generation);
            restored
        }

        fn write(&self, name: &str) {
            fs::write(self.state.join("persist/current").join(name), name).unwrap();
        }

        fn has(&self, name: &str) -> bool {
            self.state.join("persist/current").join(name).exists()
        }

        fn persisted(&self, rel: &str) -> bool {
            self.state.join("persist").join(rel).exists()
        }

        fn marker(&self) -> Option<StateGeneration> {
            read_marker(&self.state)
        }

        /// Generation 1 running with data, generation 2 staged, booted once and failed.
        fn failed_update() -> Self {
            let m = Self::install();
            assert_eq!(m.boot_ok(1), None);
            m.write("before-stage");
            m.stage(1, 2);
            m.write("after-stage");
            assert_eq!(m.boot(2), None);
            m.write("from-failed-2");
            m
        }

        fn assert_rolled_back_to_1(&self) {
            assert!(self.has("before-stage"));
            assert!(
                self.has("after-stage"),
                "snapshot must include changes up to reboot"
            );
            assert!(!self.has("from-failed-2"));
            assert!(self.persisted("failed-2/from-failed-2"));
            assert_eq!(
                self.marker(),
                Some(StateGeneration {
                    generation: 1,
                    rollback_to: None
                })
            );
        }
    }

    #[test]
    fn restores_once_and_keeps_files_saved_on_later_boots() {
        let m = Machine::failed_update();
        // Another attempt of the candidate must not re-snapshot its own state.
        assert_eq!(m.boot(2), None);
        assert!(m.boot(1).is_some());
        m.assert_rolled_back_to_1();

        for i in 0..4 {
            m.write(&format!("saved-{i}"));
            assert_eq!(m.boot(1), None);
            assert!(m.has(&format!("saved-{i}")));
            if i == 1 {
                m.bless(1);
            }
        }
        assert!(m.has("saved-0"));
        assert!(!m.persisted("failed-1"));
    }

    #[test]
    fn candidate_that_never_mounted_state_causes_no_restore() {
        let m = Machine::install();
        m.boot_ok(1);
        m.stage(1, 2);
        m.write("after-stage");
        assert_eq!(m.boot(1), None);
        assert!(m.has("after-stage"));
        assert!(!m.persisted("failed-2"));
    }

    #[test]
    fn a_later_failed_update_restores_again_once() {
        let m = Machine::failed_update();
        assert!(m.boot_ok(1).is_some());
        m.write("kept");
        m.stage(1, 3);
        assert_eq!(m.boot(3), None);
        m.write("from-failed-3");
        assert!(m.boot_ok(1).is_some());
        assert!(m.has("kept") && !m.has("from-failed-3"));
        assert!(m.persisted("failed-3/from-failed-3"));
        m.write("after-second");
        assert_eq!(m.boot(1), None);
        assert!(m.has("after-second"));
    }

    #[test]
    fn falling_back_to_an_untried_intermediate_candidate_restores_the_blessed_state() {
        let m = Machine::install();
        m.boot_ok(1);
        m.write("good");
        m.stage(1, 2);
        m.stage(1, 3);
        m.boot(3);
        m.write("from-failed-3");
        assert!(m.boot(2).is_some());
        assert!(m.has("good") && !m.has("from-failed-3"));
        // 2 now runs on 1's state and can itself be rolled back.
        m.write("from-failed-2");
        assert!(m.boot(1).is_some());
        assert!(m.has("good") && !m.has("from-failed-2"));
    }

    #[test]
    fn deliberate_older_boot_after_a_blessed_update_keeps_state_and_newer_pin() {
        let m = Machine::install();
        m.boot_ok(1);
        m.stage(1, 2);
        m.boot_ok(2);
        m.write("from-2");
        for _ in 0..2 {
            assert_eq!(m.boot_ok(1), None);
            assert!(m.has("from-2"));
        }
        let wm = RollbackWatermark::load_or_init(&m.state).unwrap();
        assert_eq!(wm.blessed_generation, Some(2));
        assert!(wm.find_pinned(2).is_some(), "2 must stay bootable");
        m.write("from-1");
        assert_eq!(m.boot_ok(2), None);
        assert!(m.has("from-1"));
    }

    #[test]
    fn power_loss_between_any_two_steps_neither_loses_nor_repeats() {
        for crash_at in [Step::Copied, Step::Ready, Step::Displaced] {
            let m = Machine::failed_update();
            let blessed = Some(1);
            let err = enter_with_hook(&m.state, 1, blessed, &mut |step| {
                if step == crash_at {
                    Err(BootError::Command("power loss".into()))
                } else {
                    Ok(())
                }
            });
            assert!(err.is_err(), "{crash_at:?}");
            // Either the old state or the restored one is complete on disk.
            if crash_at != Step::Displaced {
                assert!(
                    m.has("from-failed-2") && m.has("before-stage"),
                    "{crash_at:?}"
                );
            }

            m.boot(1);
            m.assert_rolled_back_to_1();
            assert!(!m.persisted(RESTORE_READY) && !m.persisted(RESTORE_STAGING));
            assert!(!m.persisted("failed-2-2"), "{crash_at:?}");
            m.write("after-crash");
            assert_eq!(m.boot(1), None);
            assert!(m.has("after-crash"));
        }
    }

    #[test]
    fn missing_or_corrupt_record_never_restores() {
        for contents in [None, Some(&b"{\"generation\":"[..]), Some(&b""[..])] {
            let m = Machine::failed_update();
            match contents {
                Some(bytes) => fs::write(marker_path(&m.state), bytes).unwrap(),
                None => fs::remove_file(marker_path(&m.state)).unwrap(),
            }
            assert_eq!(m.boot(1), None);
            assert!(m.has("from-failed-2") && m.has("after-stage"));
            assert_eq!(m.marker().map(|r| r.generation), Some(1));
        }
    }

    #[test]
    fn rollback_leaves_downgrade_protection_unchanged() {
        let m = Machine::failed_update();
        m.boot_ok(1);
        let mut wm = RollbackWatermark::load_or_init(&m.state).unwrap();
        assert_eq!(wm.watermark, 2);
        for generation in [1, 2] {
            let release = sign_release(
                ReleaseStatement {
                    generation,
                    root_cid: [9; 32],
                    uki_hash: [9; 32],
                    rescue_uki_hash: None,
                    timestamp: 9,
                },
                &SEED,
            )
            .unwrap();
            assert!(matches!(
                wm.admit_remote_release(&release, &[m.pk], 9),
                Err(BootError::RollbackRejected { watermark: 2, .. })
            ));
        }
    }

    #[test]
    fn gc_keeps_only_the_newest_failed_states() {
        let tmp = TempDir::new().unwrap();
        for name in ["failed-2", "failed-2-2", "failed-10", "gen-1", "current"] {
            fs::create_dir_all(tmp.path().join(name)).unwrap();
        }
        assert_eq!(
            prune_failed_states(tmp.path()).unwrap(),
            vec![tmp.path().join("failed-2")]
        );
        assert!(tmp.path().join("failed-2-2").exists());
        assert!(tmp.path().join("failed-10").exists());
        assert!(tmp.path().join("gen-1").exists());
    }

    #[cfg(unix)]
    #[test]
    fn failed_restore_copy_keeps_current_state_and_still_boots() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::TempDir::new().unwrap();
        let state = tmp.path();
        let current = state.join("persist/current");
        enter_generation(state, 1, Some(1)).unwrap();
        enter_generation(state, 2, Some(1)).unwrap();
        fs::write(current.join("wifi"), "saved").unwrap();

        // An unreadable file in the snapshot makes the copy fail (unless run as root).
        let secret = state.join("persist/gen-1/unreadable");
        fs::write(&secret, "x").unwrap();
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&secret).is_ok() {
            return;
        }

        assert_eq!(enter_generation(state, 1, Some(1)).unwrap(), None);
        assert_eq!(fs::read(current.join("wifi")).unwrap(), b"saved");
        assert_eq!(read_marker(state).unwrap().generation, 1);
        assert!(!state.join("persist").join(RESTORE_STAGING).exists());
    }
}

//! Initrd store mounting (`uxp-boot initrd-mount`) and root-storage CAS daemon (`@uxp-casd`).

#[cfg(target_os = "linux")]
use crate::cas_fuse::CasResolver;
use crate::cmdline::{BootCmdline, PROC_CMDLINE_PATH, parse_cmdline_file};
use crate::erofs::validate_erofs_superblock;
use crate::release::{BootAuthorization, PUBKEY_LEN, RollbackWatermark, SignedRelease};
use crate::{BootError, atomic_write_bytes, decode_hex_32, encode_hex, ensure_state_layout};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const DEFAULT_SYSROOT: &str = "/sysroot";
pub const DEFAULT_RUN_DIR: &str = "/run/uxp";
pub const CASD_ARG0: &str = "@uxp-casd";

/// Returns true if the process was invoked with `@...` as `argv[0]` basename or `--casd`.
pub fn should_run_as_casd(args: &[String]) -> bool {
    if let Some(arg0) = args.first()
        && let Some(base) = Path::new(arg0).file_name().and_then(|s| s.to_str())
        && base.starts_with('@')
    {
        return true;
    }
    args.iter().skip(1).any(|a| a == "--casd")
}

#[derive(Debug, Clone)]
pub struct InitrdMountOptions {
    pub cmdline_path: PathBuf,
    pub sysroot: PathBuf,
    pub run_dir: PathBuf,
    pub release_path: Option<PathBuf>,
    pub trusted_keys: Vec<[u8; PUBKEY_LEN]>,
    pub upstreams: Vec<String>,
    pub dry_run: bool,
    pub now: u64,
}

impl Default for InitrdMountOptions {
    fn default() -> Self {
        Self {
            cmdline_path: PathBuf::from(PROC_CMDLINE_PATH),
            sysroot: PathBuf::from(DEFAULT_SYSROOT),
            run_dir: PathBuf::from(DEFAULT_RUN_DIR),
            release_path: None,
            trusted_keys: Vec::new(),
            upstreams: Vec::new(),
            dry_run: false,
            now: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindMountSpec {
    pub source: PathBuf,
    pub target: PathBuf,
    pub is_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountPlan {
    pub generation: u64,
    pub root_cid: String,
    pub authorization: BootAuthorization,
    pub state_dir: PathBuf,
    pub os_erofs_path: PathBuf,
    pub cas_mount_dir: PathBuf,
    pub cas_blobs_dir: PathBuf,
    pub casd_arg0: String,
    pub sysroot: PathBuf,
    pub sysroot_nix_store: PathBuf,
    pub overlay_options: String,
    pub bind_mounts: Vec<BindMountSpec>,
    pub upstreams: Vec<String>,
    pub restored_persist_from: Option<PathBuf>,
    pub blessed_generation: Option<u64>,
}

/// Content-addressed blob store with strict BLAKE3 integrity verification on read.
#[derive(Debug, Clone)]
pub struct CasStore {
    pub blobs_dir: PathBuf,
}

impl CasStore {
    pub fn new(blobs_dir: impl Into<PathBuf>) -> Self {
        Self {
            blobs_dir: blobs_dir.into(),
        }
    }

    pub fn blob_path(&self, cid_hex: &str) -> PathBuf {
        let prefix = cid_hex.get(0..2).unwrap_or("00");
        self.blobs_dir.join(prefix).join(cid_hex)
    }

    pub fn write_verified_blob(&self, data: &[u8]) -> Result<[u8; 32], BootError> {
        let cid = *blake3::hash(data).as_bytes();
        let hex = encode_hex(&cid);
        let path = self.blob_path(&hex);
        atomic_write_bytes(&path, data)?;
        Ok(cid)
    }

    /// Write a blob whose BLAKE3 CID has already been verified by the caller, deferring fsync
    /// until `sync_store()` is called after a bulk hydration pass.
    pub fn write_preverified_blob_unsynced(
        &self,
        cid_hex: &str,
        data: &[u8],
    ) -> Result<(), BootError> {
        let path = self.blob_path(cid_hex);
        crate::atomic_write_bytes_unsynced(&path, data)
    }

    /// Flush all bulk-written blobs and shard directories on the backing filesystem.
    pub fn sync_store(&self) -> Result<(), BootError> {
        crate::sync_filesystem(&self.blobs_dir)
    }

    /// Read a blob by its 32-byte CID and verify its BLAKE3 digest before returning bytes.
    /// Fails closed with `BootError::IntegrityMismatch` if tampered.
    pub fn read_verified_blob(&self, cid: &[u8; 32]) -> Result<Vec<u8>, BootError> {
        let cid_hex = encode_hex(cid);
        let path = self.blob_path(&cid_hex);
        let bytes = fs::read(&path).map_err(|e| BootError::io(&path, e))?;
        let actual = *blake3::hash(&bytes).as_bytes();
        if &actual != cid {
            return Err(BootError::IntegrityMismatch { cid: cid_hex });
        }
        Ok(bytes)
    }

    pub fn read_verified_blob_hex(&self, cid_hex: &str) -> Result<Vec<u8>, BootError> {
        let cid = decode_hex_32(cid_hex)?;
        self.read_verified_blob(&cid)
    }

    pub fn ensure_shard_dirs(&self) -> Result<(), BootError> {
        fs::create_dir_all(&self.blobs_dir).map_err(|e| BootError::io(&self.blobs_dir, e))?;
        for byte in 0u8..=255 {
            let shard = self.blobs_dir.join(format!("{byte:02x}"));
            if !shard.exists() {
                fs::create_dir(&shard).or_else(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        Ok(())
                    } else {
                        Err(BootError::io(&shard, e))
                    }
                })?;
            }
        }
        Ok(())
    }
}

/// Verify cmdline authorization, prepare `/run/uxp/os.erofs`, and build the mount plan.
pub fn prepare_initrd_plan(opts: &InitrdMountOptions) -> Result<MountPlan, BootError> {
    let cmdline: BootCmdline = parse_cmdline_file(&opts.cmdline_path)?;
    validate_mount_path_component("minos.state", &cmdline.state_dir)?;
    validate_mount_path_component("run-dir", &opts.run_dir)?;

    let mut state_dir = cmdline.state_dir.clone();
    if !state_dir.exists() {
        let under_sysroot = opts.sysroot.join(
            state_dir
                .strip_prefix("/")
                .unwrap_or(state_dir.as_path()),
        );
        if under_sysroot.exists() {
            state_dir = under_sysroot;
        }
    }
    validate_mount_path_component("state_dir", &state_dir)?;

    let mut effective_cmdline = cmdline.clone();
    effective_cmdline.state_dir = state_dir.clone();

    ensure_state_layout(&state_dir)?;

    let mut wm = RollbackWatermark::load_or_init(&state_dir)?;
    let remote_release = load_candidate_release(&effective_cmdline, opts.release_path.as_deref())?;
    let mut effective_keys = opts.trusted_keys.clone();
    if effective_keys.is_empty() {
        let persisted_pub = state_dir.join("persist/current/etc/minos/publisher.pub");
        if let Some(loaded) = load_trusted_persisted_pubkeys(&persisted_pub) {
            effective_keys = loaded;
        }
    }
    let authorization = wm.authorize_boot(
        &effective_cmdline,
        remote_release.as_ref(),
        &effective_keys,
        opts.now,
    )?;
    if matches!(authorization, BootAuthorization::NewlyAdmitted { .. }) {
        wm.save(&state_dir)?;
    }

    // Preview only: the rollback itself runs just before the state is bind-mounted, so a
    // generation that fails earlier never counts as having touched it.
    let restored_persist_from =
        crate::persist::pending_restore(&state_dir, cmdline.generation, wm.blessed_generation);

    let os_erofs_path = opts.run_dir.join("os.erofs");
    let os_erofs_mount_dir = opts.run_dir.join("os.erofs.mnt");
    let cas_mount_dir = opts.run_dir.join("cas");
    // Always pass the canonical post-switch-root `/mnt/state/cache/uxp/blobs` path to `@uxp-casd`
    // (bridged in initrd via `/mnt/state -> /sysroot/mnt/state`) so `@uxp-casd` keeps working
    // seamlessly after `switch-root` tears down `/sysroot`.
    let cas_blobs_dir = cmdline.state_dir.join("cache/uxp/blobs");
    fs::create_dir_all(&opts.run_dir).map_err(|e| BootError::io(&opts.run_dir, e))?;
    fs::create_dir_all(&cas_mount_dir).map_err(|e| BootError::io(&cas_mount_dir, e))?;

    prepare_os_erofs(&effective_cmdline, &os_erofs_path, opts.dry_run)?;

    let sysroot_nix_store = opts.sysroot.join("nix/store");
    let overlay_options = format!(
        "ro,metacopy=on,redirect_dir=on,lowerdir={}::{}",
        os_erofs_mount_dir.display(),
        cas_mount_dir.display()
    );

    let persist_current = state_dir.join("persist/current");
    let bind_mounts = vec![
        BindMountSpec {
            source: persist_current.join("etc/machine-id"),
            target: opts.sysroot.join("etc/machine-id"),
            is_file: true,
        },
        BindMountSpec {
            source: persist_current.join("var/lib/uxp"),
            target: opts.sysroot.join("var/lib/uxp"),
            is_file: false,
        },
        BindMountSpec {
            source: persist_current.join("etc/NetworkManager/system-connections"),
            target: opts.sysroot.join("etc/NetworkManager/system-connections"),
            is_file: false,
        },
        BindMountSpec {
            source: persist_current.join("var/lib/systemd/home"),
            target: opts.sysroot.join("var/lib/systemd/home"),
            is_file: false,
        },
        BindMountSpec {
            source: persist_current.join("var/lib/bluetooth"),
            target: opts.sysroot.join("var/lib/bluetooth"),
            is_file: false,
        },
        BindMountSpec {
            source: state_dir.join("home"),
            target: opts.sysroot.join("home"),
            is_file: false,
        },
    ];

    Ok(MountPlan {
        generation: cmdline.generation,
        root_cid: cmdline.root_cid_hex(),
        authorization,
        state_dir,
        os_erofs_path,
        cas_mount_dir,
        cas_blobs_dir,
        casd_arg0: CASD_ARG0.to_string(),
        sysroot: opts.sysroot.clone(),
        sysroot_nix_store,
        overlay_options,
        bind_mounts,
        upstreams: opts.upstreams.clone(),
        restored_persist_from,
        blessed_generation: wm.blessed_generation,
    })
}

fn validate_mount_path_component(label: &str, path: &Path) -> Result<(), BootError> {
    let raw = path.to_string_lossy();
    if raw.contains(',') || raw.contains(':') || raw.contains('\n') || raw.contains('\0') {
        return Err(BootError::Cmdline(format!(
            "{label} path {path:?} contains forbidden mount option character (',', ':', '\\n', or '\\0')"
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if path
            .as_os_str()
            .as_bytes()
            .iter()
            .any(|&b| matches!(b, b',' | b':' | b'\n' | b'\0'))
        {
            return Err(BootError::Cmdline(format!(
                "{label} path contains forbidden mount option byte"
            )));
        }
    }
    Ok(())
}

/// Load `persist/current/etc/minos/publisher.pub` only if it is a regular, non-symlink file with
/// safe ownership/permissions (and NEVER fall back to mutable `cache/uxp/publisher.pub`).
fn load_trusted_persisted_pubkeys(persisted_pub: &Path) -> Option<Vec<[u8; PUBKEY_LEN]>> {
    let meta = fs::symlink_metadata(persisted_pub).ok()?;
    if !meta.file_type().is_file() {
        tracing::warn!(
            path = %persisted_pub.display(),
            "ignoring non-regular persisted publisher.pub"
        );
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let euid = unsafe { libc::geteuid() };
        let mode = meta.mode();
        if euid == 0 {
            if meta.uid() != 0 || (mode & 0o022) != 0 {
                tracing::warn!(
                    path = %persisted_pub.display(),
                    uid = meta.uid(),
                    mode = format_args!("{mode:o}"),
                    "ignoring persisted publisher.pub not strictly root-owned"
                );
                return None;
            }
        } else if (meta.uid() != 0 && meta.uid() != euid) || (mode & 0o002) != 0 {
            tracing::warn!(
                path = %persisted_pub.display(),
                uid = meta.uid(),
                mode = format_args!("{mode:o}"),
                "ignoring world-writable or foreign-owned persisted publisher.pub"
            );
            return None;
        }
    }
    crate::release::load_public_keys(&[persisted_pub.to_path_buf()]).ok()
}

fn load_candidate_release(
    cmdline: &BootCmdline,
    explicit_path: Option<&Path>,
) -> Result<Option<SignedRelease>, BootError> {
    if let Some(p) = explicit_path {
        return SignedRelease::load_from_file(p).map(Some);
    }
    let default_path = cmdline
        .state_dir
        .join(format!("cache/uxp/releases/gen-{}.json", cmdline.generation));
    if default_path.exists() {
        return SignedRelease::load_from_file(&default_path).map(Some);
    }
    Ok(None)
}

fn prepare_os_erofs(
    cmdline: &BootCmdline,
    dest_erofs: &Path,
    dry_run: bool,
) -> Result<(), BootError> {
    let cid_hex = cmdline.root_cid_hex();
    let candidates = [
        cmdline
            .state_dir
            .join(format!("cache/uxp/images/{cid_hex}.erofs")),
        cmdline
            .state_dir
            .join(format!("cache/uxp/os-gen{}.erofs", cmdline.generation)),
    ];
    for cand in candidates {
        if cand.exists() {
            let bytes = fs::read(&cand).map_err(|e| BootError::io(&cand, e))?;
            validate_erofs_superblock(&bytes)?;
            let actual_cid = *blake3::hash(&bytes).as_bytes();
            if actual_cid != cmdline.root_cid {
                return Err(BootError::IntegrityMismatch { cid: cid_hex });
            }
            return atomic_write_bytes(dest_erofs, &bytes);
        }
    }

    if dry_run {
        if !dest_erofs.exists() {
            // Dry-run inspection placeholder when no EROFS image is pre-staged.
            let mut img = vec![0u8; 4096];
            img[1024..1028].copy_from_slice(&0xE0F5_E1E2u32.to_le_bytes());
            img[1028 + 8] = 12; // blkszbits = 12 (4096 bytes)
            atomic_write_bytes(dest_erofs, &img)?;
        }
        return Ok(());
    }

    Err(BootError::Io {
        path: cmdline
            .state_dir
            .join(format!("cache/uxp/images/{cid_hex}.erofs")),
        source: std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("missing verified EROFS metadata image for root CID {cid_hex}"),
        ),
    })
}

/// Build the `Command` used to spawn `@uxp-casd` with `argv[0] = "@uxp-casd"` so systemd
/// preserves the root-storage FUSE daemon across `switch-root`.
pub fn build_casd_command(exe: &Path, plan: &MountPlan) -> Command {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(exe);
    cmd.arg0(&plan.casd_arg0)
        .arg("--casd")
        .arg("--blobs")
        .arg(&plan.cas_blobs_dir)
        .arg("--mount")
        .arg(&plan.cas_mount_dir)
        .arg("--cid")
        .arg(&plan.root_cid);
    for upstream in &plan.upstreams {
        cmd.arg("--upstream").arg(upstream);
    }
    cmd
}

/// Prepare and (unless `--dry-run`) execute the initrd mount sequence.
pub fn execute_initrd_mount(opts: &InitrdMountOptions) -> Result<MountPlan, BootError> {
    let plan = prepare_initrd_plan(opts)?;
    if opts.dry_run {
        return Ok(plan);
    }

    #[cfg(target_os = "linux")]
    {
        linux_exec::execute_mounts(&plan)?;
        Ok(plan)
    }

    #[cfg(not(target_os = "linux"))]
    {
        Err(BootError::Command(
            "initrd live mount requires Linux kernel (use --dry-run to inspect the mount plan)"
                .into(),
        ))
    }
}

/// Entrypoint for `@uxp-casd` / `uxp-boot --casd`.
pub fn run_casd(args: &[String]) -> Result<(), BootError> {
    let mut blobs_dir = PathBuf::from("/mnt/state/cache/uxp/blobs");
    let mut mount_dir = PathBuf::from("/run/uxp/cas");
    let mut root_cid: Option<String> = None;
    let mut upstreams: Vec<String> = Vec::new();
    let mut check_only = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--casd" => {}
            "--blobs" => {
                i += 1;
                blobs_dir = PathBuf::from(args.get(i).ok_or_else(|| {
                    BootError::Cmdline("--blobs requires a directory path".into())
                })?);
            }
            "--mount" => {
                i += 1;
                mount_dir = PathBuf::from(args.get(i).ok_or_else(|| {
                    BootError::Cmdline("--mount requires a directory path".into())
                })?);
            }
            "--cid" => {
                i += 1;
                root_cid = Some(
                    args.get(i)
                        .ok_or_else(|| BootError::Cmdline("--cid requires a 64-hex digest".into()))?
                        .clone(),
                );
            }
            "--upstream" => {
                i += 1;
                upstreams.push(
                    args.get(i)
                        .ok_or_else(|| {
                            BootError::Cmdline("--upstream requires a URL or path".into())
                        })?
                        .clone(),
                );
            }
            "--check-only" => {
                check_only = true;
            }
            other => {
                return Err(BootError::Cmdline(format!(
                    "unknown CAS daemon flag {other:?}"
                )));
            }
        }
        i += 1;
    }

    let store = CasStore::new(&blobs_dir);
    store.ensure_shard_dirs()?;
    fs::create_dir_all(&mount_dir).map_err(|e| BootError::io(&mount_dir, e))?;

    if check_only {
        if let Some(cid) = root_cid.as_deref() {
            let path = store.blob_path(cid);
            if path.exists() {
                store.read_verified_blob_hex(cid)?;
            }
        }
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        detach_root_storage_daemon();
        let abs_mount_dir = fs::canonicalize(&mount_dir).unwrap_or(mount_dir);
        std::env::set_current_dir(&blobs_dir).map_err(|e| BootError::io(&blobs_dir, e))?;
        let live_store = CasStore::new(".");
        let resolver = CasResolver::new(live_store, upstreams);
        crate::cas_fuse::linux_fuse::serve_cas_fuse(resolver, &abs_mount_dir)
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = upstreams;
        Err(BootError::Command(
            "CAS FUSE service requires Linux /dev/fuse (use --check-only for offline verification)"
                .into(),
        ))
    }
}

#[cfg(target_os = "linux")]
fn detach_root_storage_daemon() {
    // Detach `@uxp-casd` into its own session and migrate it out of `uxp-boot.service`'s cgroup
    // into the root cgroup (`/sys/fs/cgroup/cgroup.procs`) before mounting `/run/uxp/cas`.
    // Combined with `argv[0] = "@uxp-casd"` (exempting it from systemd's `switch-root` killall),
    // this prevents Stage 2 systemd from killing `@uxp-casd` when cleaning up initrd units.
    unsafe {
        let _ = libc::setsid();
    }
    let pid_line = format!("{}\n", std::process::id());
    let _ = fs::write("/sys/fs/cgroup/cgroup.procs", pid_line);
}

#[cfg(target_os = "linux")]
mod linux_exec {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::process::Child;
    use std::time::{Duration, Instant};

    struct MountGuard {
        child: Option<Child>,
        mounted_paths: Vec<PathBuf>,
        committed: bool,
    }

    impl MountGuard {
        fn new(child: Child) -> Self {
            Self {
                child: Some(child),
                mounted_paths: Vec::new(),
                committed: false,
            }
        }

        fn push_mount(&mut self, path: PathBuf) {
            self.mounted_paths.push(path);
        }

        fn commit(mut self) {
            self.committed = true;
            self.child = None;
            self.mounted_paths.clear();
        }
    }

    impl Drop for MountGuard {
        fn drop(&mut self) {
            if self.committed {
                return;
            }
            for mp in self.mounted_paths.iter().rev() {
                if let Ok(c_mp) = CString::new(mp.as_os_str().as_bytes()) {
                    unsafe {
                        let _ = libc::umount2(c_mp.as_ptr(), libc::MNT_DETACH);
                    }
                }
            }
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    pub fn execute_mounts(plan: &MountPlan) -> Result<(), BootError> {
        // In systemd-initrd, `fileSystems."/mnt/state".neededForBoot = true` mounts XFS at
        // `/sysroot/mnt/state`. Ensure `/mnt/state` in initrd resolves to the same directory so
        // `@uxp-casd`'s `/mnt/state/cache/uxp/blobs` path remains valid across `switch-root`.
        let sysroot_state = plan.sysroot.join("mnt/state");
        if !Path::new("/mnt/state").exists() && sysroot_state.exists() {
            let _ = fs::create_dir_all("/mnt");
            let _ = std::os::unix::fs::symlink(&sysroot_state, "/mnt/state");
        }

        let exe = std::env::current_exe().map_err(|e| BootError::io("self", e))?;
        let mut cmd = build_casd_command(&exe, plan);
        let child = cmd
            .spawn()
            .map_err(|e| BootError::Command(format!("failed to spawn {}: {e}", plan.casd_arg0)))?;
        let mut guard = MountGuard::new(child);

        // Poll `/proc/mounts` every 20ms up to 5s until `/run/uxp/cas` appears OR `@uxp-casd` exits.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut mounted = false;
        loop {
            if is_mountpoint(&plan.cas_mount_dir) {
                mounted = true;
                break;
            }
            if let Some(child_ref) = guard.child.as_mut()
                && let Ok(Some(status)) = child_ref.try_wait()
            {
                guard.child = None;
                return Err(BootError::Command(format!(
                    "{} exited prematurely with status {status}",
                    plan.casd_arg0
                )));
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !mounted {
            return Err(BootError::Command(format!(
                "timed out waiting for {} to mount {}",
                plan.casd_arg0,
                plan.cas_mount_dir.display()
            )));
        }
        guard.push_mount(plan.cas_mount_dir.clone());

        fs::create_dir_all(&plan.sysroot).map_err(|e| BootError::io(&plan.sysroot, e))?;
        if !is_mountpoint(&plan.sysroot) {
            let root_options = format!("mode=0755{}", selinux_option("rootcontext", "os_file_t"));
            sys_mount("none", &plan.sysroot, "tmpfs", 0, Some(&root_options))?;
            guard.push_mount(plan.sysroot.clone());
        }

        let erofs_mnt = plan
            .os_erofs_path
            .parent()
            .unwrap_or_else(|| Path::new("/run/uxp"))
            .join("os.erofs.mnt");
        fs::create_dir_all(&erofs_mnt).map_err(|e| BootError::io(&erofs_mnt, e))?;
        let erofs_status = Command::new("mount")
            .args(["-t", "erofs", "-o", "ro,loop"])
            .arg(&plan.os_erofs_path)
            .arg(&erofs_mnt)
            .status()
            .map_err(|e| BootError::Command(format!("mount erofs: {e}")))?;
        if !erofs_status.success() {
            return Err(BootError::Command("failed to mount EROFS metadata image".into()));
        }
        guard.push_mount(erofs_mnt);

        fs::create_dir_all(&plan.sysroot_nix_store)
            .map_err(|e| BootError::io(&plan.sysroot_nix_store, e))?;
        sys_mount(
            "overlay",
            &plan.sysroot_nix_store,
            "overlay",
            libc::MS_RDONLY,
            Some(&format!(
                "{}{}",
                plan.overlay_options,
                selinux_option("context", "store_t")
            )),
        )?;
        guard.push_mount(plan.sysroot_nix_store.clone());

        crate::persist::enter_generation(
            &plan.state_dir,
            plan.generation,
            plan.blessed_generation,
        )?;

        for bm in &plan.bind_mounts {
            if bm.is_file {
                if !bm.source.exists() {
                    if let Some(p) = bm.source.parent() {
                        fs::create_dir_all(p).map_err(|e| BootError::io(p, e))?;
                    }
                    fs::write(&bm.source, b"").map_err(|e| BootError::io(&bm.source, e))?;
                }
                if let Some(p) = bm.target.parent() {
                    fs::create_dir_all(p).map_err(|e| BootError::io(p, e))?;
                }
                if !bm.target.exists() {
                    fs::write(&bm.target, b"").map_err(|e| BootError::io(&bm.target, e))?;
                }
            } else {
                fs::create_dir_all(&bm.source).map_err(|e| BootError::io(&bm.source, e))?;
                fs::create_dir_all(&bm.target).map_err(|e| BootError::io(&bm.target, e))?;
            }
            sys_mount(&bm.source, &bm.target, "none", libc::MS_BIND, None)?;
            guard.push_mount(bm.target.clone());
        }

        let nixos_marker = plan.sysroot.join("etc/NIXOS");
        if let Some(p) = nixos_marker.parent() {
            let _ = fs::create_dir_all(p);
        }
        if !nixos_marker.exists() {
            let _ = fs::write(&nixos_marker, b"");
        }

        guard.commit();
        Ok(())
    }

    /// A label of the MinOS policy (nixos/modules/selinux) as a mount option, if SELinux is on.
    /// The image itself carries no labels.
    fn selinux_option(option: &str, file_type: &str) -> String {
        if Path::new("/sys/fs/selinux/enforce").exists() {
            format!(",{option}=system_u:object_r:{file_type}")
        } else {
            String::new()
        }
    }

    fn is_mountpoint(path: &Path) -> bool {
        let Ok(mounts) = fs::read_to_string("/proc/mounts") else {
            return false;
        };
        let target = path.to_string_lossy();
        mounts
            .lines()
            .filter_map(|line| line.split_whitespace().nth(1))
            .any(|mp| mp == target.as_ref())
    }

    fn sys_mount(
        source: impl AsRef<Path>,
        target: impl AsRef<Path>,
        fstype: &str,
        flags: libc::c_ulong,
        data: Option<&str>,
    ) -> Result<(), BootError> {
        let c_src = CString::new(source.as_ref().as_os_str().as_bytes())
            .map_err(|e| BootError::Command(e.to_string()))?;
        let c_tgt = CString::new(target.as_ref().as_os_str().as_bytes())
            .map_err(|e| BootError::Command(e.to_string()))?;
        let c_fs = CString::new(fstype).map_err(|e| BootError::Command(e.to_string()))?;
        let c_data = data
            .map(|d| CString::new(d).map_err(|e| BootError::Command(e.to_string())))
            .transpose()?;

        let rc = unsafe {
            libc::mount(
                c_src.as_ptr(),
                c_tgt.as_ptr(),
                c_fs.as_ptr(),
                flags,
                c_data
                    .as_ref()
                    .map_or(std::ptr::null(), |s| s.as_ptr().cast()),
            )
        };
        if rc != 0 {
            return Err(BootError::io(target.as_ref(), std::io::Error::last_os_error()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::{ReleaseStatement, public_key_from_seed, sign_release};
    use tempfile::TempDir;

    fn digest(tag: u8) -> [u8; 32] {
        *blake3::hash(&[tag; 8]).as_bytes()
    }

    #[test]
    fn detects_casd_invocation_via_at_prefix_or_flag() {
        assert!(should_run_as_casd(&["@uxp-casd".into()]));
        assert!(should_run_as_casd(&["/sbin/@uxp-casd".into()]));
        assert!(should_run_as_casd(&["uxp-boot".into(), "--casd".into()]));
        assert!(!should_run_as_casd(&[
            "uxp-boot".into(),
            "initrd-mount".into()
        ]));
    }

    #[test]
    fn cas_store_verifies_blake3_and_rejects_tampered_blobs() {
        let tmp = TempDir::new().unwrap();
        let store = CasStore::new(tmp.path().join("blobs"));
        let data = b"hello verified nix store chunk";
        let cid = store.write_verified_blob(data).unwrap();
        assert_eq!(store.read_verified_blob(&cid).unwrap(), data);

        // Tamper one byte on disk -> fails closed
        let path = store.blob_path(&encode_hex(&cid));
        fs::write(&path, b"hello CORRUPT nix store chunk").unwrap();
        assert!(matches!(
            store.read_verified_blob(&cid),
            Err(BootError::IntegrityMismatch { .. })
        ));
    }

    #[test]
    fn initrd_dry_run_plans_overlay_erofs_and_at_casd_arg0() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let run_dir = tmp.path().join("run/uxp");
        let sysroot = tmp.path().join("sysroot");
        let cmdline_file = tmp.path().join("cmdline");

        let seed = [0x71; 32];
        let pk = public_key_from_seed(&seed);
        let cid42 = digest(42);

        let mut wm = RollbackWatermark::default();
        let rel42 = sign_release(
            ReleaseStatement {
                generation: 42,
                root_cid: cid42,
                uki_hash: digest(142),
                rescue_uki_hash: None,
                timestamp: 1000,
            },
            &seed,
        )
        .unwrap();
        wm.admit_remote_release(&rel42, &[pk], 1000).unwrap();
        wm.blessed_generation = Some(42);
        wm.pinned[0].blessed = true;

        // Advance watermark to 43 (simulating a failed update) and verify offline fallback to 42!
        let rel43 = sign_release(
            ReleaseStatement {
                generation: 43,
                root_cid: digest(43),
                uki_hash: digest(143),
                rescue_uki_hash: None,
                timestamp: 2000,
            },
            &seed,
        )
        .unwrap();
        wm.admit_remote_release(&rel43, &[pk], 2000).unwrap();
        wm.save(&state).unwrap();

        let cid42_hex = encode_hex(&cid42);
        fs::write(
            &cmdline_file,
            format!(
                "minos.gen=42 minos.cid={cid42_hex} minos.state={} minos.offline_fallback=1",
                state.display()
            ),
        )
        .unwrap();

        let plan = execute_initrd_mount(&InitrdMountOptions {
            cmdline_path: cmdline_file,
            sysroot: sysroot.clone(),
            run_dir: run_dir.clone(),
            release_path: None,
            trusted_keys: vec![],
            upstreams: vec![],
            dry_run: true,
            now: 3000,
        })
        .unwrap();

        assert_eq!(plan.generation, 42);
        assert_eq!(plan.casd_arg0, "@uxp-casd");
        assert!(plan.os_erofs_path.exists());
        let erofs = fs::read(&plan.os_erofs_path).unwrap();
        assert_eq!(&erofs[1024..1028], &0xE0F5_E1E2u32.to_le_bytes());

        let expected_overlay = format!(
            "ro,metacopy=on,redirect_dir=on,lowerdir={}::{}",
            run_dir.join("os.erofs.mnt").display(),
            run_dir.join("cas").display()
        );
        assert_eq!(plan.overlay_options, expected_overlay);

        let cmd = build_casd_command(Path::new("/bin/uxp-boot"), &plan);
        let argv: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(argv[0], "--casd");
        assert_eq!(plan.sysroot_nix_store, sysroot.join("nix/store"));
    }

    #[test]
    fn initrd_rejects_comma_and_colon_in_state_dir_and_run_dir() {
        let tmp = TempDir::new().unwrap();
        let cid_hex = encode_hex(&digest(10));

        for bad in ["state,rw", "state:upper", "state\nbad"] {
            let cmdline_file = tmp.path().join("cmdline-bad-state");
            let bad_state = tmp.path().join(bad);
            fs::write(
                &cmdline_file,
                format!(
                    "minos.gen=1 minos.cid={cid_hex} \"minos.state={}\"",
                    bad_state.display()
                ),
            )
            .unwrap();
            let err = prepare_initrd_plan(&InitrdMountOptions {
                cmdline_path: cmdline_file,
                sysroot: tmp.path().join("sysroot"),
                run_dir: tmp.path().join("run/uxp"),
                dry_run: true,
                ..Default::default()
            })
            .unwrap_err();
            assert!(matches!(err, BootError::Cmdline(_)), "expected Cmdline error for {bad:?}, got {err:?}");
        }

        assert!(matches!(
            validate_mount_path_component("state_dir", Path::new("/tmp/a\0b")),
            Err(BootError::Cmdline(_))
        ));

        for bad in ["run,dir", "run:dir", "run\ndir"] {
            let cmdline_file = tmp.path().join("cmdline-ok-state");
            let ok_state = tmp.path().join("ok-state");
            fs::create_dir_all(&ok_state).unwrap();
            fs::write(
                &cmdline_file,
                format!("minos.gen=1 minos.cid={cid_hex} minos.state={}", ok_state.display()),
            )
            .unwrap();
            let err = prepare_initrd_plan(&InitrdMountOptions {
                cmdline_path: cmdline_file,
                sysroot: tmp.path().join("sysroot"),
                run_dir: tmp.path().join(bad),
                dry_run: true,
                ..Default::default()
            })
            .unwrap_err();
            assert!(matches!(err, BootError::Cmdline(_)), "expected Cmdline error for {bad:?}, got {err:?}");
        }
    }

    #[test]
    fn initrd_ignores_mutable_cache_publisher_pub_and_uses_persisted_root_pub() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let run_dir = tmp.path().join("run/uxp");
        let sysroot = tmp.path().join("sysroot");
        let cmdline_file = tmp.path().join("cmdline");

        let seed = [0x99; 32];
        let pk = public_key_from_seed(&seed);
        let cid1 = digest(1);
        let cid1_hex = encode_hex(&cid1);

        let rel1 = sign_release(
            ReleaseStatement {
                generation: 1,
                root_cid: cid1,
                uki_hash: digest(101),
                rescue_uki_hash: None,
                timestamp: 1000,
            },
            &seed,
        )
        .unwrap();
        let rel_path = tmp.path().join("release.json");
        crate::atomic_write_json(&rel_path, &rel1).unwrap();

        ensure_state_layout(&state).unwrap();
        // Place publisher.pub ONLY in mutable cache/uxp/publisher.pub -> MUST be ignored!
        let mutable_pub = state.join("cache/uxp/publisher.pub");
        fs::write(&mutable_pub, pk).unwrap();

        fs::write(
            &cmdline_file,
            format!("minos.gen=1 minos.cid={cid1_hex} minos.state={}", state.display()),
        )
        .unwrap();

        let err = prepare_initrd_plan(&InitrdMountOptions {
            cmdline_path: cmdline_file.clone(),
            sysroot: sysroot.clone(),
            run_dir: run_dir.clone(),
            release_path: Some(rel_path.clone()),
            trusted_keys: vec![],
            upstreams: vec![],
            dry_run: true,
            now: 1000,
        })
        .unwrap_err();
        assert!(matches!(err, BootError::InvalidSignature));

        // Now place publisher.pub under persist/current/etc/minos/publisher.pub -> admitted!
        let persisted_pub = state.join("persist/current/etc/minos/publisher.pub");
        fs::create_dir_all(persisted_pub.parent().unwrap()).unwrap();
        fs::write(&persisted_pub, pk).unwrap();

        let plan = prepare_initrd_plan(&InitrdMountOptions {
            cmdline_path: cmdline_file,
            sysroot,
            run_dir: run_dir.clone(),
            release_path: Some(rel_path),
            trusted_keys: vec![],
            upstreams: vec![],
            dry_run: true,
            now: 1000,
        })
        .unwrap();
        assert_eq!(plan.generation, 1);
        assert_eq!(
            plan.overlay_options,
            format!(
                "ro,metacopy=on,redirect_dir=on,lowerdir={}::{}",
                run_dir.join("os.erofs.mnt").display(),
                run_dir.join("cas").display()
            )
        );
    }
}

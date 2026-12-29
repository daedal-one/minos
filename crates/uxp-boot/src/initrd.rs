//! Initrd store mounting (`uxp-boot initrd-mount`) and root-storage CAS daemon (`@uxp-casd`).

#[cfg(target_os = "linux")]
use crate::repositories::{Provides, Repositories};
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
    /// The list of repositories in this image.
    pub repositories: PathBuf,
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
            repositories: crate::repositories::IMAGE_LIST.into(),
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
    pub run_dir: PathBuf,
    pub os_erofs_path: PathBuf,
    pub extension_erofs: Vec<(String, PathBuf, PathBuf, crate::ext::SignedExtension)>,
    pub trusted_keys: Vec<[u8; PUBKEY_LEN]>,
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

    // Preview only: the rollback itself runs before state is read/mounted in `execute_mounts`,
    // so read `publisher.pub` and `extensions.json` from the effective post-rollback persist dir.
    let restored_persist_from =
        crate::persist::pending_restore(&state_dir, cmdline.generation, wm.blessed_generation);
    let persist_current = state_dir.join("persist/current");
    let effective_persist = restored_persist_from
        .as_deref()
        .unwrap_or(persist_current.as_path());

    // The image's list comes with this initrd, so it always holds the keys of this generation.
    let repositories = Repositories::load(&opts.repositories, effective_persist)?;
    let mut effective_keys = opts.trusted_keys.clone();
    effective_keys.extend(repositories.keys_for(Provides::System));
    let authorization = wm.authorize_boot(
        &effective_cmdline,
        remote_release.as_ref(),
        &effective_keys,
        opts.now,
    )?;
    if matches!(authorization, BootAuthorization::NewlyAdmitted { .. }) {
        wm.save(&state_dir)?;
    }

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

    let kernel_uname = crate::ext::current_kernel_uname();
    let resolved_exts = crate::ext::resolve_boot_extensions_from_persist(
        &state_dir,
        effective_persist,
        cmdline.generation,
        kernel_uname.as_deref(),
        crate::ext::DEFAULT_OS_ABI,
        crate::ext::current_isa_level(),
        &|repository| match repository {
            None => effective_keys.clone(),
            Some(_) => repositories.extension_keys(repository),
        },
    );
    let mut extension_erofs = Vec::with_capacity(resolved_exts.len());
    let mut lower_layers = vec![os_erofs_mount_dir.display().to_string()];
    for ext in resolved_exts {
        // Copy verified EROFS bytes into root-owned tmpfs `/run/uxp` to prevent TOCTOU swaps.
        let verified_copy = opts.run_dir.join(format!("ext-{}.erofs", ext.name));
        let ext_mnt = opts.run_dir.join(format!("ext-{}.erofs.mnt", ext.name));
        validate_mount_path_component("extension-mount", &ext_mnt)?;
        atomic_write_bytes(&verified_copy, &ext.erofs_bytes)?;
        lower_layers.push(ext_mnt.display().to_string());
        extension_erofs.push((ext.name, verified_copy, ext_mnt, ext.signed));
    }

    let sysroot_nix_store = opts.sysroot.join("nix/store");
    let overlay_options = format!(
        "ro,metacopy=on,redirect_dir=on,lowerdir={}::{}",
        lower_layers.join(":"),
        cas_mount_dir.display()
    );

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
            source: persist_current.join("etc/minos"),
            target: opts.sysroot.join("etc/minos"),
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
        run_dir: opts.run_dir.clone(),
        os_erofs_path,
        extension_erofs,
        trusted_keys: effective_keys,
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

/// Whether a file that decides what is trusted (`publisher.pub`, `repositories.json`) is a regular,
/// non-symlink file that only root can write.
pub(crate) fn is_safely_owned(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() {
        tracing::warn!(
            path = %path.display(),
            "ignoring non-regular trust file"
        );
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let euid = unsafe { libc::geteuid() };
        let mode = meta.mode();
        if euid == 0 {
            if meta.uid() != 0 || (mode & 0o022) != 0 {
                tracing::warn!(
                    path = %path.display(),
                    uid = meta.uid(),
                    mode = format_args!("{mode:o}"),
                    "ignoring trust file not strictly root-owned"
                );
                return false;
            }
        } else if (meta.uid() != 0 && meta.uid() != euid) || (mode & 0o002) != 0 {
            tracing::warn!(
                path = %path.display(),
                uid = meta.uid(),
                mode = format_args!("{mode:o}"),
                "ignoring world-writable or foreign-owned trust file"
            );
            return false;
        }
    }
    true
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
        guard.push_mount(erofs_mnt.clone());

        // Perform persist rollback BEFORE mounting extensions or bind-mounting state so
        // `persist/current` reflects the booting generation's checkpoint.
        crate::persist::enter_generation(
            &plan.state_dir,
            plan.generation,
            plan.blessed_generation,
        )?;

        // Fail-open extension mounting: any single extension mount failure is logged and skipped,
        // and if the multi-layer OverlayFS mount fails we retry with base-only `os.erofs.mnt::cas`.
        let mut active_lower_layers = vec![erofs_mnt.display().to_string()];
        let mut mounted_extensions = Vec::new();
        for (ext_name, ext_erofs_path, ext_mnt, signed_ext) in &plan.extension_erofs {
            if let Err(e) = fs::create_dir_all(ext_mnt) {
                tracing::warn!(name = %ext_name, error = %e, "skipping extension: mkdir failed");
                continue;
            }
            let ok = Command::new("mount")
                .args(["-t", "erofs", "-o", "ro,loop"])
                .arg(ext_erofs_path)
                .arg(ext_mnt)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                tracing::warn!(name = %ext_name, "skipping extension: EROFS mount failed");
                continue;
            }
            guard.push_mount(ext_mnt.clone());
            active_lower_layers.push(ext_mnt.display().to_string());
            mounted_extensions.push(signed_ext.clone());
        }

        fs::create_dir_all(&plan.sysroot_nix_store)
            .map_err(|e| BootError::io(&plan.sysroot_nix_store, e))?;
        let selinux_store = selinux_option("context", "store_t");
        let combined_opts = format!(
            "ro,metacopy=on,redirect_dir=on,lowerdir={}::{}{}",
            active_lower_layers.join(":"),
            plan.cas_mount_dir.display(),
            selinux_store
        );
        if let Err(e) = sys_mount(
            "overlay",
            &plan.sysroot_nix_store,
            "overlay",
            libc::MS_RDONLY,
            Some(&combined_opts),
        ) {
            if !mounted_extensions.is_empty() {
                tracing::warn!(
                    error = %e,
                    "OverlayFS mount with extensions failed; retrying base-only /nix/store"
                );
                mounted_extensions.clear();
                let base_only_opts = format!(
                    "ro,metacopy=on,redirect_dir=on,lowerdir={}::{}{}",
                    erofs_mnt.display(),
                    plan.cas_mount_dir.display(),
                    selinux_store
                );
                sys_mount(
                    "overlay",
                    &plan.sysroot_nix_store,
                    "overlay",
                    libc::MS_RDONLY,
                    Some(&base_only_opts),
                )?;
            } else {
                return Err(e);
            }
        }
        guard.push_mount(plan.sysroot_nix_store.clone());

        // Record the exact mounted extension set for stage-2 `minos-ext-generator`.
        let _ = crate::ext::write_active_extensions_record(
            &plan.run_dir,
            plan.generation,
            &mounted_extensions,
        );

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

        // Restore persisted single-file `/etc` config (`hostname`, `localtime`, `locale.conf`,
        // `vconsole.conf`) into `/sysroot/etc` BEFORE `switch-root` so PID 1, NetworkManager,
        // and `systemd-vconsole-setup` see them from boot start.
        let sysroot_etc = plan.sysroot.join("etc");
        let product = crate::machine::read_host_dmi_product();
        let machine_id = crate::machine::read_machine_id(&plan.state_dir, &sysroot_etc);
        match crate::machine::restore_machine_etc(
            &plan.state_dir,
            &sysroot_etc,
            product.as_deref(),
            machine_id.as_deref(),
        ) {
            Ok(summary) => {
                let _ = crate::machine::apply_kernel_hostname(&summary.hostname);
            }
            Err(e) => {
                tracing::warn!(error = %e, "failed to restore persisted /etc machine config in initrd");
            }
        }
        if let Err(e) = crate::machine::project_machine_dropins(
            &plan.state_dir,
            Path::new("/run/udev/rules.d"),
            Path::new("/run/sysctl.d"),
        ) {
            tracing::warn!(error = %e, "failed to project persisted udev/sysctl drop-ins in initrd");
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
            repositories: PathBuf::new(),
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

        // Verify /etc/minos is bind-mounted while NixOS-managed /etc/udev/rules.d, /etc/sysctl.d,
        // and /etc/cups are NOT clobbered by initrd bind mounts.
        assert!(
            plan.bind_mounts
                .iter()
                .any(|b| b.target == sysroot.join("etc/minos"))
        );
        for nixos_managed in ["etc/udev/rules.d", "etc/sysctl.d", "etc/cups", "var/lib/cups"] {
            assert!(
                !plan
                    .bind_mounts
                    .iter()
                    .any(|b| b.target == sysroot.join(nixos_managed)),
                "must not bind-mount over NixOS-managed {nixos_managed}"
            );
        }
    }

    #[test]
    fn initrd_mounts_verified_extension_erofs_below_base_os_in_overlay_lowerdir() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let sysroot = tmp.path().join("sysroot");
        let run_dir = tmp.path().join("run/uxp");
        let cmdline_file = tmp.path().join("cmdline");
        let store = tmp.path().join("fake-store");
        let repo = tmp.path().join("repo");

        let seed = [0x61u8; 32];
        let pk = public_key_from_seed(&seed);
        let cid = digest(50);

        let mut wm = RollbackWatermark::default();
        let rel = sign_release(
            ReleaseStatement {
                generation: 50,
                root_cid: cid,
                uki_hash: digest(150),
                rescue_uki_hash: None,
                timestamp: 1000,
            },
            &seed,
        )
        .unwrap();
        wm.admit_remote_release(&rel, &[pk], 1000).unwrap();
        wm.blessed_generation = Some(50);
        wm.pinned[0].blessed = true;
        wm.save(&state).unwrap();

        let pkg = store.join("00000000000000000000000000000000-demo-ext-1.0");
        fs::create_dir_all(pkg.join("bin")).unwrap();
        fs::write(pkg.join("bin/demo"), vec![b'D'; 1024]).unwrap();

        crate::ext::publish_extension(&crate::ext::PublishExtensionOptions {
            repo_dir: repo.clone(),
            store_root: store,
            store_paths: vec![pkg],
            name: "demo".into(),
            revision: 1,
            arch: "x86_64-linux".into(),
            isa_level: None,
            info: Default::default(),
            abi: crate::ext::ExtensionAbi::Userspace {
                os_abi: crate::ext::DEFAULT_OS_ABI.into(),
            },
            exports: crate::ext::ExtensionExports::default(),
            publisher_seed: seed,
            timestamp: 1000,
        })
        .unwrap();
        crate::ext::enable_extension(
            &state,
            &crate::ext::ExtensionOrigin::folder(&repo, vec![pk]),
            "demo",
            "x86_64-linux",
            None,
            &Default::default(),
            false,
        )
        .unwrap();

        fs::write(
            &cmdline_file,
            format!(
                "minos.gen=50 minos.cid={} minos.state={}",
                encode_hex(&cid),
                state.display()
            ),
        )
        .unwrap();

        let plan = prepare_initrd_plan(&InitrdMountOptions {
            cmdline_path: cmdline_file,
            sysroot,
            run_dir: run_dir.clone(),
            trusted_keys: vec![pk],
            dry_run: true,
            ..Default::default()
        })
        .unwrap();

        assert_eq!(plan.extension_erofs.len(), 1);
        assert_eq!(plan.extension_erofs[0].0, "demo");
        let expected_overlay = format!(
            "ro,metacopy=on,redirect_dir=on,lowerdir={}:{}::{}",
            run_dir.join("os.erofs.mnt").display(),
            run_dir.join("ext-demo.erofs.mnt").display(),
            run_dir.join("cas").display()
        );
        assert_eq!(plan.overlay_options, expected_overlay);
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
            repositories: PathBuf::new(),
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
            repositories: PathBuf::new(),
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

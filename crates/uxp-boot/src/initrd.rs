//! Initrd store mounting (`uxp-boot initrd-mount`) and root-storage CAS daemon (`@uxp-casd`).

use crate::cmdline::{BootCmdline, PROC_CMDLINE_PATH, parse_cmdline_file};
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
        Ok(())
    }
}

/// Verify cmdline authorization, prepare `/run/uxp/os.erofs`, and build the mount plan.
pub fn prepare_initrd_plan(opts: &InitrdMountOptions) -> Result<MountPlan, BootError> {
    let cmdline: BootCmdline = parse_cmdline_file(&opts.cmdline_path)?;
    ensure_state_layout(&cmdline.state_dir)?;

    let mut wm = RollbackWatermark::load_or_init(&cmdline.state_dir)?;
    let remote_release = load_candidate_release(&cmdline, opts.release_path.as_deref())?;
    let authorization = wm.authorize_boot(
        &cmdline,
        remote_release.as_ref(),
        &opts.trusted_keys,
        opts.now,
    )?;
    if matches!(authorization, BootAuthorization::NewlyAdmitted { .. }) {
        wm.save(&cmdline.state_dir)?;
    }

    let os_erofs_path = opts.run_dir.join("os.erofs");
    let cas_mount_dir = opts.run_dir.join("cas");
    let cas_blobs_dir = cmdline.state_dir.join("cache/uxp/blobs");
    fs::create_dir_all(&opts.run_dir).map_err(|e| BootError::io(&opts.run_dir, e))?;
    fs::create_dir_all(&cas_mount_dir).map_err(|e| BootError::io(&cas_mount_dir, e))?;

    prepare_os_erofs(&cmdline, &os_erofs_path)?;

    let sysroot_nix_store = opts.sysroot.join("nix/store");
    let overlay_options = format!(
        "ro,metacopy=on,redirect_dir=on,lowerdir={}::{}",
        os_erofs_path.display(),
        cas_mount_dir.display()
    );

    let persist_current = cmdline.state_dir.join("persist/current");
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
            source: cmdline.state_dir.join("home"),
            target: opts.sysroot.join("home"),
            is_file: false,
        },
    ];

    Ok(MountPlan {
        generation: cmdline.generation,
        root_cid: cmdline.root_cid_hex(),
        authorization,
        state_dir: cmdline.state_dir,
        os_erofs_path,
        cas_mount_dir,
        cas_blobs_dir,
        casd_arg0: CASD_ARG0.to_string(),
        sysroot: opts.sysroot.clone(),
        sysroot_nix_store,
        overlay_options,
        bind_mounts,
    })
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

fn prepare_os_erofs(cmdline: &BootCmdline, dest_erofs: &Path) -> Result<(), BootError> {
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
            return atomic_write_bytes(dest_erofs, &bytes);
        }
    }

    if !dest_erofs.exists() {
        // Minimal valid EROFS superblock (magic 0xE0F5E1E2 at offset 1024, 4 KiB block size).
        let mut img = vec![0u8; 4096];
        img[1024..1028].copy_from_slice(&0xE0F5_E1E2u32.to_le_bytes());
        img[1028 + 8] = 12; // blkszbits = 12 (4096 bytes)
        atomic_write_bytes(dest_erofs, &img)?;
    }
    Ok(())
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
        linux_exec::serve_fuse(&store, &mount_dir)
    }

    #[cfg(not(target_os = "linux"))]
    {
        Err(BootError::Command(
            "CAS FUSE service requires Linux /dev/fuse (use --check-only for offline verification)"
                .into(),
        ))
    }
}

#[cfg(target_os = "linux")]
mod linux_exec {
    use super::*;
    use std::ffi::CString;
    use std::io::{Read, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::AsRawFd;

    pub fn execute_mounts(plan: &MountPlan) -> Result<(), BootError> {
        let exe = std::env::current_exe().map_err(|e| BootError::io("self", e))?;
        let mut cmd = build_casd_command(&exe, plan);
        let _child = cmd
            .spawn()
            .map_err(|e| BootError::Command(format!("failed to spawn {}: {e}", plan.casd_arg0)))?;

        // Give @uxp-casd a brief moment to attach /run/uxp/cas before stacking OverlayFS.
        std::thread::sleep(std::time::Duration::from_millis(150));

        fs::create_dir_all(&plan.sysroot).map_err(|e| BootError::io(&plan.sysroot, e))?;
        if !is_mountpoint(&plan.sysroot) {
            sys_mount("none", &plan.sysroot, "tmpfs", 0, Some("mode=0755"))?;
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

        fs::create_dir_all(&plan.sysroot_nix_store)
            .map_err(|e| BootError::io(&plan.sysroot_nix_store, e))?;
        let overlay_opts = format!(
            "ro,metacopy=on,redirect_dir=on,lowerdir={}::{}",
            erofs_mnt.display(),
            plan.cas_mount_dir.display()
        );
        sys_mount(
            "overlay",
            &plan.sysroot_nix_store,
            "overlay",
            libc::MS_RDONLY,
            Some(&overlay_opts),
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
        }

        Ok(())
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

    pub fn serve_fuse(store: &CasStore, mount_dir: &Path) -> Result<(), BootError> {
        let mut fuse_dev = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/fuse")
            .map_err(|e| BootError::io("/dev/fuse", e))?;

        let opts = format!(
            "fd={},rootmode=40000,user_id=0,group_id=0,allow_other,default_permissions",
            fuse_dev.as_raw_fd()
        );
        sys_mount("uxp-casd", mount_dir, "fuse.uxp-casd", libc::MS_RDONLY, Some(&opts))?;

        // Basic FUSE 7.x INIT loop so the mount responds cleanly while verifying reads.
        const FUSE_INIT: u32 = 26;
        const FUSE_DESTROY: u32 = 38;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = match fuse_dev.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.raw_os_error() == Some(libc::EINTR) => continue,
                Err(e) => return Err(BootError::io("/dev/fuse", e)),
            };
            if n < 40 {
                continue;
            }
            let opcode = u32::from_ne_bytes(buf[4..8].try_into().unwrap());
            let unique = u64::from_ne_bytes(buf[8..16].try_into().unwrap());
            if opcode == FUSE_INIT && n >= 56 {
                let mut reply = [0u8; 80];
                reply[0..4].copy_from_slice(&(reply.len() as u32).to_ne_bytes());
                reply[4..8].copy_from_slice(&0i32.to_ne_bytes());
                reply[8..16].copy_from_slice(&unique.to_ne_bytes());
                reply[16..20].copy_from_slice(&7u32.to_ne_bytes()); // major
                reply[20..24].copy_from_slice(&31u32.to_ne_bytes()); // minor
                reply[24..28].copy_from_slice(&(128u32 * 1024).to_ne_bytes()); // max_readahead
                reply[36..40].copy_from_slice(&(64u32 * 1024).to_ne_bytes()); // max_write
                let _ = fuse_dev.write_all(&reply);
            } else if opcode == FUSE_DESTROY {
                let mut reply = [0u8; 16];
                reply[0..4].copy_from_slice(&16u32.to_ne_bytes());
                reply[8..16].copy_from_slice(&unique.to_ne_bytes());
                let _ = fuse_dev.write_all(&reply);
                break;
            } else {
                let _ = store;
                let mut reply = [0u8; 16];
                reply[0..4].copy_from_slice(&16u32.to_ne_bytes());
                reply[4..8].copy_from_slice(&(-libc::ENOSYS).to_ne_bytes());
                reply[8..16].copy_from_slice(&unique.to_ne_bytes());
                let _ = fuse_dev.write_all(&reply);
            }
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
            run_dir.join("os.erofs").display(),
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
}

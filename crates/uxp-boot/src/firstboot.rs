//! Pure-Rust privileged first-boot account provisioning daemon (`uxp-boot firstboot-setupd`).
//!
//! Runs as root ONLY on Boot #1 before `/mnt/state/persist/current/var/lib/minos/setup-complete`
//! exists. Listens on `/run/minos-setup/setup.sock` (inside a `0750 root:minos-setup` directory),
//! validates the user's chosen account name and password from `minos-launcher --first-boot`,
//! creates an encrypted LUKS2 `systemd-homed` `.home` container under `/mnt/state/home/<user>.home`,
//! persists `/var/lib/systemd/home`, marks `setup-complete`, removes the socket, and exits.

use crate::secure_boot::escrow_hardware_vault_to_uxp_fabric;
use crate::{BootError, atomic_write_bytes, atomic_write_private_bytes};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroize;

pub const MAX_FIRSTBOOT_REQUEST_BYTES: usize = 8192;
const MAX_FIRSTBOOT_SEED_FILE_BYTES: u64 = 16 * 1024 * 1024;

fn default_adopt_uxp_pairing() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirstBootUserRequest {
    pub username: String,
    #[serde(default)]
    pub real_name: String,
    pub password: String,
    #[serde(default = "default_adopt_uxp_pairing")]
    pub adopt_uxp_pairing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirstBootUserResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

const RESERVED_USERNAMES: &[&str] = &[
    "root",
    "nobody",
    "daemon",
    "bin",
    "sys",
    "sync",
    "minos-setup",
    "cosmic-greeter",
    "greetd",
    "messagebus",
    "systemd-network",
    "systemd-resolve",
    "systemd-timesync",
];

pub fn validate_firstboot_request(req: &FirstBootUserRequest) -> Result<(String, String), String> {
    let user = req.username.trim().to_string();
    if user.is_empty() || user.len() > 31 {
        return Err("Username must be 1 to 31 characters.".into());
    }
    let mut chars = user.chars();
    let first = chars.next().unwrap();
    if !(first.is_ascii_lowercase() || first == '_') {
        return Err("Username must start with a lowercase letter (a-z) or underscore.".into());
    }
    if !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-') {
        return Err("Username may only contain lowercase letters, digits, '-' or '_'.".into());
    }
    if RESERVED_USERNAMES.contains(&user.as_str()) {
        return Err(format!("Username '{user}' is reserved by the system."));
    }
    if req.password.chars().count() < 4 {
        return Err("Password must be at least 4 characters.".into());
    }
    let real_name: String = req
        .real_name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let display_name = if real_name.is_empty() {
        user.clone()
    } else {
        real_name
    };
    Ok((user, display_name))
}

pub fn read_bounded_request(reader: impl Read) -> Result<String, String> {
    let mut line = String::new();
    BufReader::new(reader.take(MAX_FIRSTBOOT_REQUEST_BYTES as u64))
        .read_line(&mut line)
        .map_err(|e| format!("Failed reading setup request: {e}"))?;
    if line.is_empty() {
        return Err("Empty setup request.".into());
    }
    if line.len() >= MAX_FIRSTBOOT_REQUEST_BYTES && !line.ends_with('\n') {
        return Err("Setup request exceeds 8192-byte limit.".into());
    }
    Ok(line)
}

#[cfg(unix)]
fn lookup_group_gid(group_name: &str) -> Option<libc::gid_t> {
    use std::ffi::CString;

    let c_name = CString::new(group_name).ok()?;
    let mut grp: libc::group = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::group = std::ptr::null_mut();
    let mut buf = vec![0u8; 4096];
    let rc = unsafe {
        libc::getgrnam_r(
            c_name.as_ptr(),
            &mut grp,
            buf.as_mut_ptr().cast::<libc::c_char>(),
            buf.len(),
            &mut result,
        )
    };
    if rc == 0 && !result.is_null() {
        Some(grp.gr_gid)
    } else {
        None
    }
}

#[cfg(unix)]
fn chown_path(path: &Path, uid: Option<libc::uid_t>, gid: Option<libc::gid_t>) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    let u = uid.unwrap_or(libc::uid_t::MAX);
    let g = gid.unwrap_or(libc::gid_t::MAX);
    unsafe {
        let _ = libc::lchown(c_path.as_ptr(), u, g);
    }
}

#[cfg(unix)]
pub fn run_firstboot_setupd(socket_path: &Path, state_dir: &Path) -> Result<(), BootError> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use std::os::unix::net::UnixListener;
    use std::time::Duration;

    let marker = state_dir.join("persist/current/var/lib/minos/setup-complete");
    if marker.exists() {
        return Ok(());
    }

    let setup_gid = lookup_group_gid("minos-setup");
    if let Some(parent) = socket_path.parent() {
        let existed = parent.exists();
        fs::create_dir_all(parent).map_err(|e| BootError::io(parent, e))?;
        if !existed {
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o750));
            if let Some(gid) = setup_gid {
                chown_path(parent, None, Some(gid));
            }
        }
    }
    match fs::symlink_metadata(socket_path) {
        Ok(meta) => {
            if !meta.file_type().is_socket() {
                return Err(BootError::Command(format!(
                    "refusing to unlink non-socket path {}",
                    socket_path.display()
                )));
            }
            fs::remove_file(socket_path).map_err(|e| BootError::io(socket_path, e))?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(BootError::io(socket_path, e)),
    }

    let listener = UnixListener::bind(socket_path).map_err(|e| BootError::io(socket_path, e))?;
    // Assign group `minos-setup` and mode `0660` so the ephemeral graphical `minos-setup`
    // onboarding session can connect while all other unprivileged accounts are denied.
    if let Some(gid) = setup_gid {
        chown_path(socket_path, None, Some(gid));
    }
    fs::set_permissions(socket_path, fs::Permissions::from_mode(0o660))
        .map_err(|e| BootError::io(socket_path, e))?;

    tracing::info!(
        socket = %socket_path.display(),
        "minos firstboot-setupd ready for graphical account creation"
    );

    for incoming in listener.incoming() {
        let Ok(mut stream) = incoming else {
            continue;
        };
        let timeout = Some(Duration::from_secs(10));
        let _ = stream.set_read_timeout(timeout);
        let _ = stream.set_write_timeout(timeout);

        let resp = match read_bounded_request(&stream) {
            Ok(line) => match serde_json::from_str::<FirstBootUserRequest>(line.trim()) {
                Ok(mut req) => {
                    let res = provision_homed_account(&mut req, state_dir);
                    req.password.zeroize();
                    match res {
                        Ok(()) => FirstBootUserResponse {
                            ok: true,
                            error: None,
                        },
                        Err(msg) => FirstBootUserResponse {
                            ok: false,
                            error: Some(msg),
                        },
                    }
                }
                Err(e) => FirstBootUserResponse {
                    ok: false,
                    error: Some(format!("Invalid setup request: {e}")),
                },
            },
            Err(msg) => FirstBootUserResponse {
                ok: false,
                error: Some(msg),
            },
        };

        let mut encoded = serde_json::to_string(&resp).unwrap_or_else(|_| "{\"ok\":false}".into());
        encoded.push('\n');
        let _ = stream.write_all(encoded.as_bytes());
        let _ = stream.flush();

        if resp.ok {
            let _ = fs::remove_file(socket_path);
            tracing::info!("initial encrypted systemd-homed account created; closing setupd");
            return Ok(());
        }
    }

    Ok(())
}

#[cfg(not(unix))]
pub fn run_firstboot_setupd(_socket_path: &Path, _state_dir: &Path) -> Result<(), BootError> {
    Err(BootError::Command(
        "firstboot-setupd requires Unix domain sockets".into(),
    ))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(unix)]
fn same_dir_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_dir_inode(a: &Path, b: &Path) -> bool {
    a == b
}

#[cfg(unix)]
fn lookup_user_uid_gid(user: &str) -> Option<(libc::uid_t, libc::gid_t)> {
    if let Ok(out) = Command::new("homectl")
        .args(["inspect", "--json=short", "--no-pager", user])
        .output()
        && out.status.success()
        && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
        && let Some(uid_u64) = v.get("uid").and_then(|x| x.as_u64())
    {
        let uid = uid_u64 as libc::uid_t;
        let gid = v
            .get("gid")
            .and_then(|x| x.as_u64())
            .map(|g| g as libc::gid_t)
            .unwrap_or(uid);
        return Some((uid, gid));
    }

    let out_u = Command::new("id").args(["-u", user]).output().ok()?;
    if !out_u.status.success() {
        return None;
    }
    let uid = String::from_utf8_lossy(&out_u.stdout)
        .trim()
        .parse::<libc::uid_t>()
        .ok()?;
    let gid = Command::new("id")
        .args(["-g", user])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<libc::gid_t>().ok())
        .unwrap_or(uid);
    Some((uid, gid))
}

fn read_regular_nonsymlink_bounded(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() || meta.len() > max_bytes {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > max_bytes {
        return None;
    }
    Some(buf)
}

fn shred_and_remove_file(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path)
        && !meta.file_type().is_symlink()
        && meta.file_type().is_file()
    {
        let len = (meta.len() as usize).min(MAX_FIRSTBOOT_SEED_FILE_BYTES as usize);
        if len > 0
            && let Ok(mut f) = fs::OpenOptions::new().write(true).open(path)
        {
            let zeros = vec![0u8; len];
            let _ = f.write_all(&zeros);
            let _ = f.sync_all();
        }
        let _ = fs::remove_file(path);
    }
}

/// If the user chose "Add this to my devices" and paired with an existing UXP fabric during
/// graphical onboarding (`minos-setup`), escrow `hardware-vault.json` immediately and stage the
/// enrolled `agent-state.json` + `uxp-identity.json` (plus any mirrored `agent.json`) for atomic
/// import into the new user's encrypted `systemd-homed` home on first sign-in.
#[cfg(unix)]
fn handover_firstboot_uxp_state(
    user: &str,
    owner: Option<(libc::uid_t, libc::gid_t)>,
    state_dir: &Path,
    setup_home: &Path,
) {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    let agent_sock = setup_home.join("uxp/uxp-agent.sock");
    if fs::symlink_metadata(&agent_sock)
        .map(|m| m.file_type().is_socket())
        .unwrap_or(false)
    {
        match escrow_hardware_vault_to_uxp_fabric(state_dir, &agent_sock, now_unix()) {
            Ok(rec) => {
                tracing::info!(
                    fabric = ?rec.escrowed_to_fabric,
                    "escrowed hardware recovery vault via first-boot UXP pairing session"
                );
                let persisted_trust =
                    state_dir.join("persist/current/var/lib/uxp/hardware-trust.json");
                let run_trust = Path::new("/run/minos/hardware-trust.json");
                if let Ok(bytes) = fs::read(&persisted_trust)
                    && Path::new("/run/minos").is_dir()
                {
                    let _ = atomic_write_bytes(run_trust, &bytes);
                    let _ = fs::set_permissions(run_trust, fs::Permissions::from_mode(0o644));
                }
            }
            Err(e) => {
                tracing::debug!(error = %e, "first-boot hardware vault escrow deferred until login");
            }
        }
    }

    let src_agent_state = setup_home.join("uxp/agent-state.json");
    let Some(mut state_bytes) =
        read_regular_nonsymlink_bounded(&src_agent_state, MAX_FIRSTBOOT_SEED_FILE_BYTES)
    else {
        return;
    };

    let is_paired = serde_json::from_slice::<serde_json::Value>(&state_bytes)
        .ok()
        .and_then(|v| {
            let has_device = v
                .get("device_id")
                .and_then(|d| d.as_str())
                .is_some_and(|s| !s.trim().is_empty());
            let has_peers = v
                .get("peers")
                .and_then(|p| p.as_object())
                .is_some_and(|m| !m.is_empty());
            Some(has_device && has_peers)
        })
        .unwrap_or(false);

    if !is_paired {
        state_bytes.zeroize();
        return;
    }

    let seed_parent = state_dir.join("persist/current/var/lib/minos/firstboot-uxp-seed");
    let user_seed_dir = seed_parent.join(user);
    if fs::create_dir_all(&user_seed_dir).is_err() {
        state_bytes.zeroize();
        return;
    }
    let _ = fs::set_permissions(&seed_parent, fs::Permissions::from_mode(0o711));
    let _ = fs::set_permissions(&user_seed_dir, fs::Permissions::from_mode(0o700));
    if let Some((uid, gid)) = owner {
        chown_path(&user_seed_dir, Some(uid), Some(gid));
    }

    let dst_agent_state = user_seed_dir.join("agent-state.json");
    if atomic_write_private_bytes(&dst_agent_state, &state_bytes).is_ok() {
        if let Some((uid, gid)) = owner {
            chown_path(&dst_agent_state, Some(uid), Some(gid));
        }
        shred_and_remove_file(&src_agent_state);
    }
    state_bytes.zeroize();

    for (rel_src, dst_name) in [
        (".config/minos/uxp-identity.json", "uxp-identity.json"),
        (".config/minos/agent.json", "agent.json"),
    ] {
        let src = setup_home.join(rel_src);
        if let Some(mut bytes) =
            read_regular_nonsymlink_bounded(&src, MAX_FIRSTBOOT_SEED_FILE_BYTES)
        {
            if serde_json::from_slice::<serde_json::Value>(&bytes).is_ok() {
                let dst = user_seed_dir.join(dst_name);
                if atomic_write_private_bytes(&dst, &bytes).is_ok() {
                    if let Some((uid, gid)) = owner {
                        chown_path(&dst, Some(uid), Some(gid));
                    }
                    shred_and_remove_file(&src);
                }
            }
            bytes.zeroize();
        }
    }

    tracing::info!(
        user = %user,
        seed_dir = %user_seed_dir.display(),
        "staged paired first-boot UXP fabric state for encrypted home handover"
    );
}

fn hash_password_sha512_crypt(password: &str) -> Result<String, String> {
    let mut child = Command::new("openssl")
        .args(["passwd", "-6", "-stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed spawning openssl passwd: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let mut payload = format!("{password}\n");
        let write_res = stdin.write_all(payload.as_bytes());
        payload.zeroize();
        write_res.map_err(|e| format!("Failed piping password to openssl: {e}"))?;
    }

    let out = child
        .wait_with_output()
        .map_err(|e| format!("Failed waiting for openssl passwd: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("openssl passwd failed: {stderr}"));
    }
    let hash = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !hash.starts_with("$6$") {
        return Err("openssl passwd did not return a SHA-512 crypt hash".into());
    }
    Ok(hash)
}

fn build_homed_identity_json(
    user: &str,
    real_name: &str,
    image_path: &Path,
    hashed_password: &str,
    plaintext_password: &str,
) -> String {
    serde_json::json!({
        "userName": user,
        "realName": real_name,
        "disposition": "regular",
        "storage": "luks",
        "fileSystemType": "ext4",
        "imagePath": image_path.to_string_lossy(),
        "memberOf": ["wheel", "users", "video", "audio", "networkmanager"],
        "privileged": {
            "hashedPassword": [hashed_password]
        },
        "secret": {
            "password": [plaintext_password]
        }
    })
    .to_string()
}

fn provision_homed_account(req: &mut FirstBootUserRequest, state_dir: &Path) -> Result<(), String> {
    let (user, real_name) = validate_firstboot_request(req)?;

    let home_root = state_dir.join("home");
    let persist_homed = state_dir.join("persist/current/var/lib/systemd/home");
    let minos_var = state_dir.join("persist/current/var/lib/minos");
    for d in [&home_root, &persist_homed, &minos_var] {
        fs::create_dir_all(d).map_err(|e| format!("Failed creating {}: {e}", d.display()))?;
    }

    let image_path = home_root.join(format!("{user}.home"));
    let inspect_ok = Command::new("homectl")
        .args(["inspect", "--no-pager", &user])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if !inspect_ok {
        let mut hashed_pw = hash_password_sha512_crypt(&req.password)?;
        let mut identity_json =
            build_homed_identity_json(&user, &real_name, &image_path, &hashed_pw, &req.password);
        hashed_pw.zeroize();

        let mut child = Command::new("homectl")
            .args(["create", "--identity=-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                identity_json.zeroize();
                req.password.zeroize();
                format!("Failed running homectl: {e}")
            })?;

        if let Some(mut stdin) = child.stdin.take() {
            let write_res = stdin.write_all(identity_json.as_bytes());
            identity_json.zeroize();
            if let Err(e) = write_res {
                req.password.zeroize();
                let _ = child.wait();
                return Err(format!("Failed writing homed identity to homectl: {e}"));
            }
        } else {
            identity_json.zeroize();
        }

        let out = child.wait_with_output().map_err(|e| {
            req.password.zeroize();
            format!("Failed waiting for homectl create: {e}")
        })?;

        if !out.status.success() {
            req.password.zeroize();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("homectl create failed: {stderr}"));
        }

        // Verify the newly created LUKS2 systemd-homed account actually authenticates with the
        // chosen password before marking setup complete and handing off to cosmic-greeter.
        let auth_out = Command::new("homectl")
            .args(["authenticate", &user])
            .env("PASSWORD", &req.password)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output();
        req.password.zeroize();
        match auth_out {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(format!(
                    "Account created, but password verification failed: {stderr}"
                ));
            }
            Err(e) => {
                return Err(format!(
                    "Account created, but failed running homectl authenticate: {e}"
                ));
            }
        }
    } else {
        req.password.zeroize();
    }

    // Ensure `/var/lib/systemd/home` records are mirrored onto `/mnt/state/persist/current`
    // when `/var/lib/systemd/home` is not already bind-mounted to `persist_homed`.
    let live_homed = Path::new("/var/lib/systemd/home");
    if live_homed.exists() && !same_dir_inode(live_homed, &persist_homed) {
        let _ = Command::new("cp")
            .args(["-a", "/var/lib/systemd/home/.", &persist_homed.to_string_lossy()])
            .status();
    }

    #[cfg(unix)]
    {
        let owner = lookup_user_uid_gid(&user);
        let setup_home = std::env::var("MINOS_FIRSTBOOT_SETUP_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/run/minos-setup/home"));
        if req.adopt_uxp_pairing {
            handover_firstboot_uxp_state(&user, owner, state_dir, &setup_home);
        } else {
            shred_and_remove_file(&setup_home.join("uxp/agent-state.json"));
            shred_and_remove_file(&setup_home.join(".config/minos/uxp-identity.json"));
            shred_and_remove_file(&setup_home.join(".config/minos/agent.json"));
        }
        ensure_uxp_mountpoint_owner(&user, owner);
    }

    let marker = minos_var.join("setup-complete");
    atomic_write_bytes(&marker, format!("{user}\n").as_bytes())
        .map_err(|e| format!("Failed writing setup-complete marker: {e}"))?;

    Ok(())
}

#[cfg(unix)]
fn ensure_uxp_mountpoint_owner(user: &str, resolved_owner: Option<(libc::uid_t, libc::gid_t)>) {
    use std::ffi::CString;
    use std::os::unix::fs::PermissionsExt;

    let mount_dir = Path::new("/uxp");
    let Ok(meta) = fs::symlink_metadata(mount_dir) else {
        return;
    };
    if !meta.file_type().is_dir() {
        return;
    }
    let Some((uid, _)) = resolved_owner.or_else(|| lookup_user_uid_gid(user)) else {
        return;
    };
    if let Ok(c_path) = CString::new("/uxp") {
        let rc = unsafe { libc::chown(c_path.as_ptr(), uid, 0) };
        if rc != 0 {
            tracing::warn!("failed setting /uxp ownership to uid {uid}");
        }
    }
    let _ = fs::set_permissions(mount_dir, fs::Permissions::from_mode(0o755));
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn validates_firstboot_usernames_and_passwords() {
        let ok_req = FirstBootUserRequest {
            username: "carlo".into(),
            real_name: "Carlo".into(),
            password: "correct-horse-battery".into(),
            adopt_uxp_pairing: true,
        };
        assert_eq!(
            validate_firstboot_request(&ok_req).unwrap(),
            ("carlo".into(), "Carlo".into())
        );

        let reserved = FirstBootUserRequest {
            username: "root".into(),
            real_name: String::new(),
            password: "secret".into(),
            adopt_uxp_pairing: true,
        };
        assert!(validate_firstboot_request(&reserved).is_err());

        let bad_chars = FirstBootUserRequest {
            username: "Carlo Admin!".into(),
            real_name: String::new(),
            password: "secret".into(),
            adopt_uxp_pairing: true,
        };
        assert!(validate_firstboot_request(&bad_chars).is_err());

        let short_pw = FirstBootUserRequest {
            username: "carlo".into(),
            real_name: String::new(),
            password: "123".into(),
            adopt_uxp_pairing: true,
        };
        assert!(validate_firstboot_request(&short_pw).is_err());
    }

    #[test]
    fn read_bounded_request_accepts_normal_lines_and_rejects_oversized_lines() {
        let ok = "{\"username\":\"carlo\",\"password\":\"hunter2\"}\n";
        assert_eq!(read_bounded_request(ok.as_bytes()).unwrap(), ok);

        let oversized = vec![b'a'; MAX_FIRSTBOOT_REQUEST_BYTES + 128];
        assert!(read_bounded_request(oversized.as_slice()).is_err());

        let exact_no_nl = vec![b'b'; MAX_FIRSTBOOT_REQUEST_BYTES];
        assert!(read_bounded_request(exact_no_nl.as_slice()).is_err());

        assert!(read_bounded_request(&b""[..]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn handover_stages_paired_uxp_state_and_skips_unpaired_or_symlink_state() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TempDir::new().unwrap();
        let state_dir = tmp.path().join("state");
        let setup_home = tmp.path().join("setup-home");
        fs::create_dir_all(setup_home.join("uxp")).unwrap();
        fs::create_dir_all(setup_home.join(".config/minos")).unwrap();

        // 1. Unpaired standalone uxp-agent state (`peers: {}`) must NOT be handed over.
        fs::write(
            setup_home.join("uxp/agent-state.json"),
            r#"{"device_id":"d-test1","fabric_id":"f-standalone","peers":{}}"#,
        )
        .unwrap();
        handover_firstboot_uxp_state("carlo", None, &state_dir, &setup_home);
        assert!(
            !state_dir
                .join("persist/current/var/lib/minos/firstboot-uxp-seed/carlo/agent-state.json")
                .exists()
        );

        // 2. Paired uxp-agent state (`peers` non-empty) IS staged with 0600 permissions and shredded from setup_home.
        // The signed log of a few devices takes about a megabyte.
        let log = "A".repeat(1024 * 1024);
        let paired_json = format!(
            r#"{{"device_id":"d-test2","fabric_id":"f-real","peers":{{"d-mac":{{"alias":"mac"}}}},"membership_log_entries":["{log}"]}}"#
        );
        let id_json = r#"{"device_name":"minos","device_id":"d-test2"}"#;
        fs::write(setup_home.join("uxp/agent-state.json"), &paired_json).unwrap();
        fs::write(
            setup_home.join(".config/minos/uxp-identity.json"),
            id_json,
        )
        .unwrap();
        std::os::unix::fs::symlink(
            "/etc/passwd",
            setup_home.join(".config/minos/agent.json"),
        )
        .unwrap();

        handover_firstboot_uxp_state("carlo", None, &state_dir, &setup_home);

        let seed_dir = state_dir.join("persist/current/var/lib/minos/firstboot-uxp-seed/carlo");
        assert_eq!(
            fs::read_to_string(seed_dir.join("agent-state.json")).unwrap(),
            paired_json
        );
        assert_eq!(
            fs::read_to_string(seed_dir.join("uxp-identity.json")).unwrap(),
            id_json
        );
        assert!(
            !seed_dir.join("agent.json").exists(),
            "symlinks must be rejected"
        );
        assert!(
            !setup_home.join("uxp/agent-state.json").exists(),
            "ephemeral setup copy must be removed after handover"
        );
        let mode = fs::metadata(seed_dir.join("agent-state.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn builds_homed_identity_json_with_hashed_and_secret_password() {
        let json_str = build_homed_identity_json(
            "carlo",
            "Carlo",
            Path::new("/mnt/state/home/carlo.home"),
            "$6$rounds=5000$saltsalt$hashvalue",
            "correct-horse-battery",
        );
        let v: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(v["userName"], "carlo");
        assert_eq!(v["realName"], "Carlo");
        assert_eq!(v["storage"], "luks");
        assert_eq!(v["fileSystemType"], "ext4");
        assert_eq!(v["imagePath"], "/mnt/state/home/carlo.home");
        assert_eq!(
            v["privileged"]["hashedPassword"][0],
            "$6$rounds=5000$saltsalt$hashvalue"
        );
        assert_eq!(v["secret"]["password"][0], "correct-horse-battery");
    }
}

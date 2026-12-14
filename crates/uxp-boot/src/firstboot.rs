//! Pure-Rust privileged first-boot account provisioning daemon (`uxp-boot firstboot-setupd`).
//!
//! Runs as root ONLY on Boot #1 before `/mnt/state/persist/current/var/lib/minos/setup-complete`
//! exists. Listens on `/run/minos-setup/setup.sock` (inside a `0750 root:minos-setup` directory),
//! validates the user's chosen account name and password from `minos-launcher --first-boot`,
//! creates an encrypted LUKS2 `systemd-homed` `.home` container under `/mnt/state/home/<user>.home`,
//! persists `/var/lib/systemd/home`, marks `setup-complete`, removes the socket, and exits.

use crate::{BootError, atomic_write_bytes};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use zeroize::Zeroize;

pub const MAX_FIRSTBOOT_REQUEST_BYTES: usize = 8192;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirstBootUserRequest {
    pub username: String,
    #[serde(default)]
    pub real_name: String,
    pub password: String,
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
pub fn run_firstboot_setupd(socket_path: &Path, state_dir: &Path) -> Result<(), BootError> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use std::os::unix::net::UnixListener;
    use std::time::Duration;

    let marker = state_dir.join("persist/current/var/lib/minos/setup-complete");
    if marker.exists() {
        return Ok(());
    }

    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent).map_err(|e| BootError::io(parent, e))?;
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
    // Access is gated by parent directory `/run/minos-setup` (`0750 root:minos-setup`).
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
        .args(["inspect", &user])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if !inspect_ok {
        let out = Command::new("homectl")
            .arg("create")
            .arg(&user)
            .arg("--storage=luks")
            .arg("--fs-type=ext4")
            .arg(format!("--image-path={}", image_path.display()))
            .arg(format!("--real-name={real_name}"))
            .arg("--member-of=wheel,users,video,audio,networkmanager,input")
            .env("NEWPASSWORD", &req.password)
            .stdin(Stdio::null())
            .output();
        req.password.zeroize();
        let out = out.map_err(|e| format!("Failed running homectl: {e}"))?;

        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("homectl create failed: {stderr}"));
        }
    } else {
        req.password.zeroize();
    }

    // Ensure `/var/lib/systemd/home` records are mirrored onto `/mnt/state/persist/current`
    if Path::new("/var/lib/systemd/home").exists() {
        let _ = Command::new("cp")
            .args([
                "-a",
                "/var/lib/systemd/home/.",
                &persist_homed.to_string_lossy(),
            ])
            .status();
    }

    let marker = minos_var.join("setup-complete");
    atomic_write_bytes(&marker, format!("{user}\n").as_bytes())
        .map_err(|e| format!("Failed writing setup-complete marker: {e}"))?;

    #[cfg(unix)]
    ensure_uxp_mountpoint_owner(&user);

    Ok(())
}

#[cfg(unix)]
fn ensure_uxp_mountpoint_owner(user: &str) {
    use std::ffi::CString;
    use std::os::unix::fs::PermissionsExt;

    let mount_dir = Path::new("/uxp");
    let Ok(meta) = fs::symlink_metadata(mount_dir) else {
        return;
    };
    if !meta.file_type().is_dir() {
        return;
    }
    let Ok(out) = Command::new("id").args(["-u", user]).output() else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let Ok(uid) = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<libc::uid_t>()
    else {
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

    #[test]
    fn validates_firstboot_usernames_and_passwords() {
        let ok_req = FirstBootUserRequest {
            username: "carlo".into(),
            real_name: "Carlo".into(),
            password: "correct-horse-battery".into(),
        };
        assert_eq!(
            validate_firstboot_request(&ok_req).unwrap(),
            ("carlo".into(), "Carlo".into())
        );

        let reserved = FirstBootUserRequest {
            username: "root".into(),
            real_name: String::new(),
            password: "secret".into(),
        };
        assert!(validate_firstboot_request(&reserved).is_err());

        let bad_chars = FirstBootUserRequest {
            username: "Carlo Admin!".into(),
            real_name: String::new(),
            password: "secret".into(),
        };
        assert!(validate_firstboot_request(&bad_chars).is_err());

        let short_pw = FirstBootUserRequest {
            username: "carlo".into(),
            real_name: String::new(),
            password: "123".into(),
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
}

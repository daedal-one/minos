//! Local Unix-domain control socket for `uxp-mcp-bridge`.
//!
//! Used by `cosmic-applet-uxp` (live lease list, master AI toggle, panic revoke)
//! and `minos-launcher` (minting scoped capability leases on intent dispatch).

use crate::mcp::{MAX_LINE_BYTES, read_bounded_line};
use crate::policy::{CapabilityLease, PolicyEngine};
use serde::{Deserialize, Serialize};
use std::io::{BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const SOCKET_IO_TIMEOUT: Duration = Duration::from_secs(5);

pub fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Verify that `dir` is a real directory owned by the effective UID with no group/other bits (`0700`).
pub fn verify_secure_dir(dir: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("runtime path '{}' is not a real directory", dir.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = unsafe { libc::geteuid() };
        if meta.uid() != uid {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "runtime directory '{}' owned by uid {}, expected {uid}",
                    dir.display(),
                    meta.uid()
                ),
            ));
        }
        if (meta.mode() & 0o077) != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "runtime directory '{}' has insecure mode {:03o} (group/other bits must be 0)",
                    dir.display(),
                    meta.mode() & 0o777
                ),
            ));
        }
    }
    Ok(())
}

/// Create or open the dedicated `0700` runtime directory (`$XDG_RUNTIME_DIR/minos-mcp` or
/// `$HOME/.local/state/minos-mcp`), refusing any `/tmp` fallback.
pub fn ensure_secure_runtime_dir_from(
    xdg_runtime_dir: Option<&str>,
    home: Option<&str>,
) -> std::io::Result<PathBuf> {
    let dir = if let Some(xdg) = xdg_runtime_dir.filter(|s| !s.is_empty()) {
        PathBuf::from(xdg).join("minos-mcp")
    } else if let Some(home) = home.filter(|s| !s.is_empty()) {
        PathBuf::from(home).join(".local/state/minos-mcp")
    } else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "neither XDG_RUNTIME_DIR nor HOME is set; refusing insecure /tmp fallback",
        ));
    };

    match std::fs::symlink_metadata(&dir) {
        Ok(_) => verify_secure_dir(&dir)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&dir)?;
            verify_secure_dir(&dir)?;
        }
        Err(e) => return Err(e),
    }

    Ok(dir)
}

pub fn ensure_secure_runtime_dir() -> std::io::Result<PathBuf> {
    ensure_secure_runtime_dir_from(
        non_empty_env("XDG_RUNTIME_DIR").as_deref(),
        non_empty_env("HOME").as_deref(),
    )
}

pub fn default_control_socket_path_from(
    mcp_control_socket: Option<&str>,
    control_sock: Option<&str>,
    xdg_runtime_dir: Option<&str>,
    home: Option<&str>,
) -> std::io::Result<PathBuf> {
    if let Some(path) = mcp_control_socket
        .filter(|s| !s.is_empty())
        .or_else(|| control_sock.filter(|s| !s.is_empty()))
    {
        return Ok(PathBuf::from(path));
    }
    Ok(ensure_secure_runtime_dir_from(xdg_runtime_dir, home)?.join("uxp-mcp-bridge.sock"))
}

/// Resolve the `uxp-mcp-bridge` control socket path consistently for both daemon and clients:
/// `MINOS_MCP_CONTROL_SOCKET` -> `MINOS_CONTROL_SOCK` ->
/// `$XDG_RUNTIME_DIR/minos-mcp/uxp-mcp-bridge.sock` or `$HOME/.local/state/minos-mcp/uxp-mcp-bridge.sock`
/// (refusing `/tmp`).
pub fn default_control_socket_path() -> std::io::Result<PathBuf> {
    default_control_socket_path_from(
        non_empty_env("MINOS_MCP_CONTROL_SOCKET").as_deref(),
        non_empty_env("MINOS_CONTROL_SOCK").as_deref(),
        non_empty_env("XDG_RUNTIME_DIR").as_deref(),
        non_empty_env("HOME").as_deref(),
    )
}

/// Resolve the `uxp-mcp-bridge` MCP JSON-RPC socket path (`uxp-mcp-bridge.mcp.sock`).
pub fn default_mcp_socket_path() -> std::io::Result<PathBuf> {
    if let Some(path) = non_empty_env("MINOS_MCP_SOCK") {
        return Ok(PathBuf::from(path));
    }
    Ok(default_control_socket_path()?.with_extension("mcp.sock"))
}

/// Safely bind a Unix domain socket at `path`: creates parent dirs `0700`, refuses to unlink
/// non-socket files/symlinks, binds, and restricts socket permissions to `0600`.
pub fn bind_secure_unix_listener(path: &Path) -> std::io::Result<UnixListener> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(parent)?;
    }

    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            #[cfg(unix)]
            let is_socket = {
                use std::os::unix::fs::FileTypeExt;
                meta.file_type().is_socket()
            };
            #[cfg(not(unix))]
            let is_socket = false;

            if !is_socket {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!(
                        "refusing to unlink non-socket path '{}'",
                        path.display()
                    ),
                ));
            }
            std::fs::remove_file(path)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    let listener = UnixListener::bind(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(listener)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ControlRequest {
    GetStatus,
    GrantLease { lease: CapabilityLease },
    RevokeLease { lease_id: String },
    PanicRevokeAll,
    SetMasterEnabled { enabled: bool },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeStatus {
    pub ai_master_enabled: bool,
    pub active_leases: Vec<CapabilityLease>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ControlResponse {
    Status(BridgeStatus),
    Ok { message: String },
    RevokedCount { count: usize },
    Error { message: String },
}

pub fn handle_control_request(policy: &PolicyEngine, req: ControlRequest) -> ControlResponse {
    match req {
        ControlRequest::GetStatus => ControlResponse::Status(BridgeStatus {
            ai_master_enabled: policy.is_master_enabled(),
            active_leases: policy.active_leases(),
        }),
        ControlRequest::GrantLease { lease } => {
            let id = lease.lease_id.clone();
            policy.grant_lease(lease);
            ControlResponse::Ok {
                message: format!("granted lease '{id}'"),
            }
        }
        ControlRequest::RevokeLease { lease_id } => {
            let removed = policy.revoke_lease(&lease_id);
            ControlResponse::RevokedCount {
                count: usize::from(removed),
            }
        }
        ControlRequest::PanicRevokeAll => ControlResponse::RevokedCount {
            count: policy.revoke_all_leases(),
        },
        ControlRequest::SetMasterEnabled { enabled } => {
            policy.set_master_enabled(enabled);
            ControlResponse::Ok {
                message: format!("ai_master_enabled={enabled}"),
            }
        }
    }
}

/// Bind a Unix-domain control socket and serve requests in a background thread.
pub fn spawn_control_server(
    socket_path: impl AsRef<Path>,
    policy: Arc<PolicyEngine>,
) -> std::io::Result<ControlServerHandle> {
    let path = socket_path.as_ref().to_path_buf();
    let listener = bind_secure_unix_listener(&path)?;

    let server_path = path.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let policy = Arc::clone(&policy);
            std::thread::spawn(move || {
                let _ = serve_client(stream, &policy);
            });
        }
        let _ = std::fs::remove_file(&server_path);
    });

    Ok(ControlServerHandle { path })
}

#[cfg(target_os = "linux")]
fn verify_same_uid_peer(stream: &UnixStream) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if rc != 0 || len as usize != std::mem::size_of::<libc::ucred>() {
        return Err(std::io::Error::last_os_error());
    }
    let euid = unsafe { libc::geteuid() };
    if cred.uid != euid {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("control socket peer uid {} != effective uid {euid}", cred.uid),
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn verify_same_uid_peer(stream: &UnixStream) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut cred: libc::xucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::xucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            0,
            libc::LOCAL_PEERCRED,
            (&mut cred as *mut libc::xucred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let euid = unsafe { libc::geteuid() };
    if cred.cr_uid != euid {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "control socket peer uid {} != effective uid {euid}",
                cred.cr_uid
            ),
        ));
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn verify_same_uid_peer(_stream: &UnixStream) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "peer credential verification unsupported on this Unix target",
    ))
}

fn serve_client(stream: UnixStream, policy: &PolicyEngine) -> std::io::Result<()> {
    verify_same_uid_peer(&stream)?;
    stream.set_read_timeout(Some(SOCKET_IO_TIMEOUT))?;
    stream.set_write_timeout(Some(SOCKET_IO_TIMEOUT))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        match read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                let resp = ControlResponse::Error {
                    message: e.to_string(),
                };
                let encoded = serde_json::to_string(&resp).expect("control response serialization");
                let _ = writeln!(writer, "{encoded}");
                let _ = writer.flush();
                return Err(e);
            }
            Err(e) => return Err(e),
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<ControlRequest>(trimmed) {
            Ok(req) => handle_control_request(policy, req),
            Err(e) => ControlResponse::Error {
                message: format!("invalid control request: {e}"),
            },
        };
        let encoded = serde_json::to_string(&resp).expect("control response serialization");
        writeln!(writer, "{encoded}")?;
        writer.flush()?;
    }
    Ok(())
}

pub struct ControlServerHandle {
    path: PathBuf,
}

impl ControlServerHandle {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ControlServerHandle {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Transport abstraction for `ControlRequest` -> `ControlResponse`, implemented
/// both by `ControlClient` (Unix socket) and `InProcessControl` (for sandboxed tests).
pub trait ControlTransport {
    fn send(&self, req: &ControlRequest) -> std::io::Result<ControlResponse>;

    fn status(&self) -> std::io::Result<BridgeStatus> {
        match self.send(&ControlRequest::GetStatus)? {
            ControlResponse::Status(s) => Ok(s),
            other => Err(std::io::Error::other(format!("unexpected response: {other:?}"))),
        }
    }
}

/// In-process transport backed directly by a `PolicyEngine` (ideal for unit tests & Nix sandboxes).
#[derive(Clone)]
pub struct InProcessControl {
    policy: Arc<PolicyEngine>,
}

impl InProcessControl {
    pub fn new(policy: Arc<PolicyEngine>) -> Self {
        Self { policy }
    }
}

impl ControlTransport for InProcessControl {
    fn send(&self, req: &ControlRequest) -> std::io::Result<ControlResponse> {
        Ok(handle_control_request(&self.policy, req.clone()))
    }
}

/// Typed Unix-socket client used by `cosmic-applet-uxp`, `minos-launcher`, and `minosd`.
#[derive(Debug, Clone)]
pub struct ControlClient {
    socket_path: PathBuf,
    timeout: Duration,
}

impl ControlClient {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout: SOCKET_IO_TIMEOUT,
        }
    }

    pub fn with_timeout(socket_path: impl Into<PathBuf>, timeout: Duration) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout,
        }
    }
}

impl ControlTransport for ControlClient {
    fn send(&self, req: &ControlRequest) -> std::io::Result<ControlResponse> {
        let mut stream = UnixStream::connect(&self.socket_path)?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        let encoded = serde_json::to_string(req).map_err(std::io::Error::other)?;
        writeln!(stream, "{encoded}")?;
        stream.flush()?;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let n = read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "control socket closed without response",
            ));
        }
        serde_json::from_str(line.trim()).map_err(std::io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn ensure_secure_runtime_dir_uses_0700_and_never_tmp() {
        let tmp = std::env::temp_dir().join(format!("minos-rt-dir-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // Rejects when neither XDG_RUNTIME_DIR nor HOME is set
        assert!(ensure_secure_runtime_dir_from(None, None).is_err());
        assert!(ensure_secure_runtime_dir_from(Some(""), Some("")).is_err());

        // Uses $XDG_RUNTIME_DIR/minos-mcp with 0700 permissions
        let xdg_rt = ensure_secure_runtime_dir_from(Some(tmp.to_str().unwrap()), None).unwrap();
        assert_eq!(xdg_rt, tmp.join("minos-mcp"));
        assert_eq!(fs::symlink_metadata(&xdg_rt).unwrap().permissions().mode() & 0o777, 0o700);

        // Falls back to $HOME/.local/state/minos-mcp when XDG_RUNTIME_DIR is absent
        let home_base = tmp.join("home");
        fs::create_dir_all(&home_base).unwrap();
        let home_rt = ensure_secure_runtime_dir_from(None, Some(home_base.to_str().unwrap())).unwrap();
        assert_eq!(home_rt, home_base.join(".local/state/minos-mcp"));
        assert_eq!(fs::symlink_metadata(&home_rt).unwrap().permissions().mode() & 0o777, 0o700);

        // Rejects insecure 0755 existing runtime dir
        let bad_xdg = tmp.join("bad-xdg");
        fs::create_dir_all(bad_xdg.join("minos-mcp")).unwrap();
        fs::set_permissions(bad_xdg.join("minos-mcp"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ensure_secure_runtime_dir_from(Some(bad_xdg.to_str().unwrap()), None).is_err());

        // Rejects symlink runtime dir
        let sym_xdg = tmp.join("sym-xdg");
        fs::create_dir_all(&sym_xdg).unwrap();
        symlink(&xdg_rt, sym_xdg.join("minos-mcp")).unwrap();
        assert!(ensure_secure_runtime_dir_from(Some(sym_xdg.to_str().unwrap()), None).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn default_control_socket_path_prefers_env_then_secure_runtime_dir() {
        let tmp = std::env::temp_dir().join(format!("minos-ctrl-path-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        assert_eq!(
            default_control_socket_path_from(
                Some("/custom/mcp.sock"),
                Some("/custom/ctrl.sock"),
                Some(tmp.to_str().unwrap()),
                None,
            )
            .unwrap(),
            PathBuf::from("/custom/mcp.sock")
        );
        assert_eq!(
            default_control_socket_path_from(
                None,
                Some("/custom/ctrl.sock"),
                Some(tmp.to_str().unwrap()),
                None,
            )
            .unwrap(),
            PathBuf::from("/custom/ctrl.sock")
        );
        assert_eq!(
            default_control_socket_path_from(None, None, Some(tmp.to_str().unwrap()), None)
                .unwrap(),
            tmp.join("minos-mcp/uxp-mcp-bridge.sock")
        );
        assert!(default_control_socket_path_from(None, None, None, None).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn bind_secure_unix_listener_refuses_non_socket_and_symlink_targets() {
        let tmp = std::env::temp_dir().join(format!("minos-bind-check-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let regular = tmp.join("victim.txt");
        fs::write(&regular, "important").unwrap();
        let err = bind_secure_unix_listener(&regular).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&regular).unwrap(), "important");

        let link = tmp.join("evil.sock");
        symlink(&regular, &link).unwrap();
        let err = bind_secure_unix_listener(&link).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&regular).unwrap(), "important");

        let _ = fs::remove_dir_all(&tmp);
    }
}

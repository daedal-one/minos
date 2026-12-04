//! Local Unix-domain control socket for `uxp-mcp-bridge`.
//!
//! Used by `cosmic-applet-uxp` (live lease list, master AI toggle, panic revoke)
//! and `minos-launcher` (minting scoped capability leases on intent dispatch).

use crate::policy::{CapabilityLease, PolicyEngine};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let listener = UnixListener::bind(&path)?;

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

fn serve_client(stream: UnixStream, policy: &PolicyEngine) -> std::io::Result<()> {
    let mut writer = stream.try_clone()?;
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let line = line?;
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

/// Typed Unix-socket client used by `cosmic-applet-uxp` and `minos-launcher`.
#[derive(Debug, Clone)]
pub struct ControlClient {
    socket_path: PathBuf,
}

impl ControlClient {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
        }
    }
}

impl ControlTransport for ControlClient {
    fn send(&self, req: &ControlRequest) -> std::io::Result<ControlResponse> {
        let mut stream = UnixStream::connect(&self.socket_path)?;
        let encoded = serde_json::to_string(req).map_err(std::io::Error::other)?;
        writeln!(stream, "{encoded}")?;
        stream.flush()?;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        serde_json::from_str(line.trim()).map_err(std::io::Error::other)
    }
}

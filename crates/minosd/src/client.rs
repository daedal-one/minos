//! Typed Unix-domain-socket JSON-RPC 2.0 client (`MinosdClient`) for `minosd.sock`,
//! shared by `minosctl`, `minos-launcher`, `cosmic-applet-uxp`, and out-of-process
//! built-in MCP server processes (`minos-shell`, `minos-genui`).

use crate::protocol::{
    ApprovalDecision, DaemonEvent, DaemonStateSnapshot, MAX_FRAME_BYTES, PeerRole, RpcError,
    RpcRequest, RpcResponse,
};
use minos_harness::HarnessKind;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use uxp_mcp_bridge::control::{ensure_secure_runtime_dir_from, non_empty_env};

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("I/O error communicating with minosd at '{}': {source}", socket_path.display())]
    Io {
        socket_path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("minosd RPC error ({code}): {message}")]
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },
}

impl ClientError {
    pub fn from_rpc(err: RpcError) -> Self {
        Self::Rpc {
            code: err.code,
            message: err.message,
            data: err.data,
        }
    }
}

/// Resolve the secure Unix domain socket path for `minosd`:
/// `MINOSD_SOCKET` -> `$XDG_RUNTIME_DIR/minos-mcp/minosd.sock` ->
/// `$HOME/.local/state/minos-mcp/minosd.sock` (refusing `/tmp`).
pub fn default_minosd_socket_path() -> io::Result<PathBuf> {
    default_minosd_socket_path_from(
        non_empty_env("MINOSD_SOCKET").as_deref(),
        non_empty_env("XDG_RUNTIME_DIR").as_deref(),
        non_empty_env("HOME").as_deref(),
    )
}

pub fn default_minosd_socket_path_from(
    minosd_socket: Option<&str>,
    xdg_runtime_dir: Option<&str>,
    home: Option<&str>,
) -> io::Result<PathBuf> {
    if let Some(custom) = minosd_socket.filter(|s| !s.trim().is_empty()) {
        return Ok(PathBuf::from(custom));
    }
    Ok(ensure_secure_runtime_dir_from(xdg_runtime_dir, home)?.join("minosd.sock"))
}

/// Async JSON-RPC 2.0 client connecting to `minosd.sock`.
#[derive(Debug)]
pub struct MinosdClient {
    socket_path: PathBuf,
    role: PeerRole,
    next_id: AtomicU64,
}

impl Clone for MinosdClient {
    fn clone(&self) -> Self {
        Self {
            socket_path: self.socket_path.clone(),
            role: self.role.clone(),
            next_id: AtomicU64::new(self.next_id.load(Ordering::Relaxed)),
        }
    }
}

impl MinosdClient {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            role: PeerRole::TrustedUi,
            next_id: AtomicU64::new(1),
        }
    }

    pub fn from_default_env() -> io::Result<Self> {
        Ok(Self::new(default_minosd_socket_path()?))
    }

    /// Create an unprivileged agent-scoped client locked permanently to `PeerRole::AgentMcp`
    /// on every connection via an initial `minosd.auth` handshake.
    pub fn for_agent(socket_path: impl Into<PathBuf>, bubble_id: impl Into<String>) -> Self {
        Self {
            socket_path: socket_path.into(),
            role: PeerRole::AgentMcp {
                bubble_id: bubble_id.into(),
            },
            next_id: AtomicU64::new(1),
        }
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn role(&self) -> &PeerRole {
        &self.role
    }

    /// Perform a single JSON-RPC 2.0 call over `minosd.sock`.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, ClientError> {
        let stream = UnixStream::connect(&self.socket_path)
            .await
            .map_err(|source| ClientError::Io {
                socket_path: self.socket_path.clone(),
                source,
            })?;
        let (reader_half, mut writer_half) = stream.into_split();
        let mut reader = BufReader::new(reader_half);

        // If operating as an unprivileged agent MCP subprocess, perform mandatory downgrade handshake first.
        if let PeerRole::AgentMcp { ref bubble_id } = self.role {
            let auth_id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let auth_req = RpcRequest::new(
                auth_id,
                "minosd.auth",
                json!({
                    "role": "agent_mcp",
                    "bubble_id": bubble_id,
                }),
            );
            send_json_line(&self.socket_path, &mut writer_half, &auth_req).await?;
            let auth_resp = read_rpc_response(&self.socket_path, &mut reader).await?;
            if let Some(err) = auth_resp.error {
                return Err(ClientError::from_rpc(err));
            }
        }

        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = RpcRequest::new(id, method, params);
        send_json_line(&self.socket_path, &mut writer_half, &req).await?;
        let resp = read_rpc_response(&self.socket_path, &mut reader).await?;
        if let Some(err) = resp.error {
            return Err(ClientError::from_rpc(err));
        }
        Ok(resp.result.unwrap_or(Value::Null))
    }

    pub async fn call_typed<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<T, ClientError> {
        let val = self.call(method, params).await?;
        Ok(serde_json::from_value(val)?)
    }

    // ========================================================================
    // High-Level Typed Convenience Operations
    // ========================================================================

    pub async fn get_state(
        &self,
        room_id: Option<&str>,
    ) -> Result<DaemonStateSnapshot, ClientError> {
        self.call_typed("minosd.state.get", json!({ "room_id": room_id }))
            .await
    }

    pub async fn send_prompt(&self, bubble_id: &str, prompt: &str) -> Result<Value, ClientError> {
        self.call(
            "minosd.bubble.send",
            json!({
                "bubble_id": bubble_id,
                "text": prompt,
            }),
        )
        .await
    }

    pub async fn pop_bubble(&self, bubble_id: &str) -> Result<Value, ClientError> {
        self.call("minosd.bubble.pop", json!({ "bubble_id": bubble_id }))
            .await
    }

    pub async fn restore_bubble(&self, bubble_id: &str) -> Result<Value, ClientError> {
        self.call("minosd.bubble.restore", json!({ "bubble_id": bubble_id }))
            .await
    }

    pub async fn switch_harness(
        &self,
        bubble_id: Option<&str>,
        harness: HarnessKind,
        focus_pct: Option<u8>,
    ) -> Result<Value, ClientError> {
        self.call(
            "minosd.harness.switch",
            json!({
                "bubble_id": bubble_id,
                "harness": harness,
                "focus_pct": focus_pct,
            }),
        )
        .await
    }

    pub async fn list_trace(
        &self,
        bubble_id: &str,
        limit: Option<usize>,
    ) -> Result<Value, ClientError> {
        self.call(
            "minosd.trace.list",
            json!({
                "bubble_id": bubble_id,
                "limit": limit,
            }),
        )
        .await
    }

    pub async fn ui_get(&self, include_history: bool) -> Result<Value, ClientError> {
        self.call(
            "minosd.ui.get",
            json!({ "include_history": include_history }),
        )
        .await
    }

    pub async fn ui_adapt(
        &self,
        patch: Value,
        reason: Option<&str>,
    ) -> Result<Value, ClientError> {
        self.call(
            "minosd.ui.adapt",
            json!({
                "patch": patch,
                "reason": reason.unwrap_or("CLI UI adaptation"),
            }),
        )
        .await
    }

    pub async fn ui_rollback(&self, steps: Option<usize>) -> Result<Value, ClientError> {
        self.call("minosd.ui.rollback", json!({ "steps": steps }))
            .await
    }

    pub async fn ui_reset(&self, reason: Option<&str>) -> Result<Value, ClientError> {
        self.call(
            "minosd.ui.reset",
            json!({ "reason": reason.unwrap_or("minosctl ui reset") }),
        )
        .await
    }

    pub async fn resolve_approval(
        &self,
        approval_id: &str,
        confirm_token: &str,
        decision: ApprovalDecision,
    ) -> Result<Value, ClientError> {
        self.call(
            "minosd.approval.resolve",
            json!({
                "approval_id": approval_id,
                "confirm_token": confirm_token,
                "decision": decision,
            }),
        )
        .await
    }

    /// Open a persistent streaming subscription (`minosd.subscribe`) over `minosd.sock`.
    pub async fn subscribe(
        &self,
        topics: Vec<String>,
    ) -> Result<UnixEventSubscription, ClientError> {
        let stream = UnixStream::connect(&self.socket_path)
            .await
            .map_err(|source| ClientError::Io {
                socket_path: self.socket_path.clone(),
                source,
            })?;
        let (reader_half, mut writer_half) = stream.into_split();
        let mut reader = BufReader::new(reader_half);

        if let PeerRole::AgentMcp { ref bubble_id } = self.role {
            let auth_req = RpcRequest::new(
                1,
                "minosd.auth",
                json!({ "role": "agent_mcp", "bubble_id": bubble_id }),
            );
            send_json_line(&self.socket_path, &mut writer_half, &auth_req).await?;
            let auth_resp = read_rpc_response(&self.socket_path, &mut reader).await?;
            if let Some(err) = auth_resp.error {
                return Err(ClientError::from_rpc(err));
            }
        }

        let req = RpcRequest::new(2, "minosd.subscribe", json!({ "topics": topics }));
        send_json_line(&self.socket_path, &mut writer_half, &req).await?;
        let resp = read_rpc_response(&self.socket_path, &mut reader).await?;
        if let Some(err) = resp.error {
            return Err(ClientError::from_rpc(err));
        }

        Ok(UnixEventSubscription {
            socket_path: self.socket_path.clone(),
            reader,
            _writer: writer_half,
        })
    }
}

pub struct UnixEventSubscription {
    socket_path: PathBuf,
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    _writer: tokio::net::unix::OwnedWriteHalf,
}

impl UnixEventSubscription {
    pub async fn next_event(&mut self) -> Result<Option<DaemonEvent>, ClientError> {
        let mut line = String::new();
        loop {
            line.clear();
            let n = self
                .reader
                .read_line(&mut line)
                .await
                .map_err(|source| ClientError::Io {
                    socket_path: self.socket_path.clone(),
                    source,
                })?;
            if n == 0 {
                return Ok(None);
            }
            if line.len() > MAX_FRAME_BYTES {
                return Err(ClientError::Io {
                    socket_path: self.socket_path.clone(),
                    source: io::Error::new(io::ErrorKind::InvalidData, "frame exceeds 4 MiB"),
                });
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let raw: Value = serde_json::from_str(trimmed)?;
            let params = raw.get("params").unwrap_or(&raw);
            let kind = params
                .get("event")
                .or_else(|| raw.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("minosd.event")
                .to_string();
            let topic = params
                .get("topic")
                .and_then(Value::as_str)
                .unwrap_or("state")
                .to_string();
            let revision = params
                .get("revision")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let timestamp_ms = params
                .get("timestamp_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let data = params.get("data").cloned().unwrap_or(Value::Null);
            return Ok(Some(DaemonEvent::new(
                topic,
                kind,
                revision,
                timestamp_ms,
                data,
            )));
        }
    }
}

async fn send_json_line(
    socket_path: &Path,
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    req: &RpcRequest,
) -> Result<(), ClientError> {
    let mut encoded = serde_json::to_vec(req)?;
    encoded.push(b'\n');
    writer
        .write_all(&encoded)
        .await
        .map_err(|source| ClientError::Io {
            socket_path: socket_path.to_path_buf(),
            source,
        })?;
    writer.flush().await.map_err(|source| ClientError::Io {
        socket_path: socket_path.to_path_buf(),
        source,
    })?;
    Ok(())
}

async fn read_rpc_response(
    socket_path: &Path,
    reader: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
) -> Result<RpcResponse, ClientError> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|source| ClientError::Io {
                socket_path: socket_path.to_path_buf(),
                source,
            })?;
        if n == 0 {
            return Err(ClientError::Io {
                socket_path: socket_path.to_path_buf(),
                source: io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "minosd closed socket before sending response",
                ),
            });
        }
        if line.len() > MAX_FRAME_BYTES {
            return Err(ClientError::Io {
                socket_path: socket_path.to_path_buf(),
                source: io::Error::new(io::ErrorKind::InvalidData, "response exceeds 4 MiB"),
            });
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val: Value = serde_json::from_str(trimmed)?;
        // Skip asynchronous notification frames if any
        if val.get("id").is_none() || val.get("id") == Some(&Value::Null) {
            if val.get("error").is_some() {
                return Ok(serde_json::from_value(val)?);
            }
            continue;
        }
        return Ok(serde_json::from_value(val)?);
    }
}

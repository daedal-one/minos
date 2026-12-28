//! Dual-transport `minosd` server:
//! 1. Secure `0700`/`0600` Unix domain socket (`minosd.sock`) speaking newline-delimited
//!    JSON-RPC 2.0 + `minosd.subscribe` live event streams.
//! 2. Loopback HTTP/1.1 + RFC 6455 WebSocket server (`127.0.0.1:4319`):
//!    - `GET /ws`: RFC 6455 WebSocket upgrade (using a built-in RFC 3174 SHA-1 implementation)
//!      carrying JSON-RPC 2.0, PTY frames (`pty.input`, `pty.output`, `pty.resize`), and live
//!      `DaemonEvent` broadcasts (`state.updated`, `trace.event`, `pty.output`, `ui.adapted`,
//!      `approval.requested`).
//!    - `GET /api/health`, `GET /api/state`, `POST /api/rpc`.
//!    - Origin-isolated SEP-1865 MCP App serving on `Host: <view_uuid>.views.localhost...`
//!      `GET /frame` (plus `/frame/<view_uuid>` and `/mcp-app/<view_uuid>`) with strict CSP
//!      and an embedded `@modelcontextprotocol/ext-apps`-compatible `window.McpExtApps` SDK.
//!    - Optional static asset serving (`--static-dir <path>`) for `AgentShell`.
//!
//! Every connection starts as [`PeerRole::Anonymous`] and needs a token (see [`crate::auth`]):
//! `minosd.auth {token}` on a socket or WebSocket, `Authorization: Bearer` on HTTP.

use crate::auth::TokenClaim;
use crate::protocol::{
    ApprovalDecision, ApprovalSeverity, CatalogLensKind, DaemonEvent, ERR_NOT_FOUND,
    ERR_PRIVILEGED_UI_ONLY, ERR_UNAUTHENTICATED,
    ERR_CROSS_BUBBLE_FORBIDDEN, INVALID_PARAMS, INVALID_REQUEST, MAX_FRAME_BYTES, METHOD_NOT_FOUND,
    NativeStageSlot, PARSE_ERROR, PROTOCOL_VERSION, PeerRole, RpcError, RpcRequest, RpcResponse,
    TaskPriority, TaskStatus,
};
use crate::store::MinosStateStore;
use crate::protocol::LensSpec;
use crate::ui_guardrails::{CspValidator, UiCspMeta};
use base64::Engine;
use minos_harness::{HarnessKind, unix_now_ms};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use uxp_mcp_bridge::control::bind_secure_unix_listener;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

// ============================================================================
// RFC 3174 SHA-1 & RFC 6455 `Sec-WebSocket-Accept` (Zero Extra Crates)
// ============================================================================

/// Pure-Rust RFC 3174 SHA-1 message digest used exclusively for the RFC 6455
/// `Sec-WebSocket-Accept` HTTP upgrade handshake.
pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let off = i * 4;
            *word = u32::from_be_bytes([
                chunk[off],
                chunk[off + 1],
                chunk[off + 2],
                chunk[off + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// Compute RFC 6455 `Sec-WebSocket-Accept` from a client's `Sec-WebSocket-Key`.
pub fn compute_websocket_accept(sec_websocket_key: &str) -> String {
    let mut buf = Vec::with_capacity(sec_websocket_key.trim().len() + WS_GUID.len());
    buf.extend_from_slice(sec_websocket_key.trim().as_bytes());
    buf.extend_from_slice(WS_GUID.as_bytes());
    let digest = sha1_digest(&buf);
    base64::engine::general_purpose::STANDARD.encode(digest)
}

// ============================================================================
// Server Configuration & Lifecycle Handle
// ============================================================================

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub unix_socket_path: Option<PathBuf>,
    pub http_listen_addr: SocketAddr,
    pub static_dir: Option<PathBuf>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            unix_socket_path: crate::client::default_minosd_socket_path().ok(),
            http_listen_addr: SocketAddr::from(([127, 0, 0, 1], 4319)),
            static_dir: None,
        }
    }
}

pub struct MinosdServerHandle {
    store: Arc<MinosStateStore>,
    http_addr: SocketAddr,
    unix_socket_path: Option<PathBuf>,
    shutdown_tx: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl MinosdServerHandle {
    pub fn store(&self) -> &Arc<MinosStateStore> {
        &self.store
    }

    pub fn http_addr(&self) -> SocketAddr {
        self.http_addr
    }

    pub fn unix_socket_path(&self) -> Option<&Path> {
        self.unix_socket_path.as_deref()
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    pub async fn wait(mut self) {
        for task in self.tasks.drain(..) {
            let _ = task.await;
        }
    }
}

impl Drop for MinosdServerHandle {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        for task in &self.tasks {
            task.abort();
        }
        if let Some(ref sock) = self.unix_socket_path {
            let _ = std::fs::remove_file(sock);
            let _ = std::fs::remove_file(agent_socket_path(sock));
        }
    }
}

/// The socket sandboxes get, beside `socket`: it knows agent tokens only.
pub fn agent_socket_path(socket: &std::path::Path) -> PathBuf {
    socket.with_file_name("minosd-agent.sock")
}

/// Start both the secure Unix-domain-socket listener and the loopback HTTP/1.1 + WebSocket
/// listener backed by a shared [`MinosStateStore`].
pub async fn spawn_server(
    store: Arc<MinosStateStore>,
    config: ServerConfig,
) -> io::Result<MinosdServerHandle> {
    if !config.http_listen_addr.ip().is_loopback() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "refusing to bind minosd HTTP/WS server to non-loopback address '{}'",
                config.http_listen_addr
            ),
        ));
    }

    let tcp_listener = TcpListener::bind(config.http_listen_addr).await?;
    let bound_http_addr = tcp_listener.local_addr()?;

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut tasks = Vec::new();
    let started_at_ms = unix_now_ms();

    // 1. Optional secure `0700`/`0600` Unix Domain Socket listener
    if let Some(ref sock_path) = config.unix_socket_path {
        let std_listener = bind_secure_unix_listener(sock_path)?;
        std_listener.set_nonblocking(true)?;
        store.authority().install_ui_secret(sock_path)?;
        let uds_listener = UnixListener::from_std(std_listener)?;
        let agent_listener = bind_secure_unix_listener(&agent_socket_path(sock_path))?;
        agent_listener.set_nonblocking(true)?;
        let agent_listener = UnixListener::from_std(agent_listener)?;

        for (uds_listener, agents_only) in [(uds_listener, false), (agent_listener, true)] {
            let uds_store = Arc::clone(&store);
            let mut uds_shutdown = shutdown_rx.clone();
            tasks.push(tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = uds_shutdown.changed() => {
                        if *uds_shutdown.borrow() {
                            break;
                        }
                    }
                    accepted = uds_listener.accept() => {
                        match accepted {
                            Ok((stream, _)) => {
                                let conn_store = Arc::clone(&uds_store);
                                tokio::spawn(async move {
                                    let _ =
                                        handle_unix_connection(stream, conn_store, agents_only).await;
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        }));
        }
    }

    // 3. Background mtime watcher syncing external `cosmic-settings` RON edits into `minosd` + `AgentShell`
    let cosmic_store = Arc::clone(&store);
    let mut cosmic_shutdown = shutdown_rx.clone();
    tasks.push(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_millis(850));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = cosmic_shutdown.changed() => {
                    if *cosmic_shutdown.borrow() {
                        break;
                    }
                }
                _ = ticker.tick() => {
                    cosmic_store.poll_external_cosmic_theme_changes();
                }
            }
        }
    }));

    // 4. Loopback HTTP/1.1 + RFC 6455 WebSocket + SEP-1865 MCP App server
    let http_store = Arc::clone(&store);
    let static_dir = config.static_dir.clone();
    let mut http_shutdown = shutdown_rx;
    tasks.push(tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = http_shutdown.changed() => {
                    if *http_shutdown.borrow() {
                        break;
                    }
                }
                accepted = tcp_listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let _ = stream.set_nodelay(true);
                            let conn_store = Arc::clone(&http_store);
                            let conn_static = static_dir.clone();
                            tokio::spawn(async move {
                                let _ = handle_http_connection(
                                    stream,
                                    conn_store,
                                    bound_http_addr.port(),
                                    started_at_ms,
                                    conn_static,
                                ).await;
                            });
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    }));

    Ok(MinosdServerHandle {
        store,
        http_addr: bound_http_addr,
        unix_socket_path: config.unix_socket_path,
        shutdown_tx,
        tasks,
    })
}

// ============================================================================
// Transport A: Unix Domain Socket Handler (`minosd.sock`)
// ============================================================================

async fn handle_unix_connection(
    stream: UnixStream,
    store: Arc<MinosStateStore>,
    agents_only: bool,
) -> io::Result<()> {
    // Verify peer effective UID matches daemon UID (`SO_PEERCRED` / `LOCAL_PEERCRED`).
    #[cfg(unix)]
    {
        let cred = stream.peer_cred()?;
        let expected_uid = unsafe { libc::geteuid() };
        if cred.uid() != expected_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("peer uid {} does not match daemon uid {expected_uid}", cred.uid()),
            ));
        }
    }

    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    let mut role = PeerRole::Anonymous;
    // On the agent socket the UI role is refused from the start.
    let mut role_locked_to_agent = agents_only;
    let mut subscription: Option<(String, Vec<String>, tokio::sync::broadcast::Receiver<DaemonEvent>)> =
        None;

    loop {
        if let Some((ref sub_id, ref topics, ref mut ev_rx)) = subscription {
            line.clear();
            tokio::select! {
                read_res = reader.read_line(&mut line) => {
                    let n = read_res?;
                    if n == 0 {
                        break;
                    }
                    if !process_uds_line(
                        &line,
                        &store,
                        &mut role,
                        &mut role_locked_to_agent,
                        &mut subscription,
                        &mut write_half,
                    ).await? {
                        break;
                    }
                }
                ev_res = ev_rx.recv() => {
                    if let Ok(ev) = ev_res
                        && ev.visible_to(&role)
                        && (topics.is_empty() || topics.iter().any(|t| t == "*" || t == &ev.topic))
                    {
                        let wire = ev.to_wire_json(Some(sub_id), &role);
                        let mut enc = serde_json::to_vec(&wire).map_err(io::Error::other)?;
                        enc.push(b'\n');
                        write_half.write_all(&enc).await?;
                        write_half.flush().await?;
                    }
                }
            }
        } else {
            line.clear();
            let n = reader.read_line(&mut line).await?;
            if n == 0 {
                break;
            }
            if !process_uds_line(
                &line,
                &store,
                &mut role,
                &mut role_locked_to_agent,
                &mut subscription,
                &mut write_half,
            )
            .await?
            {
                break;
            }
        }
    }

    Ok(())
}

async fn process_uds_line<W: AsyncWrite + Unpin>(
    line: &str,
    store: &Arc<MinosStateStore>,
    role: &mut PeerRole,
    role_locked_to_agent: &mut bool,
    subscription: &mut Option<(String, Vec<String>, tokio::sync::broadcast::Receiver<DaemonEvent>)>,
    writer: &mut W,
) -> io::Result<bool> {
    if line.len() > MAX_FRAME_BYTES {
        let resp = RpcResponse::err(Value::Null, INVALID_REQUEST, "frame exceeds 4 MiB limit");
        write_json_line(writer, &resp).await?;
        return Ok(false);
    }
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(true);
    }

    let req: RpcRequest = match serde_json::from_str(trimmed) {
        Ok(r) => r,
        Err(e) => {
            let resp = RpcResponse::err(Value::Null, PARSE_ERROR, format!("invalid JSON: {e}"));
            write_json_line(writer, &resp).await?;
            return Ok(true);
        }
    };

    if let Some(resp) = handle_session_rpc(
        req,
        store,
        role,
        role_locked_to_agent,
        subscription,
    )
    .await
    {
        write_json_line(writer, &resp).await?;
    }
    Ok(true)
}

async fn write_json_line<W: AsyncWrite + Unpin, T: serde::Serialize>(
    writer: &mut W,
    msg: &T,
) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(msg).map_err(io::Error::other)?;
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await
}

// ============================================================================
// Shared JSON-RPC 2.0 Method Dispatcher (`minosd.*`)
// ============================================================================

async fn handle_session_rpc(
    req: RpcRequest,
    store: &Arc<MinosStateStore>,
    role: &mut PeerRole,
    role_locked_to_agent: &mut bool,
    subscription: &mut Option<(String, Vec<String>, tokio::sync::broadcast::Receiver<DaemonEvent>)>,
) -> Option<RpcResponse> {
    if req.jsonrpc != "2.0" {
        return Some(RpcResponse::err(
            req.id.unwrap_or(Value::Null),
            INVALID_REQUEST,
            "jsonrpc must be '2.0'",
        ));
    }

    // Handle connection-scoped `minosd.auth` and `minosd.subscribe` before general dispatch
    if req.method == "minosd.auth" {
        let id = req.id?;
        return Some(match authenticate_session(&req.params, store, role, role_locked_to_agent) {
            Ok(res) => RpcResponse::ok(id, res),
            Err(err) => RpcResponse::from_rpc_error(id, err),
        });
    }

    if req.method == "minosd.subscribe" {
        let id = req.id?;
        if *role == PeerRole::Anonymous {
            return Some(RpcResponse::err(
                id,
                ERR_UNAUTHENTICATED,
                "authentication required",
            ));
        }
        let topics: Vec<String> = req
            .params
            .get("topics")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let sub_id = format!("sub_{}", store.current_revision());
        *subscription = Some((sub_id.clone(), topics, store.subscribe_events()));
        return Some(RpcResponse::ok(
            id,
            json!({
                "subscription_id": sub_id,
                "current_revision": store.current_revision(),
            }),
        ));
    }

    let id = req.id?;
    match dispatch_rpc(&req.method, &req.params, store, role).await {
        Ok(res) => Some(RpcResponse::ok(id, res)),
        Err(err) => Some(RpcResponse::from_rpc_error(id, err)),
    }
}

/// `minosd.auth`: the token alone decides the role. `role` / `bubble_id` params, if given,
/// must agree with it. An agent connection stays bound to its bubble for good.
fn authenticate_session(
    params: &Value,
    store: &Arc<MinosStateStore>,
    role: &mut PeerRole,
    role_locked_to_agent: &mut bool,
) -> Result<Value, RpcError> {
    let claim = params
        .get("token")
        .and_then(Value::as_str)
        .and_then(|t| store.authority().authenticate(t))
        .ok_or_else(|| RpcError::new(ERR_UNAUTHENTICATED, "missing or invalid token"))?;
    let requested_role = params.get("role").and_then(Value::as_str);
    let requested_bubble = params.get("bubble_id").and_then(Value::as_str);
    let refused = |why: &str| RpcError::new(ERR_PRIVILEGED_UI_ONLY, why.to_string());

    match claim {
        TokenClaim::Agent { bubble_id } => {
            if matches!(requested_role, Some(r) if r != "agent_mcp" && r != "agent")
                || matches!(requested_bubble, Some(b) if b != bubble_id)
            {
                return Err(refused("token does not grant the requested role or bubble"));
            }
            if !store.has_bubble(&bubble_id) {
                return Err(RpcError::new(ERR_UNAUTHENTICATED, "missing or invalid token"));
            }
            let next = PeerRole::AgentMcp {
                bubble_id: bubble_id.clone(),
            };
            if matches!(role, PeerRole::AgentMcp { .. }) && *role != next {
                return Err(refused("agent connection cannot switch bubble_id once locked"));
            }
            *role = next;
            *role_locked_to_agent = true;
            Ok(json!({ "ok": true, "role": "agent_mcp", "bubble_id": bubble_id }))
        }
        TokenClaim::Ui => {
            if *role_locked_to_agent {
                return Err(refused("agent connection cannot upgrade to TrustedUi"));
            }
            if matches!(requested_role, Some(r) if r != "trusted_ui") {
                return Err(refused("token does not grant the requested role"));
            }
            *role = PeerRole::TrustedUi;
            Ok(json!({ "ok": true, "role": "trusted_ui" }))
        }
    }
}

/// Deny-by-default method gate. The trusted UI may call anything; agents only the list
/// below, confined to their own bubble; anonymous peers only the liveness probe.
fn authorize(
    method: &str,
    params: &Value,
    store: &Arc<MinosStateStore>,
    role: &PeerRole,
) -> Result<(), RpcError> {
    let own = match role {
        PeerRole::TrustedUi => return Ok(()),
        PeerRole::Anonymous => {
            return Err(RpcError::new(ERR_UNAUTHENTICATED, "authentication required"));
        }
        PeerRole::AgentMcp { bubble_id } => bubble_id.as_str(),
    };
    let cross_bubble = || {
        RpcError::new(
            ERR_CROSS_BUBBLE_FORBIDDEN,
            format!("agent '{own}' is confined to its own bubble"),
        )
    };
    let param_bubble = params.get("bubble_id").and_then(Value::as_str);
    match method {
        "minosd.ping" | "minosd.health" | "minosd.status" | "minosd.state.get"
        | "minosd.room.list" | "minosd.bubble.list" | "minosd.bubble.archive"
        | "bubble.archive" | "minosd.bubble.send" | "minosd.task.upsert"
        | "minosd.task.toggle" | "minosd.lens.close" | "minosd.lens.list_resources"
        | "minosd.lens.update_context" | "minosd.approval.request" | "minosd.pty.open"
        | "minosd.pty.input" | "minosd.pty.resize" | "minosd.pty.history"
        | "minosd.pty.close" | "minosd.trace.list" | "minosd.ui.get" | "minosd.ui.adapt"
        | "minosd.ui.rollback" | "minosd.cosmic.get" => Ok(()),
        "minosd.lens.open" => {
            if param_bubble != Some(own) {
                return Err(cross_bubble());
            }
            match params.get("room_id").and_then(Value::as_str) {
                Some(room)
                    if !store
                        .snapshot(role, None)
                        .rooms
                        .iter()
                        .any(|r| r.room_id == room) =>
                {
                    Err(cross_bubble())
                }
                _ => Ok(()),
            }
        }
        "minosd.lens.read_resource" => {
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
            let mine = store.snapshot(role, None).lenses.iter().any(|l| {
                matches!(&l.spec, LensSpec::McpApp { resource_uri, .. } if resource_uri == uri)
            });
            if mine { Ok(()) } else { Err(cross_bubble()) }
        }
        _ => Err(RpcError::new(
            ERR_PRIVILEGED_UI_ONLY,
            format!("'{method}' requires the trusted UI"),
        )),
    }
}

pub async fn dispatch_rpc(
    method: &str,
    params: &Value,
    store: &Arc<MinosStateStore>,
    role: &PeerRole,
) -> Result<Value, RpcError> {
    if *role == PeerRole::Anonymous
        && matches!(method, "minosd.ping" | "minosd.health" | "minosd.status")
    {
        return Ok(json!({ "ok": true, "protocol": PROTOCOL_VERSION }));
    }
    authorize(method, params, store, role)?;

    match method {
        // Trusted UI only: a single-use code the browser UI exchanges at `POST /api/session`.
        "minosd.ui.bootstrap" => {
            let authority = store.authority();
            Ok(json!({
                "code": authority.mint_bootstrap_code(),
                "expires_in_ms": authority.bootstrap_ttl().as_millis() as u64,
            }))
        }

        "minosd.ping" | "minosd.health" | "minosd.status" => {
            let snap = store.snapshot(role, None);
            Ok(json!({
                "ok": true,
                "protocol": PROTOCOL_VERSION,
                "revision": snap.revision,
                "ui_revision": snap.ui_revision,
                "active_room_id": snap.active_room_id,
                "focused_bubble_id": snap.focused_bubble_id,
                "room_count": snap.rooms.len(),
                "bubble_count": snap.bubbles.len(),
                "active_bubble_count": snap.bubbles.iter().filter(|b| !b.archived).count(),
                "sediment_bubble_count": snap.bubbles.iter().filter(|b| b.archived).count(),
                "pending_approvals": snap.approvals.iter().filter(|a| matches!(a.status, crate::protocol::ApprovalStatus::Pending)).count(),
                "active_leases": snap.active_leases.len(),
            }))
        }

        "minosd.state.get" => {
            let room_filter = params.get("room_id").and_then(Value::as_str);
            Ok(json!(store.snapshot(role, room_filter)))
        }

        "minosd.room.list" => Ok(match role {
            PeerRole::TrustedUi => json!({ "rooms": store.list_rooms() }),
            _ => json!({ "rooms": store.snapshot(role, None).rooms }),
        }),

        "minosd.room.switch" => {
            let room_id = req_str(params, "room_id")?;
            let create = params
                .get("create_if_missing")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let title = opt_string(params, "title");
            let working_dir = opt_string(params, "working_dir");
            let room = store.switch_room(room_id, create, title, working_dir)?;
            let snap = store.snapshot(role, Some(&room.room_id));
            Ok(json!({
                "revision": snap.revision,
                "active_room_id": snap.active_room_id,
                "focused_bubble_id": snap.focused_bubble_id,
                "room": room,
            }))
        }

        "minosd.bubble.list" => {
            let room_id = params.get("room_id").and_then(Value::as_str);
            Ok(match role {
                PeerRole::TrustedUi => json!({ "bubbles": store.list_bubbles(room_id) }),
                _ => json!({ "bubbles": store.snapshot(role, room_id).bubbles }),
            })
        }

        "minosd.bubble.create" => {
            let room_id = params.get("room_id").and_then(Value::as_str);
            let title = req_str(params, "title")?;
            let subtitle = opt_string(params, "subtitle");
            let harness = match params.get("harness").and_then(Value::as_str) {
                Some(h) => Some(
                    HarnessKind::from_str(h)
                        .map_err(|e| RpcError::new(INVALID_PARAMS, e))?,
                ),
                None => None,
            };
            let focus_pct = params
                .get("focus_pct")
                .and_then(Value::as_u64)
                .map(|n| n.min(100) as u8);
            let focus = params
                .get("focus")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let (mut bubble, evicted) =
                store.create_bubble(room_id, title, subtitle, harness, focus_pct, focus)?;

            if let Some(initial) = params
                .get("initial_prompt")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                let _ = store.send_to_bubble(role, &bubble.bubble_id, initial).await?;
                if let Some(updated) = store
                    .list_bubbles(Some(&bubble.room_id))
                    .into_iter()
                    .find(|b| b.bubble_id == bubble.bubble_id)
                {
                    bubble = updated;
                }
            }

            let slot_index = match bubble.residency {
                crate::protocol::BubbleResidency::Active { slot_index, .. } => Some(slot_index),
                _ => None,
            };
            let first_evicted = evicted.first().cloned();
            Ok(json!({
                "revision": store.current_revision(),
                "bubble_id": bubble.bubble_id,
                "slot_index": slot_index,
                "status": bubble.status,
                "harness": bubble.harness,
                "model_tier": bubble.model_tier,
                "evicted_to_sediment": first_evicted,
                "evicted_bubble_ids": evicted,
                "bubble": bubble,
            }))
        }

        "minosd.bubble.focus" => {
            let bid = req_str(params, "bubble_id")?;
            let (bubble, evicted) = store.focus_bubble(bid)?;
            let first_evicted = evicted.first().cloned();
            Ok(json!({
                "revision": store.current_revision(),
                "focused_bubble_id": bubble.bubble_id,
                "residency": bubble.residency,
                "evicted_to_sediment": first_evicted,
                "evicted_bubble_ids": evicted,
                "bubble": bubble,
            }))
        }

        "minosd.bubble.archive" | "bubble.archive" => {
            let bid = req_str(params, "bubble_id")?;
            let archived = store.archive_bubble(role, bid)?;
            Ok(json!({
                "revision": store.current_revision(),
                "bubble_id": archived.bubble_id,
                "archived": archived.archived,
                "residency": archived.residency,
            }))
        }

        "minosd.bubble.unarchive" | "bubble.unarchive" => {
            let bid = req_str(params, "bubble_id")?;
            let (bubble, evicted) = store.unarchive_bubble(bid)?;
            Ok(json!({
                "revision": store.current_revision(),
                "bubble_id": bubble.bubble_id,
                "archived": bubble.archived,
                "residency": bubble.residency,
                "evicted_to_sediment": evicted,
            }))
        }

        "minosd.bubble.pop" | "bubble.pop" => {
            let bid = req_str(params, "bubble_id")?;
            let summary = store.pop_bubble(bid)?;
            Ok(json!({
                "revision": store.current_revision(),
                "bubble_id": summary.bubble_id,
                "popped_at_ms": summary.popped_at_ms,
                "expires_at_ms": summary.expires_at_ms,
                "undo_window_ms": summary.expires_at_ms.saturating_sub(summary.popped_at_ms),
            }))
        }

        "minosd.bubble.restore" | "bubble.restore" => {
            let bid = req_str(params, "bubble_id")?;
            let restored = store.restore_bubble(bid)?;
            let slot_index = match restored.residency {
                crate::protocol::BubbleResidency::Active { slot_index, .. } => Some(slot_index),
                _ => None,
            };
            Ok(json!({
                "revision": store.current_revision(),
                "bubble_id": restored.bubble_id,
                "restored_slot_index": slot_index,
                "restored_lens_ids": restored.lens_ids,
                "restored_pty_ids": restored.pty_ids,
                "bubble": restored,
            }))
        }

        "minosd.bubble.send" => {
            let bid = req_str(params, "bubble_id")?;
            let prompt = params
                .get("text")
                .or_else(|| params.get("prompt"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'text' or 'prompt'"))?;
            let turn = store.send_to_bubble(role, bid, prompt).await?;
            let current_bubble = store
                .list_bubbles(None)
                .into_iter()
                .find(|b| b.bubble_id == bid);
            let status = current_bubble
                .as_ref()
                .map(|b| b.status)
                .unwrap_or(crate::protocol::BubbleStatus::Idle);
            let last_msg_id = current_bubble
                .as_ref()
                .and_then(|b| b.messages.last())
                .map(|m| m.message_id.clone());
            Ok(json!({
                "revision": store.current_revision(),
                "bubble_id": turn.bubble_id,
                "message_id": last_msg_id,
                "status": status,
                "assistant_text": turn.assistant_text,
                "harness": turn.harness_requested,
                "harness_executed": turn.harness_executed,
                "used_fallback": turn.used_fallback,
                "model_tier": turn.model_tier,
                "ui_directives": turn.ui_directives,
                "tokens_in": turn.tokens_in,
                "tokens_out": turn.tokens_out,
                "duration_ms": turn.duration_ms,
            }))
        }

        "minosd.task.upsert" => {
            let title = req_str(params, "title")?.to_string();
            let task_id = opt_string(params, "task_id");
            let room_id = opt_string(params, "room_id");
            let bubble_id = opt_string(params, "bubble_id");
            let notes = opt_string(params, "notes");
            let status: Option<TaskStatus> = params
                .get("status")
                .cloned()
                .filter(|v| !v.is_null())
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| RpcError::new(INVALID_PARAMS, format!("invalid status: {e}")))?;
            let priority: Option<TaskPriority> = params
                .get("priority")
                .cloned()
                .filter(|v| !v.is_null())
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| RpcError::new(INVALID_PARAMS, format!("invalid priority: {e}")))?;
            let due_at_ms = params.get("due_at_ms").and_then(Value::as_u64);

            let item = store.upsert_task(
                role, task_id, room_id, bubble_id, title, notes, status, priority, due_at_ms,
            )?;
            Ok(json!({
                "revision": store.current_revision(),
                "task_id": item.task_id,
                "task": item,
            }))
        }

        "minosd.task.toggle" => {
            let task_id = req_str(params, "task_id")?;
            let explicit_status: Option<TaskStatus> = params
                .get("status")
                .cloned()
                .filter(|v| !v.is_null())
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| RpcError::new(INVALID_PARAMS, format!("invalid status: {e}")))?;
            let item = store.toggle_task(role, task_id, explicit_status)?;
            Ok(json!({
                "revision": store.current_revision(),
                "task": item,
            }))
        }

        "minosd.lens.open" => {
            let room_id = params.get("room_id").and_then(Value::as_str);
            let bubble_id = params.get("bubble_id").and_then(Value::as_str);
            let title = opt_string(params, "title");
            let target = params.get("target").unwrap_or(params);
            let kind = target
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("catalog");

            if kind == "mcp_app" {
                let html = target
                    .get("html")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new(INVALID_PARAMS, "mcp_app target missing 'html'"))?
                    .to_string();
                let csp: UiCspMeta = target
                    .get("csp")
                    .cloned()
                    .filter(|v| !v.is_null())
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| RpcError::new(INVALID_PARAMS, format!("invalid csp: {e}")))?
                    .unwrap_or_default();
                let (lens, res) = store.open_mcp_app_lens(
                    role,
                    room_id,
                    bubble_id,
                    title.unwrap_or_else(|| "MCP App Lens".to_string()),
                    html,
                    opt_string(target, "resource_uri"),
                    opt_string(target, "mcp_server"),
                    opt_string(target, "bound_tool_name"),
                    target.get("tool_input").cloned(),
                    target.get("tool_result").cloned().unwrap_or(Value::Null),
                    csp,
                    target
                        .get("prefers_border")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                )?;
                Ok(json!({
                    "revision": store.current_revision(),
                    "lens_id": lens.lens_id,
                    "view_uuid": res.view_uuid,
                    "resource_uri": res.uri,
                    "frame_url": format!("http://{}.views.localhost:4319/frame", res.view_uuid),
                    "lens": lens,
                }))
            } else {
                let ck_str = target
                    .get("catalog_kind")
                    .or_else(|| target.get("lens"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'catalog_kind'"))?;
                let ck = CatalogLensKind::parse_flexible(ck_str).ok_or_else(|| {
                    RpcError::new(INVALID_PARAMS, format!("unknown catalog_kind '{ck_str}'"))
                })?;
                let props = target
                    .get("props")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let lens = store.open_catalog_lens(role, room_id, bubble_id, ck, title, props)?;
                Ok(json!({
                    "revision": store.current_revision(),
                    "lens_id": lens.lens_id,
                    "lens": lens,
                }))
            }
        }

        "minosd.lens.close" => {
            let lens_id = req_str(params, "lens_id")?;
            let closed = store.close_lens(role, lens_id)?;
            Ok(json!({
                "revision": store.current_revision(),
                "closed": closed,
            }))
        }

        "minosd.lens.list_resources" => {
            let bubble_filter = match role {
                PeerRole::TrustedUi | PeerRole::Anonymous => {
                    params.get("bubble_id").and_then(Value::as_str)
                }
                PeerRole::AgentMcp { bubble_id } => Some(bubble_id.as_str()),
            };
            Ok(json!({
                "resources": store.list_mcp_resources(bubble_filter),
            }))
        }

        "minosd.lens.read_resource" => {
            let uri = req_str(params, "uri")?;
            let res = store
                .get_mcp_resource_by_uri(uri)
                .ok_or_else(|| RpcError::new(ERR_NOT_FOUND, format!("resource '{uri}' not found")))?;
            Ok(json!(res))
        }

        "minosd.lens.update_context" => {
            let bid = req_str(params, "bubble_id")?;
            let ctx = params.get("context").cloned().unwrap_or(Value::Null);
            store.update_bubble_model_context(role, bid, ctx)?;
            Ok(json!({ "ok": true, "revision": store.current_revision() }))
        }

        "minosd.approval.request" => {
            let bid = match role {
                PeerRole::AgentMcp { bubble_id } => bubble_id.as_str(),
                PeerRole::TrustedUi | PeerRole::Anonymous => req_str(params, "bubble_id")?,
            };
            let title = params
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Approval Required");
            let summary = params
                .get("summary")
                .or_else(|| params.get("reason"))
                .and_then(Value::as_str)
                .unwrap_or("Explicit confirmation required");
            let severity = params
                .get("severity")
                .and_then(Value::as_str)
                .map(ApprovalSeverity::parse_flexible)
                .unwrap_or(ApprovalSeverity::High);
            let tool_name = req_str(params, "tool_name")?;
            let args = params
                .get("args")
                .or_else(|| params.get("arguments"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            let gate = store.request_approval(bid, title, summary, severity, tool_name, args)?;
            // `gate.confirm_token` is ALWAYS `None` here!
            Ok(json!(gate))
        }

        "minosd.approval.resolve" => {
            let approval_id = params
                .get("approval_id")
                .or_else(|| params.get("gate_id"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'approval_id'"))?;
            let token = params
                .get("confirm_token")
                .or_else(|| params.get("token"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let decision: ApprovalDecision = params
                .get("decision")
                .cloned()
                .filter(|v| !v.is_null())
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| RpcError::new(INVALID_PARAMS, format!("invalid decision: {e}")))?
                .unwrap_or(ApprovalDecision::AllowOnce);

            let resolved = store.resolve_approval(role, approval_id, token, decision)?;
            let bubble_status = store
                .list_bubbles(Some(&resolved.room_id))
                .into_iter()
                .find(|b| b.bubble_id == resolved.bubble_id)
                .map(|b| b.status);
            Ok(json!({
                "revision": store.current_revision(),
                "approval_id": resolved.approval_id,
                "status": resolved.status,
                "bubble_status": bubble_status,
                "gate": resolved,
            }))
        }

        "minosd.harness.switch" => {
            let bubble_id = params.get("bubble_id").and_then(Value::as_str);
            let harness = match params.get("harness").and_then(Value::as_str) {
                Some(s) => Some(
                    HarnessKind::from_str(s)
                        .map_err(|e| RpcError::new(INVALID_PARAMS, e))?,
                ),
                None => None,
            };
            let focus_pct = params
                .get("focus_pct")
                .and_then(Value::as_u64)
                .map(|n| n.min(100) as u8);
            store.switch_harness(role, bubble_id, harness, focus_pct)
        }

        "minosd.pty.open" => {
            let room_id = params.get("room_id").and_then(Value::as_str);
            let bubble_id = params.get("bubble_id").and_then(Value::as_str);
            let title = opt_string(params, "title");
            let cwd = opt_string(params, "cwd");
            let command: Vec<String> = params
                .get("command")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let cols = params
                .get("cols")
                .and_then(Value::as_u64)
                .map(|n| n as u16);
            let rows = params
                .get("rows")
                .and_then(Value::as_u64)
                .map(|n| n as u16);
            let session =
                store.open_pty(role, room_id, bubble_id, title, command, cwd, cols, rows)?;
            let summary = session.summary();
            Ok(json!({
                "revision": store.current_revision(),
                "pty_id": summary.pty_id,
                "pid": summary.pid,
                "write_seq_bytes": summary.write_seq_bytes,
                "pty": summary,
            }))
        }

        "minosd.pty.input" => {
            let pty_id = req_str(params, "pty_id")?;
            let data_b64 = params.get("data_b64").and_then(Value::as_str);
            let data_utf8 = params
                .get("data_utf8")
                .or_else(|| params.get("data"))
                .and_then(Value::as_str);
            let written = store.write_pty_input(role, pty_id, data_b64, data_utf8)?;
            Ok(json!({ "written_bytes": written }))
        }

        "minosd.pty.resize" => {
            let pty_id = req_str(params, "pty_id")?;
            let cols = params
                .get("cols")
                .and_then(Value::as_u64)
                .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'cols'"))?
                as u16;
            let rows = params
                .get("rows")
                .and_then(Value::as_u64)
                .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'rows'"))?
                as u16;
            let pw = params
                .get("pixel_width")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u16;
            let ph = params
                .get("pixel_height")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u16;
            store.resize_pty(role, pty_id, cols, rows, pw, ph)?;
            Ok(json!({ "ok": true }))
        }

        "minosd.pty.history" => {
            let pty_id = req_str(params, "pty_id")?;
            let since = params.get("since_seq_bytes").and_then(Value::as_u64);
            let max_b = params
                .get("max_bytes")
                .and_then(Value::as_u64)
                .map(|n| n as usize);
            Ok(json!(store.pty_history(role, pty_id, since, max_b)?))
        }

        "minosd.pty.close" => {
            let pty_id = req_str(params, "pty_id")?;
            let closed = store.close_pty(role, pty_id)?;
            Ok(json!({ "closed": closed }))
        }

        "minosd.trace.list" => {
            let bid = req_str(params, "bubble_id")?;
            let since_seq = params.get("since_seq").and_then(Value::as_u64);
            let limit = params
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| n as usize);
            let events = store.list_trace(role, bid, since_seq, limit)?;
            let next_seq = events.last().map(|e| e.seq + 1).unwrap_or(1);
            Ok(json!({
                "events": events,
                "next_seq": next_seq,
            }))
        }

        "minosd.ui.get" => {
            let inc = params
                .get("include_history")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            Ok(store.get_ui_state(inc))
        }

        "minosd.ui.adapt" => {
            let reason = params.get("reason").and_then(Value::as_str);
            let patch = params.get("patch").unwrap_or(params);
            let (rep, ui_rev, evicted) = store.adapt_ui(role, patch, reason)?;
            Ok(json!({
                "revision": store.current_revision(),
                "ui_revision": ui_rev,
                "actor": role.actor_label(),
                "computed_contrast": rep.computed_contrast,
                "warnings": rep.warnings,
                "evicted_to_sediment": evicted,
                "profile": rep.profile,
            }))
        }

        "minosd.ui.rollback" => {
            let steps = params
                .get("steps")
                .and_then(Value::as_u64)
                .map(|n| n as usize);
            let target_rev = params.get("target_ui_revision").and_then(Value::as_u64);
            let actor_filter = opt_string(params, "actor_filter");
            let (ui_rev, from_rev, profile) =
                store.rollback_ui(role, steps, target_rev, actor_filter)?;
            Ok(json!({
                "revision": store.current_revision(),
                "ui_revision": ui_rev,
                "restored_from_ui_revision": from_rev,
                "profile": profile,
            }))
        }

        "minosd.ui.reset" => {
            let reason = params.get("reason").and_then(Value::as_str);
            let (ui_rev, profile) = store.reset_ui(role, reason)?;
            Ok(json!({
                "revision": store.current_revision(),
                "ui_revision": ui_rev,
                "profile": profile,
            }))
        }

        "minosd.app.list" => Ok(json!({ "apps": store.list_native_apps() })),

        "minosd.app.launch" => {
            let app_id = req_str(params, "app_id")?;
            let bubble_id = params.get("bubble_id").and_then(Value::as_str);
            let target = opt_string(params, "target");
            let slot = params
                .get("stage_slot")
                .and_then(Value::as_str)
                .map(NativeStageSlot::parse_flexible);
            let spawn_proc = params
                .get("spawn_process")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let sess = store.launch_native_app(role, bubble_id, app_id, target, slot, spawn_proc)?;
            Ok(json!({
                "revision": store.current_revision(),
                "app": sess,
            }))
        }

        "minosd.app.set_slot" => {
            let session_id = req_str(params, "session_id")?;
            let slot_str = req_str(params, "stage_slot")?;
            let sess = store.set_native_app_slot(session_id, NativeStageSlot::parse_flexible(slot_str))?;
            Ok(json!({
                "revision": store.current_revision(),
                "app": sess,
            }))
        }

        "minosd.app.close" => {
            let session_id = req_str(params, "session_id")?;
            let closed = store.close_native_app(session_id)?;
            Ok(json!({ "closed": closed }))
        }

        "minosd.stage.update" => {
            if !role.is_trusted_ui() {
                return Err(RpcError::new(
                    ERR_PRIVILEGED_UI_ONLY,
                    "minosd.stage.update requires TrustedUi role",
                ));
            }
            let layout: crate::stage::StageLayout = serde_json::from_value(params.clone())
                .map_err(|e| RpcError::new(INVALID_PARAMS, format!("invalid layout: {e}")))?;
            store.update_stage(layout);
            Ok(json!({ "ok": true }))
        }

        "minosd.usb.list" => Ok(json!({ "volumes": store.list_usb_volumes() })),

        "minosd.usb.copy" => {
            let src = req_str(params, "source_path")?;
            let volume_id = params.get("volume_id").and_then(Value::as_str);
            store.copy_file_to_usb(std::path::Path::new(src), volume_id)
        }

        "minosd.usb.eject" => {
            let volume_id = req_str(params, "volume_id")?;
            store.eject_usb_volume(volume_id)
        }

        "minosd.cosmic.get" => Ok(store.get_cosmic_theme()),

        "minosd.cosmic.update" => {
            let reason = params.get("reason").and_then(Value::as_str);
            let patch_val = params.get("patch").unwrap_or(params);
            let patch: crate::cosmic_theme::CosmicThemePatch =
                serde_json::from_value(patch_val.clone()).map_err(|e| {
                    RpcError::new(INVALID_PARAMS, format!("invalid cosmic theme patch: {e}"))
                })?;
            let updated = store.update_cosmic_theme(role, &patch, reason)?;
            Ok(json!({
                "revision": store.current_revision(),
                "cosmic_theme": updated,
            }))
        }

        "minosd.lease.panic_revoke" => {
            if !role.is_trusted_ui() {
                return Err(RpcError::new(
                    ERR_PRIVILEGED_UI_ONLY,
                    "panic revocation requires TrustedUi role",
                ));
            }
            let store_cl = Arc::clone(store);
            let count = tokio::task::spawn_blocking(move || store_cl.panic_revoke_all_leases())
                .await
                .map_err(|e| RpcError::new(-32000, format!("panic revoke worker failed: {e}")))??;
            Ok(json!({
                "ok": true,
                "revoked_leases": count,
                "revision": store.current_revision(),
            }))
        }

        "minosd.uxp.status" => {
            if !role.is_trusted_ui() {
                return Err(RpcError::new(
                    ERR_PRIVILEGED_UI_ONLY,
                    "minosd.uxp.status requires TrustedUi role",
                ));
            }
            let store_cl = Arc::clone(store);
            let snap = tokio::task::spawn_blocking(move || crate::uxp::uxp_status_snapshot(&store_cl))
                .await
                .map_err(|e| RpcError::new(-32000, format!("uxp status worker failed: {e}")))?;
            Ok(snap)
        }

        "minosd.harness.list" => Ok(crate::system::list_harnesses(store.default_harness())),

        "minosd.session.set_env" => {
            if !role.is_trusted_ui() {
                return Err(RpcError::new(
                    ERR_PRIVILEGED_UI_ONLY,
                    "minosd.session.set_env requires TrustedUi role",
                ));
            }
            let vars: HashMap<String, String> = params
                .get("env")
                .and_then(Value::as_object)
                .map(|obj| {
                    obj.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                        .collect()
                })
                .unwrap_or_default();
            let applied = store.set_session_env(vars);
            Ok(json!({ "ok": true, "env": applied }))
        }

        "minosd.system.status" => {
            if !role.is_trusted_ui() {
                return Err(RpcError::new(
                    ERR_PRIVILEGED_UI_ONLY,
                    "minosd.system.status requires TrustedUi role",
                ));
            }
            tokio::task::spawn_blocking(crate::system::get_system_status)
                .await
                .map_err(|e| RpcError::new(-32000, format!("system status worker failed: {e}")))
        }

        "minosd.system.network" => {
            if !role.is_trusted_ui() {
                return Err(RpcError::new(
                    ERR_PRIVILEGED_UI_ONLY,
                    "minosd.system.network requires TrustedUi role",
                ));
            }
            let params_cl = params.clone();
            tokio::task::spawn_blocking(move || crate::system::execute_network_action(&params_cl))
                .await
                .map_err(|e| RpcError::new(-32000, format!("system network worker failed: {e}")))?
        }

        "minosd.system.audio" => {
            if !role.is_trusted_ui() {
                return Err(RpcError::new(
                    ERR_PRIVILEGED_UI_ONLY,
                    "minosd.system.audio requires TrustedUi role",
                ));
            }
            let params_cl = params.clone();
            tokio::task::spawn_blocking(move || crate::system::execute_audio_action(&params_cl))
                .await
                .map_err(|e| RpcError::new(-32000, format!("system audio worker failed: {e}")))?
        }

        "minosd.system.power" => {
            if !role.is_trusted_ui() {
                return Err(RpcError::new(
                    ERR_PRIVILEGED_UI_ONLY,
                    "minosd.system.power requires TrustedUi role",
                ));
            }
            let params_cl = params.clone();
            let runtime_dir = store.session_runtime_dir();
            tokio::task::spawn_blocking(move || {
                crate::system::execute_power_action(&params_cl, runtime_dir.as_deref())
            })
            .await
            .map_err(|e| RpcError::new(-32000, format!("system power worker failed: {e}")))?
        }

        "minosd.uxp.action" => {
            if !role.is_trusted_ui() {
                return Err(RpcError::new(
                    ERR_PRIVILEGED_UI_ONLY,
                    "minosd.uxp.action requires TrustedUi role",
                ));
            }
            let store_cl = Arc::clone(store);
            let params_cl = params.clone();
            tokio::task::spawn_blocking(move || crate::uxp::uxp_execute_action(&store_cl, &params_cl))
                .await
                .map_err(|e| RpcError::new(-32000, format!("uxp action worker failed: {e}")))?
        }

        other => Err(RpcError::new(
            METHOD_NOT_FOUND,
            format!("unknown minosd RPC method '{other}'"),
        )),
    }
}

fn req_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, RpcError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, format!("missing required field '{key}'")))
}

fn opt_string(params: &Value, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

// ============================================================================
// Transport B: Loopback HTTP/1.1 + RFC 6455 WebSocket + SEP-1865 MCP Apps
// ============================================================================

struct ParsedHttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
enum HostZone {
    TrustedHost,
    GuestMcpApp { view_uuid: String },
    Rejected,
}

fn classify_host_header(host_header: Option<&str>) -> HostZone {
    let Some(raw) = host_header.map(str::trim).filter(|s| !s.is_empty()) else {
        return HostZone::Rejected;
    };

    // Strip optional `:port` (handling IPv6 `[::1]:4319` cleanly)
    let host_only = if let Some(rest) = raw.strip_prefix('[') {
        rest.split(']')
            .next()
            .map(|inner| format!("[{inner}]"))
            .unwrap_or_default()
    } else {
        raw.split(':').next().unwrap_or("").to_string()
    }
    .to_ascii_lowercase();

    if matches!(
        host_only.as_str(),
        "127.0.0.1" | "localhost" | "minos.localhost" | "[::1]"
    ) {
        return HostZone::TrustedHost;
    }

    if let Some(view_uuid) = host_only.strip_suffix(".views.localhost")
        && !view_uuid.is_empty()
        && !view_uuid.contains('.')
        && view_uuid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return HostZone::GuestMcpApp {
            view_uuid: view_uuid.to_string(),
        };
    }

    HostZone::Rejected
}

/// Whether `Host` names exactly the port this server listens on (DNS-rebinding defence in
/// depth alongside [`classify_host_header`]).
fn host_port_matches(host: &str, bound_port: u16) -> bool {
    let port = match host.strip_prefix('[') {
        Some(rest) => rest.split_once("]:").map(|(_, p)| p),
        None => host.split_once(':').map(|(_, p)| p),
    };
    port.map_or(bound_port == 80, |p| p.parse() == Ok(bound_port))
}

/// A browser `Origin` must be the very origin being addressed: another port on loopback, or
/// a guest `*.views.localhost` origin, is cross-origin. Non-browser clients send none.
fn is_origin_allowed_on_trusted_zone(origin: Option<&str>, host: &str) -> bool {
    let Some(orig) = origin.map(str::trim) else {
        return true;
    };
    let lower = orig.to_ascii_lowercase();
    lower == "minos-shell://host" || lower == format!("http://{}", host.to_ascii_lowercase())
}

/// Role granted by the request's `Authorization` header: `None` if it carries an invalid
/// credential.
fn http_bearer_role(req: &ParsedHttpRequest, store: &Arc<MinosStateStore>) -> Option<PeerRole> {
    let Some(header) = req.headers.get("authorization") else {
        return Some(PeerRole::Anonymous);
    };
    let token = header.strip_prefix("Bearer ")?.trim();
    match store.authority().authenticate(token)? {
        TokenClaim::Ui => Some(PeerRole::TrustedUi),
        TokenClaim::Agent { bubble_id } => store
            .has_bubble(&bubble_id)
            .then_some(PeerRole::AgentMcp { bubble_id }),
    }
}

async fn write_unauthorized(stream: &mut TcpStream) -> io::Result<()> {
    write_http_response(
        stream,
        "401 Unauthorized",
        "application/json; charset=utf-8",
        &[("Cache-Control", "no-store"), ("WWW-Authenticate", "Bearer")],
        br#"{"ok":false,"error":"authentication required"}"#,
    )
    .await
}

async fn handle_http_connection(
    mut stream: TcpStream,
    store: Arc<MinosStateStore>,
    bound_port: u16,
    started_at_ms: u64,
    static_dir: Option<PathBuf>,
) -> io::Result<()> {
    let Some(req) = read_http_request(&mut stream).await? else {
        return Ok(());
    };

    let host = req.headers.get("host").map(String::as_str).unwrap_or("").trim();
    let zone = if host_port_matches(host, bound_port) {
        classify_host_header(Some(host))
    } else {
        HostZone::Rejected
    };

    match zone {
        HostZone::Rejected => {
            write_http_response(
                &mut stream,
                "421 Misdirected Request",
                "text/plain; charset=utf-8",
                &[],
                b"421 Misdirected Request: forbidden Host header\n",
            )
            .await
        }

        HostZone::GuestMcpApp { view_uuid } => {
            // Strict Guest Origin Lockout: ONLY `GET /frame` (or `HEAD /frame` / `GET /`) is
            // permitted on `<view_uuid>.views.localhost`! Control APIs (`/ws`, `/api/*`) return 403.
            let is_get_or_head = req.method == "GET" || req.method == "HEAD";
            if !is_get_or_head || (req.path != "/frame" && req.path != "/") {
                return write_http_response(
                    &mut stream,
                    "403 Forbidden",
                    "text/plain; charset=utf-8",
                    &[],
                    b"403 Forbidden: guest MCP App origins cannot access host control routes\n",
                )
                .await;
            }
            serve_mcp_app_frame(&mut stream, &store, &view_uuid, req.method == "HEAD").await
        }

        HostZone::TrustedHost => {
            let origin = req.headers.get("origin").map(String::as_str);
            if !is_origin_allowed_on_trusted_zone(origin, host) {
                return write_http_response(
                    &mut stream,
                    "403 Forbidden",
                    "text/plain; charset=utf-8",
                    &[],
                    b"403 Forbidden: cross-origin access denied\n",
                )
                .await;
            }

            // 1. RFC 6455 WebSocket upgrade (`GET /ws`)
            if req.method == "GET" && req.path == "/ws" {
                let is_ws_upgrade = req
                    .headers
                    .get("upgrade")
                    .is_some_and(|v| v.to_ascii_lowercase().contains("websocket"));
                let Some(ws_key) = req.headers.get("sec-websocket-key").cloned() else {
                    return write_http_response(
                        &mut stream,
                        "400 Bad Request",
                        "text/plain; charset=utf-8",
                        &[],
                        b"400 Bad Request: missing Sec-WebSocket-Key\n",
                    )
                    .await;
                };
                if !is_ws_upgrade {
                    return write_http_response(
                        &mut stream,
                        "400 Bad Request",
                        "text/plain; charset=utf-8",
                        &[],
                        b"400 Bad Request: expected Upgrade: websocket\n",
                    )
                    .await;
                }

                // Browsers cannot set headers here; they send `minosd.auth` as a first frame.
                let Some(role) = http_bearer_role(&req, &store) else {
                    return write_unauthorized(&mut stream).await;
                };
                let accept_val = compute_websocket_accept(&ws_key);
                let handshake = format!(
                    "HTTP/1.1 101 Switching Protocols\r\n\
                     Upgrade: websocket\r\n\
                     Connection: Upgrade\r\n\
                     Sec-WebSocket-Accept: {accept_val}\r\n\r\n"
                );
                stream.write_all(handshake.as_bytes()).await?;
                stream.flush().await?;
                return handle_websocket_session(stream, store, role).await;
            }

            // 2. Health endpoint (`GET /api/health`)
            if req.method == "GET" && req.path == "/api/health" {
                let body = serde_json::to_vec(&json!({
                    "ok": true,
                    "service": "minosd",
                    "version": env!("CARGO_PKG_VERSION"),
                    "protocol": PROTOCOL_VERSION,
                    "uptime_ms": unix_now_ms().saturating_sub(started_at_ms),
                    "revision": store.current_revision(),
                }))
                .unwrap_or_default();
                return write_http_response(
                    &mut stream,
                    "200 OK",
                    "application/json; charset=utf-8",
                    &[("Cache-Control", "no-store")],
                    &body,
                )
                .await;
            }

            // Bootstrap exchange (`POST /api/session`): single-use code -> UI session token
            if req.method == "POST" && req.path == "/api/session" {
                let is_json = req
                    .headers
                    .get("content-type")
                    .is_some_and(|v| v.to_ascii_lowercase().starts_with("application/json"));
                let token = serde_json::from_slice::<Value>(&req.body)
                    .ok()
                    .filter(|_| is_json)
                    .and_then(|body| {
                        let code = body.get("code")?.as_str()?;
                        store.authority().redeem_bootstrap_code(code)
                    });
                let Some(token) = token else {
                    return write_unauthorized(&mut stream).await;
                };
                let body = serde_json::to_vec(&json!({ "token": token })).unwrap_or_default();
                return write_http_response(
                    &mut stream,
                    "200 OK",
                    "application/json; charset=utf-8",
                    &[("Cache-Control", "no-store")],
                    &body,
                )
                .await;
            }

            // 3. State snapshot (`GET /api/state`)
            if req.method == "GET" && req.path == "/api/state" {
                let Some(role) =
                    http_bearer_role(&req, &store).filter(|r| *r != PeerRole::Anonymous)
                else {
                    return write_unauthorized(&mut stream).await;
                };
                let snap = store.snapshot(&role, None);
                let body = serde_json::to_vec(&snap).unwrap_or_default();
                return write_http_response(
                    &mut stream,
                    "200 OK",
                    "application/json; charset=utf-8",
                    &[("Cache-Control", "no-store")],
                    &body,
                )
                .await;
            }

            // 4. JSON-RPC 2.0 over HTTP POST (`POST /api/rpc`)
            if req.method == "POST" && req.path == "/api/rpc" {
                let parsed: RpcRequest = match serde_json::from_slice(&req.body) {
                    Ok(r) => r,
                    Err(e) => {
                        let resp =
                            RpcResponse::err(Value::Null, PARSE_ERROR, format!("parse error: {e}"));
                        let body = serde_json::to_vec(&resp).unwrap_or_default();
                        return write_http_response(
                            &mut stream,
                            "200 OK",
                            "application/json; charset=utf-8",
                            &[("Cache-Control", "no-store")],
                            &body,
                        )
                        .await;
                    }
                };
                let Some(mut role) = http_bearer_role(&req, &store) else {
                    return write_unauthorized(&mut stream).await;
                };
                let mut locked = matches!(role, PeerRole::AgentMcp { .. });
                let mut sub = None;
                let resp = handle_session_rpc(
                    parsed,
                    &store,
                    &mut role,
                    &mut locked,
                    &mut sub,
                )
                .await
                .unwrap_or_else(|| RpcResponse::ok(Value::Null, json!({})));
                let body = serde_json::to_vec(&resp).unwrap_or_default();
                return write_http_response(
                    &mut stream,
                    "200 OK",
                    "application/json; charset=utf-8",
                    &[("Cache-Control", "no-store")],
                    &body,
                )
                .await;
            }

            // 5. Direct MCP App framing (`/frame/<view_uuid>` or `/mcp-app/<view_uuid>`)
            if (req.method == "GET" || req.method == "HEAD")
                && let Some(view_uuid) = req
                    .path
                    .strip_prefix("/frame/")
                    .or_else(|| req.path.strip_prefix("/mcp-app/"))
                && !view_uuid.is_empty()
                && view_uuid
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                // Guest HTML must never run on the trusted origin, where it could read the
                // UI token: always redirect to the isolated per-view origin.
                let loc = format!("http://{view_uuid}.views.localhost:{bound_port}/frame");
                return write_http_response(
                    &mut stream,
                    "307 Temporary Redirect",
                    "text/plain; charset=utf-8",
                    &[("Location", &loc), ("Cache-Control", "no-store")],
                    b"",
                )
                .await;
            }

            // 6. Optional static directory serving (`--static-dir <path>`) for `AgentShell`
            if (req.method == "GET" || req.method == "HEAD")
                && let Some(ref dir) = static_dir
            {
                return serve_static_asset(&mut stream, dir, &req.path, req.method == "HEAD").await;
            }

            write_http_response(
                &mut stream,
                "404 Not Found",
                "application/json; charset=utf-8",
                &[],
                br#"{"ok":false,"error":"route not found"}"#,
            )
            .await
        }
    }
}

async fn serve_mcp_app_frame(
    stream: &mut TcpStream,
    store: &Arc<MinosStateStore>,
    view_uuid: &str,
    head_only: bool,
) -> io::Result<()> {
    let Some(resource) = store.get_mcp_resource_by_view_uuid(view_uuid) else {
        return write_http_response(
            stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            &[("Cache-Control", "no-store")],
            b"404 Not Found: unknown or closed MCP App view_uuid\n",
        )
        .await;
    };

    let csp_header = match CspValidator::build_header(&resource.csp) {
        Ok(h) => h,
        Err(_) => CspValidator::BASELINE_CSP.to_string(),
    };

    let injected_html = inject_sep1865_guest_sdk(&resource.html);
    let body = if head_only {
        &[][..]
    } else {
        injected_html.as_bytes()
    };

    write_http_response(
        stream,
        "200 OK",
        "text/html;profile=mcp-app; charset=utf-8",
        &[
            ("Content-Security-Policy", &csp_header),
            ("Cache-Control", "no-store, max-age=0"),
            ("X-Content-Type-Options", "nosniff"),
            ("Referrer-Policy", "no-referrer"),
            ("Cross-Origin-Opener-Policy", "same-origin"),
            (
                "Permissions-Policy",
                "camera=(), microphone=(), geolocation=(), usb=(), bluetooth=(), serial=(), hid=(), payment=()",
            ),
        ],
        body,
    )
    .await
}

async fn serve_static_asset(
    stream: &mut TcpStream,
    static_dir: &Path,
    url_path: &str,
    head_only: bool,
) -> io::Result<()> {
    let rel = url_path.trim_start_matches('/');
    let mut clean_rel = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(seg) => clean_rel.push(seg),
            Component::CurDir => {}
            _ => {
                return write_http_response(
                    stream,
                    "403 Forbidden",
                    "text/plain; charset=utf-8",
                    &[],
                    b"403 Forbidden\n",
                )
                .await;
            }
        }
    }

    let mut target = if clean_rel.as_os_str().is_empty() {
        static_dir.join("index.html")
    } else {
        static_dir.join(&clean_rel)
    };
    if target.is_dir() {
        target = target.join("index.html");
    }
    if !target.is_file() {
        // SPA fallback to `index.html` when no file extension is present
        let fallback = static_dir.join("index.html");
        if clean_rel.extension().is_none() && fallback.is_file() {
            target = fallback;
        } else {
            return write_http_response(
                stream,
                "404 Not Found",
                "text/plain; charset=utf-8",
                &[],
                b"404 Not Found\n",
            )
            .await;
        }
    }

    // Ensure canonical target remains inside canonical static_dir
    let Ok(canon_base) = std::fs::canonicalize(static_dir) else {
        return write_http_response(
            stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            &[],
            b"404 Not Found\n",
        )
        .await;
    };
    let Ok(canon_target) = std::fs::canonicalize(&target) else {
        return write_http_response(
            stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            &[],
            b"404 Not Found\n",
        )
        .await;
    };
    if !canon_target.starts_with(&canon_base) {
        return write_http_response(
            stream,
            "403 Forbidden",
            "text/plain; charset=utf-8",
            &[],
            b"403 Forbidden\n",
        )
        .await;
    }

    let mime = match canon_target
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    };

    let bytes = tokio::fs::read(&canon_target).await?;
    let body = if head_only { &[][..] } else { &bytes };
    write_http_response(
        stream,
        "200 OK",
        mime,
        &[
            ("X-Content-Type-Options", "nosniff"),
            ("X-Frame-Options", "DENY"),
            ("Referrer-Policy", "no-referrer"),
        ],
        body,
    )
    .await
}

// ============================================================================
// Embedded SEP-1865 `@modelcontextprotocol/ext-apps` Guest SDK Shim
// ============================================================================

pub const SEP1865_GUEST_SDK_SCRIPT: &str = r#"<script data-minos-sep1865-sdk>
(function() {
  "use strict";
  if (window.McpExtApps) return;

  function applyDocumentTheme(theme) {
    var mode = theme === "light" ? "light" : "dark";
    var root = document.documentElement;
    if (root) {
      root.dataset.theme = mode;
      root.style.colorScheme = mode;
      root.classList.toggle("dark", mode === "dark");
      root.classList.toggle("light", mode === "light");
    }
  }

  function applyHostStyleVariables(variables, rootEl) {
    if (!variables || typeof variables !== "object") return;
    var target = rootEl || document.documentElement;
    if (!target || !target.style) return;
    var keys = Object.keys(variables);
    for (var i = 0; i < keys.length; i++) {
      var k = keys[i];
      if (typeof k === "string" && k.indexOf("--") === 0 && typeof variables[k] === "string") {
        target.style.setProperty(k, variables[k]);
      }
    }
  }

  class App {
    constructor(appInfo, capabilities, options) {
      this.appInfo = appInfo || { name: "minos-mcp-app", version: "0.1.0" };
      this.appCapabilities = capabilities || {};
      this.options = options || {};
      this._nextId = 1;
      this._pending = new Map();
      this._listeners = new Map();
      this._hostContext = null;
      this._hostCapabilities = null;
      this._hostInfo = null;
      this._bound = false;

      this.ontoolinput = null;
      this.ontoolinputpartial = null;
      this.ontoolresult = null;
      this.ontoolcancelled = null;
      this.onhostcontextchanged = null;
      this.onteardown = null;
      this._bindWindowEvents();
    }

    _bindWindowEvents() {
      if (this._bound) return;
      this._bound = true;
      var self = this;
      window.addEventListener("message", function(ev) {
        if (ev.source !== window.parent) return;
        var msg = ev.data;
        if (!msg || typeof msg !== "object" || msg.jsonrpc !== "2.0") return;

        if (msg.id !== undefined && msg.id !== null && !msg.method) {
          var entry = self._pending.get(String(msg.id));
          if (entry) {
            self._pending.delete(String(msg.id));
            if (msg.error) {
              entry.reject(new Error(msg.error.message || "SEP-1865 RPC error"));
            } else {
              entry.resolve(msg.result);
            }
          }
          return;
        }

        if (typeof msg.method === "string") {
          var params = msg.params || {};
          if (msg.method === "ui/notifications/tool-input" && typeof self.ontoolinput === "function") {
            self.ontoolinput(params);
          } else if (msg.method === "ui/notifications/tool-input-partial" && typeof self.ontoolinputpartial === "function") {
            self.ontoolinputpartial(params);
          } else if (msg.method === "ui/notifications/tool-result" && typeof self.ontoolresult === "function") {
            self.ontoolresult(params);
          } else if (msg.method === "ui/notifications/tool-cancelled" && typeof self.ontoolcancelled === "function") {
            self.ontoolcancelled(params);
          } else if (msg.method === "ui/notifications/host-context-changed") {
            self._applyContext(params);
            if (typeof self.onhostcontextchanged === "function") {
              self.onhostcontextchanged(params);
            }
          } else if (msg.method === "ui/resource-teardown") {
            Promise.resolve(typeof self.onteardown === "function" ? self.onteardown(params) : {}).then(function(res) {
              if (msg.id !== undefined && msg.id !== null) {
                window.parent.postMessage({ jsonrpc: "2.0", id: msg.id, result: res || {} }, "*");
              }
            });
          }
          var handlers = self._listeners.get(msg.method);
          if (handlers) {
            for (var i = 0; i < handlers.length; i++) {
              handlers[i](params);
            }
          }
        }
      });
    }

    _applyContext(ctx) {
      if (!ctx || typeof ctx !== "object") return;
      this._hostContext = Object.assign({}, this._hostContext || {}, ctx);
      if (this.options.autoApplyHostStyles !== false) {
        if (ctx.theme) applyDocumentTheme(ctx.theme);
        if (ctx.styles && ctx.styles.variables) applyHostStyleVariables(ctx.styles.variables);
      }
    }

    on(method, handler) {
      if (!this._listeners.has(method)) this._listeners.set(method, []);
      this._listeners.get(method).push(handler);
      return this;
    }

    request(method, params) {
      var id = "mcp-" + (this._nextId++);
      var self = this;
      return new Promise(function(resolve, reject) {
        self._pending.set(id, { resolve: resolve, reject: reject });
        window.parent.postMessage({
          jsonrpc: "2.0",
          id: id,
          method: method,
          params: params || {}
        }, "*");
      });
    }

    notify(method, params) {
      window.parent.postMessage({
        jsonrpc: "2.0",
        method: method,
        params: params || {}
      }, "*");
    }

    connect() {
      var self = this;
      return this.request("ui/initialize", {
        protocolVersion: "2026-01-26",
        appInfo: this.appInfo,
        appCapabilities: this.appCapabilities
      }).then(function(res) {
        if (res && typeof res === "object") {
          self._hostInfo = res.hostInfo || null;
          self._hostCapabilities = res.hostCapabilities || null;
          if (res.hostContext) self._applyContext(res.hostContext);
        }
        self.notify("ui/notifications/initialized", {});
        return res;
      });
    }

    getHostContext() { return this._hostContext; }
    getHostCapabilities() { return this._hostCapabilities; }
    getHostVersion() { return this._hostInfo; }

    callServerTool(params) { return this.request("tools/call", params); }
    sendMessage(params) {
      var normalized = typeof params === "string"
        ? { role: "user", content: [{ type: "text", text: params }] }
        : params;
      return this.request("ui/message", normalized);
    }
    updateModelContext(params) { return this.request("ui/update-model-context", params); }
    openLink(params) {
      var normalized = typeof params === "string" ? { url: params } : params;
      return this.request("ui/open-link", normalized);
    }
    sendSizeChanged(params) { this.notify("ui/notifications/size-changed", params); }
  }

  var defaultApp = new App({ name: "minos-guest-lens", version: "0.1.0" });

  var sdk = Object.freeze({
    App: App,
    applyDocumentTheme: applyDocumentTheme,
    applyHostStyleVariables: applyHostStyleVariables,
    defaultApp: defaultApp,
    initialize: function(opts) {
      if (opts && opts.appInfo) defaultApp.appInfo = opts.appInfo;
      if (opts && opts.appCapabilities) defaultApp.appCapabilities = opts.appCapabilities;
      return defaultApp.connect();
    },
    callServerTool: function(p) { return defaultApp.callServerTool(p); },
    sendMessage: function(p) { return defaultApp.sendMessage(p); },
    updateModelContext: function(p) { return defaultApp.updateModelContext(p); },
    openLink: function(p) { return defaultApp.openLink(p); },
    on: function(m, h) { return defaultApp.on(m, h); }
  });

  Object.defineProperty(window, "McpExtApps", {
    value: sdk,
    writable: false,
    configurable: false,
    enumerable: true
  });
})();
</script>"#;

pub fn inject_sep1865_guest_sdk(raw_html: &str) -> String {
    let lower = raw_html.to_ascii_lowercase();
    if let Some(head_pos) = lower.find("<head")
        && let Some(close_angle) = raw_html[head_pos..].find('>')
    {
        let split_at = head_pos + close_angle + 1;
        let mut out = String::with_capacity(raw_html.len() + SEP1865_GUEST_SDK_SCRIPT.len() + 2);
        out.push_str(&raw_html[..split_at]);
        out.push('\n');
        out.push_str(SEP1865_GUEST_SDK_SCRIPT);
        out.push_str(&raw_html[split_at..]);
        return out;
    }

    if let Some(html_pos) = lower.find("<html")
        && let Some(close_angle) = raw_html[html_pos..].find('>')
    {
        let split_at = html_pos + close_angle + 1;
        let mut out = String::with_capacity(raw_html.len() + SEP1865_GUEST_SDK_SCRIPT.len() + 18);
        out.push_str(&raw_html[..split_at]);
        out.push_str("<head>");
        out.push_str(SEP1865_GUEST_SDK_SCRIPT);
        out.push_str("</head>");
        out.push_str(&raw_html[split_at..]);
        return out;
    }

    format!("{SEP1865_GUEST_SDK_SCRIPT}\n{raw_html}")
}

// ============================================================================
// HTTP/1.1 Parser & Response Writer
// ============================================================================

async fn read_http_request(stream: &mut TcpStream) -> io::Result<Option<ParsedHttpRequest>> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete HTTP request headers",
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 65_536 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP headers exceed 64 KiB limit",
            ));
        }
    };

    let header_str = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_str.split("\r\n");
    let req_line = lines.next().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing HTTP request line")
    })?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_ascii_uppercase();
    let raw_target = parts.next().unwrap_or("/");
    // Query strings are ignored: no route takes parameters, and none may carry a credential.
    let path = raw_target.split('?').next().unwrap_or("/").to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if content_len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HTTP body exceeds 4 MiB limit",
        ));
    }

    let body_start = header_end + 4;
    let already_read = buf.len().saturating_sub(body_start);
    let mut body = Vec::with_capacity(content_len);
    if already_read > 0 {
        let take_n = already_read.min(content_len);
        body.extend_from_slice(&buf[body_start..(body_start + take_n)]);
    }
    while body.len() < content_len {
        let rem = content_len - body.len();
        let mut chunk = vec![0u8; rem.min(8192)];
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated HTTP body",
            ));
        }
        body.extend_from_slice(&chunk[..n]);
    }

    Ok(Some(ParsedHttpRequest {
        method,
        path,
        headers,
        body,
    }))
}

async fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

// ============================================================================
// RFC 6455 WebSocket Frame Codec & Live Session Loop
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsMessage {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close(Vec<u8>),
}

/// Encode a server-to-client unmasked RFC 6455 WebSocket frame.
pub fn encode_server_ws_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(10 + payload.len());
    out.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len < 126 {
        out.push(len as u8);
    } else if len <= 65_535 {
        out.push(126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

/// Encode a client-to-server masked RFC 6455 WebSocket text frame (useful for tests & clients).
pub fn encode_client_ws_text_frame(text: &str, mask_key: [u8; 4]) -> Vec<u8> {
    encode_client_ws_frame(0x1, text.as_bytes(), mask_key)
}

pub fn encode_client_ws_frame(opcode: u8, payload: &[u8], mask_key: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(14 + payload.len());
    out.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len < 126 {
        out.push(0x80 | (len as u8));
    } else if len <= 65_535 {
        out.push(0x80 | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask_key);
    for (i, &b) in payload.iter().enumerate() {
        out.push(b ^ mask_key[i & 3]);
    }
    out
}

/// Read and reassemble one complete RFC 6455 WebSocket message (handling masking, 7/16/64-bit
/// lengths, continuation fragments, and interleaved control frames).
pub async fn read_ws_message<R: AsyncRead + Unpin>(
    reader: &mut R,
    require_client_mask: bool,
) -> io::Result<Option<WsMessage>> {
    let mut frag_opcode: Option<u8> = None;
    let mut frag_buf: Vec<u8> = Vec::new();

    loop {
        let mut hdr = [0u8; 2];
        match reader.read_exact(&mut hdr).await {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e),
        }

        let fin = (hdr[0] & 0x80) != 0;
        let opcode = hdr[0] & 0x0f;
        let masked = (hdr[1] & 0x80) != 0;
        if require_client_mask && !masked {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RFC 6455 violation: client-to-server WebSocket frames must be masked",
            ));
        }

        let len_code = (hdr[1] & 0x7f) as usize;
        let payload_len = if len_code < 126 {
            len_code
        } else if len_code == 126 {
            let mut ext = [0u8; 2];
            reader.read_exact(&mut ext).await?;
            usize::from(u16::from_be_bytes(ext))
        } else {
            let mut ext = [0u8; 8];
            reader.read_exact(&mut ext).await?;
            let raw_u64 = u64::from_be_bytes(ext);
            usize::try_from(raw_u64).unwrap_or(usize::MAX)
        };

        if payload_len > MAX_FRAME_BYTES || frag_buf.len().saturating_add(payload_len) > MAX_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "WebSocket message exceeds 4 MiB limit",
            ));
        }

        let mut mask_key = [0u8; 4];
        if masked {
            reader.read_exact(&mut mask_key).await?;
        }

        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            reader.read_exact(&mut payload).await?;
            if masked {
                for (i, byte) in payload.iter_mut().enumerate() {
                    *byte ^= mask_key[i & 3];
                }
            }
        }

        // Control frames (0x8..=0xA) must never be fragmented and may appear mid-fragmentation
        match opcode {
            0x8 => return Ok(Some(WsMessage::Close(payload))),
            0x9 => return Ok(Some(WsMessage::Ping(payload))),
            0xA => return Ok(Some(WsMessage::Pong(payload))),
            0x1 | 0x2 => {
                if frag_opcode.is_some() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "received new data opcode before completing fragmented WebSocket message",
                    ));
                }
                if fin {
                    return finalize_data_message(opcode, payload).map(Some);
                }
                frag_opcode = Some(opcode);
                frag_buf.extend_from_slice(&payload);
            }
            0x0 => {
                let Some(orig_op) = frag_opcode else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unexpected WebSocket continuation frame",
                    ));
                };
                frag_buf.extend_from_slice(&payload);
                if fin {
                    return finalize_data_message(orig_op, frag_buf).map(Some);
                }
            }
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unsupported WebSocket opcode 0x{other:x}"),
                ));
            }
        }
    }
}

fn finalize_data_message(opcode: u8, bytes: Vec<u8>) -> io::Result<WsMessage> {
    if opcode == 0x1 {
        let s = String::from_utf8(bytes).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid UTF-8 in WebSocket text frame: {e}"),
            )
        })?;
        Ok(WsMessage::Text(s))
    } else {
        Ok(WsMessage::Binary(bytes))
    }
}

async fn handle_websocket_session(
    stream: TcpStream,
    store: Arc<MinosStateStore>,
    mut role: PeerRole,
) -> io::Result<()> {
    let (mut reader, mut writer) = stream.into_split();
    // A task of its own: dropping a half-read frame in the `select!` below would lose its bytes.
    let (msg_tx, mut msg_rx) = tokio::sync::mpsc::channel(16);
    let mut reader_task = tokio::task::JoinSet::new();
    reader_task.spawn(async move {
        loop {
            let msg = read_ws_message(&mut reader, true).await;
            let last = !matches!(msg, Ok(Some(_)));
            if msg_tx.send(msg).await.is_err() || last {
                break;
            }
        }
    });
    let (reply_tx, mut reply_rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    let mut role_locked_to_agent = matches!(role, PeerRole::AgentMcp { .. });
    let mut custom_sub: Option<(String, Vec<String>, tokio::sync::broadcast::Receiver<DaemonEvent>)> =
        None;
    let mut live_rx = store.subscribe_events();

    loop {
        tokio::select! {
            Some(reply_json) = reply_rx.recv() => {
                let encoded = serde_json::to_vec(&reply_json).map_err(io::Error::other)?;
                let frame = encode_server_ws_frame(0x1, &encoded);
                writer.write_all(&frame).await?;
                writer.flush().await?;
            }
            msg_res = msg_rx.recv() => {
                let Some(msg) = msg_res.transpose()?.flatten() else {
                    break;
                };
                match msg {
                    WsMessage::Ping(data) => {
                        let pong = encode_server_ws_frame(0xA, &data);
                        writer.write_all(&pong).await?;
                        writer.flush().await?;
                    }
                    WsMessage::Pong(_) => {}
                    WsMessage::Close(payload) => {
                        let reply = encode_server_ws_frame(0x8, &payload);
                        let _ = writer.write_all(&reply).await;
                        let _ = writer.flush().await;
                        break;
                    }
                    WsMessage::Binary(_) => {}
                    WsMessage::Text(text) => {
                        if let Some(reply_json) = handle_ws_text_frame(
                            &text,
                            &store,
                            &mut role,
                            &mut role_locked_to_agent,
                            &mut custom_sub,
                            &reply_tx,
                        ).await {
                            let encoded = serde_json::to_vec(&reply_json).map_err(io::Error::other)?;
                            let frame = encode_server_ws_frame(0x1, &encoded);
                            writer.write_all(&frame).await?;
                            writer.flush().await?;
                        }
                    }
                }
            }
            ev_res = live_rx.recv() => {
                if let Ok(ev) = ev_res {
                    let allow = match custom_sub {
                        Some((_, ref topics, _)) if !topics.is_empty() => {
                            topics.iter().any(|t| t == "*" || t == &ev.topic)
                        }
                        _ => true,
                    };
                    if allow && ev.visible_to(&role) {
                        let sub_id = custom_sub.as_ref().map(|(id, _, _)| id.as_str());
                        let wire = ev.to_wire_json(sub_id, &role);
                        let encoded = serde_json::to_vec(&wire).map_err(io::Error::other)?;
                        let frame = encode_server_ws_frame(0x1, &encoded);
                        writer.write_all(&frame).await?;
                        writer.flush().await?;
                    }
                }
            }
        }
    }

    Ok(())
}

async fn handle_ws_text_frame(
    text: &str,
    store: &Arc<MinosStateStore>,
    role: &mut PeerRole,
    role_locked_to_agent: &mut bool,
    subscription: &mut Option<(String, Vec<String>, tokio::sync::broadcast::Receiver<DaemonEvent>)>,
    later: &tokio::sync::mpsc::UnboundedSender<Value>,
) -> Option<Value> {
    let raw: Value = match serde_json::from_str(text.trim()) {
        Ok(v) => v,
        Err(e) => {
            return Some(
                serde_json::to_value(RpcResponse::err(
                    Value::Null,
                    PARSE_ERROR,
                    format!("invalid JSON: {e}"),
                ))
                .unwrap(),
            );
        }
    };

    // Low-latency non-RPC WebSocket PTY frames (`pty.input` / `pty.resize`)
    if raw.get("jsonrpc").is_none()
        && let Some(frame_type) = raw.get("type").and_then(Value::as_str)
    {
        match frame_type {
            "pty.input" => {
                if let Some(pty_id) = raw.get("pty_id").and_then(Value::as_str) {
                    let b64 = raw.get("data_b64").and_then(Value::as_str);
                    let utf8 = raw
                        .get("data_utf8")
                        .or_else(|| raw.get("data"))
                        .and_then(Value::as_str);
                    let _ = store.write_pty_input(role, pty_id, b64, utf8);
                }
                return None;
            }
            "pty.resize" => {
                if let (Some(pty_id), Some(cols), Some(rows)) = (
                    raw.get("pty_id").and_then(Value::as_str),
                    raw.get("cols").and_then(Value::as_u64),
                    raw.get("rows").and_then(Value::as_u64),
                ) {
                    let _ = store.resize_pty(role, pty_id, cols as u16, rows as u16, 0, 0);
                }
                return None;
            }
            _ => {}
        }
    }

    let req: RpcRequest = match serde_json::from_value(raw) {
        Ok(r) => r,
        Err(e) => {
            return Some(
                serde_json::to_value(RpcResponse::err(
                    Value::Null,
                    INVALID_REQUEST,
                    format!("invalid JSON-RPC envelope: {e}"),
                ))
                .unwrap(),
            );
        }
    };

    // UXP calls wait for a person, here or on another device, for minutes, and these system calls
    // for external tools. The connection must go on serving the UI meanwhile, Panic Revoke above
    // all, so their replies follow later. Volume changes stay in order.
    let slow = req.method.starts_with("minosd.uxp.")
        || matches!(
            req.method.as_str(),
            "minosd.system.status" | "minosd.system.network"
        );
    if req.jsonrpc == "2.0" && slow && role.is_trusted_ui() {
        let id = req.id?;
        let (store, role, later) = (Arc::clone(store), role.clone(), later.clone());
        tokio::spawn(async move {
            let resp = match dispatch_rpc(&req.method, &req.params, &store, &role).await {
                Ok(res) => RpcResponse::ok(id, res),
                Err(err) => RpcResponse::from_rpc_error(id, err),
            };
            if let Ok(value) = serde_json::to_value(resp) {
                let _ = later.send(value);
            }
        });
        return None;
    }

    handle_session_rpc(req, store, role, role_locked_to_agent, subscription)
        .await
        .and_then(|resp| serde_json::to_value(resp).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_status_call_does_not_hold_up_the_connection() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MinosStateStore::open(tmp.path()).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let call = r#"{"jsonrpc":"2.0","id":7,"method":"minosd.system.status","params":{}}"#;
        let reply = handle_ws_text_frame(
            call,
            &store,
            &mut PeerRole::TrustedUi,
            &mut false,
            &mut None,
            &tx,
        )
        .await;
        assert!(reply.is_none(), "answered in line: {reply:?}");
        assert_eq!(rx.recv().await.unwrap()["id"], 7);
    }

    #[test]
    fn rfc6455_websocket_accept_matches_official_test_vector() {
        // RFC 6455 Section 1.3 normative handshake test vector:
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        assert_eq!(
            compute_websocket_accept(key),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );

        // Also verify multi-block (>55 byte) SHA-1 message padding:
        let long_msg = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        let digest = sha1_digest(long_msg);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
    }

    #[test]
    fn classifies_host_headers_into_trusted_guest_and_rejected_zones() {
        assert_eq!(
            classify_host_header(Some("127.0.0.1:4319")),
            HostZone::TrustedHost
        );
        assert_eq!(
            classify_host_header(Some("localhost:4319")),
            HostZone::TrustedHost
        );
        assert_eq!(
            classify_host_header(Some("minos.localhost:4319")),
            HostZone::TrustedHost
        );
        assert_eq!(
            classify_host_header(Some("9f8c2b4a-61e0-4d91-8a3c-52e170c9b114.views.localhost:4319")),
            HostZone::GuestMcpApp {
                view_uuid: "9f8c2b4a-61e0-4d91-8a3c-52e170c9b114".to_string()
            }
        );
        assert_eq!(
            classify_host_header(Some("evil-rebind.attacker.com:4319")),
            HostZone::Rejected
        );
        assert_eq!(classify_host_header(None), HostZone::Rejected);
        assert!(host_port_matches("127.0.0.1:4319", 4319));
        assert!(host_port_matches("[::1]:4319", 4319));
        assert!(!host_port_matches("127.0.0.1:80", 4319));
        assert!(!host_port_matches("127.0.0.1", 4319));
        let host = "127.0.0.1:4319";
        assert!(is_origin_allowed_on_trusted_zone(None, host));
        assert!(is_origin_allowed_on_trusted_zone(Some("http://127.0.0.1:4319"), host));
        for bad in [
            "http://9f8c2b4a.views.localhost:4319",
            "http://127.0.0.1:9999",
            "http://localhost:4319",
            "null",
            "",
        ] {
            assert!(!is_origin_allowed_on_trusted_zone(Some(bad), host), "{bad}");
        }
    }
}

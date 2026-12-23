//! Authentication and authorization: an unauthenticated or agent-role peer must not be able to
//! approve anything, read `confirm_token`, or reach a shell, on any transport.

use minosd::protocol::{ERR_CROSS_BUBBLE_FORBIDDEN, ERR_PRIVILEGED_UI_ONLY, ERR_UNAUTHENTICATED};
use minosd::server::WsMessage;
use minosd::{
    ApprovalDecision, ApprovalSeverity, ClientError, MinosStateStore, MinosdClient,
    MinosdServerHandle, ServerConfig, encode_client_ws_text_frame, read_ui_secret, read_ws_message,
    spawn_server, ui_token_path,
};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpStream, UnixStream};

const BUBBLE: &str = "email-davide";
const OTHER: &str = "searchbridge";

struct Daemon {
    _tmp: tempfile::TempDir,
    sock: PathBuf,
    server: MinosdServerHandle,
}

impl Daemon {
    async fn start() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("rt/minosd.sock");
        let store = MinosStateStore::open_with_options(
            tmp.path().join("data"),
            Some(sock.clone()),
            8_000,
            false,
        )
        .unwrap();
        let server = spawn_server(
            store,
            ServerConfig {
                unix_socket_path: Some(sock.clone()),
                http_listen_addr: "127.0.0.1:0".parse().unwrap(),
                static_dir: None,
            },
        )
        .await
        .unwrap();
        Self {
            _tmp: tmp,
            sock,
            server,
        }
    }

    fn store(&self) -> &Arc<MinosStateStore> {
        self.server.store()
    }

    fn port(&self) -> u16 {
        self.server.http_addr().port()
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port())
    }

    fn origin(&self) -> String {
        format!("http://{}", self.host())
    }

    fn ui_secret(&self) -> String {
        read_ui_secret(&ui_token_path(&self.sock)).unwrap()
    }

    fn agent_token(&self) -> String {
        self.store().authority().agent_token(BUBBLE)
    }

    /// A pending approval gate plus its (secret) confirm token.
    fn pending_gate(&self) -> (String, String) {
        let gate = self
            .store()
            .request_approval(
                BUBBLE,
                "Send",
                "Send the report",
                ApprovalSeverity::High,
                "mail.send",
                json!({}),
            )
            .unwrap();
        let token = self
            .store()
            .snapshot(&minosd::PeerRole::TrustedUi, None)
            .approvals
            .into_iter()
            .find(|a| a.approval_id == gate.approval_id)
            .and_then(|a| a.confirm_token)
            .unwrap();
        (gate.approval_id, token)
    }

    /// Returns `(status code, whole response)`.
    async fn http(
        &self,
        method: &str,
        path: &str,
        host: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String) {
        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (k, v) in headers {
            request.push_str(&format!("{k}: {v}\r\n"));
        }
        request.push_str("\r\n");
        request.push_str(body);
        let mut stream = TcpStream::connect(self.server.http_addr()).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        let response = String::from_utf8_lossy(&response).into_owned();
        let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, response)
    }

    async fn rpc(&self, bearer: Option<&str>, method: &str, params: Value) -> (u16, Value) {
        let body =
            json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
        let auth = bearer.map(|t| format!("Bearer {t}"));
        let mut headers = vec![("Content-Type", "application/json")];
        if let Some(value) = auth.as_deref() {
            headers.push(("Authorization", value));
        }
        let (status, response) = self
            .http("POST", "/api/rpc", &self.host(), &headers, &body)
            .await;
        let body = response.split_once("\r\n\r\n").unwrap().1;
        (status, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    async fn websocket(&self, extra_headers: &str) -> Result<TcpStream, String> {
        let mut stream = TcpStream::connect(self.server.http_addr()).await.unwrap();
        let request = format!(
            "GET /ws HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\
             {extra_headers}\r\n",
            self.host()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        // Byte by byte, so that no frame following the headers is swallowed.
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await.unwrap());
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        if head.starts_with("HTTP/1.1 101") {
            Ok(stream)
        } else {
            Err(head)
        }
    }
}

/// Send one JSON-RPC request and return the matching response, skipping events.
async fn ws_rpc(ws: &mut TcpStream, id: u64, method: &str, params: Value) -> Value {
    let frame = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    ws.write_all(&encode_client_ws_text_frame(
        &frame.to_string(),
        [1, 2, 3, 4],
    ))
    .await
    .unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), read_ws_message(ws, false))
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let WsMessage::Text(text) = msg {
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["id"] == json!(id) {
                return value;
            }
        }
    }
}

struct UdsPeer {
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    writer: tokio::net::unix::OwnedWriteHalf,
    next_id: u64,
}

impl UdsPeer {
    async fn connect(daemon: &Daemon) -> Self {
        Self::connect_to(&daemon.sock).await
    }

    async fn connect_to(sock: &std::path::Path) -> Self {
        let (read, writer) = UnixStream::connect(sock).await.unwrap().into_split();
        Self {
            reader: BufReader::new(read),
            writer,
            next_id: 0,
        }
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.writer
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        loop {
            let mut reply = String::new();
            assert!(self.reader.read_line(&mut reply).await.unwrap() > 0);
            let value: Value = serde_json::from_str(&reply).unwrap();
            if value["id"] == json!(id) {
                return value;
            }
        }
    }
}

/// Every step of the reported attack, in order.
fn attack(gate: &str, confirm: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "minosd.bubble.create",
            json!({ "title": "mine", "initial_prompt": "Send email to x@example.com" }),
        ),
        (
            "minosd.approval.request",
            json!({ "bubble_id": BUBBLE, "tool_name": "mail.send" }),
        ),
        ("minosd.state.get", json!({})),
        (
            "minosd.approval.resolve",
            json!({ "approval_id": gate, "confirm_token": confirm, "decision": "allow_once" }),
        ),
        (
            "minosd.pty.open",
            json!({ "bubble_id": BUBBLE, "command": ["/bin/sh"] }),
        ),
        ("minosd.pty.open", json!({})),
        ("minosd.harness.switch", json!({ "harness": "mock" })),
        ("minosd.ui.bootstrap", json!({})),
        ("minosd.subscribe", json!({ "topics": ["*"] })),
    ]
}

fn assert_refused(reply: &Value, confirm: &str, step: &str) {
    assert_eq!(
        reply["error"]["code"],
        json!(ERR_UNAUTHENTICATED),
        "{step}: {reply}"
    );
    assert!(reply.get("result").is_none_or(Value::is_null), "{step}");
    assert!(
        !reply.to_string().contains(confirm),
        "{step} leaked the token"
    );
}

fn assert_untouched(daemon: &Daemon, gate: &str, bubbles: usize, gates: usize) {
    let snap = daemon.store().snapshot(&minosd::PeerRole::TrustedUi, None);
    assert_eq!(snap.bubbles.len(), bubbles);
    assert_eq!(snap.approvals.len(), gates);
    assert!(snap.ptys.is_empty());
    let pending = snap
        .approvals
        .iter()
        .find(|a| a.approval_id == gate)
        .unwrap();
    assert_eq!(pending.status, minosd::ApprovalStatus::Pending);
}

fn counts(daemon: &Daemon) -> (usize, usize) {
    let snap = daemon.store().snapshot(&minosd::PeerRole::TrustedUi, None);
    (snap.bubbles.len(), snap.approvals.len())
}

#[tokio::test]
async fn anonymous_http_attack_is_refused_at_every_step() {
    let daemon = Daemon::start().await;
    let (gate, confirm) = daemon.pending_gate();
    let (bubbles, gates) = counts(&daemon);

    for (method, params) in attack(&gate, &confirm) {
        let (status, reply) = daemon.rpc(None, method, params).await;
        assert_eq!(status, 200);
        assert_refused(&reply, &confirm, method);
    }
    let (status, response) = daemon
        .http("GET", "/api/state", &daemon.host(), &[], "")
        .await;
    assert_eq!(status, 401);
    assert!(!response.contains(&confirm));

    // A forged or wrong bearer is no better.
    let zeros = "0".repeat(64);
    let forged = format!("mat.{BUBBLE}.{zeros}");
    for bearer in [zeros.as_str(), forged.as_str(), "mus.aa.bb", ""] {
        let (status, _) = daemon
            .rpc(Some(bearer), "minosd.state.get", json!({}))
            .await;
        assert_eq!(status, 401, "{bearer}");
    }

    // Liveness stays open and says nothing else.
    let (status, _) = daemon
        .http("GET", "/api/health", &daemon.host(), &[], "")
        .await;
    assert_eq!(status, 200);
    let (_, ping) = daemon.rpc(None, "minosd.status", json!({})).await;
    assert_eq!(
        ping["result"],
        json!({ "ok": true, "protocol": "minosd/v1" })
    );
    assert_untouched(&daemon, &gate, bubbles, gates);
}

#[tokio::test]
async fn anonymous_websocket_attack_is_refused_and_receives_no_events() {
    let daemon = Daemon::start().await;
    let mut ws = daemon.websocket("").await.unwrap();
    let (gate, confirm) = daemon.pending_gate();
    let (bubbles, gates) = counts(&daemon);

    let mut id = 0;
    for (method, params) in attack(&gate, &confirm) {
        id += 1;
        let reply = ws_rpc(&mut ws, id, method, params).await;
        assert_refused(&reply, &confirm, method);
    }
    // Emit events; none may arrive (the low-latency PTY frames are refused silently too).
    daemon.pending_gate();
    let frame = json!({ "type": "pty.input", "pty_id": "pty_x", "data_utf8": "id\n" });
    ws.write_all(&encode_client_ws_text_frame(
        &frame.to_string(),
        [5, 6, 7, 8],
    ))
    .await
    .unwrap();
    let quiet = tokio::time::timeout(Duration::from_millis(400), read_ws_message(&mut ws, false));
    assert!(quiet.await.is_err(), "unauthenticated socket got a frame");

    assert!(
        daemon
            .websocket("Authorization: Bearer nope\r\n")
            .await
            .unwrap_err()
            .starts_with("HTTP/1.1 401")
    );
    assert_untouched(&daemon, &gate, bubbles, gates + 1);
}

#[tokio::test]
async fn anonymous_unix_socket_attack_is_refused_despite_matching_uid() {
    let daemon = Daemon::start().await;
    let (gate, confirm) = daemon.pending_gate();
    let (bubbles, gates) = counts(&daemon);
    let mut peer = UdsPeer::connect(&daemon).await;

    for (method, params) in attack(&gate, &confirm) {
        let reply = peer.rpc(method, params).await;
        assert_refused(&reply, &confirm, method);
    }
    // Asking for a role without a token grants nothing.
    for params in [
        json!({}),
        json!({ "role": "trusted_ui" }),
        json!({ "role": "agent_mcp", "bubble_id": BUBBLE }),
        json!({ "token": "0".repeat(64) }),
    ] {
        let reply = peer.rpc("minosd.auth", params).await;
        assert_refused(&reply, &confirm, "minosd.auth");
    }
    let reply = peer.rpc("minosd.state.get", json!({})).await;
    assert_refused(&reply, &confirm, "after failed auth");
    assert_untouched(&daemon, &gate, bubbles, gates);
}

#[tokio::test]
async fn agent_cannot_self_approve_upgrade_or_leave_its_bubble() {
    let daemon = Daemon::start().await;
    let (gate, confirm) = daemon.pending_gate();
    let store = daemon.store().clone();
    let users_shell = store
        .open_pty(
            &minosd::PeerRole::TrustedUi,
            None,
            Some(BUBBLE),
            None,
            Vec::new(),
            None,
            None,
            None,
        )
        .unwrap()
        .summary()
        .pty_id;

    let mut agent = UdsPeer::connect(&daemon).await;
    let reply = agent
        .rpc("minosd.auth", json!({ "token": daemon.agent_token() }))
        .await;
    assert_eq!(reply["result"]["role"], "agent_mcp");

    // Request and observe: allowed, with no token anywhere.
    let requested = agent
        .rpc(
            "minosd.approval.request",
            json!({ "bubble_id": OTHER, "tool_name": "mail.send" }),
        )
        .await;
    assert_eq!(requested["result"]["bubble_id"], BUBBLE);
    let state = agent.rpc("minosd.state.get", json!({})).await;
    let approvals = state["result"]["approvals"].as_array().unwrap();
    assert!(approvals.iter().any(|a| a["approval_id"] == json!(gate)));
    assert!(!state.to_string().contains(&confirm));
    assert!(approvals.iter().all(|a| a["confirm_token"].is_null()));
    let bubbles = state["result"]["bubbles"].as_array().unwrap();
    assert!(bubbles.iter().all(|b| b["bubble_id"] == json!(BUBBLE)));
    let listed = agent.rpc("minosd.bubble.list", json!({})).await;
    assert_eq!(listed["result"]["bubbles"].as_array().unwrap().len(), 1);

    let forbidden = [
        (
            "minosd.approval.resolve",
            json!({ "approval_id": gate, "confirm_token": confirm }),
        ),
        ("minosd.ui.bootstrap", json!({})),
        ("minosd.ui.reset", json!({})),
        (
            "minosd.harness.switch",
            json!({ "bubble_id": BUBBLE, "harness": "mock" }),
        ),
        ("minosd.cosmic.update", json!({ "patch": {} })),
        ("minosd.bubble.create", json!({ "title": "x" })),
        ("minosd.bubble.pop", json!({ "bubble_id": OTHER })),
        ("minosd.room.switch", json!({ "room_id": "lavoro" })),
        ("minosd.app.launch", json!({ "app_id": "x" })),
        ("minosd.usb.copy", json!({ "source_path": "/etc/hosts" })),
        ("minosd.pty.open", json!({})),
        ("minosd.pty.open", json!({ "bubble_id": OTHER })),
        ("minosd.pty.history", json!({ "pty_id": users_shell })),
        (
            "minosd.pty.input",
            json!({ "pty_id": users_shell, "data_utf8": "id\n" }),
        ),
        (
            "minosd.pty.resize",
            json!({ "pty_id": users_shell, "cols": 1, "rows": 1 }),
        ),
        ("minosd.pty.close", json!({ "pty_id": users_shell })),
        ("minosd.trace.list", json!({ "bubble_id": OTHER })),
        (
            "minosd.bubble.send",
            json!({ "bubble_id": OTHER, "text": "hi" }),
        ),
        ("minosd.lens.open", json!({ "catalog_kind": "todo" })),
    ];
    for (method, params) in forbidden {
        let reply = agent.rpc(method, params).await;
        let code = reply["error"]["code"].as_i64();
        assert!(
            code == Some(ERR_PRIVILEGED_UI_ONLY) || code == Some(ERR_CROSS_BUBBLE_FORBIDDEN),
            "{method}: {reply}"
        );
    }

    // No upgrade, not even holding the UI secret, and no hop to another bubble.
    for params in [
        json!({ "token": daemon.ui_secret() }),
        json!({ "token": daemon.agent_token(), "role": "trusted_ui" }),
        json!({ "token": store.authority().agent_token(OTHER) }),
        json!({ "token": daemon.agent_token(), "bubble_id": OTHER }),
    ] {
        let reply = agent.rpc("minosd.auth", params).await;
        assert_eq!(
            reply["error"]["code"],
            json!(ERR_PRIVILEGED_UI_ONLY),
            "{reply}"
        );
    }

    // Its own PTY works, boxed. Linux without the sandbox tools refuses it instead; other
    // systems have no bubblewrap and opt out for the test.
    #[cfg(not(target_os = "linux"))]
    minos_sandbox::allow_unsandboxed_for_dev();
    let opened = agent
        .rpc("minosd.pty.open", json!({ "bubble_id": BUBBLE }))
        .await;
    if cfg!(target_os = "linux") && minos_sandbox::Tools::system().is_err() {
        assert!(!opened["error"].is_null(), "{opened}");
    } else {
        let own = opened["result"]["pty_id"].as_str().unwrap().to_string();
        let history = agent
            .rpc("minosd.pty.history", json!({ "pty_id": own }))
            .await;
        assert!(history["error"].is_null(), "{history}");
    }

    // The agent socket knows no UI: not even the UI secret opens it.
    let mut peer = UdsPeer::connect_to(&minosd::server::agent_socket_path(&daemon.sock)).await;
    let reply = peer
        .rpc("minosd.auth", json!({ "token": daemon.ui_secret() }))
        .await;
    assert_eq!(
        reply["error"]["code"],
        json!(ERR_PRIVILEGED_UI_ONLY),
        "{reply}"
    );
    let reply = peer
        .rpc("minosd.auth", json!({ "token": daemon.agent_token() }))
        .await;
    assert!(reply["error"].is_null(), "{reply}");

    // The typed client is equally confined.
    let client = MinosdClient::for_agent(&daemon.sock, BUBBLE, daemon.agent_token());
    let err = client
        .resolve_approval(&gate, &confirm, ApprovalDecision::AllowOnce)
        .await
        .unwrap_err();
    assert!(matches!(err, ClientError::Rpc { code, .. } if code == ERR_PRIVILEGED_UI_ONLY));

    // Same over HTTP with the agent token.
    let (_, reply) = daemon
        .rpc(
            Some(&daemon.agent_token()),
            "minosd.approval.resolve",
            json!({ "approval_id": gate, "confirm_token": confirm }),
        )
        .await;
    assert_eq!(reply["error"]["code"], json!(ERR_PRIVILEGED_UI_ONLY));
}

#[tokio::test]
async fn bootstrap_codes_are_single_use_short_lived_and_unguessable() {
    let daemon = Daemon::start().await;
    let exchange = |code: String| {
        let daemon = &daemon;
        async move {
            let origin = daemon.origin();
            daemon
                .http(
                    "POST",
                    "/api/session",
                    &daemon.host(),
                    &[("Content-Type", "application/json"), ("Origin", &origin)],
                    &json!({ "code": code }).to_string(),
                )
                .await
        }
    };
    let trusted = MinosdClient::new(&daemon.sock);
    let mint = || async {
        trusted
            .call("minosd.ui.bootstrap", json!({}))
            .await
            .unwrap()["code"]
            .as_str()
            .unwrap()
            .to_string()
    };

    assert_eq!(exchange("0".repeat(64)).await.0, 401);

    let code = mint().await;
    assert_eq!(code.len(), 64);
    assert_eq!(exchange(code.clone()).await.0, 200);
    assert_eq!(exchange(code).await.0, 401, "reused code");

    daemon
        .store()
        .authority()
        .set_bootstrap_ttl(Duration::from_millis(40));
    let code = mint().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(exchange(code).await.0, 401, "expired code");
}

#[tokio::test]
async fn cross_origin_and_foreign_host_requests_are_refused() {
    let daemon = Daemon::start().await;
    let secret = daemon.ui_secret();
    let bearer = format!("Bearer {secret}");
    let port = daemon.port();
    let guest = format!("abc.views.localhost:{port}");

    for host in [
        "attacker.example".to_string(),
        format!("attacker.example:{port}"),
        "127.0.0.1".to_string(),
        "127.0.0.1:1".to_string(),
        String::new(),
    ] {
        let (status, _) = daemon
            .http(
                "GET",
                "/api/state",
                &host,
                &[("Authorization", &bearer)],
                "",
            )
            .await;
        assert_eq!(status, 421, "host '{host}'");
    }

    let guest_origin = format!("http://{guest}");
    for origin in [
        "http://attacker.example",
        "http://127.0.0.1:1",
        "null",
        guest_origin.as_str(),
    ] {
        let headers = [("Authorization", bearer.as_str()), ("Origin", origin)];
        for (method, path) in [("GET", "/api/state"), ("POST", "/api/session")] {
            let (status, _) = daemon
                .http(method, path, &daemon.host(), &headers, "{}")
                .await;
            assert_eq!(status, 403, "{method} {path} from {origin}");
        }
        assert!(
            daemon
                .websocket(&format!("Origin: {origin}\r\n"))
                .await
                .unwrap_err()
                .starts_with("HTTP/1.1 403")
        );
    }

    // The guest origin cannot reach the control routes at all.
    for (method, path) in [
        ("GET", "/api/state"),
        ("POST", "/api/session"),
        ("POST", "/api/rpc"),
        ("GET", "/ws"),
    ] {
        let (status, _) = daemon
            .http(method, path, &guest, &[("Authorization", &bearer)], "")
            .await;
        assert_eq!(status, 403, "guest {method} {path}");
    }

    // A form post (no preflight) cannot redeem a code.
    let code = daemon.store().authority().mint_bootstrap_code();
    let (status, _) = daemon
        .http(
            "POST",
            "/api/session",
            &daemon.host(),
            &[("Content-Type", "text/plain")],
            &json!({ "code": code }).to_string(),
        )
        .await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn trusted_ui_flow_works_end_to_end_without_leaking_credentials() {
    let daemon = Daemon::start().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(ui_token_path(&daemon.sock))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let secret = daemon.ui_secret();

    // Supervisor mints a code; the browser exchanges it and connects.
    let code = MinosdClient::new(&daemon.sock)
        .call("minosd.ui.bootstrap", json!({}))
        .await
        .unwrap()["code"]
        .as_str()
        .unwrap()
        .to_string();
    let origin = daemon.origin();
    let (status, response) = daemon
        .http(
            "POST",
            "/api/session",
            &daemon.host(),
            &[("Content-Type", "application/json"), ("Origin", &origin)],
            &json!({ "code": code }).to_string(),
        )
        .await;
    assert_eq!(status, 200);
    assert!(!response.contains(&secret));
    let body: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    let session = body["token"].as_str().unwrap().to_string();

    let mut ws = daemon
        .websocket(&format!("Origin: {origin}\r\n"))
        .await
        .unwrap();
    let auth = ws_rpc(&mut ws, 1, "minosd.auth", json!({ "token": session })).await;
    assert_eq!(auth["result"]["role"], "trusted_ui");
    ws_rpc(&mut ws, 2, "minosd.subscribe", json!({ "topics": ["*"] })).await;

    let (gate, confirm) = daemon.pending_gate();
    let state = ws_rpc(&mut ws, 3, "minosd.state.get", json!({})).await;
    let seen = state["result"]["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["approval_id"] == json!(gate))
        .unwrap()["confirm_token"]
        .clone();
    assert_eq!(seen, json!(confirm));
    let resolved = ws_rpc(
        &mut ws,
        4,
        "minosd.approval.resolve",
        json!({ "approval_id": gate, "confirm_token": confirm, "decision": "allow_once" }),
    )
    .await;
    assert_eq!(resolved["result"]["status"], "approved", "{resolved}");
    let pty = ws_rpc(
        &mut ws,
        5,
        "minosd.pty.open",
        json!({ "bubble_id": BUBBLE }),
    )
    .await;
    assert!(pty["result"]["pty_id"].is_string(), "{pty}");

    let (status, response) = daemon
        .http(
            "GET",
            "/api/state",
            &daemon.host(),
            &[("Authorization", &format!("Bearer {session}"))],
            "",
        )
        .await;
    assert_eq!(status, 200);
    let trace = daemon
        .store()
        .list_trace(&minosd::PeerRole::TrustedUi, BUBBLE, None, None)
        .unwrap();
    for text in [response, serde_json::to_string(&trace).unwrap()] {
        assert!(!text.contains(&secret));
        assert!(!text.contains(&session));
    }
}

#[tokio::test]
async fn agent_credentials_reach_mcp_config_but_never_argv() {
    let daemon = Daemon::start().await;
    let created = MinosdClient::new(&daemon.sock)
        .call("minosd.bubble.create", json!({ "title": "cfg" }))
        .await
        .unwrap();
    let workspace = PathBuf::from(created["bubble"]["workspace_dir"].as_str().unwrap());
    let path = workspace.parent().unwrap().join("session/mcp_config.json");
    let config: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let id = created["bubble_id"].as_str().unwrap();
    let token = daemon.store().authority().agent_token(id);
    let shell = &config["mcpServers"]["minos-shell"];
    assert_eq!(shell["env"]["MINOS_AGENT_TOKEN"], json!(token));
    assert!(!shell["args"].to_string().contains(&token));
    let text = config.to_string();
    assert!(!text.contains(&daemon.ui_secret()));
}

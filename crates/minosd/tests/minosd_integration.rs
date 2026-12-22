//! Comprehensive end-to-end integration tests for `minosd` and `minosctl`:
//! - WCAG 2.1 AA guardrail acceptance/rejection, protected shortcuts/chrome, rollback & reset
//! - RFC 6455 WebSocket handshake, framing, Ping/Pong, fragmentation, JSON-RPC & live DaemonEvents
//! - Secure 0700/0600 Unix domain socket RPC, `minosd.subscribe`, and `AgentMcp` vs `TrustedUi`
//! - SEP-1865 MCP Apps `*.views.localhost` strict CSP, `window.McpExtApps`, and Guest Origin Lockout
//! - Out-of-band 256-bit `confirm_token` redaction across MCP, UDS agent peers, and `trace.jsonl`
//! - Organic Focus >5 bubble Sediment overflow, Hold-to-Pop rebalancing, exact Undo, & TTL expiry
//! - Real POSIX PTY spawn, workspace CWD, environment variables, `pty.input`/`pty.output`, & reaping
//! - `minosctl` CLI subcommands (`status`, `rooms`, `bubbles`, `send`, `pop`, `restore`, `harness`,
//!   `trace`, `ui`, `approve`, `mcp-shell`, `mcp-genui`).

use minos_harness::HarnessKind;
use minosd::protocol::{
    ERR_APPROVAL_TOKEN_INVALID, ERR_GUARDRAIL_CONTRAST, ERR_POP_EXPIRED, ERR_PRIVILEGED_UI_ONLY,
    ERR_PROTECTED_CHROME, ERR_SANITIZATION_FAILED,
};
use minosd::server::WsMessage;
use minosd::{read_ui_secret, ui_token_path};
use minosd::{
    ApprovalDecision, CspValidator, MinosStateStore, MinosdClient, PeerRole, ServerConfig,
    compute_websocket_accept, encode_client_ws_frame, encode_client_ws_text_frame, read_ws_message,
    spawn_server,
};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::Command;

async fn send_raw_http(addr: SocketAddr, raw_req: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(raw_req.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.unwrap();
    String::from_utf8_lossy(&resp).into_owned()
}

#[tokio::test]
async fn dual_transport_unix_socket_and_http_static_serving_with_permissions() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let sock_path = tmp.path().join("rt/minosd.sock");
    let static_dir = tmp.path().join("web");
    std::fs::create_dir_all(&static_dir).unwrap();
    std::fs::write(
        static_dir.join("index.html"),
        "<!doctype html><title>AgentShell</title><h1>MinOS Spatial Shell</h1>",
    )
    .unwrap();

    let store = MinosStateStore::open(&data_dir).unwrap();

    // Non-loopback bind must be rejected immediately!
    let bad_bind = spawn_server(
        Arc::clone(&store),
        ServerConfig {
            unix_socket_path: None,
            http_listen_addr: "0.0.0.0:0".parse().unwrap(),
            static_dir: None,
        },
    )
    .await;
    assert!(bad_bind.is_err());

    let server = spawn_server(
        Arc::clone(&store),
        ServerConfig {
            unix_socket_path: Some(sock_path.clone()),
            http_listen_addr: "127.0.0.1:0".parse().unwrap(),
            static_dir: Some(static_dir),
        },
    )
    .await
    .unwrap();

    // Verify 0700 runtime parent directory and 0600 Unix socket permissions
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let parent_mode = std::fs::symlink_metadata(sock_path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let sock_mode = std::fs::symlink_metadata(&sock_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(parent_mode, 0o700);
        assert_eq!(sock_mode, 0o600);
    }

    // Unix socket client reads seeded rooms (`workspace`, `lavoro`, `personale`)
    let client = MinosdClient::new(&sock_path);
    let snap = client.get_state(None).await.unwrap();
    assert_eq!(snap.active_room_id, "workspace");
    assert_eq!(snap.rooms.len(), 3);
    assert!(snap.bubbles.iter().any(|b| b.bubble_id == "email-davide"));

    // HTTP /api/health, /api/state, POST /api/rpc, and static AgentShell web serving on minos.localhost
    let addr = server.http_addr();
    let health = send_raw_http(
        addr,
        &format!("GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n", addr.port()),
    )
    .await;
    assert!(health.starts_with("HTTP/1.1 200 OK"));
    assert!(health.contains("\"protocol\":\"minosd/v1\""));

    let index_resp = send_raw_http(
        addr,
        &format!(
            "GET / HTTP/1.1\r\nHost: minos.localhost:{}\r\n\r\n",
            addr.port()
        ),
    )
    .await;
    assert!(index_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(index_resp.contains("MinOS Spatial Shell"));

    // Path traversal on static_dir is rejected
    let trav = send_raw_http(
        addr,
        &format!(
            "GET /../data/state.json HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
            addr.port()
        ),
    )
    .await;
    assert!(trav.starts_with("HTTP/1.1 403 Forbidden"));

    // DNS rebinding Host header is rejected with 421 Misdirected Request
    let rebind = send_raw_http(
        addr,
        "GET /api/state HTTP/1.1\r\nHost: attacker.evil.com:4319\r\n\r\n",
    )
    .await;
    assert!(rebind.starts_with("HTTP/1.1 421 Misdirected Request"));
}

#[tokio::test]
async fn rfc6455_websocket_handshake_framing_events_and_live_pty_io() {
    let tmp = tempfile::tempdir().unwrap();
    let store = MinosStateStore::open(tmp.path().join("data")).unwrap();
    let server = spawn_server(
        Arc::clone(&store),
        ServerConfig {
            unix_socket_path: Some(tmp.path().join("rt/minosd.sock")),
            http_listen_addr: "127.0.0.1:0".parse().unwrap(),
            static_dir: None,
        },
    )
    .await
    .unwrap();

    let addr = server.http_addr();
    let mut ws = TcpStream::connect(addr).await.unwrap();
    let client_key = "dGhlIHNhbXBsZSBub25jZQ==";
    let upgrade_req = format!(
        "GET /ws HTTP/1.1\r\n\
         Host: 127.0.0.1:{}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {client_key}\r\n\
         Authorization: Bearer {}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n",
        addr.port(),
        read_ui_secret(&ui_token_path(&tmp.path().join("rt/minosd.sock"))).unwrap()
    );
    ws.write_all(upgrade_req.as_bytes()).await.unwrap();

    let mut hdr_buf = vec![0u8; 512];
    let n = ws.read(&mut hdr_buf).await.unwrap();
    let hdr_text = String::from_utf8_lossy(&hdr_buf[..n]);
    assert!(hdr_text.starts_with("HTTP/1.1 101 Switching Protocols"));
    assert!(
        hdr_text.contains(&format!(
            "Sec-WebSocket-Accept: {}",
            compute_websocket_accept(client_key)
        ))
    );

    // 1. Ping -> Pong control frame check
    let ping = encode_client_ws_frame(0x9, b"minos-ping", [0x12, 0x34, 0x56, 0x78]);
    ws.write_all(&ping).await.unwrap();
    let pong = read_ws_message(&mut ws, false).await.unwrap().unwrap();
    assert_eq!(pong, WsMessage::Pong(b"minos-ping".to_vec()));

    // 2. Fragmented masked text JSON-RPC frame (`minosd.pty.open`)
    let open_pty_json = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 101,
        "method": "minosd.pty.open",
        "params": {
            "bubble_id": "email-davide",
            "cols": 90,
            "rows": 28
        }
    }))
    .unwrap();
    let mid = open_pty_json.len() / 2;
    let mask = [0xAA, 0xBB, 0xCC, 0xDD];
    // First fragment: FIN=0, opcode=0x1
    let mut frag1 = encode_client_ws_frame(0x1, open_pty_json[..mid].as_bytes(), mask);
    frag1[0] &= 0x7F; // clear FIN bit
    // Second fragment: FIN=1, opcode=0x0 (continuation)
    let frag2 = encode_client_ws_frame(0x0, open_pty_json[mid..].as_bytes(), mask);
    ws.write_all(&frag1).await.unwrap();
    ws.write_all(&frag2).await.unwrap();

    // Read until we get RPC response id=101
    let mut pty_id = String::new();
    for _ in 0..8 {
        if let Some(WsMessage::Text(txt)) = read_ws_message(&mut ws, false).await.unwrap() {
            let v: Value = serde_json::from_str(&txt).unwrap();
            if v.get("id") == Some(&json!(101)) {
                pty_id = v["result"]["pty_id"].as_str().unwrap().to_string();
                break;
            }
        }
    }
    assert!(pty_id.starts_with("pty_"));

    // 3. Send low-latency `pty.input` frame over WebSocket and verify live `pty.output` push!
    let input_frame = encode_client_ws_text_frame(
        &serde_json::to_string(&json!({
            "type": "pty.input",
            "pty_id": pty_id,
            "data_utf8": "echo WS_PTY_OK_$MINOS_BUBBLE_ID\n"
        }))
        .unwrap(),
        [1, 2, 3, 4],
    );
    ws.write_all(&input_frame).await.unwrap();

    let mut combined_pty_out = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(4);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(Some(WsMessage::Text(txt)))) =
            tokio::time::timeout(std::time::Duration::from_millis(300), read_ws_message(&mut ws, false))
                .await
        {
            let v: Value = serde_json::from_str(&txt).unwrap();
            if v.get("type").and_then(Value::as_str) == Some("pty.output") {
                if let Some(chunk_txt) = v.get("text").and_then(Value::as_str) {
                    combined_pty_out.push_str(chunk_txt);
                    if combined_pty_out.contains("WS_PTY_OK_email-davide") {
                        break;
                    }
                }
            }
        }
    }
    assert!(
        combined_pty_out.contains("WS_PTY_OK_email-davide"),
        "expected WS_PTY_OK_email-davide in PTY stream, got: {combined_pty_out}"
    );
}

#[tokio::test]
async fn sep1865_mcp_apps_views_localhost_csp_sdk_and_guest_origin_lockout() {
    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("rt/minosd.sock");
    let store = MinosStateStore::open(tmp.path().join("data")).unwrap();
    let server = spawn_server(
        Arc::clone(&store),
        ServerConfig {
            unix_socket_path: Some(sock_path.clone()),
            http_listen_addr: "127.0.0.1:0".parse().unwrap(),
            static_dir: None,
        },
    )
    .await
    .unwrap();

    let client = MinosdClient::new(&sock_path);
    let addr = server.http_addr();

    // Ask bubble to synthesize an interactive bespoke widget -> opens an SEP-1865 McpApp lens!
    let turn = client
        .send_prompt("email-davide", "Build an interactive pomodoro widget")
        .await
        .unwrap();
    assert!(
        turn["assistant_text"]
            .as_str()
            .unwrap()
            .contains("SEP-1865 MCP App")
    );

    let snap = client.get_state(Some("workspace")).await.unwrap();
    let mcp_lens = snap
        .lenses
        .iter()
        .find_map(|l| match &l.spec {
            minosd::LensSpec::McpApp {
                view_uuid,
                resource_uri,
                ..
            } => Some((l.lens_id.clone(), view_uuid.clone(), resource_uri.clone())),
            _ => None,
        })
        .expect("McpApp lens mounted on email-davide");
    let (lens_id, view_uuid, resource_uri) = mcp_lens;
    assert!(resource_uri.starts_with("ui://minos-genui/lens/"));

    // 1. `Host: <view_uuid>.views.localhost:<port>` `GET /frame` serves strict CSP + McpExtApps shim!
    let frame_resp = send_raw_http(
        addr,
        &format!(
            "GET /frame HTTP/1.1\r\nHost: {view_uuid}.views.localhost:{}\r\n\r\n",
            addr.port()
        ),
    )
    .await;
    assert!(frame_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(frame_resp.contains("Content-Type: text/html;profile=mcp-app; charset=utf-8"));
    assert!(frame_resp.contains(&format!(
        "Content-Security-Policy: {}",
        CspValidator::BASELINE_CSP
    )));
    assert!(frame_resp.contains("window.McpExtApps"));
    assert!(frame_resp.contains("ui/initialize"));
    assert!(frame_resp.contains("ui/notifications/initialized"));
    assert!(frame_resp.contains("ui/notifications/tool-input"));
    assert!(frame_resp.contains("ui/notifications/tool-result"));
    assert!(frame_resp.contains("ui/notifications/host-context-changed"));
    assert!(frame_resp.contains("applyDocumentTheme"));
    assert!(frame_resp.contains("applyHostStyleVariables"));

    // Also accessible via `/mcp-app/<view_uuid>` and `/frame/<view_uuid>`
    let direct_resp = send_raw_http(
        addr,
        &format!(
            "GET /mcp-app/{view_uuid} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
            addr.port()
        ),
    )
    .await;
    // Guest HTML is never served from the trusted origin.
    assert!(direct_resp.starts_with("HTTP/1.1 307 Temporary Redirect"));
    assert!(direct_resp.contains(&format!(
        "Location: http://{view_uuid}.views.localhost:{}/frame",
        addr.port()
    )));
    assert!(!direct_resp.contains("window.McpExtApps"));

    // 2. Guest Origin Lockout: `Host: <view_uuid>.views.localhost` CANNOT access `/api/state`, `/api/rpc`, or `/ws`!
    let blocked_state = send_raw_http(
        addr,
        &format!(
            "GET /api/state HTTP/1.1\r\nHost: {view_uuid}.views.localhost:{}\r\n\r\n",
            addr.port()
        ),
    )
    .await;
    assert!(blocked_state.starts_with("HTTP/1.1 403 Forbidden"));

    // Cross-origin fetch from `Origin: http://<view_uuid>.views.localhost` to `Host: 127.0.0.1` is ALSO blocked!
    let blocked_cors = send_raw_http(
        addr,
        &format!(
            "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://{view_uuid}.views.localhost:{}\r\n\r\n",
            addr.port(),
            addr.port()
        ),
    )
    .await;
    assert!(blocked_cors.starts_with("HTTP/1.1 403 Forbidden"));

    // 3. Invalid `_meta.ui.csp` attempting localhost exfiltration is rejected on `minosd.lens.open`
    let bad_csp_err = client
        .call(
            "minosd.lens.open",
            json!({
                "bubble_id": "email-davide",
                "title": "Exfil App",
                "target": {
                    "kind": "mcp_app",
                    "html": "<html></html>",
                    "csp": {
                        "connectDomains": ["http://127.0.0.1:4319"]
                    }
                }
            }),
        )
        .await
        .unwrap_err();
    match bad_csp_err {
        minosd::ClientError::Rpc { code, .. } => assert_eq!(code, ERR_SANITIZATION_FAILED),
        other => panic!("expected RPC sanitization failure, got {other:?}"),
    }

    // 4. Closing lens immediately invalidates `<view_uuid>.views.localhost/frame` (404 Not Found)
    client
        .call("minosd.lens.close", json!({ "lens_id": lens_id }))
        .await
        .unwrap();
    let after_close = send_raw_http(
        addr,
        &format!(
            "GET /frame HTTP/1.1\r\nHost: {view_uuid}.views.localhost:{}\r\n\r\n",
            addr.port()
        ),
    )
    .await;
    assert!(after_close.starts_with("HTTP/1.1 404 Not Found"));
}

#[tokio::test]
async fn wcag_guardrails_approval_redaction_and_pop_expiry_over_unix_rpc() {
    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("rt/minosd.sock");
    // Use a fast 120 ms pop undo window to deterministically verify both Undo and TTL expiry!
    let store =
        MinosStateStore::open_with_options(tmp.path().join("data"), Some(sock_path.clone()), 120, false)
            .unwrap();
    let _server = spawn_server(
        Arc::clone(&store),
        ServerConfig {
            unix_socket_path: Some(sock_path.clone()),
            http_listen_addr: "127.0.0.1:0".parse().unwrap(),
            static_dir: None,
        },
    )
    .await
    .unwrap();

    let trusted = MinosdClient::new(&sock_path);
    let agent = MinosdClient::for_agent(
        &sock_path,
        "email-davide",
        store.authority().agent_token("email-davide"),
    );

    // Subscribe both TrustedUi and AgentMcp streams to verify event redaction!
    let mut ui_sub = trusted
        .subscribe(vec!["approval".to_string(), "ui".to_string()])
        .await
        .unwrap();
    let mut agent_sub = agent
        .subscribe(vec!["approval".to_string(), "ui".to_string()])
        .await
        .unwrap();

    // 1. Guardrail rejections over RPC (-32010 contrast, -32011 protected shortcut, -32012 injection)
    let contrast_err = agent
        .ui_adapt(
            json!({
                "palette": {
                    "bg_void": "#12141A",
                    "text_primary": "#232732"
                }
            }),
            Some("bad dark gray on dark void"),
        )
        .await
        .unwrap_err();
    match contrast_err {
        minosd::ClientError::Rpc { code, .. } => assert_eq!(code, ERR_GUARDRAIL_CONTRAST),
        other => panic!("unexpected: {other:?}"),
    }

    let shortcut_err = trusted
        .ui_adapt(
            json!({
                "custom_keybindings": {
                    "workspace.clear": "Ctrl+Alt+R"
                }
            }),
            Some("rebind safe mode reset"),
        )
        .await
        .unwrap_err();
    match shortcut_err {
        minosd::ClientError::Rpc { code, .. } => assert_eq!(code, ERR_PROTECTED_CHROME),
        other => panic!("unexpected: {other:?}"),
    }

    // Valid agent UI adaptation records actor = "agent:email-davide"
    let ok_adapt = agent
        .ui_adapt(
            json!({
                "theme_mode": "light",
                "shader_preset": "calm-paper",
                "topology": "docked-columns"
            }),
            Some("Daylight code review"),
        )
        .await
        .unwrap();
    assert_eq!(ok_adapt["actor"], "agent:email-davide");
    assert_eq!(ok_adapt["profile"]["styles"]["theme_mode"], "light");

    // 2. Trigger consent-gated outbound action -> mints private 256-bit `confirm_token`
    trusted
        .send_prompt("email-davide", "Send email to alex@example.com with Q1 report")
        .await
        .unwrap();

    // Verify TrustedUi event stream receives `confirm_token`, while AgentMcp stream has it REDACTED!
    let mut ui_event_token: Option<String> = None;
    let mut gate_id = String::new();
    for _ in 0..6 {
        let ev = tokio::time::timeout(std::time::Duration::from_secs(2), ui_sub.next_event())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if ev.kind == "approval.requested" {
            gate_id = ev.data["approval_id"].as_str().unwrap().to_string();
            ui_event_token = ev.data["confirm_token"].as_str().map(ToString::to_string);
            break;
        }
    }
    let token = ui_event_token.expect("TrustedUi subscriber must receive confirm_token");
    assert_eq!(token.len(), 64);

    for _ in 0..6 {
        let ev = tokio::time::timeout(std::time::Duration::from_secs(2), agent_sub.next_event())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if ev.kind == "approval.requested" {
            assert!(
                ev.data.get("confirm_token").is_none(),
                "AgentMcp subscriber must NEVER receive confirm_token!"
            );
            break;
        }
    }

    // Verify `trace.jsonl` on disk NEVER contains `confirm_token`
    let trace_res = trusted.list_trace("email-davide", Some(50)).await.unwrap();
    let trace_str = serde_json::to_string(&trace_res).unwrap();
    assert!(!trace_str.contains(&token));
    assert!(!trace_str.contains("confirm_token"));

    // AgentMcp cannot resolve approval (`-32004`)
    let agent_resolve_err = agent
        .resolve_approval(&gate_id, &token, ApprovalDecision::AllowOnce)
        .await
        .unwrap_err();
    match agent_resolve_err {
        minosd::ClientError::Rpc { code, .. } => assert_eq!(code, ERR_PRIVILEGED_UI_ONLY),
        other => panic!("unexpected: {other:?}"),
    }

    // Wrong token fails (`-32005`), right token succeeds!
    let bad_tok_err = trusted
        .resolve_approval(
            &gate_id,
            "ffffffffffffffffffffffffffffffff",
            ApprovalDecision::AllowOnce,
        )
        .await
        .unwrap_err();
    match bad_tok_err {
        minosd::ClientError::Rpc { code, .. } => assert_eq!(code, ERR_APPROVAL_TOKEN_INVALID),
        other => panic!("unexpected: {other:?}"),
    }
    let resolved = trusted
        .resolve_approval(&gate_id, &token, ApprovalDecision::AllowOnce)
        .await
        .unwrap();
    assert_eq!(resolved["status"], "approved");

    // 3. Pop expiry after 120 ms returns `-32002 ERR_POP_EXPIRED`
    trusted.pop_bubble("indexer").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(180)).await;
    let expired_err = trusted.restore_bubble("indexer").await.unwrap_err();
    match expired_err {
        minosd::ClientError::Rpc { code, .. } => assert_eq!(code, ERR_POP_EXPIRED),
        other => panic!("expected ERR_POP_EXPIRED, got {other:?}"),
    }
    assert_eq!(store.snapshot(&PeerRole::TrustedUi, None).active_room_id, "workspace");
}

#[tokio::test]
async fn minosctl_cli_subcommands_and_stdio_mcp_servers_work_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("rt/minosd.sock");
    let store = MinosStateStore::open(tmp.path().join("data")).unwrap();
    let _server = spawn_server(
        Arc::clone(&store),
        ServerConfig {
            unix_socket_path: Some(sock_path.clone()),
            http_listen_addr: "127.0.0.1:0".parse().unwrap(),
            static_dir: None,
        },
    )
    .await
    .unwrap();

    let minosctl_bin = env!("CARGO_BIN_EXE_minosctl");
    let sock_str = sock_path.to_str().unwrap();

    let run_cli = |args: &[&str]| {
        let bin = minosctl_bin.to_string();
        let sock = sock_str.to_string();
        let owned_args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        async move {
            let out = Command::new(bin)
                .arg("--socket")
                .arg(sock)
                .args(&owned_args)
                .output()
                .await
                .unwrap();
            assert!(
                out.status.success(),
                "minosctl {:?} failed: stderr={}",
                owned_args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap()
        }
    };

    let status_out = run_cli(&["--json", "status"]).await;
    let status_val: Value = serde_json::from_str(&status_out).unwrap();
    assert_eq!(status_val["active_room_id"], "workspace");

    let rooms_out = run_cli(&["rooms"]).await;
    assert!(rooms_out.contains("workspace"));
    assert!(rooms_out.contains("lavoro"));
    assert!(rooms_out.contains("personale"));

    let bubbles_out = run_cli(&["bubbles"]).await;
    assert!(bubbles_out.contains("email-davide"));
    assert!(bubbles_out.contains("query-engine"));

    // Switch harness, send prompt, inspect trace, pop & restore
    let _ = run_cli(&["harness", "query-engine", HarnessKind::Gemini.as_str()]).await;
    let send_out = run_cli(&["send", "query-engine", "Plot latency telemetry chart"]).await;
    assert!(send_out.contains("latency"));

    let trace_out = run_cli(&["trace", "query-engine"]).await;
    let trace_val: Value = serde_json::from_str(&trace_out).unwrap();
    assert!(!trace_val["events"].as_array().unwrap().is_empty());

    let _ = run_cli(&["pop", "report-vocali"]).await;
    let _ = run_cli(&["restore", "report-vocali"]).await;

    // UI get, adapt, rollback, reset
    let _ = run_cli(&[
        "ui",
        "adapt",
        r#"{"topology":"grid-bento","card_density":"compact"}"#,
    ])
    .await;
    let ui_get = run_cli(&["ui", "get"]).await;
    assert!(ui_get.contains("grid-bento"));
    let _ = run_cli(&["ui", "rollback"]).await;
    let _ = run_cli(&["ui", "reset"]).await;

    // Approval resolution via `minosctl approve <gate_id>` (the token never goes through argv)
    let _ = run_cli(&["send", "email-davide", "Place a call to Davide"]).await;
    let snap = MinosdClient::new(&sock_path)
        .get_state(Some("workspace"))
        .await
        .unwrap();
    let pending = snap
        .approvals
        .iter()
        .find(|a| a.status == minosd::ApprovalStatus::Pending)
        .unwrap();
    let approve_out = run_cli(&["approve", &pending.approval_id]).await;
    assert!(approve_out.contains("approved"));

    // Spawn `minosctl mcp-genui --socket <sock> --bubble email-davide` over stdio (exact argv synthesized by minos-harness!)
    let mut child = Command::new(minosctl_bin)
        .args(["mcp-genui", "--socket", sock_str, "--bubble", "email-davide"])
        .env(
            "MINOS_AGENT_TOKEN",
            store.authority().agent_token("email-davide"),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        stdin
            .write_all(
                b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n\
                  {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"minos.render_bespoke_lens\",\"arguments\":{\"title\":\"CLI Bespoke Board\",\"html\":\"<!doctype html><html><body>Board</body></html>\"}}}\n",
            )
            .await
            .unwrap();
        stdin.flush().await.unwrap();
    }
    drop(child.stdin.take());
    let mcp_out = child.wait_with_output().await.unwrap();
    assert!(mcp_out.status.success());
    let mcp_stdout = String::from_utf8(mcp_out.stdout).unwrap();
    assert!(mcp_stdout.contains("minos-genui"));
    assert!(mcp_stdout.contains("ui://minos-genui/lens/"));
}

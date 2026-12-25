//! An approval that waits for a person must not hold up the rest of the AgentShell connection.
//! Alone in its file: it sets `UXP_AGENT_SOCKET` for the whole process.

use minosd::server::WsMessage;
use minosd::{
    MinosStateStore, ServerConfig, encode_client_ws_text_frame, read_ui_secret, read_ws_message,
    spawn_server, ui_token_path,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::sync::{Arc, mpsc};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

async fn reply(ws: &mut TcpStream) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), read_ws_message(ws, false))
            .await
            .expect("no reply: the connection is blocked")
            .unwrap()
            .unwrap();
        if let WsMessage::Text(text) = msg {
            let v: Value = serde_json::from_str(&text).unwrap();
            if v.get("id").is_some_and(|id| !id.is_null()) {
                return v;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn other_requests_are_answered_while_an_action_waits() {
    let tmp = tempfile::tempdir().unwrap();
    let agent_sock = tmp.path().join("agent.sock");
    // SAFETY: the only test in this process, before it starts anything that reads the environment.
    unsafe { std::env::set_var("UXP_AGENT_SOCKET", &agent_sock) };
    let agent = UnixListener::bind(&agent_sock).unwrap();
    let (answer, wait) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let (mut conn, _) = agent.accept().unwrap();
        let mut line = String::new();
        BufReader::new(conn.try_clone().unwrap()).read_line(&mut line).unwrap();
        assert!(line.contains("\"cmd\":\"pair_peer\""), "{line}");
        wait.recv().unwrap();
        conn.write_all(b"{\"ok\":true,\"result\":{}}\n").unwrap();
    });

    let store = MinosStateStore::open(tmp.path().join("data")).unwrap();
    let sock = tmp.path().join("rt/minosd.sock");
    let server = spawn_server(
        Arc::clone(&store),
        ServerConfig {
            unix_socket_path: Some(sock.clone()),
            http_listen_addr: "127.0.0.1:0".parse().unwrap(),
            static_dir: None,
        },
    )
    .await
    .unwrap();
    let addr = server.http_addr();
    let mut ws = TcpStream::connect(addr).await.unwrap();
    let upgrade = format!(
        "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nAuthorization: Bearer {}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n",
        addr.port(),
        read_ui_secret(&ui_token_path(&sock)).unwrap()
    );
    ws.write_all(upgrade.as_bytes()).await.unwrap();
    let mut header = vec![0u8; 512];
    let n = ws.read(&mut header).await.unwrap();
    assert!(header[..n].starts_with(b"HTTP/1.1 101"));

    for (id, method, params) in [
        (1, "minosd.uxp.action", json!({ "action": "pair_peer", "device_id": "d-phone" })),
        (2, "minosd.state.get", json!({})),
    ] {
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let frame = encode_client_ws_text_frame(&request.to_string(), [1, 2, 3, 4]);
        ws.write_all(&frame).await.unwrap();
    }
    assert_eq!(reply(&mut ws).await["id"], 2);
    answer.send(()).unwrap();
    let late = reply(&mut ws).await;
    assert_eq!(late["id"], 1);
    assert_eq!(late["result"]["ok"], true);
}

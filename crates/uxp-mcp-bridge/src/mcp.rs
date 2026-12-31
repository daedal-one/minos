//! Standard MCP (Model Context Protocol) JSON-RPC 2.0 server over stdio.
//!
//! Agent-agnostic: any MCP client (Claude, Gemini, Ollama agent, `minos-launcher`,
//! or a remote agent on `@builder`) can connect over stdio. Tool calls are gated
//! through `PolicyEngine` using either per-call `_minos` metadata or a default
//! session `lease_id` (e.g. from `MINOS_LEASE_ID`).

use crate::policy::{AuthRequest, ConsentTier, PolicyEngine, ScopeDecision};
use crate::providers::{ProviderRegistry, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};
use std::sync::Arc;

/// Maximum per-line size (4 MiB) accepted on JSON-RPC / control streams.
pub const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Validate a UXP peer identifier, preventing path traversal and shell/control injection.
pub fn validate_peer_name(peer: &str) -> Result<&str, String> {
    if peer.is_empty() {
        return Err("invalid peer name: must not be empty".into());
    }
    if peer.len() > 64 {
        return Err("invalid peer name: exceeds 64 bytes".into());
    }
    if peer == "." || peer == ".." {
        return Err(format!("invalid peer name '{peer}': relative path component rejected"));
    }
    if !peer
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!(
            "invalid peer name '{peer}': only [A-Za-z0-9._-] characters are allowed"
        ));
    }
    Ok(peer)
}

/// Read at most `max_bytes` from `reader` into `buf` (including trailing newline).
pub(crate) fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut String,
    max_bytes: usize,
) -> std::io::Result<usize> {
    buf.clear();
    let n = reader.take((max_bytes + 1) as u64).read_line(buf)?;
    if buf.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("line exceeds {max_bytes} byte limit"),
        ));
    }
    Ok(n)
}

#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

pub struct McpServer {
    policy: Arc<PolicyEngine>,
    registry: Arc<ProviderRegistry>,
    default_lease_id: Option<String>,
}

impl McpServer {
    pub fn new(
        policy: Arc<PolicyEngine>,
        registry: Arc<ProviderRegistry>,
        default_lease_id: Option<String>,
    ) -> Self {
        Self {
            policy,
            registry,
            default_lease_id,
        }
    }

    pub fn handle_request(&self, req: JsonRpcRequest) -> Option<JsonRpcResponse> {
        let id = req.id?;

        match req.method.as_str() {
            "initialize" => Some(ok(
                id,
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "uxp-mcp-bridge",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            )),
            "tools/list" => {
                let tools: Vec<Value> = self
                    .registry
                    .list_tools()
                    .iter()
                    .map(|t| {
                        json!({
                            "name": t.name,
                            "description": t.description,
                            "inputSchema": t.input_schema,
                            "x-minos": {
                                "domain": t.domain,
                                "consentTier": t.consent_tier
                            }
                        })
                    })
                    .collect();
                Some(ok(id, json!({ "tools": tools })))
            }
            "tools/call" => Some(self.handle_tool_call(id, &req.params)),
            other => Some(err(id, -32601, format!("method not found: {other}"), None)),
        }
    }

    fn handle_tool_call(&self, id: Value, params: &Value) -> JsonRpcResponse {
        let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
            return err(id, -32602, "missing tool 'name'".into(), None);
        };
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let Some((spec, provider)) = self.registry.lookup(tool_name) else {
            return err(id, -32602, format!("unknown tool '{tool_name}'"), None);
        };

        let meta = args.get("_minos");
        let lease_id = meta
            .and_then(|m| m.get("lease_id"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .or_else(|| self.default_lease_id.clone())
            .unwrap_or_default();

        let meta_peer = match meta.and_then(|m| m.get("peer")) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => match validate_peer_name(s) {
                Ok(valid) => Some(valid),
                Err(reason) => return err(id, -32602, reason, None),
            },
            Some(_) => {
                return err(id, -32602, "invalid '_minos.peer': expected string".into(), None);
            }
        };

        let arg_peer = match args.get("peer") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.is_empty() => None,
            Some(Value::String(s)) => match validate_peer_name(s) {
                Ok(valid) => Some(valid),
                Err(reason) => return err(id, -32602, reason, None),
            },
            Some(_) => {
                return err(id, -32602, "invalid 'peer': expected string".into(), None);
            }
        };

        let peer = match (meta_peer, arg_peer) {
            (Some(mp), Some(ap)) if mp != ap => {
                return err(
                    id,
                    -32602,
                    format!(
                        "conflicting peer values: '_minos.peer' ('{mp}') != 'peer' ('{ap}')"
                    ),
                    None,
                );
            }
            (_, Some(ap)) => ap.to_string(),
            (Some(mp), None) => mp.to_string(),
            (None, None) => "local".to_string(),
        };

        if let Err(reason) = validate_peer_name(&peer) {
            return err(id, -32602, reason, None);
        }
        let confirmed = meta
            .and_then(|m| m.get("confirmed"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut rids: Vec<String> = args
            .get("rids")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();
        for key in ["path", "working_directory"] {
            match args.get(key) {
                None | Some(Value::Null) => {}
                Some(Value::String(s)) => {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() && !rids.iter().any(|r| r == trimmed) {
                        rids.push(trimmed.to_string());
                    }
                }
                Some(_) => {
                    return err(
                        id,
                        -32602,
                        format!("invalid '{key}': expected string"),
                        None,
                    );
                }
            }
        }

        let auth_req = AuthRequest {
            lease_id,
            domain: spec.domain,
            tool_name: spec.name.clone(),
            peer: peer.clone(),
            rids,
            consent_tier: consent_tier(spec, &args),
            confirmed,
        };

        match self.policy.authorize(&auth_req) {
            ScopeDecision::Allow => match provider.call(tool_name, &peer, &args) {
                Ok(payload) => ok(
                    id,
                    json!({
                        "content": [{
                            "type": "text",
                            "text": payload.to_string()
                        }],
                        "isError": false
                    }),
                ),
                Err(e) => ok(
                    id,
                    json!({
                        "content": [{
                            "type": "text",
                            "text": e.to_string()
                        }],
                        "isError": true
                    }),
                ),
            },
            ScopeDecision::RequireConsent {
                reason,
                requested_scope,
            } => err(
                id,
                -32001,
                reason,
                Some(json!({
                    "kind": "consent_required",
                    "requested_scope": requested_scope
                })),
            ),
            ScopeDecision::Deny { reason } => err(
                id,
                -32003,
                reason,
                Some(json!({ "kind": "capability_denied" })),
            ),
        }
    }

    /// Run a newline-delimited JSON-RPC loop over arbitrary reader/writer (e.g. stdio).
    pub fn serve_stdio<R: BufRead, W: Write>(&self, mut reader: R, mut writer: W) -> std::io::Result<()> {
        let mut line = String::new();
        loop {
            match read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                    let resp = err(Value::Null, -32600, e.to_string(), None);
                    let serialized = serde_json::to_string(&resp).expect("response serialization");
                    let _ = writeln!(writer, "{serialized}");
                    let _ = writer.flush();
                    return Err(e);
                }
                Err(e) => return Err(e),
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let resp = match serde_json::from_str::<JsonRpcRequest>(trimmed) {
                Ok(req) => self.handle_request(req),
                Err(e) => Some(err(Value::Null, -32700, format!("parse error: {e}"), None)),
            };
            if let Some(resp) = resp {
                let serialized = serde_json::to_string(&resp).expect("response serialization");
                writeln!(writer, "{serialized}")?;
                writer.flush()?;
            }
        }
        Ok(())
    }
}

/// Rewrite a single JSON-RPC line before forwarding it to `uxp-mcp-bridge --daemon`,
/// attaching `_minos.lease_id = default_lease_id` on `tools/call` when `default_lease_id`
/// is present so per-bubble stdio proxies inside `minos-sandbox` authenticate against the
/// live daemon `PolicyEngine`.
pub fn inject_default_lease_line(line: &str, default_lease_id: Option<&str>) -> String {
    let Some(lid) = default_lease_id.filter(|s| !s.is_empty()) else {
        return line.to_string();
    };
    let Ok(mut val) = serde_json::from_str::<Value>(line) else {
        return line.to_string();
    };
    if val.get("method").and_then(Value::as_str) != Some("tools/call") {
        return line.to_string();
    }
    let Some(obj) = val.as_object_mut() else {
        return line.to_string();
    };
    let params = obj.entry("params").or_insert_with(|| json!({}));
    if !params.is_object() {
        *params = json!({});
    }
    let args = params
        .as_object_mut()
        .expect("object")
        .entry("arguments")
        .or_insert_with(|| json!({}));
    if !args.is_object() {
        *args = json!({});
    }
    let minos = args
        .as_object_mut()
        .expect("object")
        .entry("_minos")
        .or_insert_with(|| json!({}));
    if !minos.is_object() {
        *minos = json!({});
    }
    let minos_obj = minos.as_object_mut().expect("object");
    if minos_obj
        .get("lease_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .is_none()
    {
        minos_obj.insert("lease_id".to_string(), Value::String(lid.to_string()));
    }
    serde_json::to_string(&val).unwrap_or_else(|_| line.to_string())
}

/// Forward newline-delimited MCP JSON-RPC requests from `stdin` to a connected daemon stream
/// `(sock_reader, sock_writer)` and stream responses back to `stdout`.
pub fn proxy_stdio_to_stream<R, W, SR, SW>(
    mut stdin: R,
    mut stdout: W,
    mut sock_reader: SR,
    mut sock_writer: SW,
    default_lease_id: Option<&str>,
) -> std::io::Result<()>
where
    R: BufRead,
    W: Write,
    SR: BufRead,
    SW: Write,
{
    let mut in_line = String::new();
    let mut sock_line = String::new();
    loop {
        match read_bounded_line(&mut stdin, &mut in_line, MAX_LINE_BYTES) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                let resp = err(Value::Null, -32600, e.to_string(), None);
                let serialized = serde_json::to_string(&resp).expect("response serialization");
                let _ = writeln!(stdout, "{serialized}");
                let _ = stdout.flush();
                return Err(e);
            }
            Err(e) => return Err(e),
        }
        let trimmed = in_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let is_notification = serde_json::from_str::<Value>(trimmed)
            .ok()
            .is_some_and(|v| v.get("id").is_none());
        let rewritten = inject_default_lease_line(trimmed, default_lease_id);
        writeln!(sock_writer, "{rewritten}")?;
        sock_writer.flush()?;

        if is_notification {
            continue;
        }
        let n = read_bounded_line(&mut sock_reader, &mut sock_line, MAX_LINE_BYTES)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "uxp-mcp-bridge daemon closed MCP connection",
            ));
        }
        let reply = sock_line.trim();
        if !reply.is_empty() {
            writeln!(stdout, "{reply}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

/// `engine.execute` drives a running app with the caller's own parameters, file paths included.
fn consent_tier(spec: &ToolSpec, args: &Value) -> ConsentTier {
    if spec.name.ends_with(".live_invoke")
        && args.get("method").and_then(Value::as_str) == Some("engine.execute")
    {
        ConsentTier::RequireConfirm
    } else {
        spec.consent_tier
    }
}

fn ok(id: Value, result: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: Some(result),
        error: None,
    }
}

fn err(id: Value, code: i64, message: String, data: Option<Value>) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message,
            data,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{CapabilityLease, ToolDomain, unix_now};
    use crate::providers::{
        craft::CraftProvider, fabric::FabricProvider, pim_comms::PimCommsProvider, sys::SysProvider,
    };
    use std::fs;

    fn test_server(uxp_root: &std::path::Path) -> (McpServer, Arc<PolicyEngine>) {
        let policy = Arc::new(PolicyEngine::new());
        policy.grant_lease(CapabilityLease {
            lease_id: "sess-1".into(),
            principal: "minos-launcher".into(),
            allowed_domains: vec![
                ToolDomain::Sys,
                ToolDomain::Fabric,
                ToolDomain::Pim,
                ToolDomain::Comms,
                ToolDomain::Craft,
            ],
            allowed_peers: vec!["local".into(), "builder".into(), "phone".into(), "watch".into()],
            allowed_tools: vec!["*".into()],
            rid_prefixes: vec!["ux://me/home/brand".into()],
            expires_at_unix: unix_now() + 3600,
            remaining_calls: None,
        });

        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(SysProvider::new(uxp_root)));
        registry.register(Arc::new(FabricProvider::new(uxp_root)));
        registry.register(Arc::new(PimCommsProvider::new(uxp_root)));
        registry.register(Arc::new(CraftProvider::default()));

        let server = McpServer::new(Arc::clone(&policy), Arc::new(registry), Some("sess-1".into()));
        (server, policy)
    }

    #[test]
    fn end_to_end_fabric_monitor_sys_control_and_comms_consent() {
        let tmp = std::env::temp_dir().join(format!("minos-uxp-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("dev/watch/sys")).unwrap();
        fs::write(tmp.join("dev/watch/sys/battery.json"), r#"{"level":87}"#).unwrap();
        fs::create_dir_all(tmp.join("dev/builder/ipc/proc")).unwrap();
        fs::write(tmp.join("dev/builder/ipc/proc/nix-build-42.json"), r#"{"id":"nix-build-42","state":"running (74%)"}"#).unwrap();

        let (server, _policy) = test_server(&tmp);

        // 1. tools/list returns all 5 domains' tools
        let list_resp = server
            .handle_request(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "tools/list".into(),
                params: json!({}),
            })
            .unwrap();
        let tools = list_resp.result.unwrap()["tools"].as_array().unwrap().len();
        assert!(tools >= 14);

        // 2. Cross-device monitoring: check @builder jobs
        let proc_resp = server
            .handle_request(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(2)),
                method: "tools/call".into(),
                params: json!({
                    "name": "fabric.proc.list",
                    "arguments": { "_minos": { "peer": "builder" } }
                }),
            })
            .unwrap();
        let text = proc_resp.result.unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(text.contains("nix-build-42"));
        assert!(text.contains("running (74%)"));

        // 3. Local/remote media control writes /uxp/dev/local/ipc/media/ctl
        let media_resp = server
            .handle_request(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(3)),
                method: "tools/call".into(),
                params: json!({
                    "name": "sys.media.ctl",
                    "arguments": { "command": "pause" }
                }),
            })
            .unwrap();
        assert_eq!(media_resp.result.unwrap()["isError"], json!(false));
        assert_eq!(
            fs::read_to_string(tmp.join("dev/local/ipc/media/ctl")).unwrap(),
            "pause\n"
        );

        // 4. Outbound phone call via @phone requires explicit confirmation first
        let call_unconfirmed = server
            .handle_request(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(4)),
                method: "tools/call".into(),
                params: json!({
                    "name": "comms.telephony.dial",
                    "arguments": {
                        "target": "Mom",
                        "_minos": { "peer": "phone" }
                    }
                }),
            })
            .unwrap();
        assert_eq!(call_unconfirmed.error.unwrap().code, -32001);

        // 5. Once confirmed, places the call via /uxp/dev/phone/ipc/telephony/dial
        let call_confirmed = server
            .handle_request(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(5)),
                method: "tools/call".into(),
                params: json!({
                    "name": "comms.telephony.dial",
                    "arguments": {
                        "target": "Mom",
                        "_minos": { "peer": "phone", "confirmed": true }
                    }
                }),
            })
            .unwrap();
        assert_eq!(call_confirmed.result.unwrap()["isError"], json!(false));
        assert_eq!(
            fs::read_to_string(tmp.join("dev/phone/ipc/telephony/dial")).unwrap(),
            "Mom\n"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn validate_peer_name_rejects_traversal_and_unsafe_chars() {
        assert_eq!(validate_peer_name("local"), Ok("local"));
        assert_eq!(validate_peer_name("builder-1.uxp_0"), Ok("builder-1.uxp_0"));

        for bad in [
            "",
            ".",
            "..",
            "../../tmp",
            "a/b",
            "a\\b",
            "a\0b",
            "a b",
            "peer;id",
        ] {
            assert!(validate_peer_name(bad).is_err(), "expected '{bad}' to be rejected");
        }
        let too_long = "a".repeat(65);
        assert!(validate_peer_name(&too_long).is_err());
        let max_ok = "a".repeat(64);
        assert_eq!(validate_peer_name(&max_ok), Ok(max_ok.as_str()));
    }

    #[test]
    fn args_peer_cannot_bypass_local_only_lease_or_traverse() {
        let tmp = std::env::temp_dir().join(format!("minos-peer-scope-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("dev/local/ipc/proc")).unwrap();
        fs::create_dir_all(tmp.join("dev/builder/ipc/proc")).unwrap();
        fs::write(tmp.join("dev/builder/ipc/proc/secret-job.json"), r#"{"id":"secret-job"}"#).unwrap();

        let (server, policy) = test_server(&tmp);
        policy.grant_lease(CapabilityLease {
            lease_id: "local-only".into(),
            principal: "untrusted-agent".into(),
            allowed_domains: vec![ToolDomain::Fabric],
            allowed_peers: vec!["local".into()],
            allowed_tools: vec!["fabric.*".into()],
            rid_prefixes: vec![],
            expires_at_unix: unix_now() + 3600,
            remaining_calls: None,
        });
        policy.grant_lease(CapabilityLease {
            lease_id: "wildcard".into(),
            principal: "admin-agent".into(),
            allowed_domains: vec![ToolDomain::Fabric],
            allowed_peers: vec!["*".into()],
            allowed_tools: vec!["fabric.*".into()],
            rid_prefixes: vec![],
            expires_at_unix: unix_now() + 3600,
            remaining_calls: None,
        });

        // 1. Conflicting args["peer"] vs _minos.peer must be rejected immediately
        let conflict = server
            .handle_request(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(10)),
                method: "tools/call".into(),
                params: json!({
                    "name": "fabric.proc.list",
                    "arguments": {
                        "peer": "builder",
                        "_minos": { "lease_id": "local-only", "peer": "local" }
                    }
                }),
            })
            .unwrap();
        assert!(conflict.error.is_some());
        assert!(conflict.result.is_none());

        // 2. args["peer"] alone without _minos.peer must still be gated by PolicyEngine
        let unleased_peer = server
            .handle_request(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(11)),
                method: "tools/call".into(),
                params: json!({
                    "name": "fabric.proc.list",
                    "arguments": {
                        "peer": "builder",
                        "_minos": { "lease_id": "local-only" }
                    }
                }),
            })
            .unwrap();
        assert_eq!(unleased_peer.error.unwrap().code, -32001);

        // 3. Path traversal in peer is rejected even under wildcard lease
        for bad_peer in ["../../tmp", "a/b"] {
            let resp_meta = server
                .handle_request(JsonRpcRequest {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(12)),
                    method: "tools/call".into(),
                    params: json!({
                        "name": "fabric.proc.list",
                        "arguments": {
                            "_minos": { "lease_id": "wildcard", "peer": bad_peer }
                        }
                    }),
                })
                .unwrap();
            assert_eq!(resp_meta.error.unwrap().code, -32602);

            let resp_arg = server
                .handle_request(JsonRpcRequest {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(13)),
                    method: "tools/call".into(),
                    params: json!({
                        "name": "fabric.proc.list",
                        "arguments": {
                            "peer": bad_peer,
                            "_minos": { "lease_id": "wildcard" }
                        }
                    }),
                })
                .unwrap();
            assert_eq!(resp_arg.error.unwrap().code, -32602);
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn serve_stdio_rejects_oversized_line() {
        let tmp = std::env::temp_dir().join(format!("minos-line-cap-test-{}", std::process::id()));
        let (server, _) = test_server(&tmp);
        let oversized = format!("{}\n", "x".repeat(MAX_LINE_BYTES + 64));
        let mut out = Vec::new();
        let res = server.serve_stdio(std::io::Cursor::new(oversized.as_bytes()), &mut out);
        assert!(res.is_err());
        assert_eq!(res.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn args_path_and_working_directory_are_gated_by_lease_rid_prefixes() {
        let tmp = std::env::temp_dir().join(format!("minos-path-scope-test-{}", std::process::id()));
        let policy = Arc::new(PolicyEngine::new());
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(crate::providers::cosmic::CosmicProvider::new(&tmp)));
        let server = McpServer::new(Arc::clone(&policy), Arc::new(registry), None);
        policy.grant_lease(CapabilityLease {
            lease_id: "scoped-cosmic".into(),
            principal: "bubble-agent".into(),
            allowed_domains: vec![ToolDomain::Cosmic],
            allowed_peers: vec!["local".into()],
            allowed_tools: vec!["cosmic.*".into()],
            rid_prefixes: vec!["ux://me/home/minos/work".into()],
            expires_at_unix: unix_now() + 3600,
            remaining_calls: None,
        });

        for (tool, field, bad_val) in [
            ("cosmic.files.open", "path", "/home/alice/.ssh"),
            ("cosmic.edit.open", "path", "ux://me/home/minos/personal/notes.md"),
            ("cosmic.term.open", "working_directory", "/etc"),
        ] {
            let mut arguments = serde_json::Map::new();
            arguments.insert(field.to_string(), Value::String(bad_val.to_string()));
            arguments.insert("_minos".to_string(), json!({ "lease_id": "scoped-cosmic" }));
            let resp = server
                .handle_request(JsonRpcRequest {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(42)),
                    method: "tools/call".into(),
                    params: json!({
                        "name": tool,
                        "arguments": Value::Object(arguments),
                    }),
                })
                .unwrap();
            assert_eq!(
                resp.error.unwrap().code,
                -32001,
                "{tool} with {field}={bad_val} must require consent outside lease RID prefix"
            );
        }

        // Traversal via `path` is denied outright (-32003).
        let trav = server
            .handle_request(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(43)),
                method: "tools/call".into(),
                params: json!({
                    "name": "cosmic.edit.open",
                    "arguments": {
                        "path": "ux://me/home/minos/work/../../secret",
                        "_minos": { "lease_id": "scoped-cosmic" }
                    }
                }),
            })
            .unwrap();
        assert_eq!(trav.error.unwrap().code, -32003);

        // `inject_default_lease_line` attaches `MINOS_LEASE_ID` on `tools/call` when absent.
        let raw_call = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"cosmic.files.open","arguments":{"path":"/etc"}}}"#;
        let injected = inject_default_lease_line(raw_call, Some("scoped-cosmic"));
        let parsed: Value = serde_json::from_str(&injected).unwrap();
        assert_eq!(
            parsed["params"]["arguments"]["_minos"]["lease_id"],
            json!("scoped-cosmic")
        );
    }
}

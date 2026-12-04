//! Standard MCP (Model Context Protocol) JSON-RPC 2.0 server over stdio.
//!
//! Agent-agnostic: any MCP client (Claude, Gemini, Ollama agent, `minos-launcher`,
//! or a remote agent on `@builder`) can connect over stdio. Tool calls are gated
//! through `PolicyEngine` using either per-call `_minos` metadata or a default
//! session `lease_id` (e.g. from `MINOS_LEASE_ID`).

use crate::policy::{AuthRequest, PolicyEngine, ScopeDecision};
use crate::providers::ProviderRegistry;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::sync::Arc;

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
        let peer = meta
            .and_then(|m| m.get("peer"))
            .and_then(Value::as_str)
            .unwrap_or("local")
            .to_string();
        let confirmed = meta
            .and_then(|m| m.get("confirmed"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let rids: Vec<String> = args
            .get("rids")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let auth_req = AuthRequest {
            lease_id,
            domain: spec.domain,
            tool_name: spec.name.clone(),
            peer: peer.clone(),
            rids,
            consent_tier: spec.consent_tier,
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
    pub fn serve_stdio<R: BufRead, W: Write>(&self, reader: R, mut writer: W) -> std::io::Result<()> {
        for line in reader.lines() {
            let line = line?;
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
        fs::write(tmp.join("dev/watch/sys/battery"), "87%\n").unwrap();
        fs::create_dir_all(tmp.join("dev/builder/ipc/proc")).unwrap();
        fs::write(tmp.join("dev/builder/ipc/proc/nix-build-42"), "running (74%)\n").unwrap();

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
}

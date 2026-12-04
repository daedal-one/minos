//! End-to-end agent execution loop connecting `LlmClient` to `uxp-mcp-bridge`.
//!
//! For each user intent:
//!   1. Fetches the live tool catalog from `uxp-mcp-bridge` (`tools/list`).
//!   2. Calls the configured LLM provider (`Gemini`, `Claude`, `OpenAI / Compatible`).
//!   3. For any tool call returned by the LLM:
//!      - Mints a narrow, short-lived `CapabilityLease` via `uxp-mcp-bridge`'s control socket.
//!      - Invokes `tools/call` over MCP stdio.
//!      - If `uxp-mcp-bridge` returns `-32001` (`consent_required`), pauses and returns
//!        `AgentStep::NeedsConsent` so the UI (or voice) can confirm before retrying.

use crate::intent::{IntentDomain, ParsedIntent};
use crate::llm::{AgentConfig, LlmClient, LlmReply, ToolCall, ToolDefinition};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use uxp_mcp_bridge::control::{ControlClient, ControlRequest, ControlTransport};
use uxp_mcp_bridge::policy::{CapabilityLease, ToolDomain, unix_now};

#[derive(Debug, Clone)]
pub enum AgentOutcome {
    Answered(String),
    ExecutedTool {
        tool: String,
        peer: String,
        result: String,
    },
    NeedsConsent {
        tool: String,
        peer: String,
        reason: String,
        requested_scope: String,
        call: ToolCall,
    },
}

const SYSTEM_PROMPT: &str = "\
You are MinOS, a calm, capability-scoped personal OS assistant running on a UXP cross-device fabric. \
Use the provided MCP tools for local/remote device controls (sys.*), cross-device monitoring (fabric.*), \
calendar/timers/calls/messages (pim.*, comms.*), and native ArtCraft apps (craft.*). \
For general knowledge questions, answer concisely without calling tools.";

pub async fn run_intent(
    config: &AgentConfig,
    intent: &ParsedIntent,
    confirmed: bool,
    control_sock: &Path,
) -> Result<AgentOutcome, String> {
    let client = LlmClient::new(config.clone());

    // General Q&A runs with zero UXP capabilities minted.
    if intent.domain == IntentDomain::General {
        return match client
            .complete(SYSTEM_PROMPT, &intent.clean_text, &[])
            .await
            .map_err(|e| e.to_string())?
        {
            LlmReply::Text(t) => Ok(AgentOutcome::Answered(t)),
            LlmReply::ToolCalls { assistant_text, .. } => Ok(AgentOutcome::Answered(
                assistant_text.unwrap_or_else(|| "Done.".into()),
            )),
        };
    }

    let tools = fetch_mcp_tools()?;
    let prompt = format!(
        "Target peer: {}\nPinned app: {:?}\nScoped RIDs: {:?}\nRequest: {}",
        intent.target_peer, intent.pinned_app, intent.rids, intent.clean_text
    );

    let reply = client
        .complete(SYSTEM_PROMPT, &prompt, &tools)
        .await
        .map_err(|e| e.to_string())?;

    match reply {
        LlmReply::Text(t) => Ok(AgentOutcome::Answered(t)),
        LlmReply::ToolCalls { calls, .. } => {
            let Some(call) = calls.into_iter().next() else {
                return Ok(AgentOutcome::Answered("No action taken.".into()));
            };
            execute_tool_call(intent, &call, confirmed, control_sock)
        }
    }
}

pub fn execute_tool_call(
    intent: &ParsedIntent,
    call: &ToolCall,
    confirmed: bool,
    control_sock: &Path,
) -> Result<AgentOutcome, String> {
    let lease_id = format!("intent-{}", unix_now());
    let domain = map_tool_domain(&call.name);

    // Mint a narrow 5-minute capability lease on the running uxp-mcp-bridge if its control socket is up.
    if control_sock.exists() {
        let ctrl = ControlClient::new(control_sock);
        let lease = CapabilityLease {
            lease_id: lease_id.clone(),
            principal: "minos-launcher".into(),
            allowed_domains: vec![domain],
            allowed_peers: vec![intent.target_peer.clone()],
            allowed_tools: vec![call.name.clone()],
            rid_prefixes: if intent.rids.is_empty() {
                vec!["ux://me/home".into()]
            } else {
                intent.rids.clone()
            },
            expires_at_unix: unix_now() + 300,
            remaining_calls: Some(2),
        };
        let _ = ctrl.send(&ControlRequest::GrantLease { lease });
    }

    let mut args = call.arguments.clone();
    if let Some(obj) = args.as_object_mut() {
        obj.insert(
            "_minos".into(),
            json!({
                "lease_id": lease_id,
                "peer": intent.target_peer,
                "confirmed": confirmed
            }),
        );
    }

    let resp = call_mcp_stdio(
        &lease_id,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": call.name,
                "arguments": args
            }
        }),
    )?;

    if let Some(err) = resp.get("error") {
        let code = err["code"].as_i64().unwrap_or_default();
        let message = err["message"].as_str().unwrap_or("unknown error").to_string();
        if code == -32001 {
            let scope = err["data"]["requested_scope"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            return Ok(AgentOutcome::NeedsConsent {
                tool: call.name.clone(),
                peer: intent.target_peer.clone(),
                reason: message,
                requested_scope: scope,
                call: call.clone(),
            });
        }
        return Err(format!("MCP error ({code}): {message}"));
    }

    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("{}")
        .to_string();
    Ok(AgentOutcome::ExecutedTool {
        tool: call.name.clone(),
        peer: intent.target_peer.clone(),
        result: text,
    })
}

fn fetch_mcp_tools() -> Result<Vec<ToolDefinition>, String> {
    let resp = call_mcp_stdio(
        "dev-session",
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {}
        }),
    )?;
    let arr = resp["result"]["tools"]
        .as_array()
        .ok_or_else(|| "uxp-mcp-bridge returned no tools".to_string())?;
    Ok(arr
        .iter()
        .map(|t| ToolDefinition {
            name: t["name"].as_str().unwrap_or_default().into(),
            description: t["description"].as_str().unwrap_or_default().into(),
            input_schema: t.get("inputSchema").cloned().unwrap_or_else(|| json!({})),
        })
        .collect())
}

fn call_mcp_stdio(lease_id: &str, request: Value) -> Result<Value, String> {
    let mut child = Command::new("uxp-mcp-bridge")
        .env("MINOS_DEV_LEASE", "1")
        .env("MINOS_LEASE_ID", lease_id)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn uxp-mcp-bridge: {e}"))?;

    {
        let mut stdin = child.stdin.take().ok_or("missing bridge stdin")?;
        writeln!(stdin, "{request}").map_err(|e| e.to_string())?;
    }

    let stdout = child.stdout.take().ok_or("missing bridge stdout")?;
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    let _ = child.wait();
    serde_json::from_str(line.trim()).map_err(|e| format!("invalid MCP JSON: {e}"))
}

fn map_tool_domain(tool_name: &str) -> ToolDomain {
    if tool_name.starts_with("sys.") {
        ToolDomain::Sys
    } else if tool_name.starts_with("fabric.") {
        ToolDomain::Fabric
    } else if tool_name.starts_with("pim.") {
        ToolDomain::Pim
    } else if tool_name.starts_with("comms.") {
        ToolDomain::Comms
    } else {
        ToolDomain::Craft
    }
}

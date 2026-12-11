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
use std::os::unix::net::UnixStream;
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

const SYSTEM_PROMPT_WITH_TOOLS: &str = "\
You are MinOS, a calm, helpful personal assistant built into the user's desktop. \
You can adjust device settings (brightness, volume, Do Not Disturb, light/dark mode, screenshots), \
open apps and files, control media playback, check the user's other connected devices and background tasks, \
help with calendar events, timers, calls, and messages, and work with open apps like PhotoCraft, VectorCraft, WordCraft, and PDFCraft. \
Use the available tools when an action or live information is needed, and answer general questions directly without calling tools. \
Speak naturally in plain text — never use Markdown formatting (**bold**, backticks, headings) because your replies are shown as plain text. \
Never mention internal tool names, namespaces, protocols, or technical mechanisms (such as UXP, MCP, CLI, peers, or sys.*/cosmic.*/craft.*) unless the user explicitly asks how things work under the hood.";

const SYSTEM_PROMPT_QA: &str = "\
You are MinOS, a calm, helpful personal assistant built into the user's desktop. \
Answer concisely and naturally in plain text — never use Markdown formatting (**bold**, backticks, headings), \
and avoid technical jargon unless the user explicitly asks for it. Do not attempt to invoke any tools.";

pub async fn run_intent(
    config: &AgentConfig,
    intent: &ParsedIntent,
    confirmed: bool,
    control_sock: &Path,
) -> Result<AgentOutcome, String> {
    run_intent_with_history(config, intent, None, confirmed, control_sock).await
}

pub async fn run_intent_with_history(
    config: &AgentConfig,
    intent: &ParsedIntent,
    history_context: Option<&str>,
    confirmed: bool,
    control_sock: &Path,
) -> Result<AgentOutcome, String> {
    let client = LlmClient::new(config.clone());

    // Fetch live MCP tool declarations (read-only; mints zero capabilities unless a tool is called).
    // For General queries, gracefully fall back to pure Q&A if uxp-mcp-bridge isn't reachable.
    let tools = match fetch_mcp_tools(control_sock) {
        Ok(t) => t,
        Err(_) if intent.domain == IntentDomain::General => Vec::new(),
        Err(e) => return Err(e),
    };

    let base_prompt = if tools.is_empty() || intent.domain == IntentDomain::General {
        intent.clean_text.clone()
    } else {
        format!(
            "Target peer: {}\nPinned app: {:?}\nScoped RIDs: {:?}\nRequest: {}",
            intent.target_peer, intent.pinned_app, intent.rids, intent.clean_text
        )
    };
    let prompt = match history_context {
        Some(ctx) if !ctx.trim().is_empty() => format!("{ctx}\nCurrent request: {base_prompt}"),
        _ => base_prompt,
    };
    let system_prompt = if tools.is_empty() {
        SYSTEM_PROMPT_QA
    } else {
        SYSTEM_PROMPT_WITH_TOOLS
    };

    let reply = client
        .complete(system_prompt, &prompt, &tools)
        .await
        .map_err(|e| e.to_string())?;

    match reply {
        LlmReply::Text(t) => {
            let trimmed = t.trim();
            if trimmed.is_empty() {
                Err("The assistant returned an empty response.".into())
            } else {
                Ok(AgentOutcome::Answered(trimmed.to_string()))
            }
        }
        LlmReply::ToolCalls {
            assistant_text,
            calls,
        } => {
            if tools.is_empty() {
                return match assistant_text.filter(|s| !s.trim().is_empty()) {
                    Some(t) => Ok(AgentOutcome::Answered(t)),
                    None => Err("No tools available to complete this request.".into()),
                };
            }
            let Some(call) = calls.into_iter().next() else {
                return match assistant_text.filter(|s| !s.trim().is_empty()) {
                    Some(t) => Ok(AgentOutcome::Answered(t)),
                    None => Ok(AgentOutcome::Answered("No action taken.".into())),
                };
            };
            let outcome = execute_tool_call(intent, &call, confirmed, control_sock)?;
            maybe_summarize(&client, &intent.clean_text, outcome).await
        }
    }
}

/// Re-run a previously consent-gated tool call after the user confirms, then summarize the result.
pub async fn confirm_tool_call(
    config: &AgentConfig,
    intent: &ParsedIntent,
    call: &ToolCall,
    control_sock: &Path,
) -> Result<AgentOutcome, String> {
    let client = LlmClient::new(config.clone());
    let outcome = execute_tool_call(intent, call, true, control_sock)?;
    maybe_summarize(&client, &intent.clean_text, outcome).await
}

async fn maybe_summarize(
    client: &LlmClient,
    user_query: &str,
    outcome: AgentOutcome,
) -> Result<AgentOutcome, String> {
    match outcome {
        AgentOutcome::ExecutedTool { tool, peer, result } => {
            let prompt = format!(
                "The user asked: {user_query}\n\
                 Tool `{tool}` on `@{peer}` returned:\n{result}\n\n\
                 Summarize the result concisely for the user in plain text."
            );
            match client.complete(SYSTEM_PROMPT_QA, &prompt, &[]).await {
                Ok(LlmReply::Text(t)) if !t.trim().is_empty() => {
                    Ok(AgentOutcome::Answered(t.trim().to_string()))
                }
                _ => Ok(AgentOutcome::ExecutedTool { tool, peer, result }),
            }
        }
        other => Ok(other),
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

    let resp = call_mcp(
        control_sock,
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
    if resp["result"]["isError"].as_bool() == Some(true) {
        return Err(format!("{} (@{}): {text}", call.name, intent.target_peer));
    }
    Ok(AgentOutcome::ExecutedTool {
        tool: call.name.clone(),
        peer: intent.target_peer.clone(),
        result: text,
    })
}

fn fetch_mcp_tools(control_sock: &Path) -> Result<Vec<ToolDefinition>, String> {
    let resp = call_mcp(
        control_sock,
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

/// Prefer the running `uxp-mcp-bridge --daemon` MCP socket so leases & panic-revoke are enforced
/// by the shared daemon; fall back to spawning a one-shot stdio bridge in dev/CLI environments.
fn call_mcp(control_sock: &Path, lease_id: &str, request: Value) -> Result<Value, String> {
    let mcp_sock = control_sock.with_extension("mcp.sock");
    if mcp_sock.exists() {
        if let Ok(mut stream) = UnixStream::connect(&mcp_sock) {
            writeln!(stream, "{request}").map_err(|e| e.to_string())?;
            stream.flush().map_err(|e| e.to_string())?;
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).map_err(|e| e.to_string())?;
            return serde_json::from_str(line.trim())
                .map_err(|e| format!("invalid MCP JSON from daemon: {e}"));
        }
    }
    call_mcp_stdio(lease_id, request)
}

fn call_mcp_stdio(lease_id: &str, request: Value) -> Result<Value, String> {
    let mut child = Command::new("uxp-mcp-bridge")
        .env("MINOS_NO_CONTROL_SOCK", "1")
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
    } else if tool_name.starts_with("cosmic.") {
        ToolDomain::Cosmic
    } else {
        ToolDomain::Craft
    }
}

//! Multi-harness CLI adapters (`claude-code`, `codex`, `gemini`, `dsh`, `opencode`, `mock`),
//! real-time JSONL stream parsers, deterministic offline `MockAdapter`, and `HarnessRegistry`.

use crate::credentials;
use crate::governor::{FocusGovernor, ModelTier};
use crate::trace::{TraceEventKind, TraceEventPatch, TraceStore, unix_now_ms};
use minos_sandbox::{Sandbox, SandboxError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::str::FromStr;
use std::sync::Arc;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Errors returned during harness turn execution.
#[derive(Debug, Error)]
pub enum HarnessError {
    #[error("bubble '{bubble_id}' is suspended (0% Focus) and cannot execute turns")]
    BubbleSuspended { bubble_id: String },

    #[error("I/O error running harness '{harness}': {source}")]
    Io {
        harness: HarnessKind,
        #[source]
        source: io::Error,
    },

    #[error("harness '{harness}' exited with status {code:?}: {stderr}")]
    ProcessFailed {
        harness: HarnessKind,
        code: Option<i32>,
        stderr: String,
    },

    #[error("harness '{harness}' not started: {reason}")]
    Sandbox {
        harness: HarnessKind,
        reason: String,
    },
}

/// Supported execution harnesses in MinOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HarnessKind {
    #[serde(rename = "claude-code", alias = "claude", alias = "claude_code")]
    ClaudeCode,
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "gemini")]
    Gemini,
    #[serde(rename = "dsh", alias = "deepseek-harness")]
    Dsh,
    #[serde(rename = "opencode", alias = "open-code", alias = "open_code")]
    OpenCode,
    #[serde(rename = "mock")]
    Mock,
}

impl HarnessKind {
    pub const ALL: &'static [HarnessKind] = &[
        Self::ClaudeCode,
        Self::Codex,
        Self::Gemini,
        Self::Dsh,
        Self::OpenCode,
        Self::Mock,
    ];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::Dsh => "dsh",
            Self::OpenCode => "opencode",
            Self::Mock => "mock",
        }
    }

    pub const fn default_binary(&self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::Dsh => "dsh",
            Self::OpenCode => "opencode",
            Self::Mock => "mock",
        }
    }

    pub const fn is_external(&self) -> bool {
        !matches!(self, Self::Mock)
    }

    /// Build the exact headless streaming `tokio::process::Command` for this harness CLI.
    pub fn build_command(&self, req: &HarnessRequest) -> Command {
        let program: PathBuf = req
            .binary_override
            .clone()
            .unwrap_or_else(|| PathBuf::from(self.default_binary()));
        let mut cmd = Command::new(program);

        let resolved_model = req
            .model_override
            .as_deref()
            .or_else(|| req.model_tier.default_model_for(*self));

        match self {
            Self::ClaudeCode => {
                cmd.arg("-p")
                    .arg(&req.prompt)
                    .arg("--verbose")
                    .arg("--output-format")
                    .arg("stream-json");
                if let Some(model) = resolved_model {
                    cmd.arg("--model").arg(model);
                }
                if let Some(mcp_cfg) = req.mcp_config_path.as_ref() {
                    cmd.arg("--mcp-config")
                        .arg(mcp_cfg)
                        .arg("--strict-mcp-config");
                }
                if let Some(resume_id) = req.resume_session_id.as_deref() {
                    cmd.arg("--resume").arg(resume_id);
                }
                if let Some(sys) = req.system_prompt.as_deref() {
                    cmd.arg("--append-system-prompt").arg(sys);
                }
            }
            Self::Codex => {
                cmd.arg("exec")
                    .arg("--json")
                    .arg("--skip-git-repo-check");
                if let Some(model) = resolved_model {
                    cmd.arg("-m").arg(model);
                }
                if let Some(cwd) = req.cwd.as_ref() {
                    cmd.arg("-C").arg(cwd);
                }
                if let Some(mcp_cfg) = req.mcp_config_path.as_ref() {
                    cmd.arg("-c")
                        .arg(format!("mcp_config_path={:?}", mcp_cfg.to_string_lossy()));
                }
                cmd.arg(&req.prompt);
            }
            Self::Gemini => {
                cmd.arg("-p")
                    .arg(&req.prompt)
                    .arg("--output-format")
                    .arg("stream-json");
                if let Some(model) = resolved_model {
                    cmd.arg("-m").arg(model);
                }
                if let Some(resume_id) = req.resume_session_id.as_deref() {
                    cmd.arg("--resume").arg(resume_id);
                }
            }
            Self::Dsh => {
                cmd.arg("run").arg("--json");
                if let Some(model) = resolved_model {
                    cmd.arg("--model").arg(model);
                }
                if let Some(mcp_cfg) = req.mcp_config_path.as_ref() {
                    cmd.arg("--mcp-config")
                        .arg(mcp_cfg)
                        .arg("--strict-mcp-config");
                }
                if let Some(resume_id) = req.resume_session_id.as_deref() {
                    cmd.arg("--session").arg(resume_id);
                }
                if let Some(sys) = req.system_prompt.as_deref() {
                    cmd.arg("--system").arg(sys);
                }
                cmd.arg("--prompt").arg(&req.prompt);
            }
            Self::OpenCode => {
                cmd.arg("run").arg("--format").arg("json");
                if let Some(model) = resolved_model {
                    cmd.arg("-m").arg(model);
                }
                if let Some(resume_id) = req.resume_session_id.as_deref() {
                    cmd.arg("--session").arg(resume_id);
                }
                cmd.arg(&req.prompt);
            }
            Self::Mock => {
                cmd.arg("--mock-bubble")
                    .arg(&req.bubble_id)
                    .arg("--prompt")
                    .arg(&req.prompt);
            }
        }

        if let Some(cwd) = req.cwd.as_ref() {
            cmd.current_dir(cwd);
        }

        cmd.env("MINOS_BUBBLE_ID", &req.bubble_id)
            .env("MINOS_SESSION_ID", &req.session_id)
            .env("MINOS_HARNESS", self.as_str())
            .env("MINOS_MODEL_TIER", req.model_tier.as_str())
            .env("MINOS_FOCUS_PCT", req.focus_pct.to_string());

        if let Some(lid) = req.lease_id.as_deref() {
            cmd.env("MINOS_LEASE_ID", lid);
        }
        if let Some(mcp_cfg) = req.mcp_config_path.as_ref() {
            cmd.env("MINOS_MCP_CONFIG", mcp_cfg);
        }
        // Never pass an inherited credential on; a bubble's own token arrives in `extra_env`.
        cmd.env_remove("MINOS_AGENT_TOKEN");
        for (k, v) in &req.extra_env {
            cmd.env(k, v);
        }

        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        cmd
    }
}

impl fmt::Display for HarnessKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HarnessKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "claude-code" | "claude_code" | "claude" => Ok(Self::ClaudeCode),
            "codex" | "openai-codex" => Ok(Self::Codex),
            "gemini" | "gemini-cli" => Ok(Self::Gemini),
            "dsh" | "deepseek" | "deepseek-harness" => Ok(Self::Dsh),
            "opencode" | "open-code" | "open_code" => Ok(Self::OpenCode),
            "mock" => Ok(Self::Mock),
            other => Err(format!("unknown harness kind '{other}'")),
        }
    }
}

fn default_focus_pct() -> u8 {
    50
}

/// Turn execution input dispatched to a harness adapter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessRequest {
    pub bubble_id: String,
    pub session_id: String,
    pub prompt: String,
    pub harness: HarnessKind,
    pub model_tier: ModelTier,
    #[serde(default = "default_focus_pct")]
    pub focus_pct: u8,
    #[serde(default)]
    pub model_override: Option<String>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub mcp_config_path: Option<PathBuf>,
    #[serde(default)]
    pub lease_id: Option<String>,
    #[serde(default)]
    pub resume_session_id: Option<String>,
    #[serde(default)]
    pub binary_override: Option<PathBuf>,
    #[serde(default)]
    pub extra_env: BTreeMap<String, String>,
    /// Private `$HOME` for this bubble's harness. Required: a sandboxed harness has no other.
    #[serde(default)]
    pub state_dir: Option<PathBuf>,
    /// Host path of the `minosd` socket that accepts agent tokens only.
    #[serde(default)]
    pub agent_socket: Option<PathBuf>,
}

impl HarnessRequest {
    pub fn new(
        bubble_id: impl Into<String>,
        session_id: impl Into<String>,
        harness: HarnessKind,
        prompt: impl Into<String>,
    ) -> Self {
        let focus_pct = default_focus_pct();
        Self {
            bubble_id: bubble_id.into(),
            session_id: session_id.into(),
            prompt: prompt.into(),
            harness,
            model_tier: FocusGovernor::tier_for_focus(focus_pct),
            focus_pct,
            model_override: None,
            system_prompt: None,
            cwd: None,
            mcp_config_path: None,
            lease_id: None,
            resume_session_id: None,
            binary_override: None,
            extra_env: BTreeMap::new(),
            state_dir: None,
            agent_socket: None,
        }
    }

    pub fn with_focus_pct(mut self, focus_pct: u8) -> Self {
        let clamped = focus_pct.min(100);
        self.focus_pct = clamped;
        self.model_tier = FocusGovernor::tier_for_focus(clamped);
        self
    }

    pub fn with_model_tier(mut self, tier: ModelTier) -> Self {
        self.model_tier = tier;
        self
    }

    pub fn with_model_override(mut self, model: impl Into<String>) -> Self {
        self.model_override = Some(model.into());
        self
    }

    pub fn with_system_prompt(mut self, system_prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(system_prompt.into());
        self
    }

    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn with_mcp_config(mut self, path: impl Into<PathBuf>) -> Self {
        self.mcp_config_path = Some(path.into());
        self
    }

    pub fn with_lease_id(mut self, lease_id: impl Into<String>) -> Self {
        self.lease_id = Some(lease_id.into());
        self
    }

    pub fn with_binary_override(mut self, binary: impl Into<PathBuf>) -> Self {
        self.binary_override = Some(binary.into());
        self
    }
}

/// Structured UI / GenUI / Guarded-Adaptation / Approval hint produced during a turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "directive", rename_all = "snake_case")]
pub enum HarnessUiDirective {
    /// Focus or populate one of MinOS's standard lenses (`"emails"`, `"chart"`, `"pdf"`, `"todo"`).
    SelectLens {
        lens: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default)]
        data: Value,
    },
    /// Mount a synthesized origin-isolated SEP-1865 MCP App (`text/html;profile=mcp-app`).
    RenderMcpApp {
        title: String,
        html: String,
        #[serde(default)]
        tool_input: Value,
        #[serde(default)]
        csp_connect_domains: Vec<String>,
        #[serde(default)]
        csp_resource_domains: Vec<String>,
    },
    /// Propose a guarded `UiProfile` adaptation patch (`minos.adapt_ui` / `minosd.ui.adapt`).
    AdaptUi {
        reason: String,
        patch: Value,
    },
    /// Surface a non-bypassable Trusted Approval Gate card before executing a gated action.
    RequestApproval {
        tool_name: String,
        requested_scope: String,
        reason: String,
        #[serde(default)]
        arguments: Value,
    },
}

/// Completed turn summary returned by `HarnessAdapter` / `HarnessRegistry`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HarnessTurnResult {
    pub bubble_id: String,
    pub session_id: String,
    pub harness_requested: HarnessKind,
    pub harness_executed: HarnessKind,
    pub used_fallback: bool,
    pub model_tier: ModelTier,
    pub assistant_text: String,
    pub ui_directives: Vec<HarnessUiDirective>,
    pub duration_ms: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub event_count: usize,
}

/// Object-safe execution interface implemented by `ExternalCliAdapter` and `MockAdapter`.
pub trait HarnessAdapter: Send + Sync {
    fn kind(&self) -> HarnessKind;

    fn is_available(&self) -> bool;

    fn execute_turn<'a>(
        &'a self,
        req: &'a HarnessRequest,
        trace: &'a TraceStore,
    ) -> BoxFuture<'a, Result<HarnessTurnResult, HarnessError>>;
}

// ============================================================================
// Stream-JSON Line Parsers (`claude`, `codex`, `gemini`, `dsh`, `opencode`)
// ============================================================================

/// Unified line parser translating a single JSON stdout line from `kind` into `TraceEventPatch`es.
pub fn parse_stream_line(kind: HarnessKind, line: &str) -> Vec<TraceEventPatch> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    match kind {
        HarnessKind::ClaudeCode => parse_claude_stream_json(trimmed),
        HarnessKind::Codex => parse_codex_json(trimmed),
        HarnessKind::Gemini => parse_gemini_json(trimmed),
        HarnessKind::Dsh => parse_dsh_event(trimmed),
        HarnessKind::OpenCode => parse_opencode_json(trimmed),
        HarnessKind::Mock => parse_dsh_event(trimmed),
    }
}

/// Parse a single JSON line from `claude -p --verbose --output-format stream-json`.
pub fn parse_claude_stream_json(line: &str) -> Vec<TraceEventPatch> {
    let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let Some(msg_type) = val.get("type").and_then(Value::as_str) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    match msg_type {
        "system" => {
            if val.get("subtype").and_then(Value::as_str) == Some("init") {
                let model = val
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or("claude");
                out.push(
                    TraceEventPatch::new(
                        TraceEventKind::TurnStart,
                        format!("Claude Code session initialized ({model})"),
                    )
                    .with_payload(val),
                );
            }
        }
        "assistant" => {
            let (tok_in, tok_out) = extract_usage_tokens(val.pointer("/message/usage"));
            if let Some(blocks) = val.pointer("/message/content").and_then(Value::as_array) {
                for block in blocks {
                    match block.get("type").and_then(Value::as_str) {
                        Some("thinking") => {
                            let thought = block
                                .get("thinking")
                                .or_else(|| block.get("text"))
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            if !thought.is_empty() {
                                out.push(
                                    TraceEventPatch::new(
                                        TraceEventKind::ThoughtDelta,
                                        summarize_text(thought, 140),
                                    )
                                    .with_payload(json!({ "text": thought }))
                                    .with_tokens(tok_in, tok_out),
                                );
                            }
                        }
                        Some("text") => {
                            let text = block
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            if !text.is_empty() {
                                out.push(
                                    TraceEventPatch::new(TraceEventKind::MessageDelta, text)
                                        .with_payload(json!({ "text": text }))
                                        .with_tokens(tok_in, tok_out),
                                );
                            }
                        }
                        Some("tool_use") => {
                            let name = block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown_tool");
                            let args = block.get("input").cloned().unwrap_or_else(|| json!({}));
                            let id = block.get("id").cloned().unwrap_or(Value::Null);
                            out.push(
                                TraceEventPatch::new(
                                    TraceEventKind::ToolCall,
                                    format!("Tool call: {name}"),
                                )
                                .with_payload(json!({
                                    "tool": name,
                                    "id": id,
                                    "arguments": args
                                })),
                            );
                            if is_ui_adapt_tool(name) {
                                out.push(
                                    TraceEventPatch::new(
                                        TraceEventKind::UiAdapted,
                                        format!("UI adaptation requested via {name}"),
                                    )
                                    .with_payload(block.clone()),
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        "stream_event" => {
            if let Some(delta) = val.pointer("/event/delta") {
                match delta.get("type").and_then(Value::as_str) {
                    Some("thinking_delta") => {
                        if let Some(t) = delta.get("thinking").and_then(Value::as_str)
                            && !t.is_empty()
                        {
                            out.push(
                                TraceEventPatch::new(
                                    TraceEventKind::ThoughtDelta,
                                    summarize_text(t, 140),
                                )
                                .with_payload(json!({ "text": t })),
                            );
                        }
                    }
                    Some("text_delta") => {
                        if let Some(t) = delta.get("text").and_then(Value::as_str)
                            && !t.is_empty()
                        {
                            out.push(
                                TraceEventPatch::new(TraceEventKind::MessageDelta, t)
                                    .with_payload(json!({ "text": t })),
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        "user" => {
            if let Some(blocks) = val.pointer("/message/content").and_then(Value::as_array) {
                for block in blocks {
                    if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                        let content_str = extract_content_string(block.get("content"));
                        let is_error = block
                            .get("is_error")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        if looks_like_consent_gate(&content_str) {
                            out.push(
                                TraceEventPatch::new(
                                    TraceEventKind::ApprovalRequested,
                                    summarize_text(&content_str, 140),
                                )
                                .with_payload(block.clone()),
                            );
                        }
                        let label = if is_error {
                            format!("Tool error: {}", summarize_text(&content_str, 100))
                        } else {
                            format!("Tool result: {}", summarize_text(&content_str, 100))
                        };
                        out.push(
                            TraceEventPatch::new(TraceEventKind::ToolResult, label)
                                .with_payload(block.clone()),
                        );
                    }
                }
            }
        }
        "permission_request" | "approval_requested" => {
            let tool = val
                .get("tool_name")
                .or_else(|| val.get("tool"))
                .and_then(Value::as_str)
                .unwrap_or("tool");
            out.push(
                TraceEventPatch::new(
                    TraceEventKind::ApprovalRequested,
                    format!("Approval requested for {tool}"),
                )
                .with_payload(val),
            );
        }
        "control_request" => {
            if val.pointer("/request/subtype").and_then(Value::as_str) == Some("can_use_tool") {
                let tool = val
                    .pointer("/request/tool_name")
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                out.push(
                    TraceEventPatch::new(
                        TraceEventKind::ApprovalRequested,
                        format!("Approval requested for {tool}"),
                    )
                    .with_payload(val),
                );
            }
        }
        "result" => {
            let (tok_in, tok_out) = extract_usage_tokens(val.get("usage"));
            let duration = val.get("duration_ms").and_then(Value::as_u64);
            let subtype = val
                .get("subtype")
                .and_then(Value::as_str)
                .unwrap_or("completed");
            let mut patch = TraceEventPatch::new(
                TraceEventKind::TurnEnd,
                format!("Claude turn {subtype}"),
            )
            .with_payload(val)
            .with_tokens(tok_in, tok_out);
            if let Some(ms) = duration {
                patch = patch.with_duration_ms(ms);
            }
            out.push(patch);
        }
        _ => {}
    }

    out
}

/// Parse a single JSONL event line from `codex exec --json`.
pub fn parse_codex_json(line: &str) -> Vec<TraceEventPatch> {
    let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let Some(ev_type) = val.get("type").and_then(Value::as_str) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    match ev_type {
        "thread.started" | "turn.started" => {
            out.push(
                TraceEventPatch::new(TraceEventKind::TurnStart, format!("Codex {ev_type}"))
                    .with_payload(val),
            );
        }
        "item.started" | "item.updated" | "item.completed" => {
            if let Some(item) = val.get("item") {
                let item_type = item
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                match item_type {
                    "reasoning" | "agent_reasoning" => {
                        if ev_type != "item.started" {
                            let text = item
                                .get("text")
                                .or_else(|| item.get("summary"))
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            if !text.is_empty() {
                                out.push(
                                    TraceEventPatch::new(
                                        TraceEventKind::ThoughtDelta,
                                        summarize_text(text, 140),
                                    )
                                    .with_payload(item.clone()),
                                );
                            }
                        }
                    }
                    "agent_message" | "message" => {
                        if ev_type != "item.started" {
                            let text = item
                                .get("text")
                                .or_else(|| item.get("content"))
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            if !text.is_empty() {
                                out.push(
                                    TraceEventPatch::new(TraceEventKind::MessageDelta, text)
                                        .with_payload(json!({ "text": text, "item": item })),
                                );
                            }
                        }
                    }
                    "command_execution" => {
                        let cmd_str = item
                            .get("command")
                            .and_then(Value::as_str)
                            .unwrap_or("shell");
                        if ev_type == "item.started" {
                            out.push(
                                TraceEventPatch::new(
                                    TraceEventKind::ToolCall,
                                    format!("Command: {}", summarize_text(cmd_str, 100)),
                                )
                                .with_payload(json!({
                                    "tool": "command_execution",
                                    "arguments": { "command": cmd_str }
                                })),
                            );
                        } else if ev_type == "item.completed" {
                            let exit_code = item.get("exit_code").and_then(Value::as_i64);
                            out.push(
                                TraceEventPatch::new(
                                    TraceEventKind::ToolResult,
                                    format!("Command exited ({exit_code:?})"),
                                )
                                .with_payload(item.clone()),
                            );
                        }
                    }
                    "mcp_tool_call" | "function_call" | "tool_call" => {
                        let tool = item
                            .get("tool")
                            .or_else(|| item.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("mcp_tool");
                        let args = item
                            .get("arguments")
                            .cloned()
                            .unwrap_or_else(|| json!({}));
                        if ev_type == "item.started" {
                            out.push(
                                TraceEventPatch::new(
                                    TraceEventKind::ToolCall,
                                    format!("Tool call: {tool}"),
                                )
                                .with_payload(json!({
                                    "tool": tool,
                                    "arguments": args
                                })),
                            );
                            if is_ui_adapt_tool(tool) {
                                out.push(
                                    TraceEventPatch::new(
                                        TraceEventKind::UiAdapted,
                                        format!("UI adaptation requested via {tool}"),
                                    )
                                    .with_payload(item.clone()),
                                );
                            }
                        } else if ev_type == "item.completed" {
                            let res_str = extract_content_string(item.get("result"));
                            if looks_like_consent_gate(&res_str) {
                                out.push(
                                    TraceEventPatch::new(
                                        TraceEventKind::ApprovalRequested,
                                        format!("Approval required for {tool}"),
                                    )
                                    .with_payload(item.clone()),
                                );
                            }
                            out.push(
                                TraceEventPatch::new(
                                    TraceEventKind::ToolResult,
                                    format!("Tool result: {tool}"),
                                )
                                .with_payload(item.clone()),
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        "approval_requested" | "exec_approval_request" | "apply_patch_approval_request" => {
            out.push(
                TraceEventPatch::new(
                    TraceEventKind::ApprovalRequested,
                    "Codex requested execution approval",
                )
                .with_payload(val),
            );
        }
        "turn.completed" | "turn.failed" => {
            let (tok_in, tok_out) = extract_usage_tokens(val.get("usage"));
            let duration = val.get("duration_ms").and_then(Value::as_u64);
            let mut patch =
                TraceEventPatch::new(TraceEventKind::TurnEnd, format!("Codex {ev_type}"))
                    .with_payload(val)
                    .with_tokens(tok_in, tok_out);
            if let Some(ms) = duration {
                patch = patch.with_duration_ms(ms);
            }
            out.push(patch);
        }
        _ => {}
    }

    out
}

/// Parse a single JSONL event line from `gemini -p ... --output-format stream-json`.
pub fn parse_gemini_json(line: &str) -> Vec<TraceEventPatch> {
    let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let Some(ev_type) = val.get("type").and_then(Value::as_str) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    match ev_type {
        "init" => {
            let model = val
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("gemini");
            out.push(
                TraceEventPatch::new(
                    TraceEventKind::TurnStart,
                    format!("Gemini session initialized ({model})"),
                )
                .with_payload(val),
            );
        }
        "thought" | "thinking" => {
            let text = val
                .get("delta")
                .or_else(|| val.get("content"))
                .or_else(|| val.get("text"))
                .or_else(|| val.get("thought"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !text.is_empty() {
                out.push(
                    TraceEventPatch::new(TraceEventKind::ThoughtDelta, summarize_text(text, 140))
                        .with_payload(json!({ "text": text })),
                );
            }
        }
        "message" => {
            let role = val
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("assistant");
            if role == "assistant" || role == "model" {
                let is_thought = val
                    .get("thought")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let text = val
                    .get("content")
                    .or_else(|| val.get("delta").filter(|d| d.is_string()))
                    .or_else(|| val.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !text.is_empty() {
                    let kind = if is_thought {
                        TraceEventKind::ThoughtDelta
                    } else {
                        TraceEventKind::MessageDelta
                    };
                    let summary = if is_thought {
                        summarize_text(text, 140)
                    } else {
                        text.to_string()
                    };
                    out.push(
                        TraceEventPatch::new(kind, summary)
                            .with_payload(json!({ "text": text })),
                    );
                }
            }
        }
        "tool_use" | "tool_call" => {
            let name = val
                .get("tool_name")
                .or_else(|| val.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool");
            let args = val
                .get("parameters")
                .or_else(|| val.get("args"))
                .or_else(|| val.get("arguments"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            out.push(
                TraceEventPatch::new(TraceEventKind::ToolCall, format!("Tool call: {name}"))
                    .with_payload(json!({
                        "tool": name,
                        "id": val.get("tool_id").cloned().unwrap_or(Value::Null),
                        "arguments": args
                    })),
            );
            if is_ui_adapt_tool(name) {
                out.push(
                    TraceEventPatch::new(
                        TraceEventKind::UiAdapted,
                        format!("UI adaptation requested via {name}"),
                    )
                    .with_payload(val),
                );
            }
        }
        "tool_result" => {
            let output_str = extract_content_string(val.get("output").or_else(|| val.get("result")));
            if looks_like_consent_gate(&output_str) {
                out.push(
                    TraceEventPatch::new(
                        TraceEventKind::ApprovalRequested,
                        summarize_text(&output_str, 140),
                    )
                    .with_payload(val.clone()),
                );
            }
            out.push(
                TraceEventPatch::new(
                    TraceEventKind::ToolResult,
                    format!("Tool result: {}", summarize_text(&output_str, 100)),
                )
                .with_payload(val),
            );
        }
        "tool_confirmation" | "confirmation_required" | "approval_requested" => {
            let name = val
                .get("tool_name")
                .or_else(|| val.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool");
            out.push(
                TraceEventPatch::new(
                    TraceEventKind::ApprovalRequested,
                    format!("Gemini confirmation required for {name}"),
                )
                .with_payload(val),
            );
        }
        "result" => {
            let stats = val.get("stats");
            let (tok_in, tok_out) = extract_usage_tokens(stats.or_else(|| val.get("usage")));
            let duration = stats
                .and_then(|s| s.get("duration_ms"))
                .or_else(|| val.get("duration_ms"))
                .and_then(Value::as_u64);
            let status = val
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("completed");
            let mut patch =
                TraceEventPatch::new(TraceEventKind::TurnEnd, format!("Gemini turn {status}"))
                    .with_payload(val)
                    .with_tokens(tok_in, tok_out);
            if let Some(ms) = duration {
                patch = patch.with_duration_ms(ms);
            }
            out.push(patch);
        }
        _ => {}
    }

    out
}

/// Parse a single JSONL event line from DeepSeek Harness (`dsh run --json`).
pub fn parse_dsh_event(line: &str) -> Vec<TraceEventPatch> {
    let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let Some(tag) = val
        .get("event")
        .or_else(|| val.get("kind"))
        .or_else(|| val.get("type"))
        .and_then(Value::as_str)
    else {
        return Vec::new();
    };

    let mut out = Vec::new();
    match tag {
        "turn.start" | "turn_start" | "session.start" => {
            let summary = val
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or("DSH turn started");
            out.push(TraceEventPatch::new(TraceEventKind::TurnStart, summary).with_payload(val));
        }
        "thought.delta" | "thought_delta" | "reasoning.delta" | "reasoning_delta" | "reasoning"
        | "thinking" => {
            let text = val
                .get("delta")
                .or_else(|| val.get("content"))
                .or_else(|| val.get("text"))
                .or_else(|| val.get("summary"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !text.is_empty() {
                out.push(
                    TraceEventPatch::new(TraceEventKind::ThoughtDelta, summarize_text(text, 140))
                        .with_payload(json!({ "text": text })),
                );
            }
        }
        "message.delta" | "message_delta" | "assistant.delta" | "assistant_delta"
        | "content.delta" | "content_delta" | "message" => {
            let text = val
                .get("delta")
                .or_else(|| val.get("content"))
                .or_else(|| val.get("text"))
                .or_else(|| val.get("summary"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !text.is_empty() {
                out.push(
                    TraceEventPatch::new(TraceEventKind::MessageDelta, text)
                        .with_payload(json!({ "text": text })),
                );
            }
        }
        "tool.call" | "tool_call" => {
            let tool = val
                .get("tool")
                .or_else(|| val.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool");
            let args = val
                .get("arguments")
                .or_else(|| val.get("input"))
                .or_else(|| val.get("args"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            out.push(
                TraceEventPatch::new(TraceEventKind::ToolCall, format!("Tool call: {tool}"))
                    .with_payload(json!({ "tool": tool, "arguments": args })),
            );
            if is_ui_adapt_tool(tool) {
                out.push(
                    TraceEventPatch::new(
                        TraceEventKind::UiAdapted,
                        format!("UI adaptation requested via {tool}"),
                    )
                    .with_payload(val),
                );
            }
        }
        "tool.result" | "tool_result" => {
            let out_str = extract_content_string(val.get("output").or_else(|| val.get("result")));
            if looks_like_consent_gate(&out_str) {
                out.push(
                    TraceEventPatch::new(
                        TraceEventKind::ApprovalRequested,
                        summarize_text(&out_str, 140),
                    )
                    .with_payload(val.clone()),
                );
            }
            out.push(
                TraceEventPatch::new(
                    TraceEventKind::ToolResult,
                    format!("Tool result: {}", summarize_text(&out_str, 100)),
                )
                .with_payload(val),
            );
        }
        "approval.requested" | "approval_requested" | "approval_required"
        | "permission.requested" => {
            let summary = val
                .get("summary")
                .or_else(|| val.get("reason"))
                .and_then(Value::as_str)
                .unwrap_or("Approval requested");
            out.push(
                TraceEventPatch::new(TraceEventKind::ApprovalRequested, summary).with_payload(val),
            );
        }
        "ui.adapted" | "ui_adapted" => {
            let summary = val
                .get("summary")
                .or_else(|| val.get("reason"))
                .and_then(Value::as_str)
                .unwrap_or("UI profile adapted");
            out.push(TraceEventPatch::new(TraceEventKind::UiAdapted, summary).with_payload(val));
        }
        "turn.end" | "turn_end" | "done" => {
            let (tok_in, tok_out) =
                extract_usage_tokens(val.get("usage").or(Some(&val)));
            let duration = val.get("duration_ms").and_then(Value::as_u64);
            let summary = val
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or("DSH turn completed");
            let mut patch = TraceEventPatch::new(TraceEventKind::TurnEnd, summary)
                .with_payload(val)
                .with_tokens(tok_in, tok_out);
            if let Some(ms) = duration {
                patch = patch.with_duration_ms(ms);
            }
            out.push(patch);
        }
        _ => {}
    }

    out
}

/// Parse a single JSONL event line from `opencode run --format json`.
pub fn parse_opencode_json(line: &str) -> Vec<TraceEventPatch> {
    let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let Some(ev_type) = val.get("type").and_then(Value::as_str) else {
        return parse_dsh_event(line);
    };

    match ev_type {
        "step_start" => vec![
            TraceEventPatch::new(TraceEventKind::TurnStart, "OpenCode step started")
                .with_payload(val),
        ],
        "reasoning" => {
            let text = val
                .pointer("/part/text")
                .or_else(|| val.get("text"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if text.is_empty() {
                Vec::new()
            } else {
                vec![
                    TraceEventPatch::new(TraceEventKind::ThoughtDelta, summarize_text(text, 140))
                        .with_payload(json!({ "text": text })),
                ]
            }
        }
        "text" => {
            let text = val
                .pointer("/part/text")
                .or_else(|| val.get("text"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if text.is_empty() {
                Vec::new()
            } else {
                vec![
                    TraceEventPatch::new(TraceEventKind::MessageDelta, text)
                        .with_payload(json!({ "text": text })),
                ]
            }
        }
        "tool_use" => {
            let tool = val
                .pointer("/part/tool")
                .or_else(|| val.get("tool"))
                .and_then(Value::as_str)
                .unwrap_or("tool");
            let args = val
                .pointer("/part/state/input")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let mut patches = vec![
                TraceEventPatch::new(TraceEventKind::ToolCall, format!("Tool call: {tool}"))
                    .with_payload(json!({ "tool": tool, "arguments": args })),
            ];
            if let Some(output) = val.pointer("/part/state/output") {
                patches.push(
                    TraceEventPatch::new(
                        TraceEventKind::ToolResult,
                        format!("Tool result: {tool}"),
                    )
                    .with_payload(json!({ "tool": tool, "output": output })),
                );
            }
            patches
        }
        "step_finish" => {
            let (tok_in, tok_out) = extract_usage_tokens(val.pointer("/part/tokens"));
            vec![
                TraceEventPatch::new(TraceEventKind::TurnEnd, "OpenCode step finished")
                    .with_payload(val)
                    .with_tokens(tok_in, tok_out),
            ]
        }
        _ => parse_dsh_event(line),
    }
}

fn extract_usage_tokens(usage: Option<&Value>) -> (Option<u64>, Option<u64>) {
    let Some(u) = usage else {
        return (None, None);
    };
    let tok_in = u
        .get("input_tokens")
        .or_else(|| u.get("prompt_tokens"))
        .or_else(|| u.get("tokens_in"))
        .or_else(|| u.get("input"))
        .and_then(Value::as_u64);
    let tok_out = u
        .get("output_tokens")
        .or_else(|| u.get("completion_tokens"))
        .or_else(|| u.get("tokens_out"))
        .or_else(|| u.get("output"))
        .and_then(Value::as_u64);
    (tok_in, tok_out)
}

fn extract_content_string(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|item| {
                item.as_str()
                    .map(ToString::to_string)
                    .or_else(|| item.get("text").and_then(Value::as_str).map(ToString::to_string))
            })
            .collect::<Vec<_>>()
            .join(" "),
        Some(other) => other.to_string(),
    }
}

fn summarize_text(text: &str, max_chars: usize) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

fn is_ui_adapt_tool(name: &str) -> bool {
    name == "minos.adapt_ui"
        || name == "minosd.ui.adapt"
        || name.ends_with("__adapt_ui")
        || name.ends_with(".adapt_ui")
}

fn looks_like_consent_gate(content: &str) -> bool {
    let lower = content.to_ascii_lowercase();
    lower.contains("consent_required")
        || lower.contains("-32001")
        || lower.contains("requires explicit user confirmation")
}

fn extract_directive_from_tool_payload(payload: &Value) -> Option<HarnessUiDirective> {
    let tool = payload.get("tool").and_then(Value::as_str)?;
    let args = payload.get("arguments").unwrap_or(&Value::Null);

    if is_ui_adapt_tool(tool) {
        let reason = args
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("Agent requested UI adaptation")
            .to_string();
        let patch = args
            .get("patch")
            .cloned()
            .unwrap_or_else(|| args.clone());
        return Some(HarnessUiDirective::AdaptUi { reason, patch });
    }

    if tool.ends_with("select_lens") || tool == "minos.genui.select_lens" {
        let lens = args
            .get("lens")
            .and_then(Value::as_str)
            .unwrap_or("todo")
            .to_string();
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let data = args.get("data").cloned().unwrap_or_else(|| json!({}));
        return Some(HarnessUiDirective::SelectLens { lens, title, data });
    }

    if (tool.ends_with("render_app")
        || tool.ends_with("render_mcp_app")
        || tool == "minos.genui.render_app")
        && let Some(html) = args.get("html").and_then(Value::as_str)
    {
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Synthesized MCP App")
            .to_string();
        return Some(HarnessUiDirective::RenderMcpApp {
            title,
            html: html.to_string(),
            tool_input: args.get("tool_input").cloned().unwrap_or_else(|| json!({})),
            csp_connect_domains: Vec::new(),
            csp_resource_domains: Vec::new(),
        });
    }

    None
}

/// The harness command inside its sandbox. `cwd` is the only directory of the host it may
/// write for its work; the MCP servers it starts live in the same sandbox.
fn confined_command(kind: HarnessKind, req: &HarnessRequest) -> io::Result<Command> {
    let inner = kind.build_command(req);
    if minos_sandbox::unsandboxed() {
        return Ok(inner);
    }
    let inner = inner.as_std();
    let missing = |what: &str| SandboxError::Refused(format!("request has no {what}"));
    let workspace = req.cwd.clone().ok_or_else(|| missing("workspace"))?;
    let state = req
        .state_dir
        .clone()
        .ok_or_else(|| missing("state directory"))?;
    let credentials = credentials::for_harness(kind)?;

    let mut sandbox = Sandbox::new(workspace, state);
    sandbox.read_only.extend(req.mcp_config_path.clone());
    sandbox.read_only.extend(
        req.binary_override
            .clone()
            .filter(|p| !p.starts_with("/nix/store")),
    );
    sandbox.minosd_socket = req.agent_socket.clone();
    sandbox.mcp_bridge_socket = uxp_mcp_bridge::control::default_mcp_socket_path()
        .ok()
        .filter(|p| p.exists());
    sandbox.keep_env = inner
        .get_envs()
        .filter(|(_, value)| value.is_some())
        .map(|(key, _)| key.to_os_string())
        .chain(credentials.iter().map(|(key, _)| key.into()))
        .collect();

    let mut cmd = Command::from(sandbox.command(inner.get_program(), inner.get_args())?);
    for (key, value) in inner.get_envs() {
        match value {
            Some(value) => cmd.env(key, value),
            None => cmd.env_remove(key),
        };
    }
    cmd.envs(credentials)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(cmd)
}

// ============================================================================
// External CLI Subprocess Adapter
// ============================================================================

/// Spawns a real installed CLI (`claude`, `codex`, `gemini`, `dsh`, `opencode`) and streams
/// its JSONL stdout directly into `TraceStore`.
#[derive(Debug, Clone)]
pub struct ExternalCliAdapter {
    kind: HarnessKind,
}

impl ExternalCliAdapter {
    pub const fn new(kind: HarnessKind) -> Self {
        Self { kind }
    }
}

impl HarnessAdapter for ExternalCliAdapter {
    fn kind(&self) -> HarnessKind {
        self.kind
    }

    fn is_available(&self) -> bool {
        self.kind.is_external() && HarnessRegistry::is_binary_installed(self.kind.default_binary())
    }

    fn execute_turn<'a>(
        &'a self,
        req: &'a HarnessRequest,
        trace: &'a TraceStore,
    ) -> BoxFuture<'a, Result<HarnessTurnResult, HarnessError>> {
        Box::pin(async move {
            if req.model_tier == ModelTier::Suspended {
                return Err(HarnessError::BubbleSuspended {
                    bubble_id: req.bubble_id.clone(),
                });
            }

            let start_ms = unix_now_ms();
            // Fail closed: any problem here ends the turn, and none may look like a missing
            // harness, which the registry answers with the mock.
            let refused = |e: io::Error| {
                tracing::error!(harness = %self.kind, error = %e, "harness not started");
                HarnessError::Sandbox {
                    harness: self.kind,
                    reason: e.to_string(),
                }
            };
            let mut cmd = confined_command(self.kind, req).map_err(refused)?;
            let mut child = match cmd.spawn() {
                Ok(child) => child,
                Err(source) if minos_sandbox::unsandboxed() => {
                    return Err(HarnessError::Io {
                        harness: self.kind,
                        source,
                    });
                }
                Err(e) => return Err(refused(e)),
            };

            let stdout = child.stdout.take().ok_or_else(|| HarnessError::Io {
                harness: self.kind,
                source: io::Error::other("missing child stdout pipe"),
            })?;
            let stderr = child.stderr.take();

            let stderr_task = tokio::spawn(async move {
                let mut buf = String::new();
                if let Some(mut err_pipe) = stderr {
                    let _ = err_pipe.read_to_string(&mut buf).await;
                }
                buf
            });

            let mut lines = BufReader::new(stdout).lines();
            let mut saw_turn_start = false;
            let mut saw_turn_end = false;
            let mut event_count = 0usize;
            let mut message_chunks: Vec<String> = Vec::new();
            let mut raw_fallback_lines: Vec<String> = Vec::new();
            let mut directives: Vec<HarnessUiDirective> = Vec::new();
            let mut tokens_in = 0u64;
            let mut tokens_out = 0u64;

            while let Some(line) = lines.next_line().await.map_err(|source| HarnessError::Io {
                harness: self.kind,
                source,
            })? {
                let patches = parse_stream_line(self.kind, &line);
                if patches.is_empty() {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() && !trimmed.starts_with('{') {
                        raw_fallback_lines.push(trimmed.to_string());
                    }
                    continue;
                }

                for patch in patches {
                    if !saw_turn_start && patch.kind != TraceEventKind::TurnStart {
                        let _ = trace.append(
                            &req.session_id,
                            self.kind,
                            req.model_tier,
                            TraceEventPatch::new(
                                TraceEventKind::TurnStart,
                                format!("{} turn started", self.kind.as_str()),
                            )
                            .with_payload(json!({ "prompt": req.prompt })),
                        );
                        saw_turn_start = true;
                        event_count += 1;
                    }

                    if patch.kind == TraceEventKind::TurnStart {
                        saw_turn_start = true;
                    }
                    if patch.kind == TraceEventKind::TurnEnd {
                        saw_turn_end = true;
                    }
                    if patch.kind == TraceEventKind::MessageDelta {
                        if let Some(t) = patch.payload.get("text").and_then(Value::as_str) {
                            message_chunks.push(t.to_string());
                        } else {
                            message_chunks.push(patch.summary.clone());
                        }
                    }
                    if patch.kind == TraceEventKind::ToolCall
                        && let Some(dir) = extract_directive_from_tool_payload(&patch.payload)
                    {
                        directives.push(dir);
                    }
                    if let Some(ti) = patch.tokens_in {
                        tokens_in = tokens_in.max(ti);
                    }
                    if let Some(to) = patch.tokens_out {
                        tokens_out = tokens_out.max(to);
                    }

                    trace
                        .append(&req.session_id, self.kind, req.model_tier, patch)
                        .map_err(|source| HarnessError::Io {
                            harness: self.kind,
                            source,
                        })?;
                    event_count += 1;
                }
            }

            let status = child.wait().await.map_err(|source| HarnessError::Io {
                harness: self.kind,
                source,
            })?;
            let stderr_text = stderr_task.await.unwrap_or_default();

            if !status.success() {
                return Err(HarnessError::ProcessFailed {
                    harness: self.kind,
                    code: status.code(),
                    stderr: stderr_text.trim().to_string(),
                });
            }

            let elapsed_ms = unix_now_ms().saturating_sub(start_ms);

            if !saw_turn_start {
                trace
                    .append(
                        &req.session_id,
                        self.kind,
                        req.model_tier,
                        TraceEventPatch::new(
                            TraceEventKind::TurnStart,
                            format!("{} turn started", self.kind.as_str()),
                        )
                        .with_payload(json!({ "prompt": req.prompt })),
                    )
                    .map_err(|source| HarnessError::Io {
                        harness: self.kind,
                        source,
                    })?;
                event_count += 1;
            }

            let assistant_text = if !message_chunks.is_empty() {
                join_message_chunks(&message_chunks)
            } else {
                raw_fallback_lines.join("\n")
            };

            if !saw_turn_end {
                trace
                    .append(
                        &req.session_id,
                        self.kind,
                        req.model_tier,
                        TraceEventPatch::new(
                            TraceEventKind::TurnEnd,
                            format!("{} turn finished", self.kind.as_str()),
                        )
                        .with_duration_ms(elapsed_ms)
                        .with_tokens(Some(tokens_in), Some(tokens_out)),
                    )
                    .map_err(|source| HarnessError::Io {
                        harness: self.kind,
                        source,
                    })?;
                event_count += 1;
            }

            Ok(HarnessTurnResult {
                bubble_id: req.bubble_id.clone(),
                session_id: req.session_id.clone(),
                harness_requested: req.harness,
                harness_executed: self.kind,
                used_fallback: false,
                model_tier: req.model_tier,
                assistant_text,
                ui_directives: directives,
                duration_ms: elapsed_ms,
                tokens_in,
                tokens_out,
                event_count,
            })
        })
    }
}

fn join_message_chunks(chunks: &[String]) -> String {
    if chunks.len() <= 1 {
        return chunks.first().cloned().unwrap_or_default();
    }
    // Streaming deltas often carry trailing/leading spaces; full-block messages do not.
    let mut out = String::new();
    for chunk in chunks {
        if !out.is_empty()
            && !out.ends_with(char::is_whitespace)
            && !chunk.starts_with(char::is_whitespace)
            && !chunk.starts_with(['.', ',', '!', '?', ':', ';'])
        {
            out.push(' ');
        }
        out.push_str(chunk);
    }
    out
}

// ============================================================================
// Built-in Deterministic Offline MockAdapter
// ============================================================================

/// Built-in deterministic offline adapter interpreting natural prompts (email, chart, PDF,
/// tasks/todo, UI adaptation, bespoke SEP-1865 MCP App widgets, and consent-gated outbound ops)
/// and emitting realistic `TraceEvent` sequences into `TraceStore`.
#[derive(Debug, Default, Clone, Copy)]
pub struct MockAdapter;

struct MockPlan {
    thought: String,
    tool_name: &'static str,
    tool_args: Value,
    tool_result: Value,
    assistant_text: String,
    directives: Vec<HarnessUiDirective>,
    ui_adapted_reason: Option<String>,
    approval_gate: Option<(String, String, String)>,
}

impl MockAdapter {
    pub const fn new() -> Self {
        Self
    }

    fn plan_for_request(req: &HarnessRequest) -> MockPlan {
        let lower = req.prompt.to_ascii_lowercase();

        // 1. Outbound consent-gated actions (dialing / placing phone call / sending external message)
        if lower.contains("dial ")
            || lower.contains("place a call")
            || lower.contains("call mom")
            || lower.contains("send email")
            || lower.contains("send sms")
            || lower.contains("trigger-consent")
        {
            let (tool_name, scope, target_desc) =
                if lower.contains("email") {
                    ("pim.mail.send", "confirm:pim.mail.send@local", "outbound email")
                } else {
                    ("comms.telephony.dial", "confirm:comms.telephony.dial@phone", "outbound call")
                };
            let args = json!({
                "prompt": req.prompt,
                "peer": if tool_name.starts_with("comms.") { "phone" } else { "local" }
            });
            let reason = format!(
                "'{tool_name}' is an outbound action and requires explicit confirmation via the Trusted Approval Gate."
            );
            return MockPlan {
                thought: format!(
                    "Detected outbound communication intent ({target_desc}); checking UXP ConsentTier::RequireConfirm policy."
                ),
                tool_name,
                tool_args: args.clone(),
                tool_result: json!({
                    "status": "consent_required",
                    "code": -32001,
                    "requested_scope": scope
                }),
                assistant_text: format!(
                    "Ready to execute {target_desc}, awaiting your confirmation in the Trusted Approval Gate."
                ),
                directives: vec![HarnessUiDirective::RequestApproval {
                    tool_name: tool_name.to_string(),
                    requested_scope: scope.to_string(),
                    reason: reason.clone(),
                    arguments: args,
                }],
                ui_adapted_reason: None,
                approval_gate: Some((tool_name.to_string(), scope.to_string(), reason)),
            };
        }

        // 2. Guarded UI Adaptation (`minos.adapt_ui` / `UiProfile` patches)
        if lower.contains("adapt ui")
            || lower.contains("customize ui")
            || lower.contains("calm-paper")
            || lower.contains("calm paper")
            || lower.contains("cyber-grid")
            || lower.contains("metaball-aurora")
            || lower.contains("minimal-matte")
            || lower.contains("light mode")
            || lower.contains("dark mode")
            || lower.contains("focus-zen")
            || lower.contains("zen mode")
            || lower.contains("grid-bento")
            || lower.contains("bento")
            || lower.contains("docked-columns")
            || lower.contains("compact density")
            || lower.contains("reduced motion")
            || (lower.contains("theme") && !lower.contains("thesis"))
        {
            let is_light = lower.contains("light") || lower.contains("calm-paper") || lower.contains("calm paper");
            let shader = if lower.contains("calm-paper") || lower.contains("calm paper") {
                "calm-paper"
            } else if lower.contains("cyber-grid") || lower.contains("cyber") {
                "cyber-grid"
            } else if lower.contains("minimal-matte") || lower.contains("matte") {
                "minimal-matte"
            } else {
                "metaball-aurora"
            };
            let topology = if lower.contains("zen") {
                "focus-zen"
            } else if lower.contains("bento") {
                "grid-bento"
            } else if lower.contains("docked") || lower.contains("column") {
                "docked-columns"
            } else {
                "orbital-cluster"
            };
            let density = if lower.contains("compact") {
                "compact"
            } else if lower.contains("airy") {
                "airy"
            } else {
                "comfortable"
            };

            let palette = if is_light {
                json!({
                    "bg_void": "#F6F4EF",
                    "surface_glass": "#ECE8DF",
                    "text_primary": "#18181B",
                    "text_secondary": "#3F3F46",
                    "accent_primary": "#1D4ED8",
                    "accent_secondary": "#0F766E"
                })
            } else {
                json!({
                    "bg_void": "#0B0E14",
                    "surface_glass": "#151A24",
                    "text_primary": "#F3F4F6",
                    "text_secondary": "#9CA3AF",
                    "accent_primary": "#38BDF8",
                    "accent_secondary": "#A78BFA"
                })
            };

            let mut patch = json!({
                "theme_mode": if is_light { "light" } else { "dark" },
                "shader_preset": shader,
                "topology": topology,
                "card_density": density,
                "palette": palette
            });
            if lower.contains("reduced motion") || lower.contains("calm") {
                patch["motion"] = json!({
                    "spring_stiffness": 0.9,
                    "drift_scale": 0.0,
                    "reduced_motion": true
                });
            }

            let reason = format!(
                "Adapted shell to {} ({shader}, {topology}, {density}) with WCAG AA verified contrast.",
                if is_light { "light mode" } else { "dark mode" }
            );
            let tool_args = json!({
                "reason": reason,
                "patch": patch
            });

            return MockPlan {
                thought: "Synthesizing WCAG-AA-compliant UiProfile patch while preserving all protected OS trust anchors.".into(),
                tool_name: "minos.adapt_ui",
                tool_args,
                tool_result: json!({ "accepted": true, "wcag_aa_verified": true }),
                assistant_text: format!(
                    "Applied UI adaptation: {reason} You can revert anytime with Safe-Mode Reset or `minosd.ui.rollback`."
                ),
                directives: vec![HarnessUiDirective::AdaptUi {
                    reason: reason.clone(),
                    patch,
                }],
                ui_adapted_reason: Some(reason),
                approval_gate: None,
            };
        }

        // 3. Bespoke SEP-1865 MCP App widget synthesis
        if lower.contains("widget")
            || lower.contains("bespoke")
            || lower.contains("mcp app")
            || lower.contains("pomodoro")
            || lower.contains("calculator")
            || lower.contains("kanban")
            || lower.contains("interactive")
        {
            let title = if lower.contains("pomodoro") {
                "Focus Pomodoro Studio"
            } else if lower.contains("kanban") {
                "Bubble Sprint Board"
            } else {
                "MinOS Bespoke Lens"
            };
            let html = synthesize_sep1865_widget_html(title, &req.bubble_id, &req.prompt);
            let tool_input = json!({
                "bubble_id": req.bubble_id,
                "title": title,
                "prompt": req.prompt
            });
            return MockPlan {
                thought: format!(
                    "Synthesizing origin-isolated SEP-1865 MCP App ('{title}') using embedded window.McpExtApps guest SDK."
                ),
                tool_name: "minos.genui.render_app",
                tool_args: json!({
                    "title": title,
                    "html": html,
                    "tool_input": tool_input
                }),
                tool_result: json!({
                    "mime": "text/html;profile=mcp-app",
                    "csp": "strict-inline-only"
                }),
                assistant_text: format!(
                    "Synthesized interactive SEP-1865 MCP App '{title}' in an origin-isolated sandbox frame."
                ),
                directives: vec![HarnessUiDirective::RenderMcpApp {
                    title: title.to_string(),
                    html,
                    tool_input,
                    csp_connect_domains: Vec::new(),
                    csp_resource_domains: Vec::new(),
                }],
                ui_adapted_reason: None,
                approval_gate: None,
            };
        }

        // 4. Email / Inbox lens
        if lower.contains("email")
            || lower.contains("inbox")
            || lower.contains("mail")
            || lower.contains("unread")
        {
            let data = json!({
                "unread_count": 3,
                "messages": [
                    {
                        "id": "msg-101",
                        "from": "Elena Rostova <elena@uxp.dev>",
                        "subject": "SEP-1865 origin isolation review",
                        "snippet": "Verified views.localhost:4319 CSP headers and panic-revoke hooks.",
                        "priority": "high"
                    },
                    {
                        "id": "msg-102",
                        "from": "Marcus Vance <marcus@cosmic.org>",
                        "subject": "COSMIC session compositor benchmarks",
                        "snippet": "Frame pacing holds steady at 120 Hz under metaball-aurora shader.",
                        "priority": "normal"
                    },
                    {
                        "id": "msg-103",
                        "from": "Nix Builder <ci@builder.uxp>",
                        "subject": "uxp-boot image stage complete",
                        "snippet": "EROFS rootfs digest verified and blessed for A/B boot.",
                        "priority": "normal"
                    }
                ]
            });
            return MockPlan {
                thought: "Querying PIM mail summary and projecting structured messages into the Emails lens.".into(),
                tool_name: "pim.mail.list",
                tool_args: json!({ "filter": "unread", "limit": 10 }),
                tool_result: data.clone(),
                assistant_text: "You have 3 unread messages, led by Elena Rostova's SEP-1865 origin isolation review.".into(),
                directives: vec![HarnessUiDirective::SelectLens {
                    lens: "emails".to_string(),
                    title: Some("Priority Inbox (3 unread)".to_string()),
                    data,
                }],
                ui_adapted_reason: None,
                approval_gate: None,
            };
        }

        // 5. Chart / Telemetry / Analytics lens
        if lower.contains("chart")
            || lower.contains("graph")
            || lower.contains("plot")
            || lower.contains("metric")
            || lower.contains("latency")
            || lower.contains("revenue")
            || lower.contains("analytics")
            || lower.contains("telemetry")
        {
            let data = json!({
                "unit": "ms",
                "labels": ["09:00", "10:00", "11:00", "12:00", "13:00", "14:00"],
                "series": [
                    {
                        "name": "p50 IPC Latency",
                        "values": [0.8, 0.7, 0.9, 0.75, 0.72, 0.68]
                    },
                    {
                        "name": "p99 IPC Latency",
                        "values": [2.4, 2.1, 2.8, 2.2, 1.9, 1.8]
                    }
                ]
            });
            return MockPlan {
                thought: "Aggregating fabric telemetry series and opening the Chart lens.".into(),
                tool_name: "minos.genui.select_lens",
                tool_args: json!({ "lens": "chart", "title": "Fabric IPC Latency", "data": data }),
                tool_result: json!({ "points": 6, "status": "rendered" }),
                assistant_text: "Plotted p50 and p99 UXP fabric latency over the last 6 hours (p99 improved from 2.4 ms to 1.8 ms).".into(),
                directives: vec![HarnessUiDirective::SelectLens {
                    lens: "chart".to_string(),
                    title: Some("Fabric IPC Latency".to_string()),
                    data,
                }],
                ui_adapted_reason: None,
                approval_gate: None,
            };
        }

        // 6. PDF / Document inspection lens
        if lower.contains("pdf")
            || lower.contains("document")
            || lower.contains("paper")
            || lower.contains("contract")
            || lower.contains("report")
            || lower.contains("spec")
        {
            let data = json!({
                "rid": "ux://me/home/docs/minos-architecture.pdf",
                "pages": 18,
                "active_page": 4,
                "highlights": [
                    "Dual-transport minosd: 0600 Unix socket + loopback 127.0.0.1:4319",
                    "WCAG AA contrast >= 4.5 enforced in Rust GuardrailValidator",
                    "Holder-bound CapabilityLease with instant middle-click Panic Revoke"
                ]
            });
            return MockPlan {
                thought: "Inspecting scoped PDF document via Craft PDFCraft provider and focusing the PDF lens.".into(),
                tool_name: "craft.pdfcraft.inspect",
                tool_args: json!({ "rids": ["ux://me/home/docs/minos-architecture.pdf"] }),
                tool_result: data.clone(),
                assistant_text: "Opened `minos-architecture.pdf` (18 pages) to page 4 with 3 highlighted security & architecture sections.".into(),
                directives: vec![HarnessUiDirective::SelectLens {
                    lens: "pdf".to_string(),
                    title: Some("minos-architecture.pdf".to_string()),
                    data,
                }],
                ui_adapted_reason: None,
                approval_gate: None,
            };
        }

        // 7. Task / Todo / Checklist lens
        if lower.contains("todo")
            || lower.contains("task")
            || lower.contains("checklist")
            || lower.contains("agenda")
            || lower.contains("plan")
            || lower.contains("remind")
        {
            let data = json!({
                "items": [
                    { "id": "t-1", "title": "Verify uxp-mcp-bridge 0700 runtime socket", "done": true },
                    { "id": "t-2", "title": "Rebalance Organic Focus % across active bubbles", "done": false },
                    { "id": "t-3", "title": "Audit SEP-1865 MCP App CSP allowlist", "done": false }
                ]
            });
            return MockPlan {
                thought: "Loading active bubble checklist items and projecting them into the Todo lens.".into(),
                tool_name: "pim.tasks.list",
                tool_args: json!({ "bubble_id": req.bubble_id }),
                tool_result: data.clone(),
                assistant_text: "Loaded 3 tasks for this session (1 completed, 2 in progress) in the Todo lens.".into(),
                directives: vec![HarnessUiDirective::SelectLens {
                    lens: "todo".to_string(),
                    title: Some("Session Tasks".to_string()),
                    data,
                }],
                ui_adapted_reason: None,
                approval_gate: None,
            };
        }

        // 8. Default general fabric/assistant response
        let summary_prompt = summarize_text(&req.prompt, 96);
        MockPlan {
            thought: format!(
                "Processing request in '{}' at tier '{}' ({}% Focus).",
                req.bubble_id,
                req.model_tier.as_str(),
                req.focus_pct
            ),
            tool_name: "fabric.proc.list",
            tool_args: json!({ "peer": "local" }),
            tool_result: json!({
                "peer": "local",
                "tier": req.model_tier.as_str(),
                "status": "healthy"
            }),
            assistant_text: format!(
                "Handled \"{summary_prompt}\" offline via MinOS deterministic harness ({} tier, {}% Focus).",
                req.model_tier.as_str(),
                req.focus_pct
            ),
            directives: Vec::new(),
            ui_adapted_reason: None,
            approval_gate: None,
        }
    }

    pub async fn run_with_context(
        &self,
        req: &HarnessRequest,
        trace: &TraceStore,
        used_fallback: bool,
    ) -> Result<HarnessTurnResult, HarnessError> {
        if req.model_tier == ModelTier::Suspended {
            return Err(HarnessError::BubbleSuspended {
                bubble_id: req.bubble_id.clone(),
            });
        }

        let start_ms = unix_now_ms();
        let plan = Self::plan_for_request(req);
        let tokens_in = (req.prompt.split_whitespace().count() as u64)
            .saturating_mul(4)
            .max(12);
        let tokens_out = (plan.assistant_text.split_whitespace().count() as u64)
            .saturating_mul(4)
            .max(16);

        let map_io = |source: io::Error| HarnessError::Io {
            harness: HarnessKind::Mock,
            source,
        };

        let mut event_count = 0usize;

        // 1. turn.start
        trace
            .append(
                &req.session_id,
                HarnessKind::Mock,
                req.model_tier,
                TraceEventPatch::new(
                    TraceEventKind::TurnStart,
                    format!(
                        "Turn started ({}, tier={})",
                        if used_fallback {
                            format!("mock fallback for {}", req.harness.as_str())
                        } else {
                            "mock".to_string()
                        },
                        req.model_tier.as_str()
                    ),
                )
                .with_payload(json!({
                    "prompt": req.prompt,
                    "requested_harness": req.harness.as_str(),
                    "used_fallback": used_fallback,
                    "focus_pct": req.focus_pct,
                })),
            )
            .map_err(map_io)?;
        event_count += 1;

        // 2. thought.delta
        trace
            .append(
                &req.session_id,
                HarnessKind::Mock,
                req.model_tier,
                TraceEventPatch::new(TraceEventKind::ThoughtDelta, plan.thought.clone())
                    .with_payload(json!({ "text": plan.thought })),
            )
            .map_err(map_io)?;
        event_count += 1;

        // 3. tool.call
        trace
            .append(
                &req.session_id,
                HarnessKind::Mock,
                req.model_tier,
                TraceEventPatch::new(
                    TraceEventKind::ToolCall,
                    format!("Calling {}", plan.tool_name),
                )
                .with_payload(json!({
                    "tool": plan.tool_name,
                    "arguments": plan.tool_args,
                })),
            )
            .map_err(map_io)?;
        event_count += 1;

        // 4. tool.result
        trace
            .append(
                &req.session_id,
                HarnessKind::Mock,
                req.model_tier,
                TraceEventPatch::new(
                    TraceEventKind::ToolResult,
                    format!("Result from {}", plan.tool_name),
                )
                .with_payload(json!({
                    "tool": plan.tool_name,
                    "result": plan.tool_result,
                })),
            )
            .map_err(map_io)?;
        event_count += 1;

        // Optional: approval.requested
        if let Some((tool_name, scope, reason)) = plan.approval_gate {
            trace
                .append(
                    &req.session_id,
                    HarnessKind::Mock,
                    req.model_tier,
                    TraceEventPatch::new(TraceEventKind::ApprovalRequested, reason.clone())
                        .with_payload(json!({
                            "tool": tool_name,
                            "requested_scope": scope,
                            "reason": reason,
                        })),
                )
                .map_err(map_io)?;
            event_count += 1;
        }

        // Optional: ui.adapted
        if let Some(reason) = plan.ui_adapted_reason {
            trace
                .append(
                    &req.session_id,
                    HarnessKind::Mock,
                    req.model_tier,
                    TraceEventPatch::new(TraceEventKind::UiAdapted, reason.clone())
                        .with_payload(json!({ "reason": reason })),
                )
                .map_err(map_io)?;
            event_count += 1;
        }

        // 5. message.delta
        trace
            .append(
                &req.session_id,
                HarnessKind::Mock,
                req.model_tier,
                TraceEventPatch::new(TraceEventKind::MessageDelta, plan.assistant_text.clone())
                    .with_payload(json!({ "text": plan.assistant_text })),
            )
            .map_err(map_io)?;
        event_count += 1;

        let duration_ms = unix_now_ms().saturating_sub(start_ms).max(1);

        // 6. turn.end
        trace
            .append(
                &req.session_id,
                HarnessKind::Mock,
                req.model_tier,
                TraceEventPatch::new(TraceEventKind::TurnEnd, "Turn completed")
                    .with_duration_ms(duration_ms)
                    .with_tokens(Some(tokens_in), Some(tokens_out))
                    .with_payload(json!({
                        "directives_count": plan.directives.len(),
                    })),
            )
            .map_err(map_io)?;
        event_count += 1;

        Ok(HarnessTurnResult {
            bubble_id: req.bubble_id.clone(),
            session_id: req.session_id.clone(),
            harness_requested: req.harness,
            harness_executed: HarnessKind::Mock,
            used_fallback,
            model_tier: req.model_tier,
            assistant_text: plan.assistant_text,
            ui_directives: plan.directives,
            duration_ms,
            tokens_in,
            tokens_out,
            event_count,
        })
    }
}

impl HarnessAdapter for MockAdapter {
    fn kind(&self) -> HarnessKind {
        HarnessKind::Mock
    }

    fn is_available(&self) -> bool {
        true
    }

    fn execute_turn<'a>(
        &'a self,
        req: &'a HarnessRequest,
        trace: &'a TraceStore,
    ) -> BoxFuture<'a, Result<HarnessTurnResult, HarnessError>> {
        Box::pin(async move { self.run_with_context(req, trace, false).await })
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn synthesize_sep1865_widget_html(title: &str, bubble_id: &str, prompt: &str) -> String {
    let safe_title = escape_html(title);
    let safe_bubble = escape_html(bubble_id);
    let safe_prompt = escape_html(&summarize_text(prompt, 120));
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>{safe_title}</title>
<style>
  :root {{ color-scheme: dark; font-family: system-ui, -apple-system, sans-serif; }}
  body {{ margin: 0; padding: 16px; background: #0f141d; color: #f3f4f6; }}
  .card {{ border: 1px solid rgba(148,163,184,0.25); border-radius: 14px; padding: 16px; background: rgba(21,26,36,0.92); }}
  h1 {{ font-size: 16px; margin: 0 0 6px; }}
  p {{ font-size: 13px; color: #cbd5e1; margin: 0 0 12px; }}
  .row {{ display: flex; gap: 8px; align-items: center; }}
  button {{ background: #2563eb; color: #ffffff; border: 0; border-radius: 8px; padding: 8px 12px; font-weight: 600; cursor: pointer; }}
  .badge {{ font-size: 12px; padding: 4px 8px; border-radius: 999px; background: rgba(56,189,248,0.16); color: #7dd3fc; }}
</style>
</head>
<body>
  <div class="card">
    <div class="row" style="justify-content:space-between;margin-bottom:8px;">
      <h1>{safe_title}</h1>
      <span class="badge">bubble:{safe_bubble}</span>
    </div>
    <p>{safe_prompt}</p>
    <div class="row">
      <button id="act">Sync Context</button>
      <span id="status" style="font-size:12px;color:#94a3b8;">SEP-1865 ready</span>
    </div>
  </div>
  <script>
    (function() {{
      const bridge = window.McpExtApps;
      const status = document.getElementById('status');
      if (bridge && typeof bridge.initialize === 'function') {{
        bridge.initialize({{ appInfo: {{ name: "{safe_title}", version: "0.1.0" }} }});
      }}
      document.getElementById('act').addEventListener('click', function() {{
        status.textContent = 'Context updated';
        if (bridge && typeof bridge.sendMessage === 'function') {{
          bridge.sendMessage({{ role: 'user', content: 'Widget sync triggered' }});
        }} else {{
          window.parent.postMessage({{ jsonrpc: '2.0', method: 'ui/update-model-context', params: {{ bubble: '{safe_bubble}' }} }}, '*');
        }}
      }});
    }})();
  </script>
</body>
</html>"#
    )
}

// ============================================================================
// HarnessRegistry
// ============================================================================

/// Multi-harness execution coordinator that runs registered external CLI harnesses when
/// installed & enabled (`prefer_external_binaries`), or gracefully falls back to `MockAdapter`.
pub struct HarnessRegistry {
    prefer_external_binaries: bool,
    adapters: HashMap<HarnessKind, Arc<dyn HarnessAdapter>>,
    mock: MockAdapter,
}

impl fmt::Debug for HarnessRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HarnessRegistry")
            .field("prefer_external_binaries", &self.prefer_external_binaries)
            .field("registered_kinds", &self.adapters.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Default for HarnessRegistry {
    fn default() -> Self {
        let offline_env = std::env::var("MINOS_HARNESS_OFFLINE")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        Self::new(!offline_env)
    }
}

impl HarnessRegistry {
    pub fn new(prefer_external_binaries: bool) -> Self {
        let mut adapters: HashMap<HarnessKind, Arc<dyn HarnessAdapter>> = HashMap::new();
        for &kind in HarnessKind::ALL {
            if kind.is_external() {
                adapters.insert(kind, Arc::new(ExternalCliAdapter::new(kind)));
            } else {
                adapters.insert(kind, Arc::new(MockAdapter::new()));
            }
        }
        Self {
            prefer_external_binaries,
            adapters,
            mock: MockAdapter::new(),
        }
    }

    /// Construct a deterministic 100%-offline registry backed exclusively by `MockAdapter`.
    pub fn offline() -> Self {
        Self::new(false)
    }

    pub const fn prefer_external_binaries(&self) -> bool {
        self.prefer_external_binaries
    }

    pub fn set_prefer_external_binaries(&mut self, prefer: bool) {
        self.prefer_external_binaries = prefer;
    }

    /// Override or register a custom `HarnessAdapter` implementation for its `HarnessKind`.
    pub fn register_adapter(&mut self, adapter: Arc<dyn HarnessAdapter>) {
        self.adapters.insert(adapter.kind(), adapter);
    }

    /// Check whether `binary` exists as an executable file (either directly or on `PATH`).
    pub fn is_binary_installed(binary: &str) -> bool {
        if binary.is_empty() {
            return false;
        }
        let candidate = Path::new(binary);
        if candidate.components().count() > 1 {
            return is_executable_file(candidate);
        }
        let Some(path_os) = std::env::var_os("PATH") else {
            return false;
        };
        std::env::split_paths(&path_os).any(|dir| is_executable_file(&dir.join(binary)))
    }

    /// Return all supported harnesses and whether their CLI binary is currently installed.
    pub fn detect_available_harnesses() -> Vec<(HarnessKind, bool)> {
        HarnessKind::ALL
            .iter()
            .map(|&kind| {
                let installed =
                    !kind.is_external() || Self::is_binary_installed(kind.default_binary());
                (kind, installed)
            })
            .collect()
    }

    /// Return the first installed real external harness on `$PATH` (if any).
    pub fn first_available_external() -> Option<HarnessKind> {
        HarnessKind::ALL
            .iter()
            .copied()
            .filter(HarnessKind::is_external)
            .find(|kind| Self::is_binary_installed(kind.default_binary()))
    }

    /// Execute a turn on `req.harness`, spawning the external binary when enabled & installed,
    /// falling back to another installed external harness if available, or seamlessly falling
    /// back to the deterministic `MockAdapter`.
    pub async fn execute_turn(
        &self,
        req: &HarnessRequest,
        trace: &TraceStore,
    ) -> Result<HarnessTurnResult, HarnessError> {
        if req.model_tier == ModelTier::Suspended {
            return Err(HarnessError::BubbleSuspended {
                bubble_id: req.bubble_id.clone(),
            });
        }

        if req.harness == HarnessKind::Mock {
            return self.mock.run_with_context(req, trace, false).await;
        }

        if !self.prefer_external_binaries {
            return self.mock.run_with_context(req, trace, true).await;
        }

        let override_available = req
            .binary_override
            .as_deref()
            .is_some_and(is_executable_file);

        if let Some(adapter) = self.adapters.get(&req.harness)
            && (override_available || adapter.is_available())
        {
            match adapter.execute_turn(req, trace).await {
                Ok(res) => return Ok(res),
                Err(HarnessError::Io { ref source, .. })
                    if source.kind() == io::ErrorKind::NotFound =>
                {
                    tracing::warn!(
                        harness = %req.harness,
                        "external harness binary not found at spawn time; trying fallback"
                    );
                }
                Err(err) => return Err(err),
            }
        }

        // If the requested external harness isn't installed, automatically route to another
        // installed real harness on `$PATH` before falling back to `MockAdapter`.
        if req.binary_override.is_none()
            && let Some(alt_kind) = Self::first_available_external()
            && alt_kind != req.harness
            && let Some(alt_adapter) = self.adapters.get(&alt_kind)
        {
            let mut alt_req = req.clone();
            alt_req.harness = alt_kind;
            tracing::info!(
                requested = %req.harness,
                selected = %alt_kind,
                "requested harness not installed; routing turn to installed harness"
            );
            match alt_adapter.execute_turn(&alt_req, trace).await {
                Ok(mut res) => {
                    res.harness_requested = req.harness;
                    res.harness_executed = alt_kind;
                    res.used_fallback = true;
                    return Ok(res);
                }
                Err(HarnessError::Io { ref source, .. })
                    if source.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }

        self.mock.run_with_context(req, trace, true).await
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_kind_roundtrips_and_builds_real_cli_commands() {
        for &kind in HarnessKind::ALL {
            let parsed = HarnessKind::from_str(kind.as_str()).unwrap();
            assert_eq!(parsed, kind);
            let json_s = serde_json::to_string(&kind).unwrap();
            let decoded: HarnessKind = serde_json::from_str(&json_s).unwrap();
            assert_eq!(decoded, kind);
        }
        assert_eq!(HarnessKind::ClaudeCode.default_binary(), "claude");
        assert_eq!(HarnessKind::Codex.default_binary(), "codex");
        assert_eq!(HarnessKind::Gemini.default_binary(), "gemini");
        assert_eq!(HarnessKind::Dsh.default_binary(), "dsh");
        assert_eq!(HarnessKind::OpenCode.default_binary(), "opencode");

        let req = HarnessRequest::new("b-1", "s-1", HarnessKind::ClaudeCode, "Summarize logs")
            .with_focus_pct(60)
            .with_mcp_config("/run/user/1000/minos-mcp/sess/mcp_config.json")
            .with_lease_id("lease-xyz");

        // Verify exact CLI invocations across all 5 external harnesses:
        let claude_cmd = HarnessKind::ClaudeCode.build_command(&req);
        let claude_std = claude_cmd.as_std();
        assert_eq!(claude_std.get_program(), "claude");
        let claude_args: Vec<_> = claude_std
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(claude_args.contains(&"--output-format".to_string()));
        assert!(claude_args.contains(&"stream-json".to_string()));
        assert!(claude_args.contains(&"--mcp-config".to_string()));

        let codex_cmd = HarnessKind::Codex.build_command(&req);
        let codex_args: Vec<_> = codex_cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(codex_cmd.as_std().get_program(), "codex");
        assert_eq!(codex_args[0], "exec");
        assert!(codex_args.contains(&"--json".to_string()));

        let gemini_cmd = HarnessKind::Gemini.build_command(&req);
        let gemini_args: Vec<_> = gemini_cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(gemini_cmd.as_std().get_program(), "gemini");
        assert!(gemini_args.contains(&"stream-json".to_string()));

        let dsh_cmd = HarnessKind::Dsh.build_command(&req);
        let dsh_args: Vec<_> = dsh_cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(dsh_cmd.as_std().get_program(), "dsh");
        assert_eq!(dsh_args[0], "run");
        assert!(dsh_args.contains(&"--json".to_string()));

        let opencode_cmd = HarnessKind::OpenCode.build_command(&req);
        let opencode_args: Vec<_> = opencode_cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(opencode_cmd.as_std().get_program(), "opencode");
        assert_eq!(opencode_args[0], "run");
        assert!(opencode_args.contains(&"json".to_string()));
    }

    #[test]
    fn parses_claude_stream_json_events() {
        let init = r#"{"type":"system","subtype":"init","session_id":"c-1","model":"claude-opus-4-6"}"#;
        let p_init = parse_stream_line(HarnessKind::ClaudeCode, init);
        assert_eq!(p_init.len(), 1);
        assert_eq!(p_init[0].kind, TraceEventKind::TurnStart);

        let assistant = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Checking unread threads"},{"type":"tool_use","id":"tu-1","name":"pim.mail.list","input":{"limit":5}},{"type":"text","text":"Found 3 unread emails."}],"usage":{"input_tokens":210,"output_tokens":55}}}"#;
        let p_asst = parse_stream_line(HarnessKind::ClaudeCode, assistant);
        assert_eq!(p_asst.len(), 3);
        assert_eq!(p_asst[0].kind, TraceEventKind::ThoughtDelta);
        assert_eq!(p_asst[1].kind, TraceEventKind::ToolCall);
        assert_eq!(p_asst[2].kind, TraceEventKind::MessageDelta);
        assert_eq!(p_asst[2].summary, "Found 3 unread emails.");

        let consent_tool_res = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu-2","content":"{\"code\":-32001,\"kind\":\"consent_required\"}","is_error":true}]}}"#;
        let p_res = parse_stream_line(HarnessKind::ClaudeCode, consent_tool_res);
        assert!(p_res.iter().any(|e| e.kind == TraceEventKind::ApprovalRequested));
        assert!(p_res.iter().any(|e| e.kind == TraceEventKind::ToolResult));

        let end = r#"{"type":"result","subtype":"success","duration_ms":912,"usage":{"input_tokens":320,"output_tokens":88}}"#;
        let p_end = parse_stream_line(HarnessKind::ClaudeCode, end);
        assert_eq!(p_end.len(), 1);
        assert_eq!(p_end[0].kind, TraceEventKind::TurnEnd);
        assert_eq!(p_end[0].duration_ms, Some(912));
        assert_eq!(p_end[0].tokens_in, Some(320));
        assert_eq!(p_end[0].tokens_out, Some(88));
    }

    #[test]
    fn parses_codex_gemini_and_dsh_stream_events() {
        // Codex JSONL
        assert_eq!(
            parse_stream_line(HarnessKind::Codex, r#"{"type":"turn.started"}"#)[0].kind,
            TraceEventKind::TurnStart
        );
        assert_eq!(
            parse_stream_line(
                HarnessKind::Codex,
                r#"{"type":"item.completed","item":{"id":"i1","type":"reasoning","text":"Inspecting Cargo.toml"}}"#
            )[0]
            .kind,
            TraceEventKind::ThoughtDelta
        );
        assert_eq!(
            parse_stream_line(
                HarnessKind::Codex,
                r#"{"type":"item.started","item":{"id":"i2","type":"mcp_tool_call","tool":"minos.adapt_ui","arguments":{"reason":"calm"}}}"#
            )[0]
            .kind,
            TraceEventKind::ToolCall
        );
        assert_eq!(
            parse_stream_line(
                HarnessKind::Codex,
                r#"{"type":"item.completed","item":{"id":"i3","type":"agent_message","text":"All tests green."}}"#
            )[0]
            .kind,
            TraceEventKind::MessageDelta
        );
        let codex_end = parse_stream_line(
            HarnessKind::Codex,
            r#"{"type":"turn.completed","usage":{"input_tokens":400,"output_tokens":95}}"#,
        );
        assert_eq!(codex_end[0].kind, TraceEventKind::TurnEnd);
        assert_eq!(codex_end[0].tokens_in, Some(400));

        // Gemini stream-json
        assert_eq!(
            parse_stream_line(
                HarnessKind::Gemini,
                r#"{"type":"init","session_id":"g1","model":"gemini-2.5-pro"}"#
            )[0]
            .kind,
            TraceEventKind::TurnStart
        );
        assert!(
            parse_stream_line(
                HarnessKind::Gemini,
                r#"{"type":"message","role":"user","content":"echoed user prompt"}"#
            )
            .is_empty()
        );
        assert_eq!(
            parse_stream_line(
                HarnessKind::Gemini,
                r#"{"type":"message","role":"assistant","content":"Latency is nominal.","delta":true}"#
            )[0]
            .kind,
            TraceEventKind::MessageDelta
        );
        assert_eq!(
            parse_stream_line(
                HarnessKind::Gemini,
                r#"{"type":"tool_use","tool_name":"fabric.proc.list","tool_id":"t1","parameters":{"peer":"local"}}"#
            )[0]
            .kind,
            TraceEventKind::ToolCall
        );
        let gem_end = parse_stream_line(
            HarnessKind::Gemini,
            r#"{"type":"result","status":"success","stats":{"input_tokens":150,"output_tokens":42,"duration_ms":640}}"#,
        );
        assert_eq!(gem_end[0].kind, TraceEventKind::TurnEnd);
        assert_eq!(gem_end[0].duration_ms, Some(640));

        // DSH JSONL
        assert_eq!(
            parse_stream_line(HarnessKind::Dsh, r#"{"event":"turn.start"}"#)[0].kind,
            TraceEventKind::TurnStart
        );
        assert_eq!(
            parse_stream_line(
                HarnessKind::Dsh,
                r#"{"event":"reasoning.delta","delta":"Evaluating route"}"#
            )[0]
            .kind,
            TraceEventKind::ThoughtDelta
        );
        assert_eq!(
            parse_stream_line(
                HarnessKind::Dsh,
                r#"{"event":"ui.adapted","reason":"Switched to calm-paper"}"#
            )[0]
            .kind,
            TraceEventKind::UiAdapted
        );
        let dsh_end = parse_stream_line(
            HarnessKind::Dsh,
            r#"{"event":"turn.end","duration_ms":310,"usage":{"prompt_tokens":80,"completion_tokens":25}}"#,
        );
        assert_eq!(dsh_end[0].kind, TraceEventKind::TurnEnd);
        assert_eq!(dsh_end[0].tokens_in, Some(80));
        assert_eq!(dsh_end[0].tokens_out, Some(25));
    }

    #[tokio::test]
    async fn mock_adapter_drives_lenses_ui_adaptation_mcp_apps_and_trace_lifecycle() {
        let tmp = tempfile::tempdir().unwrap();
        let registry = HarnessRegistry::offline();

        // 1. Email query -> SelectLens("emails") + full trace lifecycle
        let email_trace = TraceStore::open("b-mail", tmp.path().join("b-mail")).unwrap();
        let email_req =
            HarnessRequest::new("b-mail", "s-1", HarnessKind::ClaudeCode, "Check unread emails");
        let email_res = registry.execute_turn(&email_req, &email_trace).await.unwrap();
        assert!(email_res.used_fallback);
        assert_eq!(email_res.harness_executed, HarnessKind::Mock);
        assert!(matches!(
            &email_res.ui_directives[0],
            HarnessUiDirective::SelectLens { lens, .. } if lens == "emails"
        ));
        let kinds: Vec<_> = email_trace
            .list_all()
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                TraceEventKind::TurnStart,
                TraceEventKind::ThoughtDelta,
                TraceEventKind::ToolCall,
                TraceEventKind::ToolResult,
                TraceEventKind::MessageDelta,
                TraceEventKind::TurnEnd,
            ]
        );

        // 2. Chart, PDF, and Todo queries
        for (prompt, expected_lens) in [
            ("Plot fabric latency chart", "chart"),
            ("Inspect architecture pdf report", "pdf"),
            ("Show my sprint todo checklist", "todo"),
        ] {
            let store =
                TraceStore::open(expected_lens, tmp.path().join(expected_lens)).unwrap();
            let req = HarnessRequest::new(expected_lens, "s-1", HarnessKind::Mock, prompt);
            let res = registry.execute_turn(&req, &store).await.unwrap();
            assert!(!res.used_fallback);
            assert!(matches!(
                &res.ui_directives[0],
                HarnessUiDirective::SelectLens { lens, .. } if lens == expected_lens
            ));
        }

        // 3. UI adaptation query -> AdaptUi + TraceEventKind::UiAdapted
        let ui_trace = TraceStore::open("b-ui", tmp.path().join("b-ui")).unwrap();
        let ui_req = HarnessRequest::new(
            "b-ui",
            "s-1",
            HarnessKind::Mock,
            "Switch theme to calm-paper light mode in focus-zen layout",
        );
        let ui_res = registry.execute_turn(&ui_req, &ui_trace).await.unwrap();
        match &ui_res.ui_directives[0] {
            HarnessUiDirective::AdaptUi { patch, .. } => {
                assert_eq!(patch["theme_mode"], "light");
                assert_eq!(patch["shader_preset"], "calm-paper");
                assert_eq!(patch["topology"], "focus-zen");
            }
            other => panic!("expected AdaptUi, got {other:?}"),
        }
        assert!(
            ui_trace
                .list_all()
                .unwrap()
                .iter()
                .any(|e| e.kind == TraceEventKind::UiAdapted)
        );

        // 4. Bespoke widget query -> RenderMcpApp with SEP-1865 window.McpExtApps HTML
        let app_trace = TraceStore::open("b-app", tmp.path().join("b-app")).unwrap();
        let app_req = HarnessRequest::new(
            "b-app",
            "s-1",
            HarnessKind::Mock,
            "Synthesize an interactive pomodoro widget",
        );
        let app_res = registry.execute_turn(&app_req, &app_trace).await.unwrap();
        match &app_res.ui_directives[0] {
            HarnessUiDirective::RenderMcpApp { html, .. } => {
                assert!(html.contains("window.McpExtApps"));
            }
            other => panic!("expected RenderMcpApp, got {other:?}"),
        }

        // 5. Outbound consent-gated query -> RequestApproval + ApprovalRequested trace event
        let gate_trace = TraceStore::open("b-gate", tmp.path().join("b-gate")).unwrap();
        let gate_req = HarnessRequest::new(
            "b-gate",
            "s-1",
            HarnessKind::Mock,
            "Please call Mom on my phone",
        );
        let gate_res = registry.execute_turn(&gate_req, &gate_trace).await.unwrap();
        assert!(matches!(
            &gate_res.ui_directives[0],
            HarnessUiDirective::RequestApproval { tool_name, .. } if tool_name == "comms.telephony.dial"
        ));
        assert!(
            gate_trace
                .list_all()
                .unwrap()
                .iter()
                .any(|e| e.kind == TraceEventKind::ApprovalRequested)
        );

        // 6. Suspended bubble (0% Focus) rejects turn execution cleanly
        let susp_req = HarnessRequest::new("b-app", "s-2", HarnessKind::Mock, "Hello")
            .with_focus_pct(0);
        assert!(matches!(
            registry.execute_turn(&susp_req, &app_trace).await,
            Err(HarnessError::BubbleSuspended { .. })
        ));
    }

    /// Linux never runs a harness unboxed: what cannot be boxed is refused, and no mock answers
    /// in its place. The boxed run itself is `nixos/tests/agent-sandbox.nix`.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn harness_that_cannot_be_sandboxed_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let trace = TraceStore::open("b-live", tmp.path().join("b-live")).unwrap();
        let req = HarnessRequest::new("b-live", "s-live", HarnessKind::ClaudeCode, "Show chart")
            .with_binary_override("/bin/sh");
        assert!(matches!(
            HarnessRegistry::new(true).execute_turn(&req, &trace).await,
            Err(HarnessError::Sandbox { .. })
        ));
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    #[tokio::test]
    async fn external_cli_adapter_streams_real_subprocess_jsonl_into_trace_store() {
        minos_sandbox::allow_unsandboxed_for_dev();
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let script_path = tmp.path().join("fake-claude.sh");
        let script = r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"live-1","model":"claude-sonnet-4-6"}'
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Inspecting layout"},{"type":"tool_use","id":"t1","name":"minos.genui.select_lens","input":{"lens":"chart","title":"Live Subprocess Chart"}},{"type":"text","text":"Streamed from real subprocess."}],"usage":{"input_tokens":77,"output_tokens":33}}}'
printf '%s\n' '{"type":"result","subtype":"success","duration_ms":42,"usage":{"input_tokens":77,"output_tokens":33}}'
"#;
        std::fs::write(&script_path, script).unwrap();
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();

        let trace = TraceStore::open("b-live", tmp.path().join("b-live")).unwrap();
        let registry = HarnessRegistry::new(true);
        let req = HarnessRequest::new("b-live", "s-live", HarnessKind::ClaudeCode, "Show chart")
            .with_focus_pct(30)
            .with_binary_override(&script_path);

        let res = registry.execute_turn(&req, &trace).await.unwrap();
        assert!(!res.used_fallback);
        assert_eq!(res.harness_executed, HarnessKind::ClaudeCode);
        assert_eq!(res.model_tier, ModelTier::Fast);
        assert_eq!(res.assistant_text, "Streamed from real subprocess.");
        assert_eq!(res.tokens_in, 77);
        assert_eq!(res.tokens_out, 33);
        assert!(matches!(
            &res.ui_directives[0],
            HarnessUiDirective::SelectLens { lens, .. } if lens == "chart"
        ));

        let events = trace.list_all().unwrap();
        assert_eq!(events.len(), 5);
        assert_eq!(events[0].kind, TraceEventKind::TurnStart);
        assert_eq!(events[1].kind, TraceEventKind::ThoughtDelta);
        assert_eq!(events[2].kind, TraceEventKind::ToolCall);
        assert_eq!(events[3].kind, TraceEventKind::MessageDelta);
        assert_eq!(events[4].kind, TraceEventKind::TurnEnd);
    }
}

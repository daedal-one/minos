//! API-backed LLM client and 3-step first-run onboarding for MinOS.
//!
//! Supports Gemini, Anthropic Claude, and OpenAI / OpenAI-compatible endpoints.
//! Credentials are stored user-privately (`0600`) at `~/.config/minos/agent.json`.

use crate::intent::IntentMode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Gemini,
    Claude,
    OpenAiCompatible,
}

impl ProviderKind {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Gemini => "Google Gemini",
            Self::Claude => "Anthropic Claude",
            Self::OpenAiCompatible => "OpenAI / Compatible",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Gemini => "gemini-2.5-flash",
            Self::Claude => "claude-sonnet-4-20250514",
            Self::OpenAiCompatible => "gpt-4o-mini",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::Gemini => "https://generativelanguage.googleapis.com",
            Self::Claude => "https://api.anthropic.com",
            Self::OpenAiCompatible => "https://api.openai.com/v1",
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentConfig {
    #[serde(default = "default_true")]
    pub ai_enabled: bool,
    pub provider: ProviderKind,
    pub api_key: String,
    pub model: String,
    pub base_url: String,
    pub intent_mode: IntentMode,
    pub always_confirm_comms: bool,
    pub voice_auto_offload: bool,
}

impl AgentConfig {
    pub fn default_for(provider: ProviderKind, api_key: String) -> Self {
        Self {
            ai_enabled: true,
            provider,
            api_key,
            model: provider.default_model().into(),
            base_url: provider.default_base_url().into(),
            intent_mode: IntentMode::Automatic,
            always_confirm_comms: true,
            voice_auto_offload: true,
        }
    }

    pub fn default_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        PathBuf::from(home).join(".config/minos/agent.json")
    }

    pub fn load_from(path: &Path) -> std::io::Result<Option<Self>> {
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(path)?;
        let cfg = serde_json::from_str(&raw).map_err(std::io::Error::other)?;
        Ok(Some(cfg))
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(path, data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }
}

/// 3-step zero-jargon onboarding state embedded right inside `minos-launcher`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OnboardingStep {
    /// Step 1: Pick Gemini, Claude, or OpenAI-compatible.
    ChooseProvider,
    /// Step 2: Enter masked API key (+ optional model/URL) and test connection.
    ConfigureKey {
        provider: ProviderKind,
        api_key: String,
        model: String,
        base_url: String,
        test_status: Option<ConnectionTestStatus>,
    },
    /// Step 3: Confirm MinOS trust & voice defaults before saving.
    TrustDefaults {
        config: AgentConfig,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionTestStatus {
    Testing,
    Ok { latency_ms: u64 },
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LlmReply {
    Text(String),
    ToolCalls {
        assistant_text: Option<String>,
        calls: Vec<ToolCall>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("provider returned {status}: {body}")]
    ApiStatus { status: u16, body: String },
    #[error("unexpected response payload: {0}")]
    Parse(String),
}

pub struct LlmClient {
    config: AgentConfig,
    http: reqwest::Client,
}

impl LlmClient {
    pub fn new(config: AgentConfig) -> Self {
        Self {
            config,
            http: reqwest::Client::new(),
        }
    }

    pub fn config(&self) -> &AgentConfig {
        &self.config
    }

    /// Build the provider-specific request URL, headers, and JSON body.
    pub fn build_request_body(
        &self,
        system_prompt: &str,
        user_prompt: &str,
        tools: &[ToolDefinition],
    ) -> (String, Value) {
        match self.config.provider {
            ProviderKind::Gemini => {
                let url = format!(
                    "{}/v1beta/models/{}:generateContent?key={}",
                    self.config.base_url.trim_end_matches('/'),
                    self.config.model,
                    self.config.api_key
                );
                let decls: Vec<Value> = tools
                    .iter()
                    .map(|t| {
                        json!({
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.input_schema
                        })
                    })
                    .collect();
                let mut body = json!({
                    "systemInstruction": { "parts": [{ "text": system_prompt }] },
                    "contents": [{ "role": "user", "parts": [{ "text": user_prompt }] }]
                });
                if !decls.is_empty() {
                    body["tools"] = json!([{ "functionDeclarations": decls }]);
                }
                (url, body)
            }
            ProviderKind::Claude => {
                let url = format!("{}/v1/messages", self.config.base_url.trim_end_matches('/'));
                let claude_tools: Vec<Value> = tools
                    .iter()
                    .map(|t| {
                        json!({
                            "name": t.name,
                            "description": t.description,
                            "input_schema": t.input_schema
                        })
                    })
                    .collect();
                let mut body = json!({
                    "model": self.config.model,
                    "max_tokens": 1024,
                    "system": system_prompt,
                    "messages": [{ "role": "user", "content": user_prompt }]
                });
                if !claude_tools.is_empty() {
                    body["tools"] = json!(claude_tools);
                }
                (url, body)
            }
            ProviderKind::OpenAiCompatible => {
                let url = format!(
                    "{}/chat/completions",
                    self.config.base_url.trim_end_matches('/')
                );
                let oai_tools: Vec<Value> = tools
                    .iter()
                    .map(|t| {
                        json!({
                            "type": "function",
                            "function": {
                                "name": t.name,
                                "description": t.description,
                                "parameters": t.input_schema
                            }
                        })
                    })
                    .collect();
                let mut body = json!({
                    "model": self.config.model,
                    "messages": [
                        { "role": "system", "content": system_prompt },
                        { "role": "user", "content": user_prompt }
                    ]
                });
                if !oai_tools.is_empty() {
                    body["tools"] = json!(oai_tools);
                }
                (url, body)
            }
        }
    }

    /// Parse a provider JSON response into a unified `LlmReply`.
    pub fn parse_response(&self, payload: &Value) -> Result<LlmReply, LlmError> {
        match self.config.provider {
            ProviderKind::Gemini => {
                let candidate = &payload["candidates"][0];
                let Some(parts) = candidate["content"]["parts"].as_array() else {
                    let reason = candidate["finishReason"]
                        .as_str()
                        .or_else(|| payload["promptFeedback"]["blockReason"].as_str())
                        .unwrap_or("empty response");
                    return Err(LlmError::Parse(format!(
                        "Gemini returned no content parts ({reason})"
                    )));
                };
                let mut calls = Vec::new();
                let mut text_parts = Vec::new();
                for (idx, p) in parts.iter().enumerate() {
                    if p.get("thought").and_then(Value::as_bool) == Some(true) {
                        continue;
                    }
                    if let Some(fc) = p.get("functionCall").filter(|v| v.is_object()) {
                        let name = fc["name"].as_str().unwrap_or_default();
                        if !name.is_empty() {
                            calls.push(ToolCall {
                                id: format!("gemini-call-{idx}"),
                                name: name.into(),
                                arguments: fc.get("args").cloned().unwrap_or_else(|| json!({})),
                            });
                        }
                    } else if let Some(t) = p.get("text").and_then(Value::as_str) {
                        if !t.is_empty() {
                            text_parts.push(t.to_string());
                        }
                    }
                }
                if !calls.is_empty() {
                    let assistant_text = (!text_parts.is_empty()).then(|| text_parts.join("\n"));
                    Ok(LlmReply::ToolCalls {
                        assistant_text,
                        calls,
                    })
                } else {
                    Ok(LlmReply::Text(text_parts.join("\n")))
                }
            }
            ProviderKind::Claude => {
                let content = payload["content"]
                    .as_array()
                    .ok_or_else(|| LlmError::Parse("missing content array".into()))?;
                let mut calls = Vec::new();
                let mut text_parts = Vec::new();
                for block in content {
                    match block["type"].as_str() {
                        Some("tool_use") => {
                            calls.push(ToolCall {
                                id: block["id"].as_str().unwrap_or_default().into(),
                                name: block["name"].as_str().unwrap_or_default().into(),
                                arguments: block.get("input").cloned().unwrap_or_else(|| json!({})),
                            });
                        }
                        Some("text") => {
                            if let Some(t) = block["text"].as_str() {
                                text_parts.push(t.to_string());
                            }
                        }
                        _ => {}
                    }
                }
                if !calls.is_empty() {
                    let assistant_text = (!text_parts.is_empty()).then(|| text_parts.join("\n"));
                    Ok(LlmReply::ToolCalls {
                        assistant_text,
                        calls,
                    })
                } else {
                    Ok(LlmReply::Text(text_parts.join("\n")))
                }
            }
            ProviderKind::OpenAiCompatible => {
                let msg = &payload["choices"][0]["message"];
                if let Some(tc) = msg.get("tool_calls").and_then(Value::as_array) {
                    if !tc.is_empty() {
                        let calls = tc
                            .iter()
                            .map(|c| {
                                let raw_args = c["function"]["arguments"].as_str().unwrap_or("{}");
                                let arguments =
                                    serde_json::from_str(raw_args).unwrap_or_else(|_| json!({}));
                                ToolCall {
                                    id: c["id"].as_str().unwrap_or_default().into(),
                                    name: c["function"]["name"].as_str().unwrap_or_default().into(),
                                    arguments,
                                }
                            })
                            .collect();
                        let assistant_text = msg["content"].as_str().map(ToString::to_string);
                        return Ok(LlmReply::ToolCalls {
                            assistant_text,
                            calls,
                        });
                    }
                }
                let text = msg["content"].as_str().unwrap_or_default().to_string();
                Ok(LlmReply::Text(text))
            }
        }
    }

    pub async fn complete(
        &self,
        system_prompt: &str,
        user_prompt: &str,
        tools: &[ToolDefinition],
    ) -> Result<LlmReply, LlmError> {
        let (url, body) = self.build_request_body(system_prompt, user_prompt, tools);
        let mut req = self.http.post(&url).json(&body);
        match self.config.provider {
            ProviderKind::Gemini => {}
            ProviderKind::Claude => {
                req = req
                    .header("x-api-key", &self.config.api_key)
                    .header("anthropic-version", "2023-06-01");
            }
            ProviderKind::OpenAiCompatible => {
                req = req.bearer_auth(&self.config.api_key);
            }
        }
        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(LlmError::ApiStatus {
                status: status.as_u16(),
                body: text,
            });
        }
        let payload: Value =
            serde_json::from_str(&text).map_err(|e| LlmError::Parse(e.to_string()))?;
        self.parse_response(&payload)
    }

    /// Lightweight connectivity probe used by Step 2 of onboarding ("Test Connection").
    pub async fn test_connection(&self) -> Result<u64, LlmError> {
        let start = std::time::Instant::now();
        let _ = self
            .complete("Reply with ok.", "ping", &[])
            .await?;
        Ok(start.elapsed().as_millis() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_saves_with_0600_permissions_and_roundtrips() {
        let tmp = std::env::temp_dir().join(format!("minos-llm-cfg-{}.json", std::process::id()));
        let cfg = AgentConfig::default_for(ProviderKind::Gemini, "secret-test-key".into());
        cfg.save_to(&tmp).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&tmp).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let loaded = AgentConfig::load_from(&tmp).unwrap().unwrap();
        assert_eq!(loaded, cfg);
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn parses_tool_calls_from_gemini_claude_and_openai() {
        let gemini = LlmClient::new(AgentConfig::default_for(ProviderKind::Gemini, "k".into()));
        let g_reply = gemini
            .parse_response(&json!({
                "candidates": [{
                    "content": {
                        "parts": [{
                            "functionCall": {
                                "name": "sys.media.ctl",
                                "args": { "command": "pause" }
                            }
                        }]
                    }
                }]
            }))
            .unwrap();
        assert!(matches!(g_reply, LlmReply::ToolCalls { calls, .. } if calls[0].name == "sys.media.ctl"));

        let claude = LlmClient::new(AgentConfig::default_for(ProviderKind::Claude, "k".into()));
        let c_reply = claude
            .parse_response(&json!({
                "content": [{
                    "type": "tool_use",
                    "id": "toolu_1",
                    "name": "fabric.proc.list",
                    "input": { "peer": "builder" }
                }]
            }))
            .unwrap();
        assert!(matches!(c_reply, LlmReply::ToolCalls { calls, .. } if calls[0].name == "fabric.proc.list"));

        let oai = LlmClient::new(AgentConfig::default_for(
            ProviderKind::OpenAiCompatible,
            "k".into(),
        ));
        let o_reply = oai
            .parse_response(&json!({
                "choices": [{
                    "message": {
                        "tool_calls": [{
                            "id": "call_1",
                            "function": {
                                "name": "comms.telephony.dial",
                                "arguments": "{\"target\":\"Mom\"}"
                            }
                        }]
                    }
                }]
            }))
            .unwrap();
        assert!(matches!(o_reply, LlmReply::ToolCalls { calls, .. } if calls[0].name == "comms.telephony.dial"));
    }

    #[test]
    fn gemini_parser_skips_thought_parts_and_null_function_call() {
        let gemini = LlmClient::new(AgentConfig::default_for(ProviderKind::Gemini, "k".into()));
        let reply = gemini
            .parse_response(&json!({
                "candidates": [{
                    "content": {
                        "parts": [
                            { "thought": true, "text": "internal reasoning..." },
                            { "text": "Here are your apps.", "functionCall": null }
                        ]
                    }
                }]
            }))
            .unwrap();
        assert_eq!(reply, LlmReply::Text("Here are your apps.".into()));
    }
}

//! `craft.*` provider — bridges ArtCraft native CLI/MCP servers AND live
//! running GUI instances (`PhotoCraft`, `VectorCraft`, `WordCraft`, `PdfCraft`)
//! under UXP RID & capability scoping, with zero patches to the apps.

use crate::policy::{ConsentTier, ToolDomain};
use crate::providers::{ProviderError, ToolProvider, ToolSpec};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

const DEFAULT_CONTROL_PORTS: &[(&str, u16)] = &[
    ("photocraft", 41701),
    ("vectorcraft", 41702),
    ("wordcraft", 41703),
    ("pdfcraft", 41704),
];

pub struct CraftProvider {
    apps: Vec<String>,
}

impl Default for CraftProvider {
    fn default() -> Self {
        Self::new(vec![
            "photocraft".into(),
            "vectorcraft".into(),
            "wordcraft".into(),
            "pdfcraft".into(),
        ])
    }
}

impl CraftProvider {
    pub fn new(apps: Vec<String>) -> Self {
        Self { apps }
    }
}

fn control_endpoint(app: &str) -> Option<(SocketAddr, String)> {
    let upper = app.to_uppercase();
    let port = std::env::var(format!("{upper}_CONTROL_PORT"))
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .or_else(|| {
            DEFAULT_CONTROL_PORTS
                .iter()
                .find(|&&(name, _)| name == app)
                .map(|&(_, p)| p)
        })?;
    let token = std::env::var(format!("{upper}_CONTROL_TOKEN"))
        .ok()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            let path = std::env::var(format!("{upper}_CONTROL_TOKEN_FILE"))
                .ok()
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var("XDG_RUNTIME_DIR")
                        .ok()
                        .map(|d| PathBuf::from(d).join("minos-hud").join(format!("{app}.token")))
                })?;
            std::fs::read_to_string(path).ok()
        })?
        .trim()
        .to_string();
    if token.is_empty() {
        return None;
    }
    Some((SocketAddr::from(([127, 0, 0, 1], port)), token))
}

fn live_control_call(app: &str, method: &str, params: Value) -> Result<Value, ProviderError> {
    let (addr, token) = control_endpoint(app).ok_or_else(|| {
        ProviderError::Unavailable(format!(
            "no live control token/port configured for {app}"
        ))
    })?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(300))
        .map_err(|e| ProviderError::Unavailable(format!("{app} live control unreachable at {addr}: {e}")))?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(3000)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

    let auth = format!("{}\n", json!({"id": 1, "method": "auth", "params": {"token": token}}));
    stream.write_all(auth.as_bytes())?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let auth_reply: Value = serde_json::from_str(line.trim())
        .map_err(|e| ProviderError::Unavailable(format!("bad auth JSON: {e}")))?;
    if auth_reply.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(ProviderError::Unavailable(
            auth_reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("control auth failed")
                .to_string(),
        ));
    }

    let req = format!("{}\n", json!({"id": 2, "method": method, "params": params}));
    stream.write_all(req.as_bytes())?;
    line.clear();
    reader.read_line(&mut line)?;
    let reply: Value = serde_json::from_str(line.trim())
        .map_err(|e| ProviderError::Unavailable(format!("bad reply JSON: {e}")))?;
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(ProviderError::Unavailable(
            reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("control call failed")
                .to_string(),
        ))
    }
}

/// The mounted files behind the call's `rids`, which the policy engine checked against the lease.
fn rid_paths(args: &Value) -> Vec<PathBuf> {
    let root = PathBuf::from(std::env::var("UXP_ROOT").unwrap_or_else(|_| "/uxp".into()));
    let Ok(real_root) = std::fs::canonicalize(&root) else {
        return Vec::new();
    };
    args.get("rids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|rid| rid.as_str()?.strip_prefix("ux://me/"))
        .map(|rest| root.join(rest))
        .filter(|path| std::fs::canonicalize(path).is_ok_and(|real| real.starts_with(&real_root)))
        .collect()
}

impl ToolProvider for CraftProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        let mut out = Vec::new();
        for app in &self.apps {
            out.push(ToolSpec {
                name: format!("craft.{app}.invoke"),
                description: format!(
                    "Invoke a command on {app}-cli (native ArtCraft MCP/CLI) scoped to granted UXP RIDs."
                ),
                domain: ToolDomain::Craft,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string", "description": "Subcommand or MCP tool name" },
                        "rids": { "type": "array", "items": { "type": "string" } },
                        "args": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["command"]
                }),
            });
            out.push(ToolSpec {
                name: format!("craft.{app}.live_menu"),
                description: format!(
                    "List live enabled menu/command actions from the running {app} GUI window."
                ),
                domain: ToolDomain::Craft,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Optional substring filter" }
                    }
                }),
            });
            out.push(ToolSpec {
                name: format!("craft.{app}.live_invoke"),
                description: format!(
                    "Invoke a live menu or engine command by id in the running {app} GUI window."
                ),
                domain: ToolDomain::Craft,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "Menu/command id (e.g. 'filter.blur.gaussianBlur')" },
                        "method": { "type": "string", "enum": ["ui.menu.invoke", "engine.execute"] },
                        "params": { "type": "object" }
                    },
                    "required": ["id"]
                }),
            });
        }
        out
    }

    fn call(&self, tool_name: &str, peer: &str, args: &Value) -> Result<Value, ProviderError> {
        let Some(rest) = tool_name.strip_prefix("craft.") else {
            return Err(ProviderError::UnknownTool(tool_name.into()));
        };
        let Some((app, op)) = rest.split_once('.') else {
            return Err(ProviderError::UnknownTool(tool_name.into()));
        };
        if !self.apps.iter().any(|a| a == app) {
            return Err(ProviderError::UnknownTool(tool_name.into()));
        }

        if peer != "local" {
            return Err(ProviderError::Unavailable(format!(
                "remote UXP ipc/exec dispatch to '@{peer}' for '{tool_name}' not yet wired"
            )));
        }

        match op {
            "live_menu" => {
                let raw = live_control_call(app, "ui.menu.list", json!({}))
                    .or_else(|_| live_control_call(app, "engine.commands", json!({})))?;
                let filter = args
                    .get("query")
                    .and_then(Value::as_str)
                    .map(str::to_lowercase);
                if let (Some(q), Some(arr)) = (filter, raw.as_array()) {
                    let filtered: Vec<Value> = arr
                        .iter()
                        .filter(|item| {
                            let label = item.get("label").and_then(Value::as_str).unwrap_or("").to_lowercase();
                            let id = item.get("id").and_then(Value::as_str).unwrap_or("").to_lowercase();
                            label.contains(&q) || id.contains(&q)
                        })
                        .take(25)
                        .cloned()
                        .collect();
                    Ok(json!({ "app": app, "actions": filtered }))
                } else {
                    Ok(json!({ "app": app, "actions": raw }))
                }
            }
            "live_invoke" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'id'".into()))?;
                let method = args
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("ui.menu.invoke");
                if !matches!(method, "ui.menu.invoke" | "engine.execute") {
                    return Err(ProviderError::InvalidArgs(format!(
                        "unknown method '{method}'"
                    )));
                }
                let params = if method == "engine.execute" {
                    json!({
                        "command": id,
                        "params": args.get("params").cloned().unwrap_or_else(|| json!({})),
                    })
                } else {
                    json!({ "id": id })
                };
                let res = live_control_call(app, method, params)?;
                Ok(json!({ "app": app, "id": id, "result": res }))
            }
            "invoke" => {
                let cmd = args
                    .get("command")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'command'".into()))?;
                let cli_args: Vec<String> = args
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default();

                let bin = format!("{app}-cli");
                let mut all_args = vec![cmd.to_string()];
                all_args.extend(cli_args);
                let argv = crate::confine::argv(&bin, &all_args, None, rid_paths(args))?;
                let output = Command::new(&argv[0])
                    .args(&argv[1..])
                    .output()
                    .map_err(|e| ProviderError::Unavailable(format!("failed to spawn '{bin}': {e}")))?;

                Ok(json!({
                    "app": app,
                    "peer": peer,
                    "exit_code": output.status.code(),
                    "stdout": String::from_utf8_lossy(&output.stdout),
                    "stderr": String::from_utf8_lossy(&output.stderr),
                }))
            }
            _ => Err(ProviderError::UnknownTool(tool_name.into())),
        }
    }
}

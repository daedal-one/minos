//! `cosmic.*` provider — Tier A zero-patch COSMIC app integration (and Tier B
//! `libcosmic` HUD socket dispatch) under UXP RID & `ConsentTier` policy.
//!
//! Uses existing OS/toolkit seams so upstream COSMIC packages stay 100% cached
//! from `nixpkgs`:
//! - `cosmic-settings`: `cosmic-config` (`~/.config/cosmic/*`) & deep-link CLI
//! - `cosmic-player`: MPRIS2 D-Bus (`org.mpris.MediaPlayer2.*`)
//! - `cosmic-screenshot`: `cosmic-screenshot` / `xdg-desktop-portal-cosmic`
//! - `cosmic-files` / `cosmic-edit` / `cosmic-term`: UXP-resolved paths & CLI

use crate::policy::{ConsentTier, ToolDomain};
use crate::providers::{ProviderError, ToolProvider, ToolSpec};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub struct CosmicProvider {
    uxp_root: PathBuf,
}

impl CosmicProvider {
    pub fn new(uxp_root: impl Into<PathBuf>) -> Self {
        Self {
            uxp_root: uxp_root.into(),
        }
    }

    /// Resolve a `ux://me/...`, `/uxp/...`, `~`, or plain path to a local filesystem path.
    pub fn resolve_path(&self, raw: &str) -> PathBuf {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix("ux://me/") {
            return self.uxp_root.join(rest);
        }
        if trimmed == "~" {
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home);
            }
        }
        if let Some(rest) = trimmed.strip_prefix("~/") {
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home).join(rest);
            }
        }
        PathBuf::from(trimmed)
    }
}

impl ToolProvider for CosmicProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "cosmic.settings.theme".into(),
                description: "Set or toggle COSMIC dark/light theme mode (live-reloads all libcosmic and ArtCraft apps).".into(),
                domain: ToolDomain::Cosmic,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "mode": { "type": "string", "enum": ["dark", "light", "toggle"] }
                    },
                    "required": ["mode"]
                }),
            },
            ToolSpec {
                name: "cosmic.settings.open".into(),
                description: "Open COSMIC Settings, optionally deep-linked to a specific page (display, sound, network, keyboard, appearance, power, bluetooth).".into(),
                domain: ToolDomain::Cosmic,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "page": { "type": "string" }
                    }
                }),
            },
            ToolSpec {
                name: "cosmic.player.control".into(),
                description: "Control media playback in COSMIC Player (or any active MPRIS2 player).".into(),
                domain: ToolDomain::Cosmic,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["play", "pause", "play_pause", "next", "previous", "stop"] }
                    },
                    "required": ["action"]
                }),
            },
            ToolSpec {
                name: "cosmic.screenshot.capture".into(),
                description: "Launch COSMIC Screenshot (interactive region or full screen) via portal.".into(),
                domain: ToolDomain::Cosmic,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "mode": { "type": "string", "enum": ["interactive", "screen"] }
                    }
                }),
            },
            ToolSpec {
                name: "cosmic.files.open".into(),
                description: "Open a directory or UXP RID in COSMIC Files.".into(),
                domain: ToolDomain::Cosmic,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "rids": { "type": "array", "items": { "type": "string" } }
                    }
                }),
            },
            ToolSpec {
                name: "cosmic.edit.open".into(),
                description: "Open a file or UXP RID in COSMIC Edit.".into(),
                domain: ToolDomain::Cosmic,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "rids": { "type": "array", "items": { "type": "string" } }
                    }
                }),
            },
            ToolSpec {
                name: "cosmic.term.open".into(),
                description: "Open a new COSMIC Terminal window, optionally in a specific directory or UXP path.".into(),
                domain: ToolDomain::Cosmic,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "working_directory": { "type": "string" }
                    }
                }),
            },
            ToolSpec {
                name: "cosmic.term.run".into(),
                description: "Spawn a COSMIC Terminal executing a command (confirm-gated).".into(),
                domain: ToolDomain::Cosmic,
                consent_tier: ConsentTier::RequireConfirm,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string" },
                        "working_directory": { "type": "string" }
                    },
                    "required": ["command"]
                }),
            },
            ToolSpec {
                name: "cosmic.hud.invoke".into(),
                description: "Invoke a live menu/action item on a Tier B libcosmic HUD socket ($XDG_RUNTIME_DIR/minos-hud/<app_id>.sock).".into(),
                domain: ToolDomain::Cosmic,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "app_id": { "type": "string" },
                        "action_id": { "type": "string" }
                    },
                    "required": ["app_id", "action_id"]
                }),
            },
        ]
    }

    fn call(&self, tool_name: &str, peer: &str, args: &Value) -> Result<Value, ProviderError> {
        if peer != "local" {
            return Err(ProviderError::Unavailable(format!(
                "remote COSMIC dispatch to '@{peer}' for '{tool_name}' not yet wired"
            )));
        }
        match tool_name {
            "cosmic.settings.theme" => {
                let mode = args
                    .get("mode")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'mode'".into()))?;
                set_cosmic_theme_mode(mode)
            }
            "cosmic.settings.open" => {
                let raw_page = args.get("page").and_then(Value::as_str).unwrap_or("").trim();
                if raw_page.starts_with('-') {
                    return Err(ProviderError::InvalidArgs("invalid 'page'".into()));
                }
                let page = match raw_page {
                    "uxp" | "ai" | "minos-ai" => "minos",
                    other => other,
                };
                let mut cmd = Command::new("cosmic-settings");
                if !page.is_empty() {
                    cmd.arg(page);
                }
                spawn_detached(cmd, "cosmic-settings")?;
                Ok(json!({ "opened": "cosmic-settings", "page": page }))
            }
            "cosmic.player.control" => {
                let action = args
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'action'".into()))?;
                mpris_control(action)
            }
            "cosmic.screenshot.capture" => {
                let mode = args
                    .get("mode")
                    .and_then(Value::as_str)
                    .unwrap_or("interactive");
                let mut cmd = Command::new("cosmic-screenshot");
                if mode == "interactive" {
                    cmd.arg("--interactive=true");
                } else {
                    cmd.arg("--interactive=false");
                }
                spawn_detached(cmd, "cosmic-screenshot")?;
                Ok(json!({ "launched": "cosmic-screenshot", "mode": mode }))
            }
            "cosmic.files.open" => {
                let target = absolute_path(first_target_path(self, args))?;
                if target.as_ref().is_some_and(|p| p.exists() && !p.is_dir()) {
                    return Err(ProviderError::InvalidArgs("not a directory".into()));
                }
                let mut cmd = Command::new("cosmic-files");
                if let Some(ref p) = target {
                    cmd.arg(p);
                }
                spawn_detached(cmd, "cosmic-files")?;
                Ok(json!({
                    "opened": "cosmic-files",
                    "path": target.map(|p| p.display().to_string()),
                }))
            }
            "cosmic.edit.open" => {
                let target = absolute_path(first_target_path(self, args))?;
                let mut cmd = Command::new("cosmic-edit");
                if let Some(ref p) = target {
                    cmd.arg(p);
                }
                spawn_detached(cmd, "cosmic-edit")?;
                Ok(json!({
                    "opened": "cosmic-edit",
                    "path": target.map(|p| p.display().to_string()),
                }))
            }
            "cosmic.term.open" => {
                let dir = args
                    .get("working_directory")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| self.resolve_path(s));
                let mut cmd = Command::new("cosmic-term");
                if let Some(ref d) = dir {
                    cmd.arg("--working-directory").arg(d);
                }
                spawn_detached(cmd, "cosmic-term")?;
                Ok(json!({
                    "opened": "cosmic-term",
                    "working_directory": dir.map(|p| p.display().to_string()),
                }))
            }
            "cosmic.term.run" => {
                let command = args
                    .get("command")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'command'".into()))?;
                let dir = args
                    .get("working_directory")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| self.resolve_path(s));
                // The terminal is the user's; what it runs is the caller's and stays confined.
                let in_place = minos_sandbox::inside() || minos_sandbox::unsandboxed();
                let argv = crate::confine::argv(
                    "sh",
                    &["-lc".to_string(), command.to_string()],
                    dir.clone(),
                    Vec::new(),
                )?;
                let mut cmd = Command::new("cosmic-term");
                if in_place && let Some(ref d) = dir {
                    cmd.arg("--working-directory").arg(d);
                }
                cmd.arg("-e").args(argv);
                spawn_detached(cmd, "cosmic-term")?;
                Ok(json!({
                    "launched": "cosmic-term",
                    "command": command,
                }))
            }
            "cosmic.hud.invoke" => {
                let app_id = args
                    .get("app_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'app_id'".into()))?;
                let action_id = args
                    .get("action_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'action_id'".into()))?;
                invoke_libcosmic_socket(app_id, action_id)
            }
            _ => Err(ProviderError::UnknownTool(tool_name.into())),
        }
    }
}

fn first_target_path(provider: &CosmicProvider, args: &Value) -> Option<PathBuf> {
    if let Some(p) = args.get("path").and_then(Value::as_str) {
        if !p.trim().is_empty() {
            return Some(provider.resolve_path(p));
        }
    }
    args.get("rids")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(|s| provider.resolve_path(s))
}

/// A relative path could start with `-` and be read as an option.
fn absolute_path(path: Option<PathBuf>) -> Result<Option<PathBuf>, ProviderError> {
    match path {
        Some(p) if !p.is_absolute() => {
            Err(ProviderError::InvalidArgs("path must be absolute".into()))
        }
        other => Ok(other),
    }
}

fn spawn_detached(mut cmd: Command, name: &str) -> Result<(), ProviderError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| ProviderError::Unavailable(format!("failed to spawn '{name}': {e}")))
}

fn cosmic_theme_mode_path() -> Result<PathBuf, ProviderError> {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map_err(|_| ProviderError::Unavailable("HOME/XDG_CONFIG_HOME not set".into()))?;
    Ok(base.join("cosmic/com.system76.CosmicTheme.Mode/v1/is_dark"))
}

fn set_cosmic_theme_mode(mode: &str) -> Result<Value, ProviderError> {
    let path = cosmic_theme_mode_path()?;
    let current = fs::read_to_string(&path)
        .ok()
        .map(|s| s.trim() == "true")
        .unwrap_or(true);
    let is_dark = match mode {
        "dark" => true,
        "light" => false,
        "toggle" => !current,
        other => {
            return Err(ProviderError::InvalidArgs(format!(
                "invalid theme mode '{other}' (expected dark, light, or toggle)"
            )));
        }
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, if is_dark { "true\n" } else { "false\n" })?;
    Ok(json!({
        "is_dark": is_dark,
        "mode": if is_dark { "dark" } else { "light" },
        "config_path": path.display().to_string(),
    }))
}

fn mpris_control(action: &str) -> Result<Value, ProviderError> {
    let method = match action {
        "play" => "Play",
        "pause" => "Pause",
        "play_pause" => "PlayPause",
        "next" => "Next",
        "previous" => "Previous",
        "stop" => "Stop",
        other => {
            return Err(ProviderError::InvalidArgs(format!(
                "unknown MPRIS action '{other}'"
            )));
        }
    };

    // Find active org.mpris.MediaPlayer2.* bus name via `busctl --user list`.
    let list_out = Command::new("busctl")
        .args(["--user", "--no-legend", "list"])
        .output()
        .map_err(|e| ProviderError::Unavailable(format!("busctl unavailable: {e}")))?;
    let stdout = String::from_utf8_lossy(&list_out.stdout);
    let mut players: Vec<&str> = stdout
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|name| name.starts_with("org.mpris.MediaPlayer2."))
        .collect();
    // Prefer COSMIC Player if running alongside other players.
    players.sort_by_key(|n| if n.to_lowercase().contains("cosmic") { 0 } else { 1 });

    let Some(bus_name) = players.first().copied() else {
        return Err(ProviderError::Unavailable(
            "no active MPRIS2 media player found".into(),
        ));
    };

    let status = Command::new("busctl")
        .args([
            "--user",
            "call",
            bus_name,
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
            method,
        ])
        .status()
        .map_err(|e| ProviderError::Unavailable(format!("busctl call failed: {e}")))?;

    if status.success() {
        Ok(json!({ "player": bus_name, "action": action, "ok": true }))
    } else {
        Err(ProviderError::Unavailable(format!(
            "MPRIS2 call {method} on {bus_name} failed"
        )))
    }
}

#[cfg(unix)]
fn invoke_libcosmic_socket(app_id: &str, action_id: &str) -> Result<Value, ProviderError> {
    use std::os::unix::net::UnixStream;
    let runtime = std::env::var("XDG_RUNTIME_DIR")
        .map_err(|_| ProviderError::Unavailable("XDG_RUNTIME_DIR not set".into()))?;
    let safe = app_id.trim().replace('/', "_");
    let sock_path = Path::new(&runtime)
        .join("minos-hud")
        .join(format!("{safe}.sock"));
    let mut stream = UnixStream::connect(&sock_path).map_err(|e| {
        ProviderError::Unavailable(format!(
            "no libcosmic HUD socket at {}: {e}",
            sock_path.display()
        ))
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let req = format!(
        "{}\n",
        json!({"id": 1, "method": "hud.invoke", "params": {"id": action_id}})
    );
    stream.write_all(req.as_bytes())?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let reply: Value = serde_json::from_str(line.trim())
        .map_err(|e| ProviderError::Unavailable(format!("bad HUD socket JSON: {e}")))?;
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(ProviderError::Unavailable(
            reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("hud.invoke failed")
                .to_string(),
        ))
    }
}

#[cfg(not(unix))]
fn invoke_libcosmic_socket(_app_id: &str, _action_id: &str) -> Result<Value, ProviderError> {
    Err(ProviderError::Unavailable(
        "unix sockets unsupported on this platform".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_uxp_rid_and_plain_paths() {
        let p = CosmicProvider::new("/uxp");
        assert_eq!(
            p.resolve_path("ux://me/home/brand/hero.png"),
            PathBuf::from("/uxp/home/brand/hero.png")
        );
        assert_eq!(p.resolve_path("/tmp/demo"), PathBuf::from("/tmp/demo"));
    }

    #[test]
    fn registers_all_cosmic_tools() {
        let p = CosmicProvider::new("/uxp");
        let names: Vec<String> = p.tools().into_iter().map(|t| t.name).collect();
        assert!(names.contains(&"cosmic.settings.theme".into()));
        assert!(names.contains(&"cosmic.player.control".into()));
        assert!(names.contains(&"cosmic.files.open".into()));
        assert!(names.contains(&"cosmic.term.run".into()));
        assert!(names.contains(&"cosmic.hud.invoke".into()));
    }
}

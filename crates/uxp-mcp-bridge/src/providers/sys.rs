//! `sys.*` provider — local & remote device controls over UXP `/uxp/dev/<peer>/{sys,ipc}/*`.

use crate::policy::{ConsentTier, ToolDomain};
use crate::providers::{ProviderError, ToolProvider, ToolSpec};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct SysProvider {
    uxp_root: PathBuf,
}

impl SysProvider {
    pub fn new(uxp_root: impl Into<PathBuf>) -> Self {
        Self {
            uxp_root: uxp_root.into(),
        }
    }

    fn peer_path(&self, peer: &str, rel: &str) -> PathBuf {
        self.uxp_root.join("dev").join(peer).join(rel)
    }
}

impl ToolProvider for SysProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "sys.display.set_brightness".into(),
                description: "Set display brightness percentage (0..100) on local or a UXP peer.".into(),
                domain: ToolDomain::Sys,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "percent": { "type": "integer", "minimum": 0, "maximum": 100 }
                    },
                    "required": ["percent"]
                }),
            },
            ToolSpec {
                name: "sys.audio.set_volume".into(),
                description: "Set audio output volume percentage (0..150) or mute state on local or a UXP peer.".into(),
                domain: ToolDomain::Sys,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "percent": { "type": "integer", "minimum": 0, "maximum": 150 },
                        "muted": { "type": "boolean" }
                    }
                }),
            },
            ToolSpec {
                name: "sys.media.ctl".into(),
                description: "Control media playback (play, pause, toggle, next, prev) via /uxp/dev/<peer>/ipc/media/ctl.".into(),
                domain: ToolDomain::Sys,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string", "enum": ["play", "pause", "toggle", "next", "prev"] }
                    },
                    "required": ["command"]
                }),
            },
            ToolSpec {
                name: "sys.dnd.set".into(),
                description: "Enable or disable Do Not Disturb on local or a UXP peer.".into(),
                domain: ToolDomain::Sys,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "enabled": { "type": "boolean" }
                    },
                    "required": ["enabled"]
                }),
            },
            ToolSpec {
                name: "sys.apps.list".into(),
                description: "List installed desktop applications (name, id, description) on this device.".into(),
                domain: ToolDomain::Sys,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "filter": { "type": "string", "description": "Optional case-insensitive substring filter" }
                    }
                }),
            },
            ToolSpec {
                name: "sys.apps.launch".into(),
                description: "Launch an installed desktop application by name or desktop id on this device.".into(),
                domain: ToolDomain::Sys,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "app": { "type": "string", "description": "Application name or desktop id (e.g. 'COSMIC Terminal', 'PhotoCraft')" }
                    },
                    "required": ["app"]
                }),
            },
        ]
    }

    fn call(&self, tool_name: &str, peer: &str, args: &Value) -> Result<Value, ProviderError> {
        match tool_name {
            "sys.media.ctl" => {
                let cmd = args
                    .get("command")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'command'".into()))?;
                if !matches!(cmd, "play" | "pause" | "toggle" | "next" | "prev") {
                    return Err(ProviderError::InvalidArgs(format!(
                        "unsupported media command '{cmd}'"
                    )));
                }
                let ctl = self.peer_path(peer, "ipc/media/ctl");
                if let Some(parent) = ctl.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&ctl, format!("{cmd}\n"))?;
                Ok(json!({ "peer": peer, "command": cmd, "status": "ok" }))
            }
            "sys.display.set_brightness" => {
                let percent = args
                    .get("percent")
                    .and_then(Value::as_u64)
                    .filter(|&p| p <= 100)
                    .ok_or_else(|| ProviderError::InvalidArgs("percent must be 0..=100".into()))?;
                let ctl = self.peer_path(peer, "sys/display/brightness");
                if let Some(parent) = ctl.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&ctl, format!("{percent}\n"))?;
                Ok(json!({ "peer": peer, "brightness_percent": percent, "status": "ok" }))
            }
            "sys.audio.set_volume" => {
                let percent = args.get("percent").and_then(Value::as_u64);
                let muted = args.get("muted").and_then(Value::as_bool);
                if percent.is_none() && muted.is_none() {
                    return Err(ProviderError::InvalidArgs(
                        "provide 'percent' and/or 'muted'".into(),
                    ));
                }
                let ctl = self.peer_path(peer, "sys/audio/ctl");
                if let Some(parent) = ctl.parent() {
                    fs::create_dir_all(parent)?;
                }
                let payload = json!({ "percent": percent, "muted": muted });
                fs::write(&ctl, payload.to_string())?;
                Ok(json!({ "peer": peer, "audio": payload, "status": "ok" }))
            }
            "sys.dnd.set" => {
                let enabled = args
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing boolean 'enabled'".into()))?;
                let ctl = self.peer_path(peer, "sys/dnd");
                if let Some(parent) = ctl.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&ctl, if enabled { "1\n" } else { "0\n" })?;
                Ok(json!({ "peer": peer, "dnd": enabled, "status": "ok" }))
            }
            "sys.apps.list" => {
                if peer != "local" {
                    return Err(ProviderError::Unavailable(format!(
                        "remote app listing on '@{peer}' not yet wired"
                    )));
                }
                let filter = args
                    .get("filter")
                    .and_then(Value::as_str)
                    .map(|s| s.to_lowercase());
                let apps: Vec<Value> = discover_desktop_apps()
                    .into_iter()
                    .filter(|a| match &filter {
                        Some(q) if !q.is_empty() => {
                            a.name.to_lowercase().contains(q)
                                || a.id.to_lowercase().contains(q)
                                || a.comment.to_lowercase().contains(q)
                        }
                        _ => true,
                    })
                    .map(|a| {
                        json!({
                            "id": a.id,
                            "name": a.name,
                            "comment": a.comment,
                        })
                    })
                    .collect();
                Ok(json!({
                    "peer": peer,
                    "count": apps.len(),
                    "apps": apps,
                }))
            }
            "sys.apps.launch" => {
                if peer != "local" {
                    return Err(ProviderError::Unavailable(format!(
                        "remote app launch on '@{peer}' not yet wired"
                    )));
                }
                let query = args
                    .get("app")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'app'".into()))?;
                let apps = discover_desktop_apps();
                let found = find_desktop_app(&apps, query).ok_or_else(|| {
                    ProviderError::Unavailable(format!("no installed app matching '{query}'"))
                })?;
                let (program, cmd_args) = parse_desktop_exec(&found.exec).ok_or_else(|| {
                    ProviderError::Unavailable(format!("invalid Exec line for '{}'", found.name))
                })?;
                Command::new(&program)
                    .args(&cmd_args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| {
                        ProviderError::Unavailable(format!("failed to launch '{}': {e}", found.name))
                    })?;
                Ok(json!({
                    "peer": peer,
                    "launched": found.name,
                    "id": found.id,
                    "status": "ok"
                }))
            }
            other => Err(ProviderError::UnknownTool(other.into())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopApp {
    pub id: String,
    pub name: String,
    pub comment: String,
    pub exec: String,
    pub icon: Option<String>,
}

pub fn launch_desktop_app(app: &DesktopApp) -> Result<(), String> {
    let (program, cmd_args) =
        parse_desktop_exec(&app.exec).ok_or_else(|| format!("invalid Exec line for '{}'", app.name))?;
    Command::new(&program)
        .args(&cmd_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to launch '{}': {e}", app.name))
}

pub fn launch_desktop_file(path: &Path) -> Result<String, String> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("app");
    let app = parse_desktop_file(path, stem)
        .ok_or_else(|| format!("failed to parse desktop file '{}'", path.display()))?;
    launch_desktop_app(&app)?;
    Ok(app.name)
}

fn desktop_app_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_DIRS") {
        for part in xdg.split(':').filter(|s| !s.is_empty()) {
            dirs.push(PathBuf::from(part).join("applications"));
        }
    }
    for fallback in [
        "/run/current-system/sw/share/applications",
        "/usr/local/share/applications",
        "/usr/share/applications",
    ] {
        let p = PathBuf::from(fallback);
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    dirs
}

pub fn discover_desktop_apps() -> Vec<DesktopApp> {
    discover_desktop_apps_in(&desktop_app_dirs())
}

fn discover_desktop_apps_in(dirs: &[PathBuf]) -> Vec<DesktopApp> {
    let mut seen_ids = HashSet::new();
    let mut apps = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("desktop") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !seen_ids.insert(stem.to_string()) {
                continue;
            }
            if let Some(app) = parse_desktop_file(&path, stem) {
                apps.push(app);
            }
        }
    }
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

fn parse_desktop_file(path: &Path, id: &str) -> Option<DesktopApp> {
    let raw = fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut entry_type = None;
    let mut name = None;
    let mut comment = String::new();
    let mut exec = None;
    let mut icon = None;
    let mut no_display = false;
    let mut hidden = false;

    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if in_entry {
                break;
            }
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim() {
            "Type" => entry_type = Some(v.trim().to_string()),
            "Name" => name = Some(v.trim().to_string()),
            "Comment" => comment = v.trim().to_string(),
            "Exec" => exec = Some(v.trim().to_string()),
            "Icon" => {
                let val = v.trim();
                if !val.is_empty() {
                    icon = Some(val.to_string());
                }
            }
            "NoDisplay" => no_display = v.trim().eq_ignore_ascii_case("true"),
            "Hidden" => hidden = v.trim().eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if entry_type.as_deref() != Some("Application") || no_display || hidden {
        return None;
    }
    let name = name.filter(|s| !s.is_empty())?;
    let exec = exec.filter(|s| !s.is_empty())?;
    Some(DesktopApp {
        id: id.to_string(),
        name,
        comment,
        exec,
        icon,
    })
}

pub fn find_desktop_app<'a>(apps: &'a [DesktopApp], query: &str) -> Option<&'a DesktopApp> {
    let q = query.trim().to_lowercase();
    apps.iter()
        .find(|a| a.id.to_lowercase() == q || a.name.to_lowercase() == q)
        .or_else(|| {
            apps.iter()
                .find(|a| a.name.to_lowercase().contains(&q) || a.id.to_lowercase().contains(&q))
        })
}

fn parse_desktop_exec(exec: &str) -> Option<(String, Vec<String>)> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => current.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            None => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    let mut filtered = tokens.into_iter().filter(|t| {
        !(t.starts_with('%') && t.len() == 2)
    });
    let prog = filtered.next()?;
    Some((prog, filtered.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_desktop_entries_and_filters_hidden() {
        let dir = std::env::temp_dir().join(format!("minos-sys-apps-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("photocraft.desktop"),
            "[Desktop Entry]\nType=Application\nName=PhotoCraft\nComment=Image editor\nExec=photocraft %F\n",
        )
        .unwrap();
        fs::write(
            dir.join("hidden.desktop"),
            "[Desktop Entry]\nType=Application\nName=Secret\nNoDisplay=true\nExec=secret\n",
        )
        .unwrap();

        let apps = discover_desktop_apps_in(&[dir.clone()]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "PhotoCraft");
        assert_eq!(
            parse_desktop_exec(&apps[0].exec),
            Some(("photocraft".into(), vec![]))
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

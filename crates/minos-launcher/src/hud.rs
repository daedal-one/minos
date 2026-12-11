//! Live app-aware HUD integration for `minos-launcher`.
//!
//! Combines three layers into a single searchable command stream for the focused window:
//! 1. **Wayland focus tracking** (`zcosmic_toplevel_info_v1` via `cosmic::cctk`) so the
//!    launcher knows which app and document had focus before `Super` was pressed.
//! 2. **ArtCraft live control protocol** (`127.0.0.1:<PORT>` JSON-lines + 64-hex token)
//!    supporting `ui.menu.list` / `ui.menu.invoke` and `engine.commands` / `engine.execute`
//!    for PhotoCraft, VectorCraft, WordCraft, and PdfCraft with zero patches to the apps.
//! 3. **COSMIC app HUD**:
//!    - Tier B: `$XDG_RUNTIME_DIR/minos-hud/<app_id>.sock` Unix socket for patched `libcosmic` apps.
//!    - Tier A: Zero-patch curated actions for stock COSMIC apps (`cosmic-settings`,
//!      `cosmic-player`, `cosmic-screenshot`, `cosmic-files`, `cosmic-edit`, `cosmic-term`)
//!      routed through `uxp-mcp-bridge`'s `cosmic.*` tools.

use crate::intent::ActiveContext;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

/// Default loopback control ports for the 4 ArtCraft apps (matching `nixos/modules/uxp-desktop.nix`).
pub const CRAFT_CONTROL_PORTS: &[(&str, u16)] = &[
    ("photocraft", 41701),
    ("vectorcraft", 41702),
    ("wordcraft", 41703),
    ("pdfcraft", 41704),
];

/// Snapshot of the last focused non-launcher Wayland toplevel window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FocusedWindow {
    pub app_id: String,
    pub title: String,
}

impl FocusedWindow {
    pub fn is_empty(&self) -> bool {
        self.app_id.trim().is_empty() && self.title.trim().is_empty()
    }

    /// Friendly display name for the launcher context chip (e.g. "PhotoCraft", "COSMIC Files").
    pub fn display_name(&self) -> Option<String> {
        if let Some(craft) = self.craft_app_key() {
            return Some(match craft {
                "photocraft" => "PhotoCraft".into(),
                "vectorcraft" => "VectorCraft".into(),
                "wordcraft" => "WordCraft".into(),
                "pdfcraft" => "PdfCraft".into(),
                other => other.to_string(),
            });
        }
        if let Some(cosmic) = self.cosmic_app_key() {
            return Some(match cosmic {
                "files" => "COSMIC Files".into(),
                "edit" => "COSMIC Edit".into(),
                "term" => "COSMIC Terminal".into(),
                "settings" => "COSMIC Settings".into(),
                "player" => "COSMIC Player".into(),
                "screenshot" => "COSMIC Screenshot".into(),
                other => format!("COSMIC {other}"),
            });
        }
        let id = self.app_id.trim();
        if !id.is_empty() {
            let short = id.rsplit('.').next().unwrap_or(id);
            return Some(short.to_string());
        }
        None
    }

    /// Returns the canonical ArtCraft key (`photocraft`, `vectorcraft`, `wordcraft`, `pdfcraft`)
    /// if the focused window belongs to an ArtCraft app.
    pub fn craft_app_key(&self) -> Option<&'static str> {
        let id = self.app_id.to_lowercase();
        let title = self.title.to_lowercase();
        for &(app, _) in CRAFT_CONTROL_PORTS {
            if id.contains(app) || title.contains(app) {
                return Some(app);
            }
        }
        None
    }

    /// Returns the canonical COSMIC app key (`files`, `edit`, `term`, `settings`, `player`, `screenshot`)
    /// if the focused window belongs to a COSMIC desktop app.
    pub fn cosmic_app_key(&self) -> Option<&'static str> {
        let id = self.app_id.to_lowercase();
        if id.contains("cosmicfiles") || id.contains("cosmic-files") {
            Some("files")
        } else if id.contains("cosmicedit") || id.contains("cosmic-edit") {
            Some("edit")
        } else if id.contains("cosmicterm") || id.contains("cosmic-term") {
            Some("term")
        } else if id.contains("cosmicsettings") || id.contains("cosmic-settings") {
            Some("settings")
        } else if id.contains("cosmicplayer") || id.contains("cosmic-player") {
            Some("player")
        } else if id.contains("cosmicscreenshot") || id.contains("cosmic-screenshot") {
            Some("screenshot")
        } else {
            None
        }
    }

    /// Convert to `ActiveContext` for `intent::resolve_enter_action`.
    pub fn to_active_context(&self) -> ActiveContext {
        ActiveContext {
            focused_app: self.display_name(),
            focused_rid: extract_rid_from_title(&self.title),
        }
    }
}

/// Extract a UXP RID (`ux://...`) or filesystem path (`/uxp/...`, `/home/...`) from a window title.
pub fn extract_rid_from_title(title: &str) -> Option<String> {
    for raw in title.split_whitespace() {
        let tok = raw.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '"' | '\'' | ',' | '—' | '–' | '-'));
        if tok.starts_with("ux://") {
            return Some(tok.to_string());
        }
        if let Some(rest) = tok.strip_prefix("/uxp/") {
            if !rest.is_empty() {
                return Some(format!("ux://me/{rest}"));
            }
        }
        if tok.starts_with("/home/") && tok.len() > 6 {
            return Some(tok.to_string());
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HudActionSource {
    /// Live ArtCraft control server (`127.0.0.1:<port>` + token).
    CraftControl {
        app: String,
        invoke_method: String,
    },
    /// Tier B `libcosmic` HUD Unix socket (`$XDG_RUNTIME_DIR/minos-hud/<app_id>.sock`).
    LibcosmicSocket {
        socket_path: PathBuf,
    },
    /// Tier A zero-patch COSMIC app tool via `uxp-mcp-bridge` (`cosmic.*`).
    CosmicBridge {
        tool: String,
        args: Value,
    },
}

#[derive(Debug, Clone)]
pub struct HudAction {
    pub id: String,
    pub label: String,
    pub path: Vec<String>,
    pub shortcut: Option<String>,
    pub enabled: bool,
    pub checked: bool,
    pub source: HudActionSource,
}

impl HudAction {
    /// Full menu progression shown as the primary row title (e.g. `Edit › Move to…`).
    pub fn progression_title(&self) -> String {
        if self.path.is_empty() {
            self.label.clone()
        } else {
            format!("{} › {}", self.path.join(" › "), self.label)
        }
    }

    /// Breadcrumb subtitle such as `Filter › Blur · Ctrl+Shift+B`.
    pub fn subtitle(&self) -> String {
        let mut parts = Vec::new();
        if !self.path.is_empty() {
            parts.push(self.path.join(" › "));
        }
        if let Some(ref sc) = self.shortcut {
            if !sc.trim().is_empty() {
                parts.push(sc.clone());
            }
        }
        parts.join("  ·  ")
    }
}

/// Resolve the loopback port and auth token for an ArtCraft app.
pub fn craft_control_endpoint(app: &str) -> Option<(SocketAddr, String)> {
    let upper = app.to_uppercase();
    let port = std::env::var(format!("{upper}_CONTROL_PORT"))
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .or_else(|| {
            CRAFT_CONTROL_PORTS
                .iter()
                .find(|&&(name, _)| name == app)
                .map(|&(_, p)| p)
        })?;

    let token = std::env::var(format!("{upper}_CONTROL_TOKEN"))
        .ok()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            let file = std::env::var(format!("{upper}_CONTROL_TOKEN_FILE"))
                .ok()
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var("XDG_RUNTIME_DIR")
                        .ok()
                        .map(|d| PathBuf::from(d).join("minos-hud").join(format!("{app}.token")))
                })?;
            std::fs::read_to_string(file).ok()
        })?
        .trim()
        .to_string();

    if token.is_empty() {
        return None;
    }

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    Some((addr, token))
}

/// Send an authenticated JSON-lines request to an ArtCraft control server.
pub fn craft_control_call(
    addr: SocketAddr,
    token: &str,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(250))
        .map_err(|e| format!("connect {addr}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

    let auth_line = format!(
        "{}\n",
        json!({"id": 1, "method": "auth", "params": {"token": token}})
    );
    stream
        .write_all(auth_line.as_bytes())
        .map_err(|e| format!("write auth: {e}"))?;
    let _ = stream.flush();

    let mut reader = BufReader::new(stream.try_clone().map_err(|e| format!("clone: {e}"))?);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("read auth reply: {e}"))?;
    let auth_reply: Value =
        serde_json::from_str(line.trim()).map_err(|e| format!("bad auth JSON: {e}"))?;
    if auth_reply.get("ok").and_then(Value::as_bool) != Some(true) {
        let msg = auth_reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("auth failed");
        return Err(msg.to_string());
    }

    let req_line = format!(
        "{}\n",
        json!({"id": 2, "method": method, "params": params})
    );
    stream
        .write_all(req_line.as_bytes())
        .map_err(|e| format!("write {method}: {e}"))?;
    let _ = stream.flush();

    line.clear();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("read {method} reply: {e}"))?;
    let reply: Value =
        serde_json::from_str(line.trim()).map_err(|e| format!("bad {method} JSON: {e}"))?;
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("control request failed")
            .to_string())
    }
}

/// Parse ArtCraft `ui.menu.list` JSON array into `HudAction` items.
pub fn parse_craft_menu_list(app: &str, value: &Value) -> Vec<HudAction> {
    let Some(arr) = value.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.trim();
            let label = item.get("label")?.as_str()?.trim();
            if id.is_empty() || label.is_empty() {
                return None;
            }
            let path = item
                .get("path")
                .and_then(Value::as_array)
                .map(|p| {
                    p.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let shortcut = item
                .get("shortcut")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let checked = item.get("checked").and_then(Value::as_bool).unwrap_or(false);
            Some(HudAction {
                id: id.to_string(),
                label: label.to_string(),
                path,
                shortcut,
                enabled,
                checked,
                source: HudActionSource::CraftControl {
                    app: app.to_string(),
                    invoke_method: "ui.menu.invoke".into(),
                },
            })
        })
        .collect()
}

/// Parse ArtCraft `engine.commands` JSON (array or `{commands: [...]}`) into `HudAction` items.
pub fn parse_craft_engine_commands(app: &str, value: &Value) -> Vec<HudAction> {
    let arr = value
        .as_array()
        .or_else(|| value.get("commands").and_then(Value::as_array));
    let Some(arr) = arr else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.trim();
            if id.is_empty() {
                return None;
            }
            let label = item
                .get("label")
                .or_else(|| item.get("title"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(id);
            let path = item
                .get("path")
                .and_then(Value::as_array)
                .map(|p| {
                    p.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .or_else(|| {
                    item.get("category")
                        .or_else(|| item.get("ribbon"))
                        .and_then(Value::as_str)
                        .map(|c| vec![c.to_string()])
                })
                .unwrap_or_default();
            let shortcut = item
                .get("shortcut")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            Some(HudAction {
                id: id.to_string(),
                label: label.to_string(),
                path,
                shortcut,
                enabled,
                checked: false,
                source: HudActionSource::CraftControl {
                    app: app.to_string(),
                    invoke_method: "engine.execute".into(),
                },
            })
        })
        .collect()
}

/// Query live menu/command actions from a running ArtCraft app.
pub fn fetch_craft_hud_actions(app: &str) -> Vec<HudAction> {
    let Some((addr, token)) = craft_control_endpoint(app) else {
        return Vec::new();
    };
    if let Ok(val) = craft_control_call(addr, &token, "ui.menu.list", json!({})) {
        let items = parse_craft_menu_list(app, &val);
        if !items.is_empty() {
            return items;
        }
    }
    if let Ok(val) = craft_control_call(addr, &token, "engine.commands", json!({})) {
        return parse_craft_engine_commands(app, &val);
    }
    Vec::new()
}

/// Invoke a live ArtCraft HUD action.
pub fn invoke_craft_hud_action(
    app: &str,
    invoke_method: &str,
    action_id: &str,
) -> Result<Value, String> {
    let (addr, token) = craft_control_endpoint(app)
        .ok_or_else(|| format!("no live control endpoint for {app}"))?;
    let params = if invoke_method == "ui.menu.invoke" {
        json!({ "id": action_id })
    } else {
        json!({ "command": action_id, "params": {} })
    };
    craft_control_call(addr, &token, invoke_method, params)
}

/// Tier B `libcosmic` HUD socket path (`$XDG_RUNTIME_DIR/minos-hud/<app_id>.sock`).
pub fn libcosmic_hud_socket(app_id: &str) -> Option<PathBuf> {
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR").ok()?;
    let safe_id = app_id.trim().replace('/', "_");
    if safe_id.is_empty() {
        return None;
    }
    let path = PathBuf::from(runtime_dir)
        .join("minos-hud")
        .join(format!("{safe_id}.sock"));
    path.exists().then_some(path)
}

/// Query a Tier B `libcosmic` HUD Unix socket (`hud.list`).
#[cfg(unix)]
pub fn fetch_libcosmic_hud_actions(socket_path: &Path) -> Vec<HudAction> {
    use std::os::unix::net::UnixStream;
    let Ok(mut stream) = UnixStream::connect(socket_path) else {
        return Vec::new();
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
    let req = format!("{}\n", json!({"id": 1, "method": "hud.list", "params": {}}));
    if stream.write_all(req.as_bytes()).is_err() {
        return Vec::new();
    }
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return Vec::new();
    }
    let Ok(reply) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let Some(arr) = reply.get("result").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.trim();
            let label = item.get("label")?.as_str()?.trim();
            if id.is_empty() || label.is_empty() {
                return None;
            }
            let path = item
                .get("path")
                .and_then(Value::as_array)
                .map(|p| {
                    p.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let shortcut = item
                .get("shortcut")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let checked = item.get("checked").and_then(Value::as_bool).unwrap_or(false);
            Some(HudAction {
                id: id.to_string(),
                label: label.to_string(),
                path,
                shortcut,
                enabled,
                checked,
                source: HudActionSource::LibcosmicSocket {
                    socket_path: socket_path.to_path_buf(),
                },
            })
        })
        .collect()
}

#[cfg(not(unix))]
pub fn fetch_libcosmic_hud_actions(_socket_path: &Path) -> Vec<HudAction> {
    Vec::new()
}

/// Invoke an action on a Tier B `libcosmic` HUD Unix socket (`hud.invoke`).
#[cfg(unix)]
pub fn invoke_libcosmic_hud_action(socket_path: &Path, action_id: &str) -> Result<Value, String> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(socket_path)
        .map_err(|e| format!("connect {}: {e}", socket_path.display()))?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let req = format!(
        "{}\n",
        json!({"id": 1, "method": "hud.invoke", "params": {"id": action_id}})
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("write hud.invoke: {e}"))?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("read hud.invoke reply: {e}"))?;
    let reply: Value =
        serde_json::from_str(line.trim()).map_err(|e| format!("bad hud.invoke JSON: {e}"))?;
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("hud.invoke failed")
            .to_string())
    }
}

#[cfg(not(unix))]
pub fn invoke_libcosmic_hud_action(_socket_path: &Path, _action_id: &str) -> Result<Value, String> {
    Err("unix sockets unsupported on this platform".into())
}

/// Tier A zero-patch curated HUD actions for stock COSMIC desktop apps.
pub fn builtin_cosmic_hud_actions(cosmic_app: &str) -> Vec<HudAction> {
    let mk = |id: &str, label: &str, path: &[&str], tool: &str, args: Value| HudAction {
        id: id.into(),
        label: label.into(),
        path: path.iter().map(|s| (*s).to_string()).collect(),
        shortcut: None,
        enabled: true,
        checked: false,
        source: HudActionSource::CosmicBridge {
            tool: tool.into(),
            args,
        },
    };
    match cosmic_app {
        "player" => vec![
            mk("player.play_pause", "Play / Pause", &["COSMIC Player", "Playback"], "cosmic.player.control", json!({"action": "play_pause"})),
            mk("player.next", "Next Track", &["COSMIC Player", "Playback"], "cosmic.player.control", json!({"action": "next"})),
            mk("player.previous", "Previous Track", &["COSMIC Player", "Playback"], "cosmic.player.control", json!({"action": "previous"})),
            mk("player.stop", "Stop Playback", &["COSMIC Player", "Playback"], "cosmic.player.control", json!({"action": "stop"})),
        ],
        "settings" => vec![
            mk("settings.dark", "Switch to Dark Mode", &["Desktop", "Appearance"], "cosmic.settings.theme", json!({"mode": "dark"})),
            mk("settings.light", "Switch to Light Mode", &["Desktop", "Appearance"], "cosmic.settings.theme", json!({"mode": "light"})),
            mk("settings.appearance", "Appearance & Theme", &["Desktop"], "cosmic.settings.open", json!({"page": "appearance"})),
            mk("settings.wallpaper", "Wallpaper", &["Desktop"], "cosmic.settings.open", json!({"page": "wallpaper"})),
            mk("settings.dock", "Dock", &["Desktop"], "cosmic.settings.open", json!({"page": "dock"})),
            mk("settings.panel", "Panel", &["Desktop"], "cosmic.settings.open", json!({"page": "panel"})),
            mk("settings.workspaces", "Workspaces", &["Desktop"], "cosmic.settings.open", json!({"page": "workspaces"})),
            mk("settings.window_management", "Window Management", &["Desktop"], "cosmic.settings.open", json!({"page": "window-management"})),
            mk("settings.notifications", "Notifications", &["Desktop"], "cosmic.settings.open", json!({"page": "notifications"})),
            mk("settings.display", "Displays", &["Displays & Input"], "cosmic.settings.open", json!({"page": "display"})),
            mk("settings.sound", "Sound & Audio", &["System"], "cosmic.settings.open", json!({"page": "sound"})),
            mk("settings.power", "Power & Battery", &["System"], "cosmic.settings.open", json!({"page": "power"})),
            mk("settings.network", "Network & Wi-Fi", &["Network & Wireless"], "cosmic.settings.open", json!({"page": "network"})),
            mk("settings.vpn", "VPN", &["Network & Wireless"], "cosmic.settings.open", json!({"page": "vpn"})),
            mk("settings.bluetooth", "Bluetooth", &["Network & Wireless"], "cosmic.settings.open", json!({"page": "bluetooth"})),
            mk("settings.keyboard", "Keyboard & Shortcuts", &["Input Devices"], "cosmic.settings.open", json!({"page": "keyboard"})),
            mk("settings.mouse", "Mouse", &["Input Devices"], "cosmic.settings.open", json!({"page": "mouse"})),
            mk("settings.touchpad", "Touchpad", &["Input Devices"], "cosmic.settings.open", json!({"page": "touchpad"})),
            mk("settings.accessibility", "Accessibility", &["System"], "cosmic.settings.open", json!({"page": "accessibility"})),
            mk("settings.applications", "Default Applications", &["Applications"], "cosmic.settings.open", json!({"page": "default-apps"})),
            mk("settings.startup", "Startup Applications", &["Applications"], "cosmic.settings.open", json!({"page": "startup-apps"})),
            mk("settings.time", "Date & Time", &["Time & Language"], "cosmic.settings.open", json!({"page": "time"})),
            mk("settings.region", "Region & Language", &["Time & Language"], "cosmic.settings.open", json!({"page": "region"})),
            mk("settings.users", "Users & Accounts", &["System"], "cosmic.settings.open", json!({"page": "users"})),
            mk("settings.about", "About This Device", &["System"], "cosmic.settings.open", json!({"page": "about"})),
        ],
        "screenshot" => vec![
            mk("screenshot.interactive", "Capture Interactive Region", &["COSMIC Screenshot"], "cosmic.screenshot.capture", json!({"mode": "interactive"})),
            mk("screenshot.screen", "Capture Full Screen", &["COSMIC Screenshot"], "cosmic.screenshot.capture", json!({"mode": "screen"})),
        ],
        "files" => vec![
            mk("files.home", "Open Home Folder", &["COSMIC Files"], "cosmic.files.open", json!({"path": "~"})),
            mk("files.uxp", "Open UXP Fabric (/uxp)", &["COSMIC Files"], "cosmic.files.open", json!({"path": "/uxp"})),
        ],
        "edit" => vec![
            mk("edit.new", "New Document in COSMIC Edit", &["COSMIC Edit", "File"], "cosmic.edit.open", json!({"path": ""})),
        ],
        "term" => vec![
            mk("term.new", "Open New COSMIC Terminal", &["COSMIC Terminal"], "cosmic.term.open", json!({})),
        ],
        _ => Vec::new(),
    }
}

/// Fetch all live HUD actions for the currently focused window.
/// Tries ArtCraft control socket -> Tier B `libcosmic` socket -> Tier A COSMIC bridge actions.
pub fn fetch_hud_actions(focused: &FocusedWindow) -> Vec<HudAction> {
    if let Some(craft_app) = focused.craft_app_key() {
        let live = fetch_craft_hud_actions(craft_app);
        if !live.is_empty() {
            return live;
        }
    }
    if let Some(sock) = libcosmic_hud_socket(&focused.app_id) {
        let live = fetch_libcosmic_hud_actions(&sock);
        if !live.is_empty() {
            return live;
        }
    }
    if let Some(cosmic_app) = focused.cosmic_app_key() {
        return builtin_cosmic_hud_actions(cosmic_app);
    }
    Vec::new()
}

/// Local semantic synonym groups for zero-latency query expansion.
const SYNONYM_GROUPS: &[&[&str]] = &[
    &["dock", "panel", "taskbar", "bar", "shelf", "launcher"],
    &["wallpaper", "background", "backdrop", "desktop"],
    &["dark", "light", "theme", "appearance", "accent", "color", "night"],
    &["display", "screen", "monitor", "resolution", "scale", "hidpi"],
    &["brightness", "backlight", "dim"],
    &["sound", "audio", "volume", "speaker", "microphone", "mute"],
    &["network", "wifi", "wireless", "ethernet", "internet", "vpn"],
    &["bluetooth", "bt", "pair", "headphones"],
    &["keyboard", "shortcut", "shortcuts", "keybind", "hotkey", "layout"],
    &["mouse", "touchpad", "trackpad", "pointer", "cursor", "scroll"],
    &["power", "battery", "sleep", "suspend", "energy"],
    &["time", "date", "clock", "timezone"],
    &["blur", "soften", "smooth", "gaussian", "sharpen"],
    &["crop", "trim", "cut", "canvas"],
    &["resize", "scale", "dimensions", "size", "transform"],
    &["export", "save", "render", "output", "pdf", "png", "svg"],
    &["undo", "redo", "revert", "history"],
    &["move", "arrange", "order", "bring", "send", "layer", "align"],
    &["copy", "paste", "duplicate", "clone"],
    &["find", "search", "replace", "filter"],
    &["font", "text", "typeface", "typography"],
];

fn tokenize_hud_text(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn expand_synonyms(term: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    for group in SYNONYM_GROUPS {
        if group.iter().any(|&w| w == term || (term.len() >= 3 && w.starts_with(term))) {
            for &w in *group {
                if w != term && !out.contains(&w) {
                    out.push(w);
                }
            }
        }
    }
    out
}

fn trigram_similarity(a: &str, b: &str) -> f64 {
    if a.len() < 3 || b.len() < 3 {
        return 0.0;
    }
    fn trigrams(s: &str) -> Vec<&str> {
        let bytes = s.as_bytes();
        (0..bytes.len().saturating_sub(2))
            .filter_map(|i| std::str::from_utf8(&bytes[i..i + 3]).ok())
            .collect()
    }
    let ta = trigrams(a);
    let tb = trigrams(b);
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    let matches = ta.iter().filter(|t| tb.contains(t)).count();
    (2.0 * matches as f64) / (ta.len() + tb.len()) as f64
}

/// Filter and rank enabled `HudAction` items using Okapi BM25 + breadcrumb progression
/// matching + local synonym expansion + typo-tolerant trigram fallback.
pub fn filter_hud_actions(actions: &[HudAction], query: &str, limit: usize) -> Vec<HudAction> {
    let enabled: Vec<&HudAction> = actions.iter().filter(|a| a.enabled).collect();
    let q_tokens = tokenize_hud_text(query);
    if q_tokens.is_empty() {
        return enabled.into_iter().take(limit).cloned().collect();
    }

    // Pre-tokenize each enabled action into weighted fields: label, path, id.
    struct Doc<'a> {
        action: &'a HudAction,
        label_tokens: Vec<String>,
        path_tokens: Vec<String>,
        id_tokens: Vec<String>,
        all_tokens: Vec<String>,
        progression_lower: String,
        label_lower: String,
    }

    let docs: Vec<Doc<'_>> = enabled
        .iter()
        .map(|&a| {
            let label_tokens = tokenize_hud_text(&a.label);
            let path_tokens = tokenize_hud_text(&a.path.join(" "));
            let id_tokens = tokenize_hud_text(&a.id);
            let mut all_tokens = Vec::with_capacity(
                label_tokens.len() + path_tokens.len() + id_tokens.len(),
            );
            all_tokens.extend(path_tokens.iter().cloned());
            all_tokens.extend(label_tokens.iter().cloned());
            all_tokens.extend(id_tokens.iter().cloned());
            Doc {
                action: a,
                label_tokens,
                path_tokens,
                id_tokens,
                all_tokens,
                progression_lower: a.progression_title().to_lowercase(),
                label_lower: a.label.to_lowercase(),
            }
        })
        .collect();

    let n = docs.len() as f64;
    let avgdl = (docs.iter().map(|d| d.all_tokens.len()).sum::<usize>() as f64 / n.max(1.0)).max(1.0);
    let k1 = 1.2_f64;
    let b = 0.75_f64;

    // Document frequency helper (exact or prefix match).
    let df_of = |term: &str| -> f64 {
        docs.iter()
            .filter(|d| d.all_tokens.iter().any(|t| t == term || t.starts_with(term)))
            .count() as f64
    };
    let idf_of = |term: &str| -> f64 {
        let df = df_of(term);
        ((n - df + 0.5) / (df + 0.5) + 1.0).ln().max(0.1)
    };

    let q_clean = q_tokens.join(" ");
    let mut scored: Vec<(f64, &HudAction)> = docs
        .iter()
        .filter_map(|doc| {
            let dl = doc.all_tokens.len() as f64;
            let norm = 1.0 - b + b * (dl / avgdl);
            let mut score = 0.0_f64;
            let mut matched_terms = 0usize;

            // Track earliest token positions in progression order for breadcrumb bonus.
            let mut last_pos: Option<usize> = None;
            let mut in_order_hits = 0usize;

            for qt in &q_tokens {
                let idf = idf_of(qt);
                let mut tf = 0.0_f64;

                for t in &doc.label_tokens {
                    if t == qt {
                        tf += 3.0;
                    } else if t.starts_with(qt.as_str()) {
                        tf += 2.2;
                    } else if t.contains(qt.as_str()) {
                        tf += 1.2;
                    }
                }
                for t in &doc.path_tokens {
                    if t == qt {
                        tf += 2.0;
                    } else if t.starts_with(qt.as_str()) {
                        tf += 1.5;
                    } else if t.contains(qt.as_str()) {
                        tf += 0.8;
                    }
                }
                for t in &doc.id_tokens {
                    if t == qt {
                        tf += 1.0;
                    } else if t.starts_with(qt.as_str()) {
                        tf += 0.7;
                    }
                }

                if tf > 0.0 {
                    matched_terms += 1;
                    score += idf * (tf * (k1 + 1.0)) / (tf + k1 * norm);
                    if let Some(pos) = doc
                        .all_tokens
                        .iter()
                        .position(|t| t == qt || t.starts_with(qt.as_str()) || t.contains(qt.as_str()))
                    {
                        if last_pos.is_none_or(|prev| pos >= prev) {
                            in_order_hits += 1;
                            last_pos = Some(pos);
                        }
                    }
                    continue;
                }

                // Local semantic synonym expansion (e.g. "taskbar" -> "dock", "soften" -> "blur").
                let mut syn_tf = 0.0_f64;
                for syn in expand_synonyms(qt) {
                    if doc.label_tokens.iter().any(|t| t == syn || t.starts_with(syn)) {
                        syn_tf += 1.8;
                    } else if doc.path_tokens.iter().any(|t| t == syn || t.starts_with(syn)) {
                        syn_tf += 1.2;
                    }
                }
                if syn_tf > 0.0 {
                    matched_terms += 1;
                    score += 0.65 * idf * (syn_tf * (k1 + 1.0)) / (syn_tf + k1 * norm);
                    continue;
                }

                // Typo-tolerant trigram fallback (e.g. "gausian" -> "gaussian").
                let best_sim = doc
                    .label_tokens
                    .iter()
                    .chain(doc.path_tokens.iter())
                    .map(|t| trigram_similarity(qt, t))
                    .fold(0.0_f64, f64::max);
                if best_sim >= 0.45 {
                    matched_terms += 1;
                    score += 0.55 * idf * best_sim;
                }
            }

            // Require all query terms to match (either literally, via synonym, or via fuzzy trigram).
            if matched_terms < q_tokens.len() || score <= 0.0 {
                return None;
            }

            // Exact/prefix label and breadcrumb progression bonuses.
            if doc.label_lower == q_clean {
                score += 12.0;
            } else if doc.label_lower.starts_with(&q_clean) {
                score += 6.0;
            } else if doc.progression_lower.contains(&q_clean) {
                score += 4.0;
            }
            if q_tokens.len() > 1 && in_order_hits == q_tokens.len() {
                score += 3.0;
            }

            Some((score, doc.action))
        })
        .collect();

    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.label.cmp(&b.1.label))
    });
    scored.into_iter().take(limit).map(|(_, a)| a.clone()).collect()
}

/// Background Wayland `zcosmic_toplevel_info_v1` focus tracker.
/// Keeps track of the last focused non-launcher window so `minos-launcher` knows
/// what app the user was working in when they hit `Super`.
#[cfg(all(feature = "cosmic-ui", target_os = "linux"))]
pub fn spawn_focus_tracker() -> Arc<RwLock<FocusedWindow>> {
    use cosmic::cctk::cosmic_protocols::toplevel_info::v1::client::zcosmic_toplevel_handle_v1;
    use cosmic::cctk::sctk::registry::{ProvidesRegistryState, RegistryState};
    use cosmic::cctk::toplevel_info::{ToplevelInfoHandler, ToplevelInfoState};
    use cosmic::cctk::wayland_client::globals::registry_queue_init;
    use cosmic::cctk::wayland_client::{Connection, QueueHandle};
    use cosmic::cctk::wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1;

    struct TrackerState {
        registry_state: RegistryState,
        toplevel_info: ToplevelInfoState,
        shared: Arc<RwLock<FocusedWindow>>,
    }

    impl TrackerState {
        fn refresh_focused(&self) {
            for info in self.toplevel_info.toplevels() {
                let app_low = info.app_id.to_lowercase();
                if app_low.contains("minos-launcher") || app_low.contains("com.minos.launcher") {
                    continue;
                }
                if info.state.contains(&zcosmic_toplevel_handle_v1::State::Activated) {
                    if let Ok(mut guard) = self.shared.write() {
                        guard.app_id = info.app_id.clone();
                        guard.title = info.title.clone();
                    }
                    return;
                }
            }
        }
    }

    impl ProvidesRegistryState for TrackerState {
        fn registry(&mut self) -> &mut RegistryState {
            &mut self.registry_state
        }
        cosmic::cctk::sctk::registry_handlers!();
    }

    impl ToplevelInfoHandler for TrackerState {
        fn toplevel_info_state(&mut self) -> &mut ToplevelInfoState {
            &mut self.toplevel_info
        }
        fn new_toplevel(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _toplevel: &ExtForeignToplevelHandleV1,
        ) {
            self.refresh_focused();
        }
        fn update_toplevel(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _toplevel: &ExtForeignToplevelHandleV1,
        ) {
            self.refresh_focused();
        }
        fn toplevel_closed(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _toplevel: &ExtForeignToplevelHandleV1,
        ) {
            self.refresh_focused();
        }
    }

    cosmic::cctk::sctk::delegate_registry!(TrackerState);
    cosmic::cctk::delegate_toplevel_info!(TrackerState);

    let shared = Arc::new(RwLock::new(FocusedWindow::default()));
    let thread_shared = Arc::clone(&shared);
    let _ = std::thread::Builder::new()
        .name("minos-focus-tracker".into())
        .spawn(move || {
            let Ok(conn) = Connection::connect_to_env() else {
                tracing::warn!("minos-focus-tracker: could not connect to Wayland display");
                return;
            };
            let Ok((globals, mut event_queue)) = registry_queue_init::<TrackerState>(&conn) else {
                tracing::warn!("minos-focus-tracker: registry_queue_init failed");
                return;
            };
            let qh = event_queue.handle();
            let registry_state = RegistryState::new(&globals);
            let Some(toplevel_info) = ToplevelInfoState::try_new(&registry_state, &qh) else {
                tracing::warn!("minos-focus-tracker: compositor does not advertise ext-foreign-toplevel-list-v1");
                return;
            };
            let mut state = TrackerState {
                registry_state,
                toplevel_info,
                shared: thread_shared,
            };
            loop {
                if event_queue.blocking_dispatch(&mut state).is_err() {
                    break;
                }
            }
        });
    shared
}

#[cfg(not(all(feature = "cosmic-ui", target_os = "linux")))]
pub fn spawn_focus_tracker() -> Arc<RwLock<FocusedWindow>> {
    Arc::new(RwLock::new(FocusedWindow::default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn focused_window_detects_craft_and_cosmic_apps() {
        let photo = FocusedWindow {
            app_id: "photocraft".into(),
            title: "hero.png (/uxp/home/brand/hero.png) — PhotoCraft".into(),
        };
        assert_eq!(photo.craft_app_key(), Some("photocraft"));
        assert_eq!(photo.display_name().as_deref(), Some("PhotoCraft"));
        assert_eq!(
            photo.to_active_context().focused_rid.as_deref(),
            Some("ux://me/home/brand/hero.png")
        );

        let files = FocusedWindow {
            app_id: "com.system76.CosmicFiles".into(),
            title: "Home — COSMIC Files".into(),
        };
        assert_eq!(files.cosmic_app_key(), Some("files"));
        assert_eq!(files.display_name().as_deref(), Some("COSMIC Files"));
    }

    #[test]
    fn parses_and_filters_craft_menu_list() {
        let payload = json!([
            {
                "id": "filter.blur.gaussianBlur",
                "label": "Gaussian Blur...",
                "path": ["Filter", "Blur"],
                "shortcut": "Ctrl+Shift+B",
                "enabled": true,
                "checked": false
            },
            {
                "id": "file.export",
                "label": "Export...",
                "path": ["File"],
                "shortcut": "Ctrl+Shift+E",
                "enabled": true,
                "checked": false
            },
            {
                "id": "edit.undo",
                "label": "Undo",
                "path": ["Edit"],
                "shortcut": "Ctrl+Z",
                "enabled": false,
                "checked": false
            }
        ]);
        let actions = parse_craft_menu_list("photocraft", &payload);
        assert_eq!(actions.len(), 3);

        // Disabled items are excluded by filter_hud_actions.
        let filtered = filter_hud_actions(&actions, "blur", 5);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "filter.blur.gaussianBlur");
        assert_eq!(filtered[0].subtitle(), "Filter › Blur  ·  Ctrl+Shift+B");

        let undo = filter_hud_actions(&actions, "undo", 5);
        assert!(undo.is_empty());

        // Breadcrumb progression search ("filter > blur") and typo fallback ("gausian").
        let prog = filter_hud_actions(&actions, "filter > blur", 5);
        assert_eq!(prog.len(), 1);
        assert_eq!(prog[0].progression_title(), "Filter › Blur › Gaussian Blur...");

        let typo = filter_hud_actions(&actions, "gausian", 5);
        assert_eq!(typo.len(), 1);
        assert_eq!(typo[0].id, "filter.blur.gaussianBlur");
    }

    #[test]
    fn cosmic_settings_finds_dock_and_semantic_synonyms() {
        let settings = builtin_cosmic_hud_actions("settings");
        let dock = filter_hud_actions(&settings, "dock", 5);
        assert!(!dock.is_empty());
        assert_eq!(dock[0].id, "settings.dock");
        assert_eq!(dock[0].progression_title(), "Desktop › Dock");

        let taskbar = filter_hud_actions(&settings, "taskbar", 5);
        assert!(!taskbar.is_empty());
        assert!(taskbar.iter().any(|a| a.id == "settings.dock" || a.id == "settings.panel"));
    }

    #[test]
    fn loopback_craft_control_handshake_and_invoke() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let token = "a".repeat(64);
        let server_token = token.clone();

        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(sock.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let auth: Value = serde_json::from_str(line.trim()).unwrap();
            assert_eq!(auth["method"], "auth");
            assert_eq!(auth["params"]["token"], server_token);
            sock.write_all(b"{\"id\":1,\"ok\":true,\"result\":{}}\n")
                .unwrap();

            line.clear();
            reader.read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            assert_eq!(req["method"], "ui.menu.list");
            sock.write_all(
                b"{\"id\":2,\"ok\":true,\"result\":[{\"id\":\"file.new\",\"label\":\"New...\",\"path\":[\"File\"],\"enabled\":true,\"checked\":false}]}\n",
            )
            .unwrap();
        });

        let res = craft_control_call(addr, &token, "ui.menu.list", json!({})).unwrap();
        let items = parse_craft_menu_list("photocraft", &res);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "file.new");
        handle.join().unwrap();
    }
}

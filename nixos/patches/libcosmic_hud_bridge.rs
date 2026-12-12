//! MinOS Tier B HUD menu exporter for `libcosmic`.
//!
//! Automatically indexes every `MenuBar`'s `MenuTree` (`path`, `label`, `shortcut`,
//! `enabled`, `checked`) on the UI thread and serves a lightweight JSON-lines Unix
//! domain socket at `$XDG_RUNTIME_DIR/minos-hud/<APP_ID>.sock`:
//! - `{"id": 1, "method": "hud.list", "params": {}}` -> flat list of menu actions
//! - `{"id": 2, "method": "hud.invoke", "params": {"id": "<action_id>"}}` -> queues
//!   the corresponding `Application::Message` into `Cosmic::update` on the UI thread.
//!
//! Zero external crate dependencies (no `serde_json`), zero `unsafe`, zero per-app code.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, RwLock};

use crate::widget::menu::Tree as MenuTree;

/// Metadata attached to `MenuTree` nodes during menu construction.
///
/// Intentionally non-generic over `Message` so `MenuTree<Message>` remains
/// `Send + Sync` even when `Message` is `!Send` or `!Sync`.
#[derive(Clone, Debug)]
pub(crate) enum HudNodeMeta {
    /// Root menu or subfolder (e.g. "File", "Edit", "View").
    Group { label: String },
    /// Leaf clickable menu item.
    Leaf {
        label: String,
        shortcut: Option<String>,
        enabled: bool,
        checked: bool,
        msg_id: Option<u64>,
    },
}

/// Serializable metadata exported over `hud.list`.
#[derive(Clone, Debug)]
struct HudActionMeta {
    id: String,
    label: String,
    path: Vec<String>,
    shortcut: Option<String>,
    enabled: bool,
    checked: bool,
}

static SNAPSHOT: OnceLock<RwLock<Vec<HudActionMeta>>> = OnceLock::new();
static PENDING_INVOKES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
static WAKE_TX: OnceLock<Mutex<Option<iced_futures::futures::channel::mpsc::Sender<()>>>> =
    OnceLock::new();
static SERVER_STARTED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

thread_local! {
    /// Captures the label passed to `menu_root(label)` so the immediately following
    /// `MenuTree::with_children(...)` knows the root menu's title.
    static LAST_ROOT_LABEL: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Monotonic token counter for stashed UI-thread menu messages.
    static NEXT_STASH_ID: Cell<u64> = const { Cell::new(0) };
    /// Staging map from `msg_id` -> type-erased `App::Message` (UI thread only).
    static STASHED_MESSAGES: RefCell<HashMap<u64, Box<dyn Any>>> = RefCell::new(HashMap::new());
    /// UI-thread-only map from `action_id` -> type-erased `App::Message` (no `Send` bound required).
    static ACTION_MESSAGES: RefCell<HashMap<String, Box<dyn Any>>> = RefCell::new(HashMap::new());
}

fn snapshot() -> &'static RwLock<Vec<HudActionMeta>> {
    SNAPSHOT.get_or_init(|| RwLock::new(Vec::new()))
}

fn pending_invokes() -> &'static Mutex<Vec<String>> {
    PENDING_INVOKES.get_or_init(|| Mutex::new(Vec::new()))
}

fn wake_tx() -> &'static Mutex<Option<iced_futures::futures::channel::mpsc::Sender<()>>> {
    WAKE_TX.get_or_init(|| Mutex::new(None))
}

/// Stash a leaf menu item's `Message` on the UI thread and return its `Send + Sync` token.
pub(crate) fn stash_leaf_message<Message: 'static>(msg: Message) -> u64 {
    let id = NEXT_STASH_ID.with(|c| {
        let v = c.get().wrapping_add(1);
        c.set(v);
        v
    });
    STASHED_MESSAGES.with(|cell| {
        let mut map = cell.borrow_mut();
        if map.len() >= 4096 {
            map.clear();
        }
        map.insert(id, Box::new(msg));
    });
    id
}

/// Record the label of a `menu_root(...)` button for the upcoming `MenuTree::with_children`.
pub(crate) fn record_root_label(label: &str) {
    let trimmed = label.trim();
    if !trimmed.is_empty() {
        LAST_ROOT_LABEL.with(|cell| {
            *cell.borrow_mut() = Some(trimmed.to_string());
        });
    }
}

/// Pop the last `menu_root(...)` label (if any) when building a `MenuTree::with_children`.
pub(crate) fn take_root_label() -> Option<String> {
    LAST_ROOT_LABEL.with(|cell| cell.borrow_mut().take())
}

fn slugify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_sep = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_sep = false;
        } else if !prev_sep {
            out.push('_');
            prev_sep = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "item".into()
    } else {
        out
    }
}

fn walk_tree<Message>(
    node: &MenuTree<Message>,
    path: &mut Vec<String>,
    metas: &mut Vec<HudActionMeta>,
    msg_tokens: &mut Vec<(String, u64)>,
    used_ids: &mut HashSet<String>,
) {
    match node.hud_meta.as_ref() {
        Some(HudNodeMeta::Group { label }) => {
            let pushed = !label.trim().is_empty();
            if pushed {
                path.push(label.trim().to_string());
            }
            for child in &node.children {
                walk_tree(child, path, metas, msg_tokens, used_ids);
            }
            if pushed {
                path.pop();
            }
        }
        Some(HudNodeMeta::Leaf {
            label,
            shortcut,
            enabled,
            checked,
            msg_id,
        }) => {
            let mut id_parts: Vec<String> = path.iter().map(|p| slugify(p)).collect();
            id_parts.push(slugify(label.as_str()));
            let base_id = id_parts.join(".");
            let mut id = base_id.clone();
            let mut suffix = 2usize;
            while !used_ids.insert(id.clone()) {
                id = format!("{base_id}_{suffix}");
                suffix += 1;
            }
            let is_enabled = *enabled;
            let is_checked = *checked;
            metas.push(HudActionMeta {
                id: id.clone(),
                label: label.clone(),
                path: path.clone(),
                shortcut: shortcut.clone(),
                enabled: is_enabled,
                checked: is_checked,
            });
            if is_enabled {
                if let Some(token) = *msg_id {
                    msg_tokens.push((id, token));
                }
            }
        }
        None => {
            for child in &node.children {
                walk_tree(child, path, metas, msg_tokens, used_ids);
            }
        }
    }
}

/// Called by `MenuBar::new` whenever an app builds its menu bar.
pub(crate) fn publish_menu<Message>(roots: &[MenuTree<Message>]) {
    let mut metas = Vec::new();
    let mut msg_tokens = Vec::new();
    let mut used_ids = HashSet::new();
    let mut path = Vec::new();
    for root in roots {
        walk_tree(root, &mut path, &mut metas, &mut msg_tokens, &mut used_ids);
    }
    if metas.is_empty() {
        return;
    }
    if let Ok(mut guard) = snapshot().write() {
        *guard = metas;
    }
    ACTION_MESSAGES.with(|cell| {
        let mut prev = std::mem::take(&mut *cell.borrow_mut());
        let mut next = HashMap::with_capacity(msg_tokens.len());
        STASHED_MESSAGES.with(|stash| {
            let mut stash = stash.borrow_mut();
            for (id, token) in msg_tokens {
                if let Some(boxed) = stash.remove(&token) {
                    next.insert(id, boxed);
                } else if let Some(existing) = prev.remove(&id) {
                    next.insert(id, existing);
                }
            }
            stash.clear();
        });
        *cell.borrow_mut() = next;
    });
}

/// Drain any queued HUD invocations on the UI thread and return their `Message`s.
pub(crate) fn drain_pending<Message: Clone + 'static>() -> Vec<Message> {
    let ids: Vec<String> = match pending_invokes().lock() {
        Ok(mut guard) => std::mem::take(&mut *guard),
        Err(_) => return Vec::new(),
    };
    if ids.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(ids.len());
    ACTION_MESSAGES.with(|cell| {
        let map = cell.borrow();
        for id in ids {
            if let Some(boxed) = map.get(&id) {
                if let Some(msg) = boxed.downcast_ref::<Message>() {
                    out.push(msg.clone());
                }
            }
        }
    });
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn serialize_snapshot_json() -> String {
    let guard = match snapshot().read() {
        Ok(g) => g,
        Err(_) => return "[]".into(),
    };
    let mut out = String::from("[");
    for (idx, item) in guard.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        out.push_str(&json_escape(&item.id));
        out.push_str(",\"label\":");
        out.push_str(&json_escape(&item.label));
        out.push_str(",\"path\":[");
        for (p_idx, p) in item.path.iter().enumerate() {
            if p_idx > 0 {
                out.push(',');
            }
            out.push_str(&json_escape(p));
        }
        out.push(']');
        if let Some(ref sc) = item.shortcut {
            out.push_str(",\"shortcut\":");
            out.push_str(&json_escape(sc));
        }
        out.push_str(",\"enabled\":");
        out.push_str(if item.enabled { "true" } else { "false" });
        out.push_str(",\"checked\":");
        out.push_str(if item.checked { "true" } else { "false" });
        out.push('}');
    }
    out.push(']');
    out
}

/// Minimal JSON string-field extractor for `{"method": "...", "params": {"id": "..."}}`.
fn extract_json_str(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = json.find(&needle)? + needle.len();
    let rest = json[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => {
                if let Some(esc) = chars.next() {
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        other => out.push(other),
                    }
                }
            }
            c => out.push(c),
        }
    }
    None
}

#[cfg(unix)]
fn ensure_socket_server(app_id: &str) {
    if app_id.is_empty() || app_id == "com.minos.Launcher" {
        return;
    }
    let started = SERVER_STARTED.get_or_init(|| Mutex::new(HashSet::new()));
    {
        let Ok(mut set) = started.lock() else {
            return;
        };
        if !set.insert(app_id.to_string()) {
            return;
        }
    }

    let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") else {
        return;
    };
    let safe_id = app_id.trim().replace('/', "_");
    let dir = PathBuf::from(runtime_dir).join("minos-hud");
    let sock_path = dir.join(format!("{safe_id}.sock"));

    let _ = std::thread::Builder::new()
        .name(format!("minos-hud-{safe_id}"))
        .spawn(move || {
            use std::os::unix::fs::PermissionsExt;
            use std::os::unix::net::UnixListener;

            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
            let _ = std::fs::remove_file(&sock_path);
            let Ok(listener) = UnixListener::bind(&sock_path) else {
                return;
            };
            let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));

            for incoming in listener.incoming() {
                let Ok(mut stream) = incoming else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(500)));
                let Ok(clone) = stream.try_clone() else {
                    continue;
                };
                let mut reader = BufReader::new(clone);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                    continue;
                }
                let trimmed = line.trim();
                let method = extract_json_str(trimmed, "method").unwrap_or_default();
                let reply = match method.as_str() {
                    "hud.list" => {
                        let list = serialize_snapshot_json();
                        format!("{{\"id\":1,\"ok\":true,\"result\":{list}}}\n")
                    }
                    "hud.invoke" => {
                        // Search inside params slice so we don't match top-level numeric `"id": 1`.
                        let params_slice = trimmed
                            .find("\"params\"")
                            .map(|i| &trimmed[i..])
                            .unwrap_or(trimmed);
                        if let Some(action_id) = extract_json_str(params_slice, "id") {
                            if let Ok(mut q) = pending_invokes().lock() {
                                q.push(action_id.clone());
                            }
                            if let Ok(mut tx_guard) = wake_tx().lock() {
                                if let Some(tx) = tx_guard.as_mut() {
                                    let _ = tx.try_send(());
                                }
                            }
                            format!(
                                "{{\"id\":1,\"ok\":true,\"result\":{{\"invoked\":{}}}}}\n",
                                json_escape(&action_id)
                            )
                        } else {
                            "{\"id\":1,\"ok\":false,\"error\":\"missing params.id\"}\n".into()
                        }
                    }
                    _ => "{\"id\":1,\"ok\":false,\"error\":\"unknown method\"}\n".into(),
                };
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.flush();
            }
        });
}

struct HudWake;

/// Subscription wired into `Cosmic::subscription()` that starts the per-app HUD socket
/// and wakes `Cosmic::update()` whenever `minos-launcher` invokes a menu action.
#[cfg(unix)]
pub(crate) fn subscription<Message: Send + 'static>(
    app_id: &'static str,
) -> iced_futures::Subscription<crate::Action<Message>> {
    use iced_futures::futures::{SinkExt, StreamExt};
    ensure_socket_server(app_id);
    iced_futures::Subscription::run_with(std::any::TypeId::of::<HudWake>(), |_| {
        iced::stream::channel(
            16,
            |mut output: iced_futures::futures::channel::mpsc::Sender<crate::Action<Message>>| async move {
                let (tx, mut rx) = iced_futures::futures::channel::mpsc::channel(16);
                if let Ok(mut guard) = wake_tx().lock() {
                    *guard = Some(tx);
                }
                while rx.next().await.is_some() {
                    let _ = output.send(crate::Action::None).await;
                }
            },
        )
    })
}

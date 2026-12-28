//! Persistent session state store (`MinosStateStore`) managing Rooms, Organic Focus Bubbles,
//! >5-bubble Sediment overflow, Hold-to-Pop 8s Undo snapshots, private-token Approval Gates,
//! SEP-1865 MCP App resources, persistent PTYs, per-bubble workspaces & `TraceStore`s,
//! and multi-harness turn execution via `minos-harness`.

use crate::auth::Authority;
use crate::cosmic_theme::{
    CosmicThemePatch, CosmicThemeState, cosmic_config_mtime_fingerprint, cosmic_swatches_json,
    read_cosmic_theme_from_dir, write_cosmic_theme_to_dir,
};
use crate::protocol::{
    ApprovalDecision, ApprovalGate, ApprovalId, ApprovalSeverity, ApprovalStatus, Bubble, BubbleId,
    BubbleMessage, BubbleResidency, BubbleStatus, CatalogLensKind, DaemonEvent,
    DaemonStateSnapshot, ERR_APPROVAL_TOKEN_INVALID, ERR_CROSS_BUBBLE_FORBIDDEN, ERR_NOT_FOUND,
    ERR_POP_EXPIRED, ERR_UNAUTHENTICATED, ERR_PRIVILEGED_UI_ONLY, FocusGovernorState, INVALID_PARAMS, LensId,
    LensInstance, LensSpec, McpAppResource, MessageRole, NativeAppDescriptor, NativeAppSession,
    NativeStageSlot, POP_UNDO_WINDOW_MS, PROTOCOL_VERSION, PeerRole, PopSnapshotSummary, PtySize,
    RpcError, Room, RoomId, SedimentReason, TaskItem, TaskPriority, TaskStatus, UsbVolumeSummary,
};
use crate::pty::{PtyHistorySlice, PtyManager, PtySession, PtySpawnSpec};
use crate::stage::{self, StageLayout};
use crate::ui_guardrails::{
    CspValidator, GuardrailError, UiCspMeta, UiHistorySummary, UiProfile, UiProfileHistory,
    ValidationReport,
};
use base64::Engine;
use minos_harness::{
    AutoEffortRouter, FocusGovernor, HarnessKind, HarnessRegistry, HarnessRequest,
    HarnessTurnResult, HarnessUiDirective, ModelTier, TraceEvent, TraceEventKind, TraceEventPatch,
    McpConfigOptions, TraceStore, mint_bubble_lease, synthesize_mcp_config_with_options,
    unix_now_ms,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::broadcast;
use uxp_mcp_bridge::control::{
    ControlClient, ControlRequest, ControlResponse, ControlTransport, InProcessControl,
    default_control_socket_path,
};
use uxp_mcp_bridge::policy::{CapabilityLease, ConsentTier, PolicyEngine, ToolDomain};

const BRIDGE_SYNC_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(400);

/// Mirrors `PolicyEngine` control mutations (`GrantLease`, `RevokeLease`, `PanicRevokeAll`)
/// to both `minosd`'s local in-process `PolicyEngine` and, whenever `uxp-mcp-bridge --daemon`
/// is running on `default_control_socket_path()`, the live host daemon socket used by
/// sandboxed MCP proxies and `cosmic-applet-uxp`.
struct MirroredBridgeControl {
    local: InProcessControl,
    daemon_socket: Option<PathBuf>,
    synced_leases: Arc<Mutex<HashSet<String>>>,
}

impl MirroredBridgeControl {
    fn new(policy: Arc<PolicyEngine>, synced_leases: Arc<Mutex<HashSet<String>>>) -> Self {
        let daemon_socket = default_control_socket_path().ok().filter(|p| p.exists());
        Self {
            local: InProcessControl::new(policy),
            daemon_socket,
            synced_leases,
        }
    }

    fn client(&self) -> Option<ControlClient> {
        let sock = self.daemon_socket.as_ref()?;
        Some(ControlClient::with_timeout(sock, BRIDGE_SYNC_TIMEOUT))
    }

    fn try_fetch_daemon_leases(&self) -> Option<Vec<CapabilityLease>> {
        self.client()?.status().ok().map(|st| st.active_leases)
    }

    fn try_push_lease_to_daemon(&self, lease: &CapabilityLease) -> bool {
        let Some(client) = self.client() else {
            return false;
        };
        if matches!(
            client.send(&ControlRequest::GrantLease {
                lease: lease.clone(),
            }),
            Ok(ControlResponse::Ok { .. })
        ) {
            if let Ok(mut set) = self.synced_leases.lock() {
                set.insert(lease.lease_id.clone());
            }
            true
        } else {
            false
        }
    }
}

impl MirroredBridgeControl {
    /// Apply `req` locally and to the bridge daemon. The second value says why the daemon, which
    /// enforces leases for sandboxed agents, did not confirm it; `None` if it did or is not running.
    fn send_both(
        &self,
        req: &ControlRequest,
    ) -> std::io::Result<(ControlResponse, Option<String>)> {
        let local_resp = self.local.send(req)?;
        let Some(client) = self.client() else {
            return Ok((local_resp, None));
        };
        let problem = match client.send(req) {
            Ok(ControlResponse::Error { message }) => Some(message),
            Ok(_) => {
                if let Ok(mut set) = self.synced_leases.lock() {
                    match req {
                        ControlRequest::GrantLease { lease } => {
                            set.insert(lease.lease_id.clone());
                        }
                        ControlRequest::RevokeLease { lease_id } => {
                            set.remove(lease_id);
                        }
                        ControlRequest::PanicRevokeAll => {
                            set.clear();
                        }
                        ControlRequest::GetStatus | ControlRequest::SetMasterEnabled { .. } => {}
                    }
                }
                None
            }
            // A socket file nobody listens on: there is no daemon left to enforce anything.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                ) =>
            {
                None
            }
            Err(e) => Some(e.to_string()),
        };
        if let Some(why) = &problem {
            tracing::warn!(error = %why, "uxp-mcp-bridge daemon did not confirm a lease change");
        }
        Ok((local_resp, problem))
    }

    /// As `send`, but fails unless a running daemon confirmed the change too.
    fn send_confirmed(&self, req: &ControlRequest) -> Result<ControlResponse, String> {
        match self.send_both(req) {
            Ok((resp, None)) => Ok(resp),
            Ok((_, Some(why))) => Err(why),
            Err(e) => Err(e.to_string()),
        }
    }
}

impl ControlTransport for MirroredBridgeControl {
    fn send(&self, req: &ControlRequest) -> std::io::Result<ControlResponse> {
        self.send_both(req).map(|(resp, _)| resp)
    }
}

/// The error for a revocation or switch-off that the bridge daemon did not confirm.
fn bridge_unconfirmed(what: &str, why: &str) -> RpcError {
    RpcError::new(
        -32011,
        format!("{what} was not confirmed by the AI bridge, so agents may still have access: {why}"),
    )
}

/// Write a bubble's `0600` `mcp_config.json`, handing its MCP servers the agent token.
fn write_agent_mcp_config(
    authority: &Authority,
    session_dir: &Path,
    bubble_id: &str,
    minosd_socket: &Path,
    lease_id: Option<&str>,
) -> std::io::Result<()> {
    let options = McpConfigOptions {
        agent_token: Some(authority.agent_token(bubble_id)),
        ..McpConfigOptions::default()
    };
    synthesize_mcp_config_with_options(session_dir, bubble_id, minosd_socket, lease_id, &options)
        .map(|_| ())
}

/// The `minosd` socket as an agent's processes see it.
fn agent_socket_as_seen(socket: &Path) -> PathBuf {
    if minos_sandbox::unsandboxed() {
        socket.to_path_buf()
    } else {
        PathBuf::from(minos_sandbox::MINOSD_SOCKET)
    }
}

/// What may be handed to a desktop app, which runs with the user's rights: a web address for the
/// browser, else a file that really lies in the bubble's workspace or on removable media. The
/// target may come from an agent, so it can be neither an option nor a link elsewhere.
fn native_app_argument(app_id: &str, target: &str, workspace: &Path) -> Result<String, RpcError> {
    let refused = |why: &str| RpcError::new(INVALID_PARAMS, format!("target '{target}' {why}"));
    if matches!(app_id, "chromium" | "firefox" | "browser") {
        return if target.starts_with("http://") || target.starts_with("https://") {
            if app_id == "chromium" {
                Ok(format!("--app={target}"))
            } else {
                Ok(target.to_string())
            }
        } else {
            Err(refused("is not a web address"))
        };
    }
    // A terminal would run what it is given.
    if app_id == "cosmic-term" {
        return Err(refused("cannot be given to a terminal"));
    }
    let path = if target.starts_with("~/") {
        if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home).join(&target[2..])
        } else {
            workspace.join(target)
        }
    } else {
        workspace.join(target)
    };
    if target.starts_with('-')
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(refused("is not a plain path"));
    }
    // The file may not exist yet; its directory must.
    let real = fs::canonicalize(&path)
        .or_else(|e| match (path.parent(), path.file_name()) {
            (Some(dir), Some(name)) if fs::symlink_metadata(&path).is_err() => {
                fs::canonicalize(dir).map(|dir| dir.join(name))
            }
            _ => Err(e),
        })
        .map_err(|_| refused("does not exist"))?;
    let mut allowed_roots: Vec<PathBuf> = vec![
        workspace.to_path_buf(),
        PathBuf::from("/run/media"),
        PathBuf::from("/media"),
        PathBuf::from("/uxp"),
    ];
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        allowed_roots.push(PathBuf::from(home));
    }
    let allowed = allowed_roots
        .iter()
        .any(|root| fs::canonicalize(root).is_ok_and(|root| real.starts_with(root)));
    if !allowed {
        return Err(refused("is outside the allowed directories"));
    }
    Ok(real.to_string_lossy().into_owned())
}

fn parse_desktop_entry_descriptor(path: &Path, content: &str) -> Option<NativeAppDescriptor> {
    let mut in_entry = false;
    let mut name: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut exec_raw: Option<String> = None;
    let mut categories = String::new();
    let mut no_display = false;
    let mut hidden = false;
    let mut is_applet = false;
    let mut entry_type = String::new();

    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "Type" => entry_type = v.to_string(),
            "Name" if name.is_none() => name = Some(v.to_string()),
            "Comment" | "GenericName" if comment.is_none() => comment = Some(v.to_string()),
            "Exec" if exec_raw.is_none() => exec_raw = Some(v.to_string()),
            "Categories" => categories = v.to_string(),
            "NoDisplay" => no_display = v.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = v.eq_ignore_ascii_case("true"),
            "X-CosmicApplet" => is_applet = v.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if entry_type != "Application" || no_display || hidden || is_applet {
        return None;
    }
    let name = name?;
    let exec_raw = exec_raw?;
    let exec_program = exec_raw
        .split_whitespace()
        .next()?
        .trim_matches('"')
        .to_string();
    if exec_program.is_empty() {
        return None;
    }
    let app_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&exec_program)
        .to_ascii_lowercase();
    let cat_lower = categories.to_ascii_lowercase();
    let category = if cat_lower.contains("webbrowser") {
        "browser"
    } else if cat_lower.contains("audiovideo") || cat_lower.contains("video") {
        "media"
    } else if cat_lower.contains("filemanager") {
        "files"
    } else if cat_lower.contains("office") || cat_lower.contains("graphics") {
        "productivity"
    } else {
        "system"
    };
    Some(NativeAppDescriptor {
        app_id,
        name,
        summary: comment.unwrap_or_else(|| "Applicazione Wayland installata".to_string()),
        category: category.to_string(),
        exec_program,
        supports_mcp: false,
        default_slot: NativeStageSlot::SplitDetail,
    })
}

/// The private `$HOME` of one of a bubble's sandboxes, never shared with another bubble.
fn agent_state_dir(bubble_dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let homes = bubble_dir.join("agent-home");
    ensure_dir_0700(&homes)?;
    let home = homes.join(name);
    ensure_dir_0700(&home)?;
    Ok(home)
}

/// An app that ends well this soon has only passed its request on to a running instance.
const HANDOVER_WINDOW: std::time::Duration = std::time::Duration::from_secs(3);

/// Persisted JSON schema stored at `<data_dir>/state.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedState {
    pub revision: u64,
    pub active_room_id: RoomId,
    pub focused_bubble_id: Option<BubbleId>,
    pub default_harness: HarnessKind,
    pub global_focus_pct: u8,
    pub rooms: Vec<Room>,
    pub bubbles: Vec<Bubble>,
    pub tasks: Vec<TaskItem>,
    pub lenses: Vec<LensInstance>,
    #[serde(default)]
    pub native_apps: Vec<NativeAppSession>,
    pub mcp_resources: HashMap<String, McpAppResource>,
    /// Persisted approval gates NEVER carry `confirm_token` (`confirm_token` is `None`).
    pub approvals: Vec<ApprovalGate>,
    pub ui_history: UiProfileHistory,
    #[serde(default)]
    pub cosmic_theme: CosmicThemeState,
}

#[derive(Debug, Clone)]
struct BubbleFocusBackup {
    bubble_id: BubbleId,
    focus_pct: u8,
    model_tier: ModelTier,
    archived: bool,
    residency: BubbleResidency,
    status: BubbleStatus,
}

#[derive(Debug, Clone)]
struct PopSnapshot {
    summary: PopSnapshotSummary,
    bubble: Bubble,
    frozen_lenses: Vec<LensInstance>,
    frozen_resources: Vec<McpAppResource>,
    room_focus_backup: Vec<BubbleFocusBackup>,
    previous_focused_bubble_id: Option<BubbleId>,
}

struct StoreMutable {
    state: PersistedState,
    /// Private server-side map of `approval_id -> 256-bit hex confirm_token`.
    /// NEVER serialized to disk, NEVER logged to `trace.jsonl`, and NEVER exposed to MCP tools.
    private_confirm_tokens: HashMap<ApprovalId, String>,
    pop_snapshots: Vec<PopSnapshot>,
    trace_stores: HashMap<BubbleId, TraceStore>,
    cosmic_mtime_fingerprint: u128,
}

pub struct MinosStateStore {
    data_dir: PathBuf,
    cosmic_config_dir: PathBuf,
    minosd_socket_hint: PathBuf,
    pop_undo_window_ms: u64,
    inner: Mutex<StoreMutable>,
    pty_manager: Arc<PtyManager>,
    policy_engine: Arc<PolicyEngine>,
    daemon_synced_leases: Arc<Mutex<HashSet<String>>>,
    harness_registry: RwLock<HarnessRegistry>,
    events_tx: broadcast::Sender<DaemonEvent>,
    authority: Arc<Authority>,
    /// PTYs opened by an agent role; the only ones an agent may drive or read.
    agent_ptys: Mutex<HashSet<String>>,
    /// Session environment variables injected by `minos-agentshell-session` (e.g. `WAYLAND_DISPLAY`).
    session_env: Mutex<HashMap<String, String>>,
    /// What the shell last asked for; `None` until it does.
    stage: Mutex<Option<StageLayout>>,
}

impl MinosStateStore {
    /// Resolve the default persistent data directory (`MINOSD_DATA_DIR` or `$HOME/.local/share/minos`).
    pub fn default_data_dir() -> io::Result<PathBuf> {
        if let Ok(custom) = std::env::var("MINOSD_DATA_DIR")
            && !custom.trim().is_empty()
        {
            return Ok(PathBuf::from(custom));
        }
        if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME")
            && !xdg_data.trim().is_empty()
        {
            return Ok(PathBuf::from(xdg_data).join("minos"));
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return Ok(PathBuf::from(home).join(".local/share/minos"));
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "neither MINOSD_DATA_DIR, XDG_DATA_HOME, nor HOME is set",
        ))
    }

    /// Open (or initialize & seed) a `MinosStateStore` rooted at `data_dir`.
    pub fn open(data_dir: impl Into<PathBuf>) -> std::io::Result<Arc<Self>> {
        Self::open_with_options(data_dir, None, POP_UNDO_WINDOW_MS, false)
    }

    pub fn open_with_options(
        data_dir: impl Into<PathBuf>,
        socket_hint: Option<PathBuf>,
        pop_undo_window_ms: u64,
        prefer_external_harnesses: bool,
    ) -> std::io::Result<Arc<Self>> {
        Self::open_with_cosmic_dir(
            data_dir,
            socket_hint,
            pop_undo_window_ms,
            prefer_external_harnesses,
            None,
        )
    }

    pub fn open_with_cosmic_dir(
        data_dir: impl Into<PathBuf>,
        socket_hint: Option<PathBuf>,
        pop_undo_window_ms: u64,
        prefer_external_harnesses: bool,
        explicit_cosmic_dir: Option<PathBuf>,
    ) -> std::io::Result<Arc<Self>> {
        let data_dir = data_dir.into();
        ensure_dir_0700(&data_dir)?;

        let minosd_socket_hint =
            socket_hint.unwrap_or_else(|| data_dir.join("runtime/minosd.sock"));
        let state_path = data_dir.join("state.json");

        let mut persisted = if state_path.exists() {
            let raw = fs::read_to_string(&state_path)?;
            let mut loaded: PersistedState = serde_json::from_str(&raw).map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("corrupt state.json: {e}"),
                )
            })?;
            // Strip any stale tokens or pending transient approvals from previous process lifetime
            for gate in &mut loaded.approvals {
                gate.confirm_token = None;
                if gate.status == ApprovalStatus::Pending {
                    gate.status = ApprovalStatus::Expired;
                }
            }
            // Their processes belonged to the previous session: the PIDs may be anybody's by now.
            loaded.native_apps.clear();
            loaded
        } else {
            seed_default_state(&data_dir)
        };
        ensure_shell_rooms(&data_dir, &mut persisted);

        let policy_engine = Arc::new(PolicyEngine::new());
        let daemon_synced_leases = Arc::new(Mutex::new(HashSet::new()));
        let control = MirroredBridgeControl::new(
            Arc::clone(&policy_engine),
            Arc::clone(&daemon_synced_leases),
        );

        let authority = Arc::new(Authority::new());
        let mut trace_stores = HashMap::new();
        for bubble in &mut persisted.bubbles {
            let bdir = bubble_base_dir(&data_dir, &bubble.room_id, &bubble.bubble_id);
            let wdir = bdir.join("workspace");
            let sdir = bdir.join("session");
            ensure_dir_0700(&bdir)?;
            ensure_dir_0700(&wdir)?;
            ensure_dir_0700(&sdir)?;
            bubble.workspace_dir = wdir.to_string_lossy().into_owned();

            // `PolicyEngine` is in-memory on both `minosd` and `uxp-mcp-bridge --daemon`, so
            // replace any persisted lease IDs from a previous process lifetime with a fresh live lease.
            bubble.lease_ids.clear();
            if !bubble.archived
                && let Ok(lease) = mint_bubble_lease(
                    &control,
                    &bubble.bubble_id,
                    bubble.harness,
                    vec![
                        ToolDomain::Pim,
                        ToolDomain::Fabric,
                        ToolDomain::Craft,
                        ToolDomain::Cosmic,
                    ],
                    vec![format!("ux://me/home/minos/{}", bubble.room_id)],
                    86_400,
                )
            {
                bubble.lease_ids.push(lease.lease_id);
            }

            let _ = write_agent_mcp_config(
                &authority,
                &sdir,
                &bubble.bubble_id,
                &agent_socket_as_seen(&minosd_socket_hint),
                bubble.lease_ids.first().map(String::as_str),
            );

            if let Ok(ts) = TraceStore::open(&bubble.bubble_id, &bdir) {
                trace_stores.insert(bubble.bubble_id.clone(), ts);
            }
        }

        let cosmic_config_dir = explicit_cosmic_dir.unwrap_or_else(|| {
            std::env::var("MINOSD_COSMIC_CONFIG_DIR")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir.join("cosmic"))
        });
        let initial_fp = cosmic_config_mtime_fingerprint(&cosmic_config_dir);
        if initial_fp > 0 {
            persisted.cosmic_theme = read_cosmic_theme_from_dir(&cosmic_config_dir);
            let _ = persisted.ui_history.adapt_json(
                &persisted.cosmic_theme.to_ui_profile_patch_json(),
                "cosmic-theme".to_string(),
                "Initial sync from COSMIC desktop config",
            );
        }

        let (events_tx, _) = broadcast::channel(1024);
        let pty_manager = Arc::new(PtyManager::new());

        let store = Arc::new(Self {
            data_dir,
            cosmic_config_dir,
            minosd_socket_hint,
            pop_undo_window_ms: pop_undo_window_ms.max(50),
            inner: Mutex::new(StoreMutable {
                state: persisted,
                private_confirm_tokens: HashMap::new(),
                pop_snapshots: Vec::new(),
                trace_stores,
                cosmic_mtime_fingerprint: initial_fp,
            }),
            pty_manager: Arc::clone(&pty_manager),
            policy_engine,
            daemon_synced_leases,
            harness_registry: RwLock::new(HarnessRegistry::new(prefer_external_harnesses)),
            events_tx: events_tx.clone(),
            authority,
            agent_ptys: Mutex::new(HashSet::new()),
            session_env: Mutex::new(HashMap::new()),
            stage: Mutex::new(None),
        });

        // Persist initial seeded state if `state.json` did not exist yet
        if !state_path.exists() {
            store.persist_locked_snapshot()?;
        }

        // Forward live PTY output chunks as `pty.output` `DaemonEvent`s whenever a tokio runtime is active
        let mut pty_rx = pty_manager.subscribe_all();
        let pty_events_tx = events_tx;
        let store_weak = Arc::downgrade(&store);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                while let Ok(chunk) = pty_rx.recv().await {
                    let rev = store_weak
                        .upgrade()
                        .map(|s| s.current_revision())
                        .unwrap_or(1);
                    let ev = DaemonEvent::new(
                        "pty",
                        "pty.output",
                        rev,
                        unix_now_ms(),
                        json!({
                            "pty_id": chunk.pty_id,
                            "room_id": chunk.room_id,
                            "bubble_id": chunk.bubble_id,
                            "seq_bytes": chunk.seq_bytes,
                            "data_b64": chunk.data_b64(),
                            "text": chunk.lossy_utf8(),
                        }),
                    );
                    let _ = pty_events_tx.send(ev);
                }
            });
        }

        Ok(store)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn authority(&self) -> &Arc<Authority> {
        &self.authority
    }

    pub fn has_bubble(&self, bubble_id: &str) -> bool {
        self.inner
            .lock()
            .expect("store mutex poisoned")
            .state
            .bubbles
            .iter()
            .any(|b| b.bubble_id == bubble_id)
    }

    /// Lens owner: `None` if no such lens, `Some(None)` for a room-level lens.
    pub fn lens_owner(&self, lens_id: &str) -> Option<Option<BubbleId>> {
        self.inner
            .lock()
            .expect("store mutex poisoned")
            .state
            .lenses
            .iter()
            .find(|l| l.lens_id == lens_id)
            .map(|l| l.bubble_id.clone())
    }

    pub fn pty_manager(&self) -> &Arc<PtyManager> {
        &self.pty_manager
    }

    pub fn policy_engine(&self) -> &Arc<PolicyEngine> {
        &self.policy_engine
    }

    pub fn set_prefer_external_harnesses(&self, prefer: bool) {
        if let Ok(mut reg) = self.harness_registry.write() {
            reg.set_prefer_external_binaries(prefer);
        }
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<DaemonEvent> {
        self.events_tx.subscribe()
    }

    pub fn current_revision(&self) -> u64 {
        self.inner
            .lock()
            .map(|g| g.state.revision)
            .unwrap_or(1)
    }

    fn persist_locked_snapshot(&self) -> std::io::Result<()> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| std::io::Error::other("store mutex poisoned"))?;
        write_persisted_state(&self.data_dir, &guard.state)
    }

    /// Build a role-scoped [`DaemonStateSnapshot`]. `confirm_token` is populated ONLY when
    /// `role == PeerRole::TrustedUi`.
    pub fn snapshot(&self, role: &PeerRole, room_filter: Option<&str>) -> DaemonStateSnapshot {
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();
        self.reap_expired_pops_locked(&mut guard, now);

        let bubbles: Vec<Bubble> = guard
            .state
            .bubbles
            .iter()
            .filter(|b| room_filter.is_none_or(|rid| b.room_id == rid))
            .cloned()
            .collect();

        let tasks: Vec<TaskItem> = guard
            .state
            .tasks
            .iter()
            .filter(|t| room_filter.is_none_or(|rid| t.room_id == rid))
            .cloned()
            .collect();

        let lenses: Vec<LensInstance> = guard
            .state
            .lenses
            .iter()
            .filter(|l| room_filter.is_none_or(|rid| l.room_id == rid))
            .cloned()
            .collect();

        let native_apps: Vec<NativeAppSession> = guard
            .state
            .native_apps
            .iter()
            .filter(|a| room_filter.is_none_or(|rid| a.room_id == rid))
            .cloned()
            .collect();

        let approvals: Vec<ApprovalGate> = guard
            .state
            .approvals
            .iter()
            .filter(|a| room_filter.is_none_or(|rid| a.room_id == rid))
            .map(|gate| {
                let mut g = gate.clone();
                if role.is_trusted_ui() && g.status == ApprovalStatus::Pending {
                    g.confirm_token = guard.private_confirm_tokens.get(&g.approval_id).cloned();
                } else {
                    g.confirm_token = None;
                }
                g
            })
            .collect();

        let pop_undo_buffer: Vec<PopSnapshotSummary> = guard
            .pop_snapshots
            .iter()
            .filter(|p| room_filter.is_none_or(|rid| p.summary.room_id == rid))
            .map(|p| p.summary.clone())
            .collect();

        let mut snapshot = DaemonStateSnapshot {
            protocol_version: PROTOCOL_VERSION.to_string(),
            revision: guard.state.revision,
            timestamp_ms: now,
            active_room_id: guard.state.active_room_id.clone(),
            focused_bubble_id: guard.state.focused_bubble_id.clone(),
            rooms: guard.state.rooms.clone(),
            bubbles,
            pop_undo_buffer,
            tasks,
            lenses,
            native_apps,
            approvals,
            ptys: self.pty_manager.list_summaries(),
            focus_governor: FocusGovernorState {
                focus_pct: guard.state.global_focus_pct,
                active_tier: FocusGovernor::tier_for_focus(guard.state.global_focus_pct),
                default_harness: guard.state.default_harness,
            },
            active_leases: Vec::new(),
            ui_profile: guard.state.ui_history.current.clone(),
            ui_revision: guard.state.ui_history.ui_revision,
            cosmic_theme: guard.state.cosmic_theme.clone(),
        };
        drop(guard);
        snapshot.active_leases = self.synced_active_leases();
        scope_snapshot(&mut snapshot, role);
        snapshot
    }

    // ========================================================================
    // Rooms
    // ========================================================================

    pub fn list_rooms(&self) -> Vec<Room> {
        self.inner
            .lock()
            .expect("store mutex poisoned")
            .state
            .rooms
            .clone()
    }

    pub fn switch_room(
        &self,
        room_id: &str,
        create_if_missing: bool,
        title: Option<String>,
        working_dir: Option<String>,
    ) -> Result<Room, RpcError> {
        let trimmed = room_id.trim();
        if trimmed.is_empty() {
            return Err(RpcError::new(INVALID_PARAMS, "room_id must not be empty"));
        }

        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();

        let room = if let Some(existing) = guard
            .state
            .rooms
            .iter()
            .find(|r| r.room_id == trimmed)
            .cloned()
        {
            existing
        } else if create_if_missing {
            let rdir = self.data_dir.join("rooms").join(trimmed);
            let _ = ensure_dir_0700(&rdir);
            let created = Room {
                room_id: trimmed.to_string(),
                title: title.unwrap_or_else(|| trimmed.to_string()),
                icon: "layers".to_string(),
                working_dir: working_dir
                    .unwrap_or_else(|| rdir.to_string_lossy().into_owned()),
                default_rid_scope: vec![format!("ux://me/home/minos/{trimmed}")],
                active_lens_id: None,
                perspective_name: None,
                created_at_ms: now,
            };
            guard.state.rooms.push(created.clone());
            created
        } else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("room '{trimmed}' not found"),
            ));
        };

        guard.state.active_room_id = room.room_id.clone();
        guard.state.focused_bubble_id = guard
            .state
            .bubbles
            .iter()
            .find(|b| b.room_id == room.room_id && !b.archived)
            .map(|b| b.bubble_id.clone());
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        let focused = guard.state.focused_bubble_id.clone();
        drop(guard);

        self.emit(
            "state",
            "room.switched",
            rev,
            json!({
                "active_room_id": room.room_id,
                "focused_bubble_id": focused,
            }),
        );
        self.emit_state_updated(rev);
        Ok(room)
    }

    // ========================================================================
    // Bubbles (Create, Focus, Sediment >5 Overflow, Hold-to-Pop & Undo)
    // ========================================================================

    pub fn list_bubbles(&self, room_id: Option<&str>) -> Vec<Bubble> {
        let guard = self.inner.lock().expect("store mutex poisoned");
        guard
            .state
            .bubbles
            .iter()
            .filter(|b| room_id.is_none_or(|r| b.room_id == r))
            .cloned()
            .collect()
    }

    pub fn create_bubble(
        &self,
        room_id: Option<&str>,
        title: impl Into<String>,
        subtitle: Option<String>,
        harness: Option<HarnessKind>,
        focus_pct: Option<u8>,
        focus: bool,
    ) -> Result<(Bubble, Vec<BubbleId>), RpcError> {
        let title = title.into();
        if title.trim().is_empty() {
            return Err(RpcError::new(
                INVALID_PARAMS,
                "bubble title must not be empty",
            ));
        }

        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();
        let target_room = room_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| guard.state.active_room_id.clone());

        if !guard.state.rooms.iter().any(|r| r.room_id == target_room) {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("room '{target_room}' not found"),
            ));
        }

        let bubble_id = mint_prefixed_id("bub");
        let harness_kind = harness.unwrap_or(guard.state.default_harness);
        let requested_focus = FocusGovernor::snap_to_step(focus_pct.unwrap_or(25).clamp(5, 100));
        let model_tier = FocusGovernor::tier_for_focus(requested_focus);

        let bdir = bubble_base_dir(&self.data_dir, &target_room, &bubble_id);
        let wdir = bdir.join("workspace");
        let sdir = bdir.join("session");
        ensure_dir_0700(&bdir).map_err(io_to_rpc)?;
        ensure_dir_0700(&wdir).map_err(io_to_rpc)?;
        ensure_dir_0700(&sdir).map_err(io_to_rpc)?;

        let control = MirroredBridgeControl::new(
            Arc::clone(&self.policy_engine),
            Arc::clone(&self.daemon_synced_leases),
        );
        let mut lease_ids = Vec::new();
        if let Ok(lease) = mint_bubble_lease(
            &control,
            &bubble_id,
            harness_kind,
            vec![
                ToolDomain::Pim,
                ToolDomain::Fabric,
                ToolDomain::Craft,
                ToolDomain::Cosmic,
            ],
            vec![format!("ux://me/home/minos/{target_room}")],
            86_400,
        ) {
            lease_ids.push(lease.lease_id);
        }

        let _ = write_agent_mcp_config(
            &self.authority,
            &sdir,
            &bubble_id,
            &agent_socket_as_seen(&self.minosd_socket_hint),
            lease_ids.first().map(String::as_str),
        );
        if let Ok(ts) = TraceStore::open(&bubble_id, &bdir) {
            guard.trace_stores.insert(bubble_id.clone(), ts);
        }

        let bubble = Bubble {
            bubble_id: bubble_id.clone(),
            room_id: target_room.clone(),
            title: title.trim().to_string(),
            subtitle: subtitle.unwrap_or_else(|| format!("{} session", harness_kind.as_str())),
            status: BubbleStatus::Idle,
            focus_pct: requested_focus,
            model_tier,
            harness: harness_kind,
            archived: false,
            residency: BubbleResidency::Active {
                slot_index: 0,
                pinned: false,
            },
            lease_ids,
            pty_ids: Vec::new(),
            lens_ids: Vec::new(),
            active_lens_id: None,
            ui_model_context: None,
            messages: Vec::new(),
            workspace_dir: wdir.to_string_lossy().into_owned(),
            created_at_ms: now,
            last_active_at_ms: now,
        };

        guard.state.bubbles.push(bubble);
        if focus {
            guard.state.focused_bubble_id = Some(bubble_id.clone());
        }

        let evicted = enforce_room_active_cap_and_reindex(
            &mut guard.state,
            &target_room,
            Some(&bubble_id),
            now,
        );
        rebalance_room_focus(&mut guard.state, &target_room, &bubble_id, requested_focus);

        let created = guard
            .state
            .bubbles
            .iter()
            .find(|b| b.bubble_id == bubble_id)
            .cloned()
            .unwrap();
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        for ev_id in &evicted {
            self.emit(
                "bubble",
                "bubble.archived",
                rev,
                json!({
                    "bubble_id": ev_id,
                    "reason": "capacity_overflow",
                }),
            );
        }
        self.emit(
            "bubble",
            "bubble.created",
            rev,
            json!({
                "bubble": created,
                "evicted_to_sediment": evicted,
            }),
        );
        self.emit_state_updated(rev);
        Ok((created, evicted))
    }

    pub fn focus_bubble(&self, bubble_id: &str) -> Result<(Bubble, Vec<BubbleId>), RpcError> {
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();

        let Some(idx) = guard
            .state
            .bubbles
            .iter()
            .position(|b| b.bubble_id == bubble_id)
        else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("bubble '{bubble_id}' not found"),
            ));
        };

        let room_id = guard.state.bubbles[idx].room_id.clone();
        let was_archived = guard.state.bubbles[idx].archived;
        if was_archived {
            guard.state.bubbles[idx].archived = false;
            guard.state.bubbles[idx].residency = BubbleResidency::Active {
                slot_index: 0,
                pinned: false,
            };
            if guard.state.bubbles[idx].focus_pct == 0 {
                guard.state.bubbles[idx].focus_pct = 25;
                guard.state.bubbles[idx].model_tier = ModelTier::Fast;
            }
        }
        guard.state.bubbles[idx].last_active_at_ms = now;
        guard.state.focused_bubble_id = Some(bubble_id.to_string());
        guard.state.active_room_id = room_id.clone();

        let evicted =
            enforce_room_active_cap_and_reindex(&mut guard.state, &room_id, Some(bubble_id), now);
        if was_archived {
            let target_f = guard
                .state
                .bubbles
                .iter()
                .find(|b| b.bubble_id == bubble_id)
                .map(|b| b.focus_pct)
                .unwrap_or(25);
            rebalance_room_focus(&mut guard.state, &room_id, bubble_id, target_f);
        }

        let updated = guard
            .state
            .bubbles
            .iter()
            .find(|b| b.bubble_id == bubble_id)
            .cloned()
            .unwrap();
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit(
            "bubble",
            "bubble.focused",
            rev,
            json!({
                "focused_bubble_id": bubble_id,
                "residency": updated.residency,
                "evicted_to_sediment": evicted,
            }),
        );
        self.emit_state_updated(rev);
        Ok((updated, evicted))
    }

    pub fn archive_bubble(&self, role: &PeerRole, bubble_id: &str) -> Result<Bubble, RpcError> {
        self.check_bubble_scope(role, bubble_id)?;
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();

        let Some(idx) = guard
            .state
            .bubbles
            .iter()
            .position(|b| b.bubble_id == bubble_id)
        else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("bubble '{bubble_id}' not found"),
            ));
        };

        let reason = if role.is_trusted_ui() {
            SedimentReason::UserArchived
        } else {
            SedimentReason::AgentArchived
        };
        let room_id = guard.state.bubbles[idx].room_id.clone();
        guard.state.bubbles[idx].archived = true;
        guard.state.bubbles[idx].focus_pct = 0;
        guard.state.bubbles[idx].model_tier = ModelTier::Suspended;
        guard.state.bubbles[idx].residency = BubbleResidency::Sediment {
            archived_at_ms: now,
            reason,
        };

        if guard.state.focused_bubble_id.as_deref() == Some(bubble_id) {
            guard.state.focused_bubble_id = guard
                .state
                .bubbles
                .iter()
                .find(|b| b.room_id == room_id && !b.archived)
                .map(|b| b.bubble_id.clone());
        }

        let _ = enforce_room_active_cap_and_reindex(&mut guard.state, &room_id, None, now);
        let archived = guard
            .state
            .bubbles
            .iter()
            .find(|b| b.bubble_id == bubble_id)
            .cloned()
            .unwrap();
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit(
            "bubble",
            "bubble.archived",
            rev,
            json!({
                "bubble_id": bubble_id,
                "residency": archived.residency,
            }),
        );
        self.emit_state_updated(rev);
        Ok(archived)
    }

    pub fn unarchive_bubble(&self, bubble_id: &str) -> Result<(Bubble, Vec<BubbleId>), RpcError> {
        self.focus_bubble(bubble_id)
    }

    /// Hold-to-Pop: snapshots the bubble and the room's exact pre-pop focus/status state into
    /// `pop_undo_buffer` (`8,000 ms` TTL) and proportionally rebalances remaining active bubbles
    /// via `FocusGovernor`.
    pub fn pop_bubble(&self, bubble_id: &str) -> Result<PopSnapshotSummary, RpcError> {
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();
        self.reap_expired_pops_locked(&mut guard, now);

        let Some(idx) = guard
            .state
            .bubbles
            .iter()
            .position(|b| b.bubble_id == bubble_id)
        else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("bubble '{bubble_id}' not found"),
            ));
        };

        let room_id = guard.state.bubbles[idx].room_id.clone();
        let previous_focused = guard.state.focused_bubble_id.clone();

        // Snapshot exact focus/status/residency across all sibling bubbles in the room BEFORE rebalancing!
        let room_focus_backup: Vec<BubbleFocusBackup> = guard
            .state
            .bubbles
            .iter()
            .filter(|b| b.room_id == room_id && b.bubble_id != bubble_id)
            .map(|b| BubbleFocusBackup {
                bubble_id: b.bubble_id.clone(),
                focus_pct: b.focus_pct,
                model_tier: b.model_tier,
                archived: b.archived,
                residency: b.residency.clone(),
                status: b.status,
            })
            .collect();

        let popped_bubble = guard.state.bubbles.remove(idx);
        let prev_slot = match popped_bubble.residency {
            BubbleResidency::Active { slot_index, .. } => Some(slot_index),
            BubbleResidency::Sediment { .. } => None,
        };

        // Detach lenses & MCP App resources owned by this bubble into the frozen snapshot
        let mut frozen_lenses = Vec::new();
        let mut remaining_lenses = Vec::with_capacity(guard.state.lenses.len());
        for lens in guard.state.lenses.drain(..) {
            if lens.bubble_id.as_deref() == Some(bubble_id) {
                frozen_lenses.push(lens);
            } else {
                remaining_lenses.push(lens);
            }
        }
        guard.state.lenses = remaining_lenses;

        let mut frozen_resources = Vec::new();
        let view_uuids: Vec<String> = guard
            .state
            .mcp_resources
            .iter()
            .filter(|(_, r)| r.bubble_id.as_deref() == Some(bubble_id))
            .map(|(k, _)| k.clone())
            .collect();
        for vu in view_uuids {
            if let Some(res) = guard.state.mcp_resources.remove(&vu) {
                frozen_resources.push(res);
            }
        }

        // Re-index active slots and redistribute focus budget across remaining active bubbles in room
        let _ = enforce_room_active_cap_and_reindex(&mut guard.state, &room_id, None, now);
        redistribute_full_budget_after_pop(&mut guard.state, &room_id);

        if guard.state.focused_bubble_id.as_deref() == Some(bubble_id) {
            guard.state.focused_bubble_id = guard
                .state
                .bubbles
                .iter()
                .find(|b| b.room_id == room_id && !b.archived)
                .map(|b| b.bubble_id.clone());
        }

        let summary = PopSnapshotSummary {
            bubble_id: popped_bubble.bubble_id.clone(),
            room_id: room_id.clone(),
            title: popped_bubble.title.clone(),
            previous_slot_index: prev_slot,
            previous_focus_pct: popped_bubble.focus_pct,
            popped_at_ms: now,
            expires_at_ms: now.saturating_add(self.pop_undo_window_ms),
        };

        guard.pop_snapshots.push(PopSnapshot {
            summary: summary.clone(),
            bubble: popped_bubble,
            frozen_lenses,
            frozen_resources,
            room_focus_backup,
            previous_focused_bubble_id: previous_focused,
        });

        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit(
            "bubble",
            "bubble.popped",
            rev,
            json!({
                "bubble_id": summary.bubble_id,
                "popped_at_ms": summary.popped_at_ms,
                "expires_at_ms": summary.expires_at_ms,
                "undo_window_ms": self.pop_undo_window_ms,
            }),
        );
        self.emit_state_updated(rev);
        Ok(summary)
    }

    /// Undo a Hold-to-Pop within the `8,000 ms` window (or unarchive a Sediment bubble when
    /// `from_sediment` is true or when the bubble is currently archived).
    pub fn restore_bubble(&self, bubble_id: &str) -> Result<Bubble, RpcError> {
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();

        if let Some(pos) = guard
            .pop_snapshots
            .iter()
            .position(|s| s.summary.bubble_id == bubble_id)
        {
            let snap = guard.pop_snapshots.remove(pos);
            if now >= snap.summary.expires_at_ms {
                // Finalize PTYs & leases on expired snapshot
                self.finalize_expired_pop(&snap);
                let _ = bump_and_persist(&self.data_dir, &mut guard.state);
                return Err(RpcError::new(
                    ERR_POP_EXPIRED,
                    format!(
                        "Hold-to-Pop undo window ({} ms) expired for bubble '{bubble_id}'",
                        self.pop_undo_window_ms
                    ),
                ));
            }

            let room_id = snap.bubble.room_id.clone();

            // Restore sibling bubbles' exact pre-pop focus/status/residency state
            for backup in &snap.room_focus_backup {
                if let Some(sib) = guard
                    .state
                    .bubbles
                    .iter_mut()
                    .find(|b| b.bubble_id == backup.bubble_id)
                {
                    sib.focus_pct = backup.focus_pct;
                    sib.model_tier = backup.model_tier;
                    sib.archived = backup.archived;
                    sib.residency = backup.residency.clone();
                    sib.status = backup.status;
                }
            }

            // Re-insert popped bubble at its original slot position
            let insert_idx = snap
                .summary
                .previous_slot_index
                .map(|s| (s as usize).min(guard.state.bubbles.len()))
                .unwrap_or(guard.state.bubbles.len());
            guard.state.bubbles.insert(insert_idx, snap.bubble);

            for lens in snap.frozen_lenses {
                guard.state.lenses.push(lens);
            }
            for res in snap.frozen_resources {
                guard
                    .state
                    .mcp_resources
                    .insert(res.view_uuid.clone(), res);
            }

            if snap.previous_focused_bubble_id.is_some() {
                guard.state.focused_bubble_id = snap.previous_focused_bubble_id;
            }

            let _ = enforce_room_active_cap_and_reindex(
                &mut guard.state,
                &room_id,
                Some(bubble_id),
                now,
            );

            let restored = guard
                .state
                .bubbles
                .iter()
                .find(|b| b.bubble_id == bubble_id)
                .cloned()
                .unwrap();
            let rev = bump_and_persist(&self.data_dir, &mut guard.state);
            drop(guard);

            self.emit(
                "bubble",
                "bubble.restored",
                rev,
                json!({
                    "bubble_id": restored.bubble_id,
                    "restored_lens_ids": restored.lens_ids,
                    "restored_pty_ids": restored.pty_ids,
                    "focus_pct": restored.focus_pct,
                }),
            );
            self.emit_state_updated(rev);
            return Ok(restored);
        }

        // If bubble exists in Sediment, promote it back to Active
        let exists_in_sediment = guard
            .state
            .bubbles
            .iter()
            .any(|b| b.bubble_id == bubble_id && b.archived);
        drop(guard);

        if exists_in_sediment {
            let (restored, _) = self.focus_bubble(bubble_id)?;
            return Ok(restored);
        }

        Err(RpcError::new(
            ERR_NOT_FOUND,
            format!("no undoable popped or archived bubble '{bubble_id}' found"),
        ))
    }

    fn reap_expired_pops_locked(&self, guard: &mut StoreMutable, now_ms: u64) {
        let mut kept = Vec::with_capacity(guard.pop_snapshots.len());
        for snap in guard.pop_snapshots.drain(..) {
            if now_ms >= snap.summary.expires_at_ms {
                self.finalize_expired_pop(&snap);
            } else {
                kept.push(snap);
            }
        }
        guard.pop_snapshots = kept;
    }

    fn finalize_expired_pop(&self, snap: &PopSnapshot) {
        let _ = self.pty_manager.close_for_bubble(&snap.bubble.bubble_id);
        let control = MirroredBridgeControl::new(
            Arc::clone(&self.policy_engine),
            Arc::clone(&self.daemon_synced_leases),
        );
        for lid in &snap.bubble.lease_ids {
            let _ = uxp_mcp_bridge::control::ControlTransport::send(
                &control,
                &uxp_mcp_bridge::control::ControlRequest::RevokeLease {
                    lease_id: lid.clone(),
                },
            );
        }
    }

    fn synced_active_leases(&self) -> Vec<uxp_mcp_bridge::policy::CapabilityLease> {
        let bridge_ctrl = MirroredBridgeControl::new(
            Arc::clone(&self.policy_engine),
            Arc::clone(&self.daemon_synced_leases),
        );
        if let Some(mut remote_leases) = bridge_ctrl.try_fetch_daemon_leases() {
            let mut remote_ids: HashSet<String> =
                remote_leases.iter().map(|l| l.lease_id.clone()).collect();
            for local in self.policy_engine.active_leases() {
                if remote_ids.contains(&local.lease_id) {
                    continue;
                }
                let was_synced = self
                    .daemon_synced_leases
                    .lock()
                    .map(|set| set.contains(&local.lease_id))
                    .unwrap_or(false);
                if was_synced {
                    // Previously synced to `uxp-mcp-bridge --daemon` and now absent there
                    // (e.g. revoked via `cosmic-applet-uxp` Panic Revoke): revoke locally too.
                    self.policy_engine.revoke_lease(&local.lease_id);
                    if let Ok(mut set) = self.daemon_synced_leases.lock() {
                        set.remove(&local.lease_id);
                    }
                } else if bridge_ctrl.try_push_lease_to_daemon(&local) {
                    // Daemon was not listening when this lease was minted; push it now.
                    remote_ids.insert(local.lease_id.clone());
                    remote_leases.push(local);
                }
            }
            return remote_leases;
        }
        self.policy_engine.active_leases()
    }

    pub fn current_active_leases(&self) -> Vec<uxp_mcp_bridge::policy::CapabilityLease> {
        self.synced_active_leases()
    }

    pub fn bridge_ai_master_enabled(&self) -> bool {
        let bridge_ctrl = MirroredBridgeControl::new(
            Arc::clone(&self.policy_engine),
            Arc::clone(&self.daemon_synced_leases),
        );
        if let Some(client) = bridge_ctrl.client()
            && let Ok(st) = client.status()
        {
            self.policy_engine.set_master_enabled(st.ai_master_enabled);
            return st.ai_master_enabled;
        }
        self.policy_engine.is_master_enabled()
    }

    pub fn set_bridge_ai_master_enabled(&self, enabled: bool) -> Result<bool, RpcError> {
        let bridge_ctrl = MirroredBridgeControl::new(
            Arc::clone(&self.policy_engine),
            Arc::clone(&self.daemon_synced_leases),
        );
        let sent = bridge_ctrl.send_confirmed(&ControlRequest::SetMasterEnabled { enabled });
        let rev = {
            let mut guard = self.inner.lock().expect("store mutex poisoned");
            bump_and_persist(&self.data_dir, &mut guard.state)
        };
        self.emit_state_updated(rev);
        sent.map_err(|why| bridge_unconfirmed("the AI access change", &why))?;
        Ok(self.policy_engine.is_master_enabled())
    }

    pub fn revoke_single_lease(&self, lease_id: &str) -> Result<bool, RpcError> {
        let bridge_ctrl = MirroredBridgeControl::new(
            Arc::clone(&self.policy_engine),
            Arc::clone(&self.daemon_synced_leases),
        );
        let resp = bridge_ctrl.send_confirmed(&ControlRequest::RevokeLease {
            lease_id: lease_id.to_string(),
        });
        let mut removed_from_bubble = false;
        let rev = {
            let mut guard = self.inner.lock().expect("store mutex poisoned");
            for b in &mut guard.state.bubbles {
                let before = b.lease_ids.len();
                b.lease_ids.retain(|id| id != lease_id);
                if b.lease_ids.len() != before {
                    removed_from_bubble = true;
                }
            }
            bump_and_persist(&self.data_dir, &mut guard.state)
        };
        self.emit_state_updated(rev);
        let resp = resp.map_err(|why| bridge_unconfirmed("the revocation", &why))?;
        let removed_from_policy =
            matches!(resp, ControlResponse::RevokedCount { count } if count > 0);
        Ok(removed_from_policy || removed_from_bubble)
    }

    /// Everything is revoked here either way; the error says that the bridge daemon did not confirm.
    pub fn panic_revoke_all_leases(&self) -> Result<usize, RpcError> {
        let before = self.synced_active_leases().len();
        let bridge_ctrl = MirroredBridgeControl::new(
            Arc::clone(&self.policy_engine),
            Arc::clone(&self.daemon_synced_leases),
        );
        let sent = bridge_ctrl.send_confirmed(&ControlRequest::PanicRevokeAll);
        let rev = {
            let mut guard = self.inner.lock().expect("store mutex poisoned");
            for b in &mut guard.state.bubbles {
                b.lease_ids.clear();
                if matches!(b.status, BubbleStatus::Running | BubbleStatus::AwaitingApproval) {
                    b.status = BubbleStatus::Idle;
                }
            }
            let mut denied_ids = Vec::new();
            for gate in &mut guard.state.approvals {
                if gate.status == ApprovalStatus::Pending {
                    gate.status = ApprovalStatus::Denied;
                    denied_ids.push(gate.approval_id.clone());
                }
            }
            for id in denied_ids {
                guard.private_confirm_tokens.remove(&id);
            }
            bump_and_persist(&self.data_dir, &mut guard.state)
        };
        self.emit(
            "state",
            "leases.panic_revoked",
            rev,
            json!({ "revoked_leases": before }),
        );
        self.emit_state_updated(rev);
        sent.map_err(|why| bridge_unconfirmed("Panic Revoke", &why))?;
        Ok(before)
    }

    // ========================================================================
    // Harness Switching & FocusGovernor Rebalancing
    // ========================================================================

    pub fn switch_harness(
        &self,
        role: &PeerRole,
        bubble_id: Option<&str>,
        harness: Option<HarnessKind>,
        focus_pct: Option<u8>,
    ) -> Result<Value, RpcError> {
        if let Some(bid) = bubble_id {
            self.check_bubble_scope(role, bid)?;
        } else if !role.is_trusted_ui() {
            return Err(RpcError::new(
                ERR_PRIVILEGED_UI_ONLY,
                "global harness override requires TrustedUi role",
            ));
        }

        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let mut updated_bubble: Option<Bubble> = None;

        if let Some(bid) = bubble_id {
            let Some(idx) = guard.state.bubbles.iter().position(|b| b.bubble_id == bid) else {
                return Err(RpcError::new(
                    ERR_NOT_FOUND,
                    format!("bubble '{bid}' not found"),
                ));
            };
            if let Some(hk) = harness {
                guard.state.bubbles[idx].harness = hk;
            }
            let room_id = guard.state.bubbles[idx].room_id.clone();
            if let Some(pct) = focus_pct {
                let snapped = FocusGovernor::snap_to_step(pct.min(100));
                rebalance_room_focus(&mut guard.state, &room_id, bid, snapped);
            }
            updated_bubble = Some(guard.state.bubbles[idx].clone());
        } else {
            if let Some(hk) = harness {
                guard.state.default_harness = hk;
            }
            if let Some(pct) = focus_pct {
                guard.state.global_focus_pct = pct.min(100);
            }
        }

        let fg = FocusGovernorState {
            focus_pct: updated_bubble
                .as_ref()
                .map(|b| b.focus_pct)
                .unwrap_or(guard.state.global_focus_pct),
            active_tier: updated_bubble
                .as_ref()
                .map(|b| b.model_tier)
                .unwrap_or_else(|| FocusGovernor::tier_for_focus(guard.state.global_focus_pct)),
            default_harness: guard.state.default_harness,
        };
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        let payload = json!({
            "revision": rev,
            "bubble_id": bubble_id,
            "harness": updated_bubble.as_ref().map(|b| b.harness).or(harness),
            "focus_governor": fg,
        });
        self.emit("state", "harness.switched", rev, payload.clone());
        self.emit_state_updated(rev);
        Ok(payload)
    }

    // ========================================================================
    // Tasks (`upsert` & `toggle`)
    // ========================================================================

    pub fn upsert_task(
        &self,
        role: &PeerRole,
        task_id: Option<String>,
        room_id: Option<String>,
        bubble_id: Option<String>,
        title: String,
        notes: Option<String>,
        status: Option<TaskStatus>,
        priority: Option<TaskPriority>,
        due_at_ms: Option<u64>,
    ) -> Result<TaskItem, RpcError> {
        if title.trim().is_empty() {
            return Err(RpcError::new(
                INVALID_PARAMS,
                "task title must not be empty",
            ));
        }
        let scoped_bubble = match role {
            PeerRole::Anonymous => return Err(unauthenticated()),
            PeerRole::TrustedUi => bubble_id,
            PeerRole::AgentMcp { bubble_id: own } => {
                if let Some(ref req_b) = bubble_id
                    && req_b != own
                {
                    return Err(RpcError::new(
                        ERR_CROSS_BUBBLE_FORBIDDEN,
                        format!("agent '{own}' cannot mutate tasks for bubble '{req_b}'"),
                    ));
                }
                Some(own.clone())
            }
        };

        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();

        let resolved_room = if let Some(ref bid) = scoped_bubble
            && let Some(b) = guard.state.bubbles.iter().find(|b| &b.bubble_id == bid)
        {
            b.room_id.clone()
        } else {
            room_id.unwrap_or_else(|| guard.state.active_room_id.clone())
        };

        if let PeerRole::AgentMcp { bubble_id: own } = role
            && let Some(ref tid) = task_id
            && let Some(existing) = guard.state.tasks.iter().find(|t| &t.task_id == tid)
            && existing.bubble_id.as_ref() != Some(own)
        {
            return Err(RpcError::new(
                ERR_CROSS_BUBBLE_FORBIDDEN,
                format!("agent '{own}' cannot mutate task '{tid}'"),
            ));
        }

        let item = if let Some(ref tid) = task_id
            && let Some(existing) = guard.state.tasks.iter_mut().find(|t| &t.task_id == tid)
        {
            existing.title = title.trim().to_string();
            if notes.is_some() {
                existing.notes = notes;
            }
            if let Some(st) = status {
                existing.status = st;
            }
            if let Some(pr) = priority {
                existing.priority = pr;
            }
            if due_at_ms.is_some() {
                existing.due_at_ms = due_at_ms;
            }
            existing.updated_at_ms = now;
            existing.clone()
        } else {
            let created = TaskItem {
                task_id: task_id.unwrap_or_else(|| mint_prefixed_id("tsk")),
                room_id: resolved_room,
                bubble_id: scoped_bubble,
                title: title.trim().to_string(),
                notes,
                status: status.unwrap_or(TaskStatus::Todo),
                priority: priority.unwrap_or(TaskPriority::Normal),
                due_at_ms,
                updated_at_ms: now,
            };
            guard.state.tasks.push(created.clone());
            created
        };

        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit("task", "task.upserted", rev, json!({ "task": item }));
        self.emit_state_updated(rev);
        Ok(item)
    }

    pub fn toggle_task(
        &self,
        role: &PeerRole,
        task_id: &str,
        explicit_status: Option<TaskStatus>,
    ) -> Result<TaskItem, RpcError> {
        if matches!(role, PeerRole::Anonymous) {
            return Err(unauthenticated());
        }
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let Some(task) = guard.state.tasks.iter_mut().find(|t| t.task_id == task_id) else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("task '{task_id}' not found"),
            ));
        };
        if let PeerRole::AgentMcp { bubble_id } = role
            && task.bubble_id.as_ref() != Some(bubble_id)
        {
            return Err(RpcError::new(
                ERR_CROSS_BUBBLE_FORBIDDEN,
                format!("agent '{bubble_id}' cannot toggle a task it does not own"),
            ));
        }

        task.status = explicit_status.unwrap_or(match task.status {
            TaskStatus::Done => TaskStatus::Todo,
            _ => TaskStatus::Done,
        });
        task.updated_at_ms = unix_now_ms();
        let updated = task.clone();
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit("task", "task.toggled", rev, json!({ "task": updated }));
        self.emit_state_updated(rev);
        Ok(updated)
    }

    // ========================================================================
    // Lenses (Fast-Path Catalog & Origin-Isolated SEP-1865 MCP Apps)
    // ========================================================================

    pub fn open_catalog_lens(
        &self,
        role: &PeerRole,
        room_id: Option<&str>,
        bubble_id: Option<&str>,
        catalog_kind: CatalogLensKind,
        title: Option<String>,
        props: Value,
    ) -> Result<LensInstance, RpcError> {
        if let Some(bid) = bubble_id {
            self.check_bubble_scope(role, bid)?;
        }

        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();

        let resolved_room = if let Some(bid) = bubble_id
            && let Some(b) = guard.state.bubbles.iter().find(|b| b.bubble_id == bid)
        {
            b.room_id.clone()
        } else {
            room_id
                .map(ToString::to_string)
                .unwrap_or_else(|| guard.state.active_room_id.clone())
        };

        // Update existing catalog lens of the same kind on this bubble if present, else create new
        if let Some(bid) = bubble_id
            && let Some(existing) = guard.state.lenses.iter_mut().find(|l| {
                l.bubble_id.as_deref() == Some(bid)
                    && matches!(
                        l.spec,
                        LensSpec::Catalog {
                            catalog_kind: ck,
                            ..
                        } if ck == catalog_kind
                    )
            })
        {
            if let Some(t) = title {
                existing.title = t;
            }
            if !props.is_null() {
                existing.spec = LensSpec::Catalog {
                    catalog_kind,
                    props,
                };
            }
            existing.opened_at_ms = now;
            let lens = existing.clone();
            if let Some(b) = guard.state.bubbles.iter_mut().find(|b| b.bubble_id == bid) {
                b.active_lens_id = Some(lens.lens_id.clone());
                b.last_active_at_ms = now;
            }
            let rev = bump_and_persist(&self.data_dir, &mut guard.state);
            drop(guard);
            self.emit("lens", "lens.opened", rev, json!({ "lens": lens }));
            self.emit_state_updated(rev);
            return Ok(lens);
        }

        let lens_id = mint_prefixed_id("lns");
        let lens = LensInstance {
            lens_id: lens_id.clone(),
            room_id: resolved_room.clone(),
            bubble_id: bubble_id.map(ToString::to_string),
            title: title.unwrap_or_else(|| format!("{} lens", catalog_kind.as_str())),
            spec: LensSpec::Catalog {
                catalog_kind,
                props,
            },
            opened_at_ms: now,
        };
        guard.state.lenses.push(lens.clone());

        if let Some(bid) = bubble_id
            && let Some(b) = guard.state.bubbles.iter_mut().find(|b| b.bubble_id == bid)
        {
            if !b.lens_ids.contains(&lens_id) {
                b.lens_ids.push(lens_id.clone());
            }
            b.active_lens_id = Some(lens_id.clone());
            b.last_active_at_ms = now;
        }
        if let Some(r) = guard
            .state
            .rooms
            .iter_mut()
            .find(|r| r.room_id == resolved_room)
        {
            r.active_lens_id = Some(lens_id);
        }

        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit("lens", "lens.opened", rev, json!({ "lens": lens }));
        self.emit_state_updated(rev);
        Ok(lens)
    }

    /// Register a dynamic SEP-1865 `ui://minos-genui/lens/<view_uuid>.html` resource
    /// (`mimeType: "text/html;profile=mcp-app"`), validate `_meta.ui.csp` via [`CspValidator`],
    /// and mount an origin-isolated `LensSpec::McpApp` on the target bubble/room.
    #[allow(clippy::too_many_arguments)]
    pub fn open_mcp_app_lens(
        &self,
        role: &PeerRole,
        room_id: Option<&str>,
        bubble_id: Option<&str>,
        title: String,
        html: String,
        resource_uri: Option<String>,
        mcp_server: Option<String>,
        bound_tool_name: Option<String>,
        tool_input: Option<Value>,
        structured_content: Value,
        csp: UiCspMeta,
        prefers_border: bool,
    ) -> Result<(LensInstance, McpAppResource), RpcError> {
        if let Some(bid) = bubble_id {
            self.check_bubble_scope(role, bid)?;
        }
        // Strictly validate `_meta.ui.csp` BEFORE registering view_uuid!
        let _ = CspValidator::build_header(&csp)
            .map_err(|e| RpcError::new(e.rpc_code(), e.to_string()))?;

        let view_uuid = mint_uuid_v4();
        let uri = resource_uri
            .filter(|u| u.starts_with("ui://"))
            .unwrap_or_else(|| format!("ui://minos-genui/lens/{view_uuid}.html"));

        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();

        let resolved_room = if let Some(bid) = bubble_id
            && let Some(b) = guard.state.bubbles.iter().find(|b| b.bubble_id == bid)
        {
            b.room_id.clone()
        } else {
            room_id
                .map(ToString::to_string)
                .unwrap_or_else(|| guard.state.active_room_id.clone())
        };

        let resource = McpAppResource {
            view_uuid: view_uuid.clone(),
            uri: uri.clone(),
            title: title.clone(),
            mime_type: "text/html;profile=mcp-app".to_string(),
            html,
            structured_content: structured_content.clone(),
            csp: csp.clone(),
            bubble_id: bubble_id.map(ToString::to_string),
            created_at_ms: now,
        };
        guard
            .state
            .mcp_resources
            .insert(view_uuid.clone(), resource.clone());

        let lens_id = mint_prefixed_id("lns");
        let tool_res_opt = if structured_content.is_null() {
            None
        } else {
            Some(structured_content)
        };
        let lens = LensInstance {
            lens_id: lens_id.clone(),
            room_id: resolved_room.clone(),
            bubble_id: bubble_id.map(ToString::to_string),
            title,
            spec: LensSpec::McpApp {
                view_uuid: view_uuid.clone(),
                resource_uri: uri,
                mcp_server: mcp_server.unwrap_or_else(|| "minos-genui".to_string()),
                bound_tool_name,
                tool_input,
                tool_result: tool_res_opt,
                csp,
                prefers_border,
            },
            opened_at_ms: now,
        };
        guard.state.lenses.push(lens.clone());

        if let Some(bid) = bubble_id
            && let Some(b) = guard.state.bubbles.iter_mut().find(|b| b.bubble_id == bid)
        {
            b.lens_ids.push(lens_id.clone());
            b.active_lens_id = Some(lens_id.clone());
            b.last_active_at_ms = now;
        }
        if let Some(r) = guard
            .state
            .rooms
            .iter_mut()
            .find(|r| r.room_id == resolved_room)
        {
            r.active_lens_id = Some(lens_id);
        }

        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit(
            "lens",
            "lens.opened",
            rev,
            json!({
                "lens": lens,
                "view_uuid": view_uuid,
            }),
        );
        self.emit_state_updated(rev);
        Ok((lens, resource))
    }

    pub fn close_lens(&self, role: &PeerRole, lens_id: &str) -> Result<bool, RpcError> {
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let Some(idx) = guard.state.lenses.iter().position(|l| l.lens_id == lens_id) else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("lens '{lens_id}' not found"),
            ));
        };
        match guard.state.lenses[idx].bubble_id {
            Some(ref bid) => self.check_bubble_scope(role, bid)?,
            None if !role.is_trusted_ui() => {
                return Err(RpcError::new(
                    ERR_PRIVILEGED_UI_ONLY,
                    "only the trusted UI may close a room-level lens",
                ));
            }
            None => {}
        }

        let removed = guard.state.lenses.remove(idx);
        if let LensSpec::McpApp { ref view_uuid, .. } = removed.spec {
            guard.state.mcp_resources.remove(view_uuid);
        }
        for b in &mut guard.state.bubbles {
            b.lens_ids.retain(|id| id != lens_id);
            if b.active_lens_id.as_deref() == Some(lens_id) {
                b.active_lens_id = b.lens_ids.last().cloned();
            }
        }
        for r in &mut guard.state.rooms {
            if r.active_lens_id.as_deref() == Some(lens_id) {
                r.active_lens_id = None;
            }
        }

        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit("lens", "lens.closed", rev, json!({ "lens_id": lens_id }));
        self.emit_state_updated(rev);
        Ok(true)
    }

    pub fn get_mcp_resource_by_view_uuid(&self, view_uuid: &str) -> Option<McpAppResource> {
        self.inner
            .lock()
            .expect("store mutex poisoned")
            .state
            .mcp_resources
            .get(view_uuid)
            .cloned()
    }

    pub fn get_mcp_resource_by_uri(&self, uri: &str) -> Option<McpAppResource> {
        self.inner
            .lock()
            .expect("store mutex poisoned")
            .state
            .mcp_resources
            .values()
            .find(|r| r.uri == uri)
            .cloned()
    }

    pub fn list_mcp_resources(&self, bubble_filter: Option<&str>) -> Vec<McpAppResource> {
        let guard = self.inner.lock().expect("store mutex poisoned");
        let mut list: Vec<McpAppResource> = guard
            .state
            .mcp_resources
            .values()
            .filter(|r| bubble_filter.is_none_or(|bid| r.bubble_id.as_deref() == Some(bid)))
            .cloned()
            .collect();
        list.sort_by(|a, b| a.created_at_ms.cmp(&b.created_at_ms));
        list
    }

    pub fn update_bubble_model_context(
        &self,
        role: &PeerRole,
        bubble_id: &str,
        context: Value,
    ) -> Result<(), RpcError> {
        self.check_bubble_scope(role, bubble_id)?;
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let Some(bubble) = guard
            .state
            .bubbles
            .iter_mut()
            .find(|b| b.bubble_id == bubble_id)
        else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("bubble '{bubble_id}' not found"),
            ));
        };
        bubble.ui_model_context = Some(context);
        bubble.last_active_at_ms = unix_now_ms();
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);
        self.emit_state_updated(rev);
        Ok(())
    }

    // ========================================================================
    // OS-Trusted Approval Gates (256-bit Private Server-Side `confirm_token`)
    // ========================================================================

    /// Mint a new pending [`ApprovalGate`] whose 256-bit hex `confirm_token` is stored
    /// ONLY in `private_confirm_tokens` (never returned to MCP tools, never written to
    /// `trace.jsonl`; delivered solely to `PeerRole::TrustedUi` clients on `minosd.sock` / `/ws`).
    pub fn request_approval(
        &self,
        bubble_id: &str,
        title: impl Into<String>,
        summary: impl Into<String>,
        severity: ApprovalSeverity,
        tool_name: impl Into<String>,
        args: Value,
    ) -> Result<ApprovalGate, RpcError> {
        let title = title.into();
        let summary = summary.into();
        let tool_name = tool_name.into();

        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();

        let Some(b_idx) = guard
            .state
            .bubbles
            .iter()
            .position(|b| b.bubble_id == bubble_id)
        else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("bubble '{bubble_id}' not found"),
            ));
        };

        let room_id = guard.state.bubbles[b_idx].room_id.clone();
        let harness = guard.state.bubbles[b_idx].harness;
        let model_tier = guard.state.bubbles[b_idx].model_tier;
        guard.state.bubbles[b_idx].status = BubbleStatus::AwaitingApproval;
        guard.state.bubbles[b_idx].last_active_at_ms = now;

        let approval_id = mint_prefixed_id("apr");
        let confirm_token = mint_256bit_hex_token();
        guard
            .private_confirm_tokens
            .insert(approval_id.clone(), confirm_token.clone());

        let domain = infer_tool_domain(&tool_name);
        let redacted_gate = ApprovalGate {
            approval_id: approval_id.clone(),
            bubble_id: bubble_id.to_string(),
            room_id,
            title: title.clone(),
            summary: summary.clone(),
            severity,
            tool_name: tool_name.clone(),
            domain,
            consent_tier: ConsentTier::RequireConfirm,
            target_peer: args
                .get("peer")
                .and_then(Value::as_str)
                .unwrap_or("local")
                .to_string(),
            requested_rids: Vec::new(),
            arguments_preview: args,
            reason: summary.clone(),
            status: ApprovalStatus::Pending,
            created_at_ms: now,
            expires_at_ms: now.saturating_add(600_000),
            confirm_token: None,
        };

        guard.state.approvals.push(redacted_gate.clone());

        if let Some(ts) = guard.trace_stores.get(bubble_id) {
            let _ = ts.append(
                bubble_id,
                harness,
                model_tier,
                TraceEventPatch::new(
                    TraceEventKind::ApprovalRequested,
                    format!("{title}: {summary}"),
                )
                .with_payload(json!({
                    "approval_id": approval_id,
                    "tool_name": tool_name,
                    "severity": severity,
                })),
            );
        }

        let mut ui_gate = redacted_gate.clone();
        ui_gate.confirm_token = Some(confirm_token);

        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        // `DaemonEvent::redacted_for` automatically strips `confirm_token` for any non-TrustedUi subscriber!
        self.emit("approval", "approval.requested", rev, json!(ui_gate));
        self.emit_state_updated(rev);
        Ok(redacted_gate)
    }

    pub fn resolve_approval(
        &self,
        role: &PeerRole,
        approval_id: &str,
        confirm_token: &str,
        decision: ApprovalDecision,
    ) -> Result<ApprovalGate, RpcError> {
        if !role.is_trusted_ui() {
            return Err(RpcError::new(
                ERR_PRIVILEGED_UI_ONLY,
                "minosd.approval.resolve is restricted exclusively to OS-Trusted UI peers",
            ));
        }
        if confirm_token.trim().is_empty() {
            return Err(RpcError::new(
                ERR_APPROVAL_TOKEN_INVALID,
                "missing out-of-band confirm_token",
            ));
        }

        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();

        let Some(expected) = guard.private_confirm_tokens.get(approval_id).cloned() else {
            return Err(RpcError::new(
                ERR_APPROVAL_TOKEN_INVALID,
                format!("unknown, expired, or already-resolved approval gate '{approval_id}'"),
            ));
        };

        if !constant_time_eq(expected.as_bytes(), confirm_token.trim().as_bytes()) {
            return Err(RpcError::new(
                ERR_APPROVAL_TOKEN_INVALID,
                "invalid confirm_token for approval gate",
            ));
        }

        let Some(g_idx) = guard
            .state
            .approvals
            .iter()
            .position(|g| g.approval_id == approval_id)
        else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("approval gate '{approval_id}' not found"),
            ));
        };

        if now > guard.state.approvals[g_idx].expires_at_ms {
            guard.private_confirm_tokens.remove(approval_id);
            guard.state.approvals[g_idx].status = ApprovalStatus::Expired;
            let _ = bump_and_persist(&self.data_dir, &mut guard.state);
            return Err(RpcError::new(
                ERR_APPROVAL_TOKEN_INVALID,
                "approval gate has expired",
            ));
        }

        guard.private_confirm_tokens.remove(approval_id);
        let new_status = if decision.is_approved() {
            ApprovalStatus::Approved
        } else {
            ApprovalStatus::Denied
        };
        guard.state.approvals[g_idx].status = new_status;
        guard.state.approvals[g_idx].confirm_token = None;
        let resolved_gate = guard.state.approvals[g_idx].clone();

        let bubble_id = resolved_gate.bubble_id.clone();
        if let Some(bubble) = guard
            .state
            .bubbles
            .iter_mut()
            .find(|b| b.bubble_id == bubble_id)
        {
            bubble.status = if decision.is_approved() {
                BubbleStatus::Completed
            } else {
                BubbleStatus::Idle
            };
            bubble.last_active_at_ms = now;
            bubble.messages.push(BubbleMessage {
                message_id: mint_prefixed_id("msg"),
                role: MessageRole::System,
                content: format!(
                    "Trusted Approval Gate '{}' ({}) resolved: {:?}.",
                    resolved_gate.title, resolved_gate.tool_name, decision
                ),
                timestamp_ms: now,
                model_tier: Some(bubble.model_tier),
                attached_lens_id: None,
            });
        }

        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit(
            "approval",
            "approval.resolved",
            rev,
            json!({
                "approval_id": resolved_gate.approval_id,
                "bubble_id": resolved_gate.bubble_id,
                "status": resolved_gate.status,
                "decision": decision,
            }),
        );
        self.emit_state_updated(rev);
        Ok(resolved_gate)
    }

    // ========================================================================
    // Guarded UI Adaptation (`get` | `adapt` | `rollback` | `reset`)
    // ========================================================================

    pub fn get_ui_state(&self, include_history: bool) -> Value {
        let guard = self.inner.lock().expect("store mutex poisoned");
        let hist: Vec<UiHistorySummary> = if include_history {
            guard.state.ui_history.summaries()
        } else {
            Vec::new()
        };
        json!({
            "ui_revision": guard.state.ui_history.ui_revision,
            "profile": guard.state.ui_history.current,
            "computed_contrast": guard.state.ui_history.current_contrast(),
            "history": hist,
        })
    }

    pub fn adapt_ui(
        &self,
        role: &PeerRole,
        raw_patch: &Value,
        reason: Option<&str>,
    ) -> Result<(ValidationReport, u64, Vec<BubbleId>), RpcError> {
        let actor = role.actor_label();
        let reason_str = reason
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("UI profile customization");

        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let now = unix_now_ms();

        let report = match guard
            .state
            .ui_history
            .adapt_json(raw_patch, actor.clone(), reason_str)
        {
            Ok(rep) => rep,
            Err(err) => {
                let rev = guard.state.revision;
                drop(guard);
                self.emit(
                    "ui",
                    "ui.guardrail_rejected",
                    rev,
                    json!({
                        "actor": actor,
                        "reason": reason_str,
                        "error": err.to_string(),
                        "code": err.rpc_code(),
                    }),
                );
                return Err(guardrail_to_rpc(err));
            }
        };

        let ui_rev = guard.state.ui_history.ui_revision;

        // If `max_active_bubbles` decreased, sweep overflow bubbles into Sediment across all rooms!
        let room_ids: Vec<RoomId> = guard
            .state
            .rooms
            .iter()
            .map(|r| r.room_id.clone())
            .collect();
        let mut evicted_all = Vec::new();
        for rid in room_ids {
            let mut ev =
                enforce_room_active_cap_and_reindex(&mut guard.state, &rid, None, now);
            evicted_all.append(&mut ev);
        }

        if let PeerRole::AgentMcp { ref bubble_id } = *role
            && let Some(ts) = guard.trace_stores.get(bubble_id)
        {
            let (hk, tier) = guard
                .state
                .bubbles
                .iter()
                .find(|b| &b.bubble_id == bubble_id)
                .map(|b| (b.harness, b.model_tier))
                .unwrap_or((HarnessKind::Mock, ModelTier::Fast));
            let _ = ts.append(
                bubble_id,
                hk,
                tier,
                TraceEventPatch::new(TraceEventKind::UiAdapted, reason_str.to_string())
                    .with_payload(json!({
                        "ui_revision": ui_rev,
                        "actor": actor,
                        "patch": raw_patch,
                        "warnings": report.warnings,
                    })),
            );
        }

        // Mirror theme mode, frosted blur, and accent back to COSMIC RON config so open `libcosmic` apps match!
        let (is_dark_now, is_frosted_now, accent_now) = {
            let cur_styles = &guard.state.ui_history.current.styles;
            (
                cur_styles.theme_mode == crate::ui_guardrails::ThemeMode::Dark,
                cur_styles.glass_blur_px > 0,
                cur_styles.palette.accent_primary.clone(),
            )
        };
        let _ = guard.state.cosmic_theme.apply_patch(&CosmicThemePatch {
            is_dark: Some(is_dark_now),
            is_frosted: Some(is_frosted_now),
            accent_hex: Some(accent_now),
            ..Default::default()
        });
        let _ = write_cosmic_theme_to_dir(&self.cosmic_config_dir, &guard.state.cosmic_theme);
        guard.cosmic_mtime_fingerprint = cosmic_config_mtime_fingerprint(&self.cosmic_config_dir);

        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit(
            "ui",
            "ui.adapted",
            rev,
            json!({
                "ui_revision": ui_rev,
                "actor": actor,
                "reason": reason_str,
                "profile": report.profile,
                "computed_contrast": report.computed_contrast,
                "warnings": report.warnings,
                "evicted_to_sediment": evicted_all,
            }),
        );
        self.emit_state_updated(rev);
        Ok((report, ui_rev, evicted_all))
    }

    pub fn rollback_ui(
        &self,
        role: &PeerRole,
        steps: Option<usize>,
        target_ui_revision: Option<u64>,
        actor_filter: Option<String>,
    ) -> Result<(u64, u64, UiProfile), RpcError> {
        let effective_filter = match role {
            PeerRole::Anonymous => return Err(unauthenticated()),
            PeerRole::TrustedUi => actor_filter,
            PeerRole::AgentMcp { bubble_id } => Some(format!("agent:{bubble_id}")),
        };

        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let (restored_from, profile) = guard
            .state
            .ui_history
            .rollback(steps, target_ui_revision, effective_filter.as_deref())
            .map_err(guardrail_to_rpc)?;
        let ui_rev = guard.state.ui_history.ui_revision;
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit(
            "ui",
            "ui.adapted",
            rev,
            json!({
                "ui_revision": ui_rev,
                "restored_from_ui_revision": restored_from,
                "profile": profile,
                "rollback": true,
            }),
        );
        self.emit_state_updated(rev);
        Ok((ui_rev, restored_from, profile))
    }

    pub fn reset_ui(
        &self,
        role: &PeerRole,
        reason: Option<&str>,
    ) -> Result<(u64, UiProfile), RpcError> {
        if !role.is_trusted_ui() {
            return Err(RpcError::new(
                ERR_PRIVILEGED_UI_ONLY,
                "factory Safe-Mode UI reset requires TrustedUi role",
            ));
        }
        let reason_str = reason.unwrap_or("Safe-Mode UI Reset");
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let profile = guard
            .state
            .ui_history
            .reset_to_defaults(role.actor_label(), reason_str);
        guard.state.cosmic_theme = CosmicThemeState::default_dark();
        let _ = write_cosmic_theme_to_dir(&self.cosmic_config_dir, &guard.state.cosmic_theme);
        guard.cosmic_mtime_fingerprint = cosmic_config_mtime_fingerprint(&self.cosmic_config_dir);
        let ui_rev = guard.state.ui_history.ui_revision;
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit(
            "ui",
            "ui.adapted",
            rev,
            json!({
                "ui_revision": ui_rev,
                "reason": reason_str,
                "profile": profile,
                "reset": true,
            }),
        );
        self.emit_state_updated(rev);
        Ok((ui_rev, profile))
    }

    // ========================================================================
    // Persistent PTY Helpers
    // ========================================================================

    pub fn open_pty(
        &self,
        role: &PeerRole,
        room_id: Option<&str>,
        bubble_id: Option<&str>,
        title: Option<String>,
        command: Vec<String>,
        cwd: Option<String>,
        cols: Option<u16>,
        rows: Option<u16>,
    ) -> Result<PtySession, RpcError> {
        match role {
            PeerRole::Anonymous => return Err(unauthenticated()),
            PeerRole::AgentMcp { bubble_id: own } if bubble_id != Some(own.as_str()) => {
                return Err(RpcError::new(
                    ERR_CROSS_BUBBLE_FORBIDDEN,
                    format!("agent '{own}' may only open PTYs inside its own bubble"),
                ));
            }
            _ => {}
        }
        if let Some(bid) = bubble_id {
            self.check_bubble_scope(role, bid)?;
        }

        // An agent's shell is confined to the bubble it belongs to.
        let mut sandbox = None;
        let (pty_id, resolved_room, resolved_cwd, resolved_title) = {
            let guard = self.inner.lock().expect("store mutex poisoned");
            let pty_id = mint_prefixed_id("pty");
            if let Some(bid) = bubble_id {
                let Some(b) = guard.state.bubbles.iter().find(|b| b.bubble_id == bid) else {
                    return Err(RpcError::new(
                        ERR_NOT_FOUND,
                        format!("bubble '{bid}' not found"),
                    ));
                };
                let dir = cwd
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(&b.workspace_dir));
                if !role.is_trusted_ui() && !minos_sandbox::unsandboxed() {
                    let bdir = bubble_base_dir(&self.data_dir, &b.room_id, &b.bubble_id);
                    let home = agent_state_dir(&bdir, "shell").map_err(io_to_rpc)?;
                    sandbox = Some(minos_sandbox::Sandbox::new(&b.workspace_dir, home));
                }
                (
                    pty_id,
                    b.room_id.clone(),
                    dir,
                    title.unwrap_or_else(|| format!("{} shell", b.title)),
                )
            } else {
                let rid = room_id
                    .map(ToString::to_string)
                    .unwrap_or_else(|| guard.state.active_room_id.clone());
                let dir = cwd
                    .map(PathBuf::from)
                    .unwrap_or_else(|| self.data_dir.join("rooms").join(&rid).join("workspace"));
                (
                    pty_id,
                    rid,
                    dir,
                    title.unwrap_or_else(|| "MinOS Shell".to_string()),
                )
            }
        };

        let session = self
            .pty_manager
            .spawn(PtySpawnSpec {
                agent_owned: !role.is_trusted_ui(),
                sandbox,
                pty_id: pty_id.clone(),
                room_id: resolved_room,
                bubble_id: bubble_id.map(ToString::to_string),
                title: resolved_title,
                cwd: resolved_cwd,
                command,
                size: PtySize {
                    cols: cols.unwrap_or(100),
                    rows: rows.unwrap_or(30),
                    pixel_width: 0,
                    pixel_height: 0,
                },
            })
            .map_err(io_to_rpc)?;
        if !role.is_trusted_ui() {
            self.agent_ptys
                .lock()
                .expect("agent pty lock")
                .insert(pty_id.clone());
        }

        let rev = {
            let mut guard = self.inner.lock().expect("store mutex poisoned");
            if let Some(bid) = bubble_id
                && let Some(b) = guard.state.bubbles.iter_mut().find(|b| b.bubble_id == bid)
            {
                b.pty_ids.push(pty_id.clone());
            }
            bump_and_persist(&self.data_dir, &mut guard.state)
        };

        self.emit(
            "pty",
            "pty.opened",
            rev,
            json!({ "pty": session.summary() }),
        );
        self.emit_state_updated(rev);
        Ok(session)
    }

    /// Look up a PTY, enforcing that `role` may drive it. Agents are limited to PTYs they
    /// opened themselves: a user's shell on the same bubble stays private.
    fn pty_for(&self, role: &PeerRole, pty_id: &str) -> Result<PtySession, RpcError> {
        if matches!(role, PeerRole::Anonymous) {
            return Err(unauthenticated());
        }
        let session = self.pty_manager.get(pty_id);
        if let PeerRole::AgentMcp { bubble_id } = role {
            let owned = self
                .agent_ptys
                .lock()
                .expect("agent pty lock")
                .contains(pty_id);
            if !owned || session.as_ref().and_then(|s| s.bubble_id()) != Some(bubble_id.as_str()) {
                return Err(RpcError::new(
                    ERR_CROSS_BUBBLE_FORBIDDEN,
                    format!("agent '{bubble_id}' cannot access PTY '{pty_id}'"),
                ));
            }
        }
        session.ok_or_else(|| RpcError::new(ERR_NOT_FOUND, format!("pty '{pty_id}' not found")))
    }

    pub fn close_pty(&self, role: &PeerRole, pty_id: &str) -> Result<bool, RpcError> {
        if !role.is_trusted_ui() {
            self.pty_for(role, pty_id)?;
        }
        Ok(self.pty_manager.close(pty_id))
    }

    pub fn write_pty_input(
        &self,
        role: &PeerRole,
        pty_id: &str,
        data_b64: Option<&str>,
        data_utf8: Option<&str>,
    ) -> Result<usize, RpcError> {
        let session = self.pty_for(role, pty_id)?;

        let raw_bytes = if let Some(b64) = data_b64 {
            base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .map_err(|e| RpcError::new(INVALID_PARAMS, format!("invalid base64: {e}")))?
        } else if let Some(txt) = data_utf8 {
            txt.as_bytes().to_vec()
        } else {
            return Err(RpcError::new(
                INVALID_PARAMS,
                "provide either 'data_b64' or 'data_utf8'",
            ));
        };

        session.write_input(&raw_bytes).map_err(io_to_rpc)
    }

    pub fn resize_pty(
        &self,
        role: &PeerRole,
        pty_id: &str,
        cols: u16,
        rows: u16,
        pixel_width: u16,
        pixel_height: u16,
    ) -> Result<(), RpcError> {
        let session = self.pty_for(role, pty_id)?;
        session
            .resize_with_pixels(PtySize {
                cols,
                rows,
                pixel_width,
                pixel_height,
            })
            .map_err(io_to_rpc)?;
        let rev = self.current_revision();
        self.emit(
            "pty",
            "pty.resized",
            rev,
            json!({ "pty_id": pty_id, "cols": cols, "rows": rows }),
        );
        Ok(())
    }

    pub fn pty_history(
        &self,
        role: &PeerRole,
        pty_id: &str,
        since_seq_bytes: Option<u64>,
        max_bytes: Option<usize>,
    ) -> Result<PtyHistorySlice, RpcError> {
        let session = self.pty_for(role, pty_id)?;
        Ok(session.history(since_seq_bytes, max_bytes))
    }

    // ========================================================================
    // Trace Query (`trace.jsonl`)
    // ========================================================================

    pub fn list_trace(
        &self,
        role: &PeerRole,
        bubble_id: &str,
        since_seq: Option<u64>,
        limit: Option<usize>,
    ) -> Result<Vec<TraceEvent>, RpcError> {
        self.check_bubble_scope(role, bubble_id)?;
        let trace = {
            let mut guard = self.inner.lock().expect("store mutex poisoned");
            self.ensure_trace_store_locked(&mut guard, bubble_id)?
        };

        let mut events = trace.list_all().map_err(io_to_rpc)?;
        if let Some(min_seq) = since_seq {
            events.retain(|e| e.seq > min_seq);
        }
        let max_n = limit.unwrap_or(100).min(1000);
        if events.len() > max_n {
            let drop_count = events.len() - max_n;
            events.drain(0..drop_count);
        }
        Ok(events)
    }

    // ========================================================================
    // Natural Command & Multi-Harness Turn Processor (`send_to_bubble`)
    // ========================================================================

    pub async fn send_to_bubble(
        &self,
        role: &PeerRole,
        bubble_id: &str,
        prompt: impl Into<String>,
    ) -> Result<HarnessTurnResult, RpcError> {
        self.check_bubble_scope(role, bubble_id)?;
        let prompt = prompt.into();
        if prompt.trim().is_empty() {
            return Err(RpcError::new(INVALID_PARAMS, "prompt must not be empty"));
        }

        // 1. Append user message, ensure bubble is active (auto-promoting if in Sediment with 0% focus),
        //    and build `HarnessRequest`.
        let (req, trace_store) = {
            let mut guard = self.inner.lock().expect("store mutex poisoned");
            let now = unix_now_ms();
            let Some(b_idx) = guard
                .state
                .bubbles
                .iter()
                .position(|b| b.bubble_id == bubble_id)
            else {
                return Err(RpcError::new(
                    ERR_NOT_FOUND,
                    format!("bubble '{bubble_id}' not found"),
                ));
            };

            if guard.state.bubbles[b_idx].archived || guard.state.bubbles[b_idx].focus_pct == 0 {
                let room_id = guard.state.bubbles[b_idx].room_id.clone();
                guard.state.bubbles[b_idx].archived = false;
                guard.state.bubbles[b_idx].focus_pct = 25;
                guard.state.bubbles[b_idx].model_tier = ModelTier::Fast;
                let _ = enforce_room_active_cap_and_reindex(
                    &mut guard.state,
                    &room_id,
                    Some(bubble_id),
                    now,
                );
                rebalance_room_focus(&mut guard.state, &room_id, bubble_id, 25);
            }

            let is_foreground =
                guard.state.focused_bubble_id.as_deref() == Some(bubble_id);
            let bound_apps: Vec<NativeAppSession> = guard
                .state
                .native_apps
                .iter()
                .filter(|a| a.bubble_id == bubble_id)
                .cloned()
                .collect();
            let auto_tier =
                AutoEffortRouter::select_tier(&prompt, is_foreground, !bound_apps.is_empty());

            let b = &mut guard.state.bubbles[b_idx];
            b.status = BubbleStatus::Running;
            b.model_tier = auto_tier;
            b.last_active_at_ms = now;
            b.messages.push(BubbleMessage {
                message_id: mint_prefixed_id("msg"),
                role: MessageRole::User,
                content: prompt.clone(),
                timestamp_ms: now,
                model_tier: Some(b.model_tier),
                attached_lens_id: None,
            });

            let mut context_blocks = Vec::new();
            if let Some(ref ctx) = b.ui_model_context {
                context_blocks.push(format!("[MCP App Context: {ctx}]"));
            }
            for app in &bound_apps {
                let target_str = app.target.as_deref().unwrap_or(&app.workspace_dir);
                context_blocks.push(format!(
                    "[Bound Native App: {} ({}) target={} mcp={} cwd={}]",
                    app.app_name, app.app_id, target_str, app.supports_mcp, app.workspace_dir
                ));
            }
            let effective_prompt = if context_blocks.is_empty() {
                prompt.clone()
            } else {
                format!("{prompt}\n\n{}", context_blocks.join("\n"))
            };

            let bdir = bubble_base_dir(&self.data_dir, &b.room_id, &b.bubble_id);
            let _ = fs::create_dir_all(&b.workspace_dir);
            let mcp_cfg = bdir.join("session/mcp_config.json");
            if !mcp_cfg.exists() {
                let _ = minos_harness::synthesize_mcp_config(
                    &bdir.join("session"),
                    &b.bubble_id,
                    &self.minosd_socket_hint,
                    b.lease_ids.first().map(String::as_str),
                );
            }

            let mut hreq = HarnessRequest::new(
                b.bubble_id.clone(),
                format!("sess-{}", b.bubble_id),
                b.harness,
                effective_prompt,
            )
            .with_focus_pct(b.focus_pct)
            .with_model_tier(b.model_tier)
            .with_cwd(&b.workspace_dir);
            if mcp_cfg.exists() {
                hreq = hreq.with_mcp_config(mcp_cfg);
            }
            if let Some(lid) = b.lease_ids.first() {
                hreq = hreq.with_lease_id(lid.clone());
            }
            hreq.extra_env.insert(
                "MINOS_AGENT_TOKEN".to_string(),
                self.authority.agent_token(&b.bubble_id),
            );
            hreq.state_dir = Some(agent_state_dir(&bdir, b.harness.as_str()).map_err(io_to_rpc)?);
            hreq.agent_socket = Some(crate::server::agent_socket_path(&self.minosd_socket_hint))
                .filter(|path| path.exists());
            hreq.extra_env.insert(
                "MINOSD_SOCKET".to_string(),
                self.minosd_socket_hint.to_string_lossy().into_owned(),
            );

            let ts = self.ensure_trace_store_locked(&mut guard, bubble_id)?;
            let rev = bump_and_persist(&self.data_dir, &mut guard.state);
            drop(guard);
            self.emit_state_updated(rev);
            (hreq, ts)
        };

        // Subscribe to `TraceStore` during the turn so live `trace.event` notifications stream out!
        let mut trace_rx = trace_store.subscribe();

        // Execute turn via `HarnessRegistry`
        let turn_res = {
            let adapter_prefer_ext = self
                .harness_registry
                .read()
                .map(|r| r.prefer_external_binaries())
                .unwrap_or(false);
            let registry = HarnessRegistry::new(adapter_prefer_ext);
            registry.execute_turn(&req, &trace_store).await
        };

        // Drain emitted `TraceEvent`s into live `DaemonEvent` broadcasts
        while let Ok(tev) = trace_rx.try_recv() {
            let rev = self.current_revision();
            self.emit("trace", "trace.event", rev, json!(tev));
        }

        let turn = match turn_res {
            Ok(t) => t,
            Err(err) => {
                let mut guard = self.inner.lock().expect("store mutex poisoned");
                if let Some(b) = guard
                    .state
                    .bubbles
                    .iter_mut()
                    .find(|b| b.bubble_id == bubble_id)
                {
                    b.status = BubbleStatus::Failed;
                }
                let rev = bump_and_persist(&self.data_dir, &mut guard.state);
                drop(guard);
                self.emit_state_updated(rev);
                return Err(RpcError::new(-32000, err.to_string()));
            }
        };

        // 2. Apply structured `HarnessUiDirective`s (Catalog Lenses, Bespoke MCP Apps,
        //    Guarded UI Adaptation, and Trusted Approval Gates).
        let agent_role = PeerRole::AgentMcp {
            bubble_id: bubble_id.to_string(),
        };
        let mut attached_lens_id: Option<LensId> = None;
        let mut entered_approval_gate = false;

        for directive in &turn.ui_directives {
            match directive {
                HarnessUiDirective::SelectLens { lens, title, data } => {
                    if let Some(ck) = CatalogLensKind::parse_flexible(lens)
                        && let Ok(inst) = self.open_catalog_lens(
                            &agent_role,
                            None,
                            Some(bubble_id),
                            ck,
                            title.clone(),
                            data.clone(),
                        )
                    {
                        attached_lens_id = Some(inst.lens_id);
                    }
                }
                HarnessUiDirective::RenderMcpApp {
                    title,
                    html,
                    tool_input,
                    csp_connect_domains,
                    csp_resource_domains,
                } => {
                    let csp = UiCspMeta {
                        connect_domains: csp_connect_domains.clone(),
                        resource_domains: csp_resource_domains.clone(),
                        frame_domains: Vec::new(),
                    };
                    if let Ok((inst, _)) = self.open_mcp_app_lens(
                        &agent_role,
                        None,
                        Some(bubble_id),
                        title.clone(),
                        html.clone(),
                        None,
                        Some("minos-genui".to_string()),
                        Some("minos.render_bespoke_lens".to_string()),
                        Some(tool_input.clone()),
                        tool_input.clone(),
                        csp,
                        true,
                    ) {
                        attached_lens_id = Some(inst.lens_id);
                    }
                }
                HarnessUiDirective::AdaptUi { reason, patch } => {
                    let _ = self.adapt_ui(&agent_role, patch, Some(reason));
                }
                HarnessUiDirective::RequestApproval {
                    tool_name,
                    requested_scope,
                    reason,
                    arguments,
                } => {
                    let _ = self.request_approval(
                        bubble_id,
                        format!("Confirm {tool_name}"),
                        format!("{reason} (scope: {requested_scope})"),
                        ApprovalSeverity::High,
                        tool_name.clone(),
                        arguments.clone(),
                    );
                    entered_approval_gate = true;
                }
            }
        }

        // 3. Record assistant turn response and finalize bubble status
        let rev = {
            let mut guard = self.inner.lock().expect("store mutex poisoned");
            let now = unix_now_ms();
            if let Some(b) = guard
                .state
                .bubbles
                .iter_mut()
                .find(|b| b.bubble_id == bubble_id)
            {
                if !entered_approval_gate {
                    b.status = BubbleStatus::Idle;
                }
                b.last_active_at_ms = now;
                b.messages.push(BubbleMessage {
                    message_id: mint_prefixed_id("msg"),
                    role: MessageRole::Assistant,
                    content: turn.assistant_text.clone(),
                    timestamp_ms: now,
                    model_tier: Some(turn.model_tier),
                    attached_lens_id,
                });
            }
            bump_and_persist(&self.data_dir, &mut guard.state)
        };

        self.emit(
            "bubble",
            "bubble.output_delta",
            rev,
            json!({
                "bubble_id": bubble_id,
                "assistant_text": turn.assistant_text,
                "model_tier": turn.model_tier,
                "harness_executed": turn.harness_executed,
            }),
        );
        self.emit_state_updated(rev);
        Ok(turn)
    }

    pub async fn dispatch_prompt(
        &self,
        bubble_id: &str,
        prompt: impl Into<String>,
    ) -> Result<HarnessTurnResult, RpcError> {
        self.send_to_bubble(&PeerRole::TrustedUi, bubble_id, prompt)
            .await
    }

    // ========================================================================
    // Internal Helpers
    // ========================================================================

    fn check_bubble_scope(&self, role: &PeerRole, target_bubble_id: &str) -> Result<(), RpcError> {
        match role {
            PeerRole::Anonymous => Err(unauthenticated()),
            PeerRole::TrustedUi => Ok(()),
            PeerRole::AgentMcp { bubble_id } => {
                if bubble_id == target_bubble_id {
                    Ok(())
                } else {
                    Err(RpcError::new(
                        ERR_CROSS_BUBBLE_FORBIDDEN,
                        format!(
                            "agent scoped to bubble '{bubble_id}' cannot access bubble '{target_bubble_id}'"
                        ),
                    ))
                }
            }
        }
    }

    fn ensure_trace_store_locked(
        &self,
        guard: &mut StoreMutable,
        bubble_id: &str,
    ) -> Result<TraceStore, RpcError> {
        if let Some(ts) = guard.trace_stores.get(bubble_id) {
            return Ok(ts.clone());
        }
        let Some(b) = guard
            .state
            .bubbles
            .iter()
            .find(|b| b.bubble_id == bubble_id)
        else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("bubble '{bubble_id}' not found"),
            ));
        };
        let bdir = bubble_base_dir(&self.data_dir, &b.room_id, &b.bubble_id);
        let ts = TraceStore::open(&b.bubble_id, &bdir).map_err(io_to_rpc)?;
        guard.trace_stores.insert(bubble_id.to_string(), ts.clone());
        Ok(ts)
    }

    fn emit(&self, topic: &str, kind: &str, revision: u64, data: Value) {
        let ev = DaemonEvent::new(topic, kind, revision, unix_now_ms(), data);
        let _ = self.events_tx.send(ev);
    }

    fn emit_state_updated(&self, revision: u64) {
        self.emit(
            "state",
            "state.updated",
            revision,
            json!({ "revision": revision }),
        );
    }

    // ========================================================================
    // Session Environment & Live Wayland Socket Discovery
    // ========================================================================

    pub fn set_session_env(&self, vars: HashMap<String, String>) -> HashMap<String, String> {
        const ALLOWED_KEYS: &[&str] = &[
            "WAYLAND_DISPLAY",
            "XDG_CURRENT_DESKTOP",
            "XDG_SESSION_DESKTOP",
            "XDG_SESSION_TYPE",
            "DISPLAY",
            "COSMIC_DATA_CONTROL_ENABLED",
            "MOZ_ENABLE_WAYLAND",
            "NIXOS_OZONE_WL",
        ];
        let mut guard = self.session_env.lock().expect("session_env mutex poisoned");
        for (k, v) in vars {
            if ALLOWED_KEYS.contains(&k.as_str()) && !v.trim().is_empty() {
                guard.insert(k, v);
            }
        }
        guard.clone()
    }

    pub fn session_runtime_dir(&self) -> Option<PathBuf> {
        self.minosd_socket_hint.parent().map(Path::to_path_buf)
    }

    pub fn default_harness(&self) -> HarnessKind {
        self.inner
            .lock()
            .expect("store mutex poisoned")
            .state
            .default_harness
    }

    /// Resolve a live Wayland display socket name for spawning GUI apps:
    /// 1. Explicit `WAYLAND_DISPLAY` provided via `minosd.session.set_env`
    /// 2. Inherited `WAYLAND_DISPLAY` environment variable
    /// 3. Live listening `wayland-*` Unix socket in `$XDG_RUNTIME_DIR`
    pub fn resolve_wayland_display(&self) -> Option<String> {
        if let Some(wd) = self
            .session_env
            .lock()
            .expect("session_env mutex poisoned")
            .get("WAYLAND_DISPLAY")
            .filter(|s| !s.trim().is_empty())
            .cloned()
        {
            return Some(wd);
        }
        if let Ok(wd) = std::env::var("WAYLAND_DISPLAY")
            && !wd.trim().is_empty()
        {
            return Some(wd);
        }
        #[cfg(unix)]
        if let Ok(xdg_runtime) = std::env::var("XDG_RUNTIME_DIR")
            && !xdg_runtime.trim().is_empty()
            && let Ok(rd) = fs::read_dir(&xdg_runtime)
        {
            use std::os::unix::fs::FileTypeExt;
            let mut candidates: Vec<String> = rd
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if !name.starts_with("wayland-") || name.ends_with(".lock") {
                        return None;
                    }
                    let path = entry.path();
                    let meta = fs::symlink_metadata(&path).ok()?;
                    if !meta.file_type().is_socket() {
                        return None;
                    }
                    match std::os::unix::net::UnixStream::connect(&path) {
                        Ok(_) => Some(name),
                        Err(e)
                            if !matches!(
                                e.kind(),
                                io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                            ) =>
                        {
                            Some(name)
                        }
                        Err(_) => None,
                    }
                })
                .collect();
            candidates.sort();
            if let Some(first) = candidates.into_iter().next() {
                return Some(first);
            }
        }
        None
    }

    // ========================================================================
    // Native Wayland Application Docking & Removable USB / Filesystem Bridge
    // ========================================================================

    pub fn list_native_apps(&self) -> Vec<NativeAppDescriptor> {
        let mut apps = vec![
            NativeAppDescriptor {
                app_id: "firefox".to_string(),
                name: "Firefox".to_string(),
                summary: "Browser Web Wayland nativo".to_string(),
                category: "browser".to_string(),
                exec_program: "firefox".to_string(),
                supports_mcp: false,
                default_slot: NativeStageSlot::SplitDetail,
            },
            NativeAppDescriptor {
                app_id: "cosmic-files".to_string(),
                name: "File (COSMIC Files)".to_string(),
                summary: "Gestore file nativo e unità USB".to_string(),
                category: "files".to_string(),
                exec_program: "cosmic-files".to_string(),
                supports_mcp: false,
                default_slot: NativeStageSlot::SplitDetail,
            },
            NativeAppDescriptor {
                app_id: "cosmic-term".to_string(),
                name: "Terminale (COSMIC Term)".to_string(),
                summary: "Terminale nativo Wayland GPU-accelerated".to_string(),
                category: "system".to_string(),
                exec_program: "cosmic-term".to_string(),
                supports_mcp: false,
                default_slot: NativeStageSlot::SplitDetail,
            },
            NativeAppDescriptor {
                app_id: "cosmic-edit".to_string(),
                name: "Editor di testo (COSMIC Edit)".to_string(),
                summary: "Editor di testo e codice nativo COSMIC".to_string(),
                category: "productivity".to_string(),
                exec_program: "cosmic-edit".to_string(),
                supports_mcp: false,
                default_slot: NativeStageSlot::SplitDetail,
            },
            NativeAppDescriptor {
                app_id: "cosmic-settings".to_string(),
                name: "Impostazioni di sistema".to_string(),
                summary: "Configurazione completa COSMIC & MinOS".to_string(),
                category: "system".to_string(),
                exec_program: "cosmic-settings".to_string(),
                supports_mcp: false,
                default_slot: NativeStageSlot::SplitDetail,
            },
            NativeAppDescriptor {
                app_id: "wordcraft".to_string(),
                name: "WordCraft".to_string(),
                summary: "Documenti e scrittura assistita (ArtCraft)".to_string(),
                category: "craft".to_string(),
                exec_program: "wordcraft".to_string(),
                supports_mcp: true,
                default_slot: NativeStageSlot::SplitDetail,
            },
            NativeAppDescriptor {
                app_id: "pdfcraft".to_string(),
                name: "PdfCraft".to_string(),
                summary: "Lettura, firma e annotazione PDF (ArtCraft)".to_string(),
                category: "craft".to_string(),
                exec_program: "pdfcraft".to_string(),
                supports_mcp: true,
                default_slot: NativeStageSlot::SplitDetail,
            },
            NativeAppDescriptor {
                app_id: "photocraft".to_string(),
                name: "PhotoCraft".to_string(),
                summary: "Fotoritocco ed esportazione immagini (ArtCraft)".to_string(),
                category: "craft".to_string(),
                exec_program: "photocraft".to_string(),
                supports_mcp: true,
                default_slot: NativeStageSlot::SplitDetail,
            },
            NativeAppDescriptor {
                app_id: "vectorcraft".to_string(),
                name: "VectorCraft".to_string(),
                summary: "Grafica vettoriale e diagrammi SVG (ArtCraft)".to_string(),
                category: "craft".to_string(),
                exec_program: "vectorcraft".to_string(),
                supports_mcp: true,
                default_slot: NativeStageSlot::SplitDetail,
            },
            NativeAppDescriptor {
                app_id: "mpv".to_string(),
                name: "Player Video (mpv)".to_string(),
                summary: "Riproduzione video hardware con Picture-in-Picture".to_string(),
                category: "media".to_string(),
                exec_program: "mpv".to_string(),
                supports_mcp: false,
                default_slot: NativeStageSlot::CornerPip,
            },
        ];

        // Also discover additional installed Freedesktop `.desktop` apps from XDG_DATA_DIRS.
        let mut seen_ids: HashSet<String> = apps.iter().map(|a| a.app_id.clone()).collect();
        let mut seen_bins: HashSet<String> = apps.iter().map(|a| a.exec_program.clone()).collect();
        let mut app_dirs = Vec::new();
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            app_dirs.push(PathBuf::from(home).join(".local/share/applications"));
        }
        if let Ok(xdg_data) = std::env::var("XDG_DATA_DIRS") {
            for dir in std::env::split_paths(&xdg_data) {
                app_dirs.push(dir.join("applications"));
            }
        } else {
            app_dirs.push(PathBuf::from("/run/current-system/sw/share/applications"));
            app_dirs.push(PathBuf::from("/usr/share/applications"));
        }

        for dir in app_dirs {
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) != Some("desktop") {
                    continue;
                }
                let Ok(content) = fs::read_to_string(&path) else {
                    continue;
                };
                if let Some(desc) = parse_desktop_entry_descriptor(&path, &content)
                    && !seen_ids.contains(&desc.app_id)
                    && !seen_bins.contains(&desc.exec_program)
                {
                    seen_ids.insert(desc.app_id.clone());
                    seen_bins.insert(desc.exec_program.clone());
                    apps.push(desc);
                }
            }
        }

        apps
    }

    /// Take the layout the shell wants for its native windows and pass it to the compositor.
    pub fn update_stage(&self, layout: StageLayout) {
        *self.stage.lock().expect("stage mutex poisoned") = Some(layout);
        self.push_stage(None);
    }

    /// Send the compositor every native window with its place, hidden unless the shell shows it.
    /// Returns whether the compositor got it.
    fn push_stage(&self, closing: Option<&NativeAppSession>) -> bool {
        let Some(socket) = self
            .session_runtime_dir()
            .map(|dir| dir.join(stage::SOCKET_NAME))
        else {
            return false;
        };
        let apps = self
            .inner
            .lock()
            .expect("store mutex poisoned")
            .state
            .native_apps
            .clone();
        let guard = self.stage.lock().expect("stage mutex poisoned");
        // Until the shell reports a layout, windows are better floating than invisible.
        let Some(layout) = guard.as_ref() else {
            return false;
        };
        stage::send(&socket, layout, &apps, closing)
    }

    /// A launched process ended: its window is gone, unless it only handed over to another one.
    fn native_app_exited(&self, pid: u32, handed_over: bool) {
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let Some(idx) = guard
            .state
            .native_apps
            .iter()
            .position(|a| a.pid == Some(pid))
        else {
            return;
        };
        if handed_over {
            // The PID is free to be reused, so it must never be signalled again.
            guard.state.native_apps[idx].pid = None;
            bump_and_persist(&self.data_dir, &mut guard.state);
            drop(guard);
            self.push_stage(None);
            return;
        }
        let removed = guard.state.native_apps.remove(idx);
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);
        self.emit(
            "app",
            "app.closed",
            rev,
            json!({ "session_id": removed.session_id }),
        );
        self.emit_state_updated(rev);
        self.push_stage(None);
    }

    pub fn launch_native_app(
        self: &Arc<Self>,
        role: &PeerRole,
        bubble_id: Option<&str>,
        app_id: &str,
        target: Option<String>,
        slot: Option<NativeStageSlot>,
        spawn_os_process: bool,
    ) -> Result<NativeAppSession, RpcError> {
        let catalog = self.list_native_apps();
        // Resolve `browser` / `chromium` alias to `firefox` when Firefox is installed (MinOS default).
        let effective_id = match app_id {
            "browser" | "chromium" => {
                if HarnessRegistry::is_binary_installed("firefox") {
                    "firefox"
                } else if HarnessRegistry::is_binary_installed("chromium") {
                    "chromium"
                } else {
                    "firefox"
                }
            }
            other => other,
        };
        // Only apps from the curated/discovered catalog may be launched.
        let desc = catalog
            .iter()
            .find(|a| a.app_id == effective_id || a.exec_program == effective_id)
            .cloned()
            .or_else(|| {
                if effective_id == "chromium" {
                    Some(NativeAppDescriptor {
                        app_id: "chromium".to_string(),
                        name: "Browser Web".to_string(),
                        summary: "Browser Wayland nativo".to_string(),
                        category: "browser".to_string(),
                        exec_program: "chromium".to_string(),
                        supports_mcp: false,
                        default_slot: NativeStageSlot::SplitDetail,
                    })
                } else {
                    None
                }
            })
            .ok_or_else(|| RpcError::new(ERR_NOT_FOUND, format!("unknown app '{app_id}'")))?;

        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let resolved_bubble_id = if let Some(bid) = bubble_id {
            drop(guard);
            self.check_bubble_scope(role, bid)?;
            guard = self.inner.lock().expect("store mutex poisoned");
            bid.to_string()
        } else if let Some(ref focused) = guard.state.focused_bubble_id {
            focused.clone()
        } else {
            let active_room = guard.state.active_room_id.clone();
            guard
                .state
                .bubbles
                .iter()
                .find(|b| b.room_id == active_room && !b.archived)
                .map(|b| b.bubble_id.clone())
                .ok_or_else(|| RpcError::new(ERR_NOT_FOUND, "no active activity found"))?
        };

        let Some(bubble) = guard
            .state
            .bubbles
            .iter()
            .find(|b| b.bubble_id == resolved_bubble_id)
            .cloned()
        else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("activity '{resolved_bubble_id}' not found"),
            ));
        };

        let stage_slot = slot.unwrap_or(desc.default_slot);
        let _ = fs::create_dir_all(&bubble.workspace_dir);
        let mut exec_args = Vec::new();
        // They would fork, and the window would belong to a process we do not know.
        if matches!(desc.app_id.as_str(), "cosmic-files" | "cosmic-term") {
            exec_args.push("--no-daemon".to_string());
        }
        if let Some(ref t) = target
            && !t.trim().is_empty()
        {
            exec_args.push(native_app_argument(
                &desc.app_id,
                t,
                Path::new(&bubble.workspace_dir),
            )?);
        }

        let wayland_display = self.resolve_wayland_display();
        let extra_env = self
            .session_env
            .lock()
            .expect("session_env mutex poisoned")
            .clone();
        let mut spawned = None;
        let (pid, spawn_mode) = if spawn_os_process {
            if let Some(ref wd) = wayland_display {
                let mut cmd = std::process::Command::new(&desc.exec_program);
                cmd.args(&exec_args)
                    .env_remove("MINOS_AGENT_TOKEN")
                    .env("WAYLAND_DISPLAY", wd)
                    .env("XDG_SESSION_TYPE", "wayland")
                    .env("XDG_CURRENT_DESKTOP", "COSMIC")
                    .env("MOZ_ENABLE_WAYLAND", "1")
                    .env("NIXOS_OZONE_WL", "1")
                    .current_dir(&bubble.workspace_dir)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                for (k, v) in &extra_env {
                    cmd.env(k, v);
                }
                match cmd.spawn() {
                    Ok(child) => {
                        let cpid = child.id();
                        tracing::info!(
                            app = %desc.app_id,
                            program = %desc.exec_program,
                            pid = cpid,
                            wayland_display = %wd,
                            "spawned native Wayland application"
                        );
                        spawned = Some(child);
                        (Some(cpid), "wayland_spawned".to_string())
                    }
                    Err(e) => {
                        tracing::warn!(
                            app = %desc.app_id,
                            program = %desc.exec_program,
                            error = %e,
                            "failed to spawn native Wayland application"
                        );
                        (None, format!("spawn_failed: {e}"))
                    }
                }
            } else {
                (None, "wayland_staged".to_string())
            }
        } else {
            (None, "wayland_staged".to_string())
        };

        let session = NativeAppSession {
            session_id: mint_prefixed_id("app"),
            bubble_id: bubble.bubble_id.clone(),
            room_id: bubble.room_id.clone(),
            app_id: desc.app_id,
            app_name: desc.name,
            exec_program: desc.exec_program,
            exec_args,
            target,
            stage_slot,
            pid,
            spawn_mode,
            supports_mcp: desc.supports_mcp,
            workspace_dir: bubble.workspace_dir.clone(),
            started_at_ms: unix_now_ms(),
        };

        // Replace existing session of the same app_id on the same activity so windows don't pile up
        guard
            .state
            .native_apps
            .retain(|a| !(a.bubble_id == session.bubble_id && a.app_id == session.app_id));
        guard.state.native_apps.push(session.clone());
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit("app", "app.launched", rev, json!({ "app": session }));
        self.emit_state_updated(rev);
        self.push_stage(None);
        if let Some(mut child) = spawned {
            let store = Arc::downgrade(self);
            let started = std::time::Instant::now();
            std::thread::spawn(move || {
                let pid = child.id();
                let ok = child.wait().is_ok_and(|status| status.success());
                let handed_over = ok && started.elapsed() < HANDOVER_WINDOW;
                if let Some(store) = store.upgrade() {
                    store.native_app_exited(pid, handed_over);
                }
            });
        }
        Ok(session)
    }

    pub fn set_native_app_slot(
        &self,
        session_id: &str,
        stage_slot: NativeStageSlot,
    ) -> Result<NativeAppSession, RpcError> {
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let Some(sess) = guard
            .state
            .native_apps
            .iter_mut()
            .find(|a| a.session_id == session_id)
        else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("native app session '{session_id}' not found"),
            ));
        };
        sess.stage_slot = stage_slot;
        let updated = sess.clone();
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit("app", "app.slot_changed", rev, json!({ "app": updated }));
        self.emit_state_updated(rev);
        Ok(updated)
    }

    pub fn close_native_app(&self, session_id: &str) -> Result<bool, RpcError> {
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        let Some(idx) = guard
            .state
            .native_apps
            .iter()
            .position(|a| a.session_id == session_id)
        else {
            return Ok(false);
        };
        let removed = guard.state.native_apps.remove(idx);
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);
        // Closing the window lets the app ask about unsaved work; a signal would not.
        let asked = self.push_stage(Some(&removed));
        #[cfg(unix)]
        if !asked && let Some(pid) = removed.pid {
            unsafe {
                let _ = libc::kill(pid as libc::pid_t, libc::SIGTERM);
            }
        }

        self.emit(
            "app",
            "app.closed",
            rev,
            json!({ "session_id": session_id }),
        );
        self.emit_state_updated(rev);
        Ok(true)
    }

    /// Discover real removable volumes (`/proc/mounts` `/run/media/*`, `/media/*`, plus any hotplug
    /// directory mounted under `<data_dir>/removable-media/*`).
    pub fn list_usb_volumes(&self) -> Vec<UsbVolumeSummary> {
        let mut out = Vec::new();

        // 1. Check `<data_dir>/removable-media/*` (real directories on disk used by hotplug tests & staging)
        let local_media_root = self.data_dir.join("removable-media");
        if let Ok(rd) = fs::read_dir(&local_media_root) {
            for entry in rd.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let label = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("USB")
                    .to_string();
                let slug: String = label
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
                    .collect();
                let (total_bytes, free_bytes) = statvfs_bytes(&path).unwrap_or((32_000_000_000, 24_800_000_000));
                let file_names = list_dir_filenames(&path);
                out.push(UsbVolumeSummary {
                    volume_id: format!("usb-{}", slug.trim_matches('-')),
                    label,
                    device: "removable".to_string(),
                    mount_point: path.display().to_string(),
                    fs_type: "exfat".to_string(),
                    total_bytes,
                    free_bytes,
                    file_names,
                });
            }
        }

        // 2. Check Linux `/proc/mounts` for `/run/media/*` and `/media/*`
        if let Ok(mounts) = fs::read_to_string("/proc/mounts") {
            for line in mounts.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() < 3 {
                    continue;
                }
                let dev = parts[0].replace("\\040", " ");
                let mp = parts[1].replace("\\040", " ");
                if !(mp.starts_with("/run/media/") || mp.starts_with("/media/")) {
                    continue;
                }
                let path = PathBuf::from(&mp);
                let label = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("USB")
                    .to_string();
                let slug: String = label
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
                    .collect();
                let (total_bytes, free_bytes) = statvfs_bytes(&path).unwrap_or((0, 0));
                let file_names = list_dir_filenames(&path);
                out.push(UsbVolumeSummary {
                    volume_id: format!("usb-{}", slug.trim_matches('-')),
                    label,
                    device: dev,
                    mount_point: mp,
                    fs_type: parts[2].to_string(),
                    total_bytes,
                    free_bytes,
                    file_names,
                });
            }
        }

        out
    }

    /// Perform a real POSIX atomic file copy (`temp + sync_all() + rename`) onto a mounted USB volume.
    pub fn copy_file_to_usb(
        &self,
        source_path: &Path,
        volume_id: Option<&str>,
    ) -> Result<Value, RpcError> {
        // A link an agent left in a workspace must not pick which of the user's files is copied.
        let rooms = self.data_dir.join("rooms");
        if let Ok(rest) = source_path.strip_prefix(&rooms)
            && fs::canonicalize(source_path).ok()
                != fs::canonicalize(&rooms).ok().map(|r| r.join(rest))
        {
            return Err(RpcError::new(
                INVALID_PARAMS,
                "source path goes through a link inside a workspace",
            ));
        }
        if !source_path.is_file() {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("source file '{}' does not exist", source_path.display()),
            ));
        }
        let volumes = self.list_usb_volumes();
        let vol = if let Some(vid) = volume_id {
            volumes.into_iter().find(|v| v.volume_id == vid)
        } else {
            volumes.into_iter().next()
        }
        .ok_or_else(|| RpcError::new(ERR_NOT_FOUND, "no mounted USB volume found"))?;

        let file_name = source_path
            .file_name()
            .ok_or_else(|| RpcError::new(INVALID_PARAMS, "source path has no filename"))?;
        let mount_dir = PathBuf::from(&vol.mount_point);
        let dst_path = mount_dir.join(file_name);
        let tmp_path = mount_dir.join(format!(".minos-{}.part", file_name.to_string_lossy()));

        let mut src = fs::File::open(source_path).map_err(io_to_rpc)?;
        let mut dst = fs::File::create(&tmp_path).map_err(io_to_rpc)?;
        let copied_bytes = std::io::copy(&mut src, &mut dst).map_err(io_to_rpc)?;
        dst.sync_all().map_err(io_to_rpc)?;
        drop(dst);
        fs::rename(&tmp_path, &dst_path).map_err(io_to_rpc)?;

        let rev = self.current_revision();
        self.emit(
            "usb",
            "usb.copied",
            rev,
            json!({
                "volume_id": vol.volume_id,
                "dest_path": dst_path.display().to_string(),
                "copied_bytes": copied_bytes,
            }),
        );
        Ok(json!({
            "volume_id": vol.volume_id,
            "dest_path": dst_path.display().to_string(),
            "copied_bytes": copied_bytes,
        }))
    }

    pub fn eject_usb_volume(&self, volume_id: &str) -> Result<Value, RpcError> {
        let volumes = self.list_usb_volumes();
        let Some(vol) = volumes.into_iter().find(|v| v.volume_id == volume_id) else {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("USB volume '{volume_id}' not found"),
            ));
        };

        if vol.device.starts_with("/dev/") {
            let _ = std::process::Command::new("udisksctl")
                .args(["unmount", "--no-user-interaction", "-b", &vol.device])
                .status();
        } else {
            let local_root = self.data_dir.join("removable-media");
            let mp = PathBuf::from(&vol.mount_point);
            if mp.starts_with(&local_root) {
                let _ = fs::remove_dir_all(&mp);
            }
        }

        let rev = self.current_revision();
        self.emit("usb", "usb.ejected", rev, json!({ "volume_id": volume_id }));
        Ok(json!({ "ejected": true, "volume_id": volume_id }))
    }

    // ========================================================================
    // Bidirectional `libcosmic` / `cosmic-theme` Synchronization
    // ========================================================================

    pub fn get_cosmic_theme(&self) -> Value {
        let guard = self.inner.lock().expect("store mutex poisoned");
        json!({
            "cosmic_theme": guard.state.cosmic_theme,
            "swatches": cosmic_swatches_json(),
            "config_dir": self.cosmic_config_dir.display().to_string(),
        })
    }

    pub fn update_cosmic_theme(
        &self,
        role: &PeerRole,
        patch: &CosmicThemePatch,
        reason: Option<&str>,
    ) -> Result<CosmicThemeState, RpcError> {
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        guard
            .state
            .cosmic_theme
            .apply_patch(patch)
            .map_err(|msg| RpcError::new(INVALID_PARAMS, msg))?;

        let updated = guard.state.cosmic_theme.clone();
        let ui_patch = updated.to_ui_profile_patch_json();
        let _ = guard.state.ui_history.adapt_json(
            &ui_patch,
            role.actor_label(),
            reason.unwrap_or("Sync COSMIC desktop theme"),
        );

        let _ = write_cosmic_theme_to_dir(&self.cosmic_config_dir, &updated);
        guard.cosmic_mtime_fingerprint = cosmic_config_mtime_fingerprint(&self.cosmic_config_dir);
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit(
            "ui",
            "cosmic.theme_updated",
            rev,
            json!({ "cosmic_theme": updated }),
        );
        self.emit_state_updated(rev);
        Ok(updated)
    }

    /// Check if an external `libcosmic` application (e.g. `cosmic-settings`) modified any RON file
    /// under `cosmic_config_dir`, and if so reload & broadcast it to all `AgentShell` peers.
    pub fn poll_external_cosmic_theme_changes(&self) -> bool {
        let fp = cosmic_config_mtime_fingerprint(&self.cosmic_config_dir);
        if fp == 0 {
            return false;
        }
        let mut guard = self.inner.lock().expect("store mutex poisoned");
        if fp == guard.cosmic_mtime_fingerprint {
            return false;
        }
        guard.cosmic_mtime_fingerprint = fp;
        let reloaded = read_cosmic_theme_from_dir(&self.cosmic_config_dir);
        if reloaded == guard.state.cosmic_theme {
            return false;
        }
        let ui_patch = reloaded.to_ui_profile_patch_json();
        let _ = guard.state.ui_history.adapt_json(
            &ui_patch,
            "cosmic-settings".to_string(),
            "External COSMIC desktop RON change",
        );
        guard.state.cosmic_theme = reloaded.clone();
        let rev = bump_and_persist(&self.data_dir, &mut guard.state);
        drop(guard);

        self.emit(
            "ui",
            "cosmic.theme_updated",
            rev,
            json!({ "cosmic_theme": reloaded }),
        );
        self.emit_state_updated(rev);
        true
    }
}

use std::io;

// ============================================================================
// Active Cap, Sediment Overflow, FocusGovernor & Cryptographic Helpers
// ============================================================================

fn enforce_room_active_cap_and_reindex(
    state: &mut PersistedState,
    room_id: &str,
    protected_bubble_id: Option<&str>,
    now_ms: u64,
) -> Vec<BubbleId> {
    let max_active = usize::from(state.ui_history.current.layout.max_active_bubbles);
    let focused = state.focused_bubble_id.clone();
    let mut evicted = Vec::new();

    loop {
        let active_indices: Vec<usize> = state
            .bubbles
            .iter()
            .enumerate()
            .filter(|(_, b)| b.room_id == room_id && !b.archived)
            .map(|(i, _)| i)
            .collect();

        if active_indices.len() <= max_active {
            break;
        }

        // Choose eviction candidate: prefer non-protected, non-focused, non-awaiting-approval,
        // non-pinned, lowest focus_pct, oldest last_active_at_ms.
        let candidate_idx = active_indices
            .iter()
            .copied()
            .filter(|&i| {
                let b = &state.bubbles[i];
                Some(b.bubble_id.as_str()) != protected_bubble_id
            })
            .min_by_key(|&i| {
                let b = &state.bubbles[i];
                let is_focused = u8::from(focused.as_deref() == Some(b.bubble_id.as_str()));
                let is_awaiting = u8::from(b.status == BubbleStatus::AwaitingApproval);
                let is_pinned = match b.residency {
                    BubbleResidency::Active { pinned, .. } => u8::from(pinned),
                    BubbleResidency::Sediment { .. } => 0,
                };
                (
                    is_focused,
                    is_awaiting,
                    is_pinned,
                    b.focus_pct,
                    b.last_active_at_ms,
                )
            });

        let Some(ev_idx) = candidate_idx else {
            break;
        };

        let b = &mut state.bubbles[ev_idx];
        b.archived = true;
        b.focus_pct = 0;
        b.model_tier = ModelTier::Suspended;
        b.residency = BubbleResidency::Sediment {
            archived_at_ms: now_ms,
            reason: SedimentReason::CapacityOverflow,
        };
        evicted.push(b.bubble_id.clone());
    }

    // Re-index active `slot_index` 0..N
    let mut slot: u8 = 0;
    for b in state
        .bubbles
        .iter_mut()
        .filter(|b| b.room_id == room_id && !b.archived)
    {
        let pinned = match b.residency {
            BubbleResidency::Active { pinned, .. } => pinned,
            BubbleResidency::Sediment { .. } => false,
        };
        b.residency = BubbleResidency::Active {
            slot_index: slot,
            pinned,
        };
        slot = slot.saturating_add(1);
    }

    evicted
}

fn rebalance_room_focus(
    state: &mut PersistedState,
    room_id: &str,
    target_bubble_id: &str,
    new_focus: u8,
) {
    let mut pairs: Vec<(String, u8)> = state
        .bubbles
        .iter()
        .filter(|b| b.room_id == room_id && !b.archived)
        .map(|b| (b.bubble_id.clone(), b.focus_pct))
        .collect();

    let allocs = FocusGovernor::rebalance_budget(target_bubble_id, new_focus, &mut pairs);
    for alloc in allocs {
        if let Some(b) = state
            .bubbles
            .iter_mut()
            .find(|b| b.bubble_id == alloc.bubble_id)
        {
            b.focus_pct = alloc.focus_pct;
            b.model_tier = alloc.tier;
        }
    }
}

fn redistribute_full_budget_after_pop(state: &mut PersistedState, room_id: &str) {
    let active_ids: Vec<(usize, u8)> = state
        .bubbles
        .iter()
        .enumerate()
        .filter(|(_, b)| b.room_id == room_id && !b.archived)
        .map(|(i, b)| (i, b.focus_pct.max(5)))
        .collect();

    if active_ids.is_empty() {
        return;
    }

    let sum: u32 = active_ids.iter().map(|(_, f)| u32::from(*f)).sum();
    if sum == 0 {
        return;
    }

    // Scale remaining active bubbles proportionally in 5%-steps to reclaim the popped bubble's
    // freed attention budget up to 100%.
    let total_steps = 20usize; // 20 * 5% = 100%
    let mut steps_vec: Vec<(usize, usize, f64)> = active_ids
        .iter()
        .map(|&(idx, f)| {
            let exact = (f64::from(f) * (total_steps as f64)) / (sum as f64);
            let base = exact.floor() as usize;
            (idx, base, exact - (base as f64))
        })
        .collect();

    let used: usize = steps_vec.iter().map(|(_, b, _)| *b).sum();
    let mut rem = total_steps.saturating_sub(used);
    let mut order: Vec<usize> = (0..steps_vec.len()).collect();
    order.sort_by(|&a, &b| steps_vec[b].2.total_cmp(&steps_vec[a].2));
    for oi in order {
        if rem == 0 {
            break;
        }
        steps_vec[oi].1 += 1;
        rem -= 1;
    }

    for (idx, steps, _) in steps_vec {
        let pct = ((steps as u8).saturating_mul(5)).min(100);
        state.bubbles[idx].focus_pct = pct;
        state.bubbles[idx].model_tier = FocusGovernor::tier_for_focus(pct);
    }
}

fn bubble_base_dir(data_dir: &Path, room_id: &str, bubble_id: &str) -> PathBuf {
    data_dir
        .join("rooms")
        .join(sanitize_slug(room_id))
        .join("bubbles")
        .join(sanitize_slug(bubble_id))
}

fn sanitize_slug(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if out.is_empty() {
        "default".to_string()
    } else {
        out
    }
}

fn ensure_dir_0700(dir: &Path) -> io::Result<()> {
    if !dir.exists() {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn bump_and_persist(data_dir: &Path, state: &mut PersistedState) -> u64 {
    state.revision = state.revision.saturating_add(1);
    let _ = write_persisted_state(data_dir, state);
    state.revision
}

fn write_persisted_state(data_dir: &Path, state: &PersistedState) -> io::Result<()> {
    ensure_dir_0700(data_dir)?;
    let state_tmp = data_dir.join("state.json.tmp");
    let state_dst = data_dir.join("state.json");
    let encoded = serde_json::to_vec_pretty(state).map_err(io::Error::other)?;
    write_atomic_0600(&state_tmp, &state_dst, &encoded)?;

    let ui_tmp = data_dir.join("ui-profile.json.tmp");
    let ui_dst = data_dir.join("ui-profile.json");
    if let Ok(ui_bytes) = serde_json::to_vec_pretty(&state.ui_history) {
        let _ = write_atomic_0600(&ui_tmp, &ui_dst, &ui_bytes);
    }
    Ok(())
}

fn write_atomic_0600(tmp: &Path, dst: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(tmp)?;
    f.write_all(bytes)?;
    f.write_all(b"\n")?;
    f.sync_all()?;
    drop(f);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(tmp, dst)
}

fn unauthenticated() -> RpcError {
    RpcError::new(ERR_UNAUTHENTICATED, "authentication required")
}

/// Cut a snapshot down to what `role` may see.
fn scope_snapshot(snap: &mut DaemonStateSnapshot, role: &PeerRole) {
    let own = match role {
        PeerRole::TrustedUi => return,
        PeerRole::AgentMcp { bubble_id } => Some(bubble_id.as_str()),
        PeerRole::Anonymous => None,
    };
    snap.bubbles.retain(|b| Some(b.bubble_id.as_str()) == own);
    let room = snap.bubbles.first().map(|b| b.room_id.clone());
    let leases: Vec<String> = snap
        .bubbles
        .iter()
        .flat_map(|b| b.lease_ids.iter().cloned())
        .collect();
    snap.rooms.retain(|r| Some(&r.room_id) == room.as_ref());
    snap.tasks
        .retain(|t| own.is_some() && t.bubble_id.as_deref() == own);
    snap.lenses
        .retain(|l| own.is_some() && l.bubble_id.as_deref() == own);
    snap.native_apps
        .retain(|a| Some(a.bubble_id.as_str()) == own);
    snap.approvals
        .retain(|a| Some(a.bubble_id.as_str()) == own);
    snap.ptys
        .retain(|p| own.is_some() && p.bubble_id.as_deref() == own);
    snap.pop_undo_buffer
        .retain(|p| Some(p.bubble_id.as_str()) == own);
    snap.active_leases.retain(|l| leases.contains(&l.lease_id));
    if snap.focused_bubble_id.as_deref() != own {
        snap.focused_bubble_id = None;
    }
}

fn mint_prefixed_id(prefix: &str) -> String {
    let mut rnd = [0u8; 8];
    let _ = getrandom::fill(&mut rnd);
    let mut hex = String::with_capacity(16);
    for b in rnd {
        hex.push_str(&format!("{b:02x}"));
    }
    format!("{prefix}_{hex}")
}

/// Mint a random 256-bit lowercase hex token (64 hex chars) via OS CSPRNG.
pub fn mint_256bit_hex_token() -> String {
    let mut rnd = [0u8; 32];
    getrandom::fill(&mut rnd).expect("OS CSPRNG available");
    let mut hex = String::with_capacity(64);
    for b in rnd {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

pub fn mint_uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS CSPRNG available");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn infer_tool_domain(tool_name: &str) -> ToolDomain {
    let prefix = tool_name.split('.').next().unwrap_or("");
    match prefix {
        "sys" => ToolDomain::Sys,
        "fabric" => ToolDomain::Fabric,
        "pim" => ToolDomain::Pim,
        "comms" => ToolDomain::Comms,
        "craft" => ToolDomain::Craft,
        _ => ToolDomain::Cosmic,
    }
}

fn io_to_rpc(err: io::Error) -> RpcError {
    RpcError::new(-32000, format!("I/O error: {err}"))
}

fn list_dir_filenames(dir: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();
    names
}

fn statvfs_bytes(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(path.as_os_str().as_bytes()).ok()?;
        unsafe {
            let mut st: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(c.as_ptr(), &mut st) == 0 {
                let fr = if st.f_frsize > 0 { st.f_frsize as u64 } else { st.f_bsize as u64 };
                return Some(((st.f_blocks as u64) * fr, (st.f_bavail as u64) * fr));
            }
        }
        None
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn guardrail_to_rpc(err: GuardrailError) -> RpcError {
    let code = err.rpc_code();
    match err {
        GuardrailError::ContrastViolation {
            ref message,
            computed,
        } => RpcError::new(code, message.clone()).with_data(json!({ "computed_contrast": computed })),
        other => RpcError::new(code, other.to_string()),
    }
}

// ============================================================================
// Rich Organic Focus Default Seeding (`workspace`, `lavoro`, `personale`)
// ============================================================================

/// Rooms and activities the AgentShell always shows (`createRooms` in `apps/agentshell/src/app.js`).
/// They must exist here under the same ids, or everything started from them is refused.
type ShellActivity = (&'static str, &'static str, &'static str, u8);
const SHELL_ROOMS: &[(&str, &str, &str, &[ShellActivity])] = &[
    (
        "general",
        "Home",
        "sparkles",
        &[
            ("main-workspace", "Spazio attivo", "Attività principale", 50),
            ("research", "Ricerca", "Ricerche, note e documentazione", 25),
            ("notes", "Note", "Appunti rapidi e bozze", 25),
        ],
    ),
    (
        "work",
        "Lavoro",
        "briefcase",
        &[
            ("work-core", "Progetto", "Sessione di lavoro", 50),
            ("work-docs", "Documenti", "Documenti e specifiche", 25),
        ],
    ),
    (
        "personal",
        "Personale",
        "sun",
        &[("personal-home", "Personale", "Spazio personale", 50)],
    ),
];

fn ensure_shell_rooms(data_dir: &Path, state: &mut PersistedState) {
    let now = unix_now_ms();
    for (room_id, title, icon, activities) in SHELL_ROOMS {
        if !state.rooms.iter().any(|r| r.room_id == *room_id) {
            state.rooms.push(Room {
                room_id: room_id.to_string(),
                title: title.to_string(),
                icon: icon.to_string(),
                working_dir: data_dir
                    .join("rooms")
                    .join(room_id)
                    .to_string_lossy()
                    .into_owned(),
                default_rid_scope: vec![format!("ux://me/home/{room_id}")],
                active_lens_id: None,
                perspective_name: None,
                created_at_ms: now,
            });
        }
        for (slot, (bubble_id, title, subtitle, focus_pct)) in activities.iter().enumerate() {
            if state.bubbles.iter().any(|b| b.bubble_id == *bubble_id) {
                continue;
            }
            state.bubbles.push(Bubble {
                bubble_id: bubble_id.to_string(),
                room_id: room_id.to_string(),
                title: title.to_string(),
                subtitle: subtitle.to_string(),
                status: BubbleStatus::Idle,
                focus_pct: *focus_pct,
                model_tier: FocusGovernor::tier_for_focus(*focus_pct),
                harness: state.default_harness,
                archived: false,
                residency: BubbleResidency::Active {
                    slot_index: slot as u8,
                    pinned: slot == 0,
                },
                lease_ids: Vec::new(),
                pty_ids: Vec::new(),
                lens_ids: Vec::new(),
                active_lens_id: None,
                ui_model_context: None,
                messages: Vec::new(),
                workspace_dir: String::new(), // Set for every bubble when the store opens.
                created_at_ms: now,
                last_active_at_ms: now,
            });
        }
    }
}

fn seed_default_state(data_dir: &Path) -> PersistedState {
    let now = unix_now_ms();

    let rooms = vec![
        Room {
            room_id: "workspace".to_string(),
            title: "Workspace".to_string(),
            icon: "sparkles".to_string(),
            working_dir: data_dir
                .join("rooms/workspace")
                .to_string_lossy()
                .into_owned(),
            default_rid_scope: vec!["ux://me/home/workspace".to_string()],
            active_lens_id: Some("lns_davide_emails".to_string()),
            perspective_name: Some("organic-focus".to_string()),
            created_at_ms: now,
        },
        Room {
            room_id: "lavoro".to_string(),
            title: "Lavoro".to_string(),
            icon: "briefcase".to_string(),
            working_dir: data_dir
                .join("rooms/lavoro")
                .to_string_lossy()
                .into_owned(),
            default_rid_scope: vec!["ux://me/home/lavoro".to_string()],
            active_lens_id: Some("lns_minos_todo".to_string()),
            perspective_name: None,
            created_at_ms: now,
        },
        Room {
            room_id: "personale".to_string(),
            title: "Personale".to_string(),
            icon: "sun".to_string(),
            working_dir: data_dir
                .join("rooms/personale")
                .to_string_lossy()
                .into_owned(),
            default_rid_scope: vec!["ux://me/home/personale".to_string()],
            active_lens_id: Some("lns_reading_pdf".to_string()),
            perspective_name: None,
            created_at_ms: now,
        },
    ];

    let lenses = vec![
        LensInstance {
            lens_id: "lns_davide_emails".to_string(),
            room_id: "workspace".to_string(),
            bubble_id: Some("email-davide".to_string()),
            title: "Thread Email Davide (Q1 Roadmap)".to_string(),
            spec: LensSpec::Catalog {
                catalog_kind: CatalogLensKind::Emails,
                props: json!({
                    "unread_count": 2,
                    "messages": [
                        {
                            "id": "em-1",
                            "from": "Davide Conti <alex@example.com>",
                            "subject": "Allineamento milestone QueryEngine & SLA Q1",
                            "snippet": "Ho allegato il PDF con i benchmark p99 e la checklist di rilascio.",
                            "priority": "high"
                        },
                        {
                            "id": "em-2",
                            "from": "Elena Rostova <sam@example.com>",
                            "subject": "Re: Allineamento milestone QueryEngine & SLA Q1",
                            "snippet": "Confermo che l'isolamento SEP-1865 views.localhost e' attivo.",
                            "priority": "normal"
                        }
                    ]
                }),
            },
            opened_at_ms: now,
        },
        LensInstance {
            lens_id: "lns_davide_todo".to_string(),
            room_id: "workspace".to_string(),
            bubble_id: Some("email-davide".to_string()),
            title: "Azioni Email Davide".to_string(),
            spec: LensSpec::Catalog {
                catalog_kind: CatalogLensKind::Todo,
                props: json!({
                    "filter_bubble": "email-davide"
                }),
            },
            opened_at_ms: now,
        },
        LensInstance {
            lens_id: "lns_davide_chart".to_string(),
            room_id: "workspace".to_string(),
            bubble_id: Some("email-davide".to_string()),
            title: "Impatto SLA & Budget Q1".to_string(),
            spec: LensSpec::Catalog {
                catalog_kind: CatalogLensKind::Chart,
                props: json!({
                    "unit": "ms",
                    "labels": ["W1", "W2", "W3", "W4"],
                    "series": [
                        { "name": "Target SLA", "values": [25.0, 25.0, 20.0, 20.0] },
                        { "name": "Measured p95", "values": [22.4, 19.8, 17.1, 14.6] }
                    ]
                }),
            },
            opened_at_ms: now,
        },
        LensInstance {
            lens_id: "lns_davide_pdf".to_string(),
            room_id: "workspace".to_string(),
            bubble_id: Some("email-davide".to_string()),
            title: "Allegato: System-Q1-Architecture.pdf".to_string(),
            spec: LensSpec::Catalog {
                catalog_kind: CatalogLensKind::Pdf,
                props: json!({
                    "rid": "ux://me/home/workspace/docs/System-Q1-Architecture.pdf",
                    "pages": 12,
                    "active_page": 3,
                    "highlights": [
                        "Sezione 3: Latenza QueryEngine < 15ms p95",
                        "Sezione 5: Rollout graduale su Indexer e Report vocali"
                    ]
                }),
            },
            opened_at_ms: now,
        },
        LensInstance {
            lens_id: "lns_query-engine_chart".to_string(),
            room_id: "workspace".to_string(),
            bubble_id: Some("query-engine".to_string()),
            title: "QueryEngine Latency Benchmarks".to_string(),
            spec: LensSpec::Catalog {
                catalog_kind: CatalogLensKind::Chart,
                props: json!({
                    "unit": "ms",
                    "labels": ["p50", "p90", "p95", "p99"],
                    "series": [
                        { "name": "Hybrid BM25+Dense", "values": [3.2, 8.4, 11.9, 18.2] },
                        { "name": "Baseline Dense", "values": [6.1, 14.5, 19.7, 29.4] }
                    ]
                }),
            },
            opened_at_ms: now,
        },
        LensInstance {
            lens_id: "lns_minos_todo".to_string(),
            room_id: "lavoro".to_string(),
            bubble_id: Some("minos-fabric".to_string()),
            title: "MinOS Core Checklist".to_string(),
            spec: LensSpec::Catalog {
                catalog_kind: CatalogLensKind::Todo,
                props: json!({ "filter_bubble": "minos-fabric" }),
            },
            opened_at_ms: now,
        },
        LensInstance {
            lens_id: "lns_reading_pdf".to_string(),
            room_id: "personale".to_string(),
            bubble_id: Some("letture-calme".to_string()),
            title: "Calm Computing Notes.pdf".to_string(),
            spec: LensSpec::Catalog {
                catalog_kind: CatalogLensKind::Pdf,
                props: json!({
                    "rid": "ux://me/home/personale/calm-computing.pdf",
                    "pages": 24,
                    "active_page": 1
                }),
            },
            opened_at_ms: now,
        },
    ];

    let tasks = vec![
        TaskItem {
            task_id: "tsk_davide_1".to_string(),
            room_id: "workspace".to_string(),
            bubble_id: Some("email-davide".to_string()),
            title: "Rispondere a Davide con tabella SLA QueryEngine aggiornata".to_string(),
            notes: Some("Includere confronto p95/p99 W1-W4".to_string()),
            status: TaskStatus::InProgress,
            priority: TaskPriority::High,
            due_at_ms: None,
            updated_at_ms: now,
        },
        TaskItem {
            task_id: "tsk_davide_2".to_string(),
            room_id: "workspace".to_string(),
            bubble_id: Some("email-davide".to_string()),
            title: "Verificare note PDF pagina 3 prima della call".to_string(),
            notes: None,
            status: TaskStatus::Todo,
            priority: TaskPriority::Normal,
            due_at_ms: None,
            updated_at_ms: now,
        },
        TaskItem {
            task_id: "tsk_sb_1".to_string(),
            room_id: "workspace".to_string(),
            bubble_id: Some("query-engine".to_string()),
            title: "Validare indice HNSW shard-4 sotto carico concorrente".to_string(),
            notes: None,
            status: TaskStatus::InProgress,
            priority: TaskPriority::High,
            due_at_ms: None,
            updated_at_ms: now,
        },
        TaskItem {
            task_id: "tsk_vocali_1".to_string(),
            room_id: "workspace".to_string(),
            bubble_id: Some("report-vocali".to_string()),
            title: "Trascrivere e sintetizzare 3 memo vocali mattutini".to_string(),
            notes: None,
            status: TaskStatus::Done,
            priority: TaskPriority::Normal,
            due_at_ms: None,
            updated_at_ms: now,
        },
        TaskItem {
            task_id: "tsk_minos_1".to_string(),
            room_id: "lavoro".to_string(),
            bubble_id: Some("minos-fabric".to_string()),
            title: "Verificare dual-transport minosd.sock + 127.0.0.1:4319".to_string(),
            notes: None,
            status: TaskStatus::InProgress,
            priority: TaskPriority::Critical,
            due_at_ms: None,
            updated_at_ms: now,
        },
    ];

    let mk_bubble = |id: &str,
                     room: &str,
                     title: &str,
                     subtitle: &str,
                     focus_pct: u8,
                     slot: u8,
                     harness: HarnessKind,
                     lens_ids: Vec<&str>,
                     greeting: &str|
     -> Bubble {
        let tier = FocusGovernor::tier_for_focus(focus_pct);
        let active_lens = lens_ids.first().map(|s| (*s).to_string());
        Bubble {
            bubble_id: id.to_string(),
            room_id: room.to_string(),
            title: title.to_string(),
            subtitle: subtitle.to_string(),
            status: BubbleStatus::Idle,
            focus_pct,
            model_tier: tier,
            harness,
            archived: false,
            residency: BubbleResidency::Active {
                slot_index: slot,
                pinned: slot == 0,
            },
            lease_ids: Vec::new(),
            pty_ids: Vec::new(),
            lens_ids: lens_ids.into_iter().map(ToString::to_string).collect(),
            active_lens_id: active_lens.clone(),
            ui_model_context: None,
            messages: vec![BubbleMessage {
                message_id: format!("msg_seed_{id}"),
                role: MessageRole::Assistant,
                content: greeting.to_string(),
                timestamp_ms: now,
                model_tier: Some(tier),
                attached_lens_id: active_lens,
            }],
            workspace_dir: bubble_base_dir(data_dir, room, id)
                .join("workspace")
                .to_string_lossy()
                .into_owned(),
            created_at_ms: now,
            last_active_at_ms: now,
        }
    };

    // Room `workspace`: 45 + 30 + 15 + 10 = 100% Organic Focus budget!
    let bubbles = vec![
        mk_bubble(
            "email-davide",
            "workspace",
            "Email Davide",
            "Sintesi thread Q1, allegato PDF & bozza risposta",
            45,
            0,
            HarnessKind::ClaudeCode,
            vec![
                "lns_davide_emails",
                "lns_davide_todo",
                "lns_davide_chart",
                "lns_davide_pdf",
            ],
            "Ho preparato il contesto completo per l'email di Davide: thread, 2 azioni prioritarie, grafico SLA e PDF annotato a pagina 3.",
        ),
        mk_bubble(
            "query-engine",
            "workspace",
            "QueryEngine",
            "Benchmark latenza ibrida BM25+Dense (p95 11.9 ms)",
            30,
            1,
            HarnessKind::Codex,
            vec!["lns_query-engine_chart"],
            "Benchmark completati: la pipeline ibrida riduce la latenza p99 da 29.4 ms a 18.2 ms.",
        ),
        mk_bubble(
            "report-vocali",
            "workspace",
            "Report vocali",
            "Trascrizione & digest note vocali giornaliere",
            15,
            2,
            HarnessKind::Gemini,
            vec![],
            "3 report vocali sintetizzati e collegati ai task della stanza Workspace.",
        ),
        mk_bubble(
            "indexer",
            "workspace",
            "Indexer",
            "Monitoraggio background pipeline & indicizzazione",
            10,
            3,
            HarnessKind::Dsh,
            vec![],
            "Indicizzazione incrementale Indexer attiva in modalita' Local (batching 5m).",
        ),
        mk_bubble(
            "minos-fabric",
            "lavoro",
            "MinOS UXP Fabric",
            "minosd dual-transport & GuardrailValidator",
            65,
            0,
            HarnessKind::ClaudeCode,
            vec!["lns_minos_todo"],
            "Sessione architetturale MinOS pronta (`minosd.sock` + `127.0.0.1:4319`).",
        ),
        mk_bubble(
            "cosmic-hud",
            "lavoro",
            "COSMIC HUD & Applet",
            "WorkingOrb, lease minting & middle-click Panic Revoke",
            35,
            1,
            HarnessKind::OpenCode,
            vec![],
            "Sincronizzazione `minos-launcher` e `cosmic-applet-uxp` verificata.",
        ),
        mk_bubble(
            "letture-calme",
            "personale",
            "Letture & Paper",
            "Annotazioni Calm Computing & design spaziale",
            50,
            0,
            HarnessKind::Gemini,
            vec!["lns_reading_pdf"],
            "Documento `Calm Computing Notes.pdf` aperto alla prima pagina.",
        ),
    ];

    PersistedState {
        revision: 1,
        active_room_id: "workspace".to_string(),
        focused_bubble_id: Some("email-davide".to_string()),
        default_harness: HarnessKind::ClaudeCode,
        global_focus_pct: 60,
        rooms,
        bubbles,
        tasks,
        lenses,
        native_apps: Vec::new(),
        mcp_resources: HashMap::new(),
        approvals: Vec::new(),
        ui_history: UiProfileHistory::default(),
        cosmic_theme: CosmicThemeState::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_revocation_the_bridge_does_not_confirm_is_an_error() {
        use std::os::unix::net::UnixListener;
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("bridge.sock");
        let policy = Arc::new(PolicyEngine::default());
        let control = MirroredBridgeControl {
            local: InProcessControl::new(Arc::clone(&policy)),
            daemon_socket: Some(sock.clone()),
            synced_leases: Arc::default(),
        };
        let off = ControlRequest::SetMasterEnabled { enabled: false };

        // Listening, but it never answers. The change still applies here.
        let listener = UnixListener::bind(&sock).unwrap();
        assert!(control.send_confirmed(&off).is_err());
        assert!(!policy.is_master_enabled());
        assert!(control.send_confirmed(&ControlRequest::PanicRevokeAll).is_err());

        // Gone, its socket file left behind: nobody else holds leases.
        drop(listener);
        assert!(control.send_confirmed(&off).is_ok());
    }

    #[test]
    fn a_reopened_store_has_the_shell_rooms_and_forgets_dead_apps() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = |store: &Arc<MinosStateStore>, bubble: &str| {
            store.launch_native_app(
                &PeerRole::TrustedUi,
                Some(bubble),
                "cosmic-files",
                None,
                None,
                false,
            )
        };
        // What a store written before these rooms existed looks like.
        let store = MinosStateStore::open(tmp.path()).unwrap();
        launch(&store, "email-davide").unwrap();
        drop(store);
        let path = tmp.path().join("state.json");
        let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(state["native_apps"].as_array().unwrap().len(), 1);
        let is_shell = |id: &Value| SHELL_ROOMS.iter().any(|room| id == room.0);
        for list in ["rooms", "bubbles"] {
            let items = state[list].as_array_mut().unwrap();
            items.retain(|item| !is_shell(&item["room_id"]));
        }
        fs::write(&path, state.to_string()).unwrap();

        let store = MinosStateStore::open(tmp.path()).unwrap();
        let snap = store.snapshot(&PeerRole::TrustedUi, None);
        assert!(snap.native_apps.is_empty());
        for (room, _, _, activities) in SHELL_ROOMS {
            store.switch_room(room, false, None, None).unwrap();
            for (bubble, ..) in *activities {
                launch(&store, bubble).unwrap();
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn native_apps_get_only_web_addresses_or_workspace_files() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::write(tmp.path().join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(tmp.path().join("secret"), workspace.join("link")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("absent"), workspace.join("dangling")).unwrap();

        assert!(native_app_argument("pdfcraft", "new.pdf", &workspace).is_ok());
        assert!(native_app_argument("chromium", "https://example.org", &workspace).is_ok());
        for (app, target) in [
            ("chromium", "file:///etc/passwd"),
            ("chromium", "--no-sandbox"),
            ("cosmic-edit", "--help"),
            ("cosmic-edit", "../secret"),
            ("cosmic-edit", "link"),
            ("cosmic-edit", "dangling"),
            ("cosmic-edit", "/etc/passwd"),
            ("cosmic-term", "new.sh"),
        ] {
            assert!(native_app_argument(app, target, &workspace).is_err(), "{app} {target}");
        }
    }

    #[tokio::test]
    async fn seeds_organic_focus_rooms_and_handles_sediment_overflow_pop_and_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MinosStateStore::open(tmp.path()).unwrap();

        let snap = store.snapshot(&PeerRole::TrustedUi, Some("workspace"));
        assert_eq!(snap.active_room_id, "workspace");
        assert_eq!(snap.rooms.len(), 6);
        assert_eq!(snap.bubbles.len(), 4);
        assert!(snap.bubbles.iter().any(|b| b.bubble_id == "email-davide"));
        assert!(snap.bubbles.iter().any(|b| b.bubble_id == "query-engine"));
        assert!(snap.bubbles.iter().any(|b| b.bubble_id == "report-vocali"));
        assert!(snap.bubbles.iter().any(|b| b.bubble_id == "indexer"));

        // Default max_active_bubbles = 5: adding 2 more bubbles overflows the 6th into Sediment!
        let (b5, ev5) = store
            .create_bubble(Some("workspace"), "Bubble 5", None, Some(HarnessKind::Mock), Some(20), true)
            .unwrap();
        assert!(ev5.is_empty());
        let (b6, ev6) = store
            .create_bubble(Some("workspace"), "Bubble 6", None, Some(HarnessKind::Mock), Some(20), true)
            .unwrap();
        assert_eq!(ev6.len(), 1);
        let evicted_id = &ev6[0];
        let workspace_bubbles = store.list_bubbles(Some("workspace"));
        assert_eq!(workspace_bubbles.iter().filter(|b| !b.archived).count(), 5);
        assert!(
            workspace_bubbles
                .iter()
                .find(|b| &b.bubble_id == evicted_id)
                .unwrap()
                .archived
        );
        assert_ne!(b5.bubble_id, b6.bubble_id);

        // Hold-to-Pop `query-engine` snapshots focus distribution and Undo restores it identically!
        let pre_pop = store.list_bubbles(Some("workspace"));
        let sb_pre_focus = pre_pop
            .iter()
            .find(|b| b.bubble_id == "query-engine")
            .unwrap()
            .focus_pct;

        let pop_summary = store.pop_bubble("query-engine").unwrap();
        assert_eq!(pop_summary.bubble_id, "query-engine");
        assert!(
            !store
                .list_bubbles(Some("workspace"))
                .iter()
                .any(|b| b.bubble_id == "query-engine")
        );

        let restored = store.restore_bubble("query-engine").unwrap();
        assert_eq!(restored.focus_pct, sb_pre_focus);
        assert!(
            store
                .snapshot(&PeerRole::TrustedUi, Some("workspace"))
                .lenses
                .iter()
                .any(|l| l.lens_id == "lns_query-engine_chart")
        );
    }

    #[tokio::test]
    async fn approval_gate_redacts_confirm_token_from_agents_and_verifies_constant_time() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MinosStateStore::open(tmp.path()).unwrap();

        let agent_role = PeerRole::AgentMcp {
            bubble_id: "email-davide".to_string(),
        };

        let gate_from_api = store
            .request_approval(
                "email-davide",
                "Send email to Davide",
                "Outbound email via pim.mail.send",
                ApprovalSeverity::High,
                "pim.mail.send",
                json!({ "to": "alex@example.com" }),
            )
            .unwrap();
        // Direct/MCP return value NEVER has confirm_token!
        assert!(gate_from_api.confirm_token.is_none());

        // Agent snapshot NEVER has confirm_token!
        let agent_snap = store.snapshot(&agent_role, None);
        assert!(agent_snap.approvals[0].confirm_token.is_none());

        // TrustedUi snapshot DOES receive the 256-bit hex confirm_token!
        let ui_snap = store.snapshot(&PeerRole::TrustedUi, None);
        let secret = ui_snap.approvals[0]
            .confirm_token
            .clone()
            .expect("TrustedUi receives confirm_token");
        assert_eq!(secret.len(), 64);

        // Agent cannot call resolve_approval even if it somehow guessed a token!
        let err_agent = store
            .resolve_approval(
                &agent_role,
                &gate_from_api.approval_id,
                &secret,
                ApprovalDecision::AllowOnce,
            )
            .unwrap_err();
        assert_eq!(err_agent.code, ERR_PRIVILEGED_UI_ONLY);

        // Wrong token from TrustedUi fails with ERR_APPROVAL_TOKEN_INVALID
        let err_bad = store
            .resolve_approval(
                &PeerRole::TrustedUi,
                &gate_from_api.approval_id,
                "00000000000000000000000000000000",
                ApprovalDecision::AllowOnce,
            )
            .unwrap_err();
        assert_eq!(err_bad.code, ERR_APPROVAL_TOKEN_INVALID);

        // Exact token from TrustedUi succeeds!
        let resolved = store
            .resolve_approval(
                &PeerRole::TrustedUi,
                &gate_from_api.approval_id,
                &secret,
                ApprovalDecision::AllowOnce,
            )
            .unwrap();
        assert_eq!(resolved.status, ApprovalStatus::Approved);
        assert!(resolved.confirm_token.is_none());
    }

    #[tokio::test]
    async fn native_app_binding_slot_switching_and_usb_atomic_copy_work() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MinosStateStore::open(tmp.path()).unwrap();

        let sess = store
            .launch_native_app(
                &PeerRole::TrustedUi,
                Some("email-davide"),
                "wordcraft",
                Some("Proposta_Q4.md".to_string()),
                None,
                false,
            )
            .expect("launch_native_app");
        assert_eq!(sess.app_id, "wordcraft");
        assert_eq!(sess.stage_slot, NativeStageSlot::SplitDetail);
        assert!(sess.supports_mcp);

        let full = store
            .set_native_app_slot(&sess.session_id, NativeStageSlot::FullStage)
            .expect("set_native_app_slot");
        assert_eq!(full.stage_slot, NativeStageSlot::FullStage);
        assert!(store.close_native_app(&sess.session_id).unwrap());

        // Real filesystem USB hotplug directory + atomic copy + eject
        let usb_dir = tmp.path().join("removable-media/Kingston 32GB");
        fs::create_dir_all(&usb_dir).unwrap();
        let vols = store.list_usb_volumes();
        assert_eq!(vols.len(), 1);
        assert_eq!(vols[0].label, "Kingston 32GB");

        let src_file = tmp.path().join("Budget_Q4_v3.pdf");
        fs::write(&src_file, b"SIGNED-PDF").unwrap();
        let copy_res = store
            .copy_file_to_usb(&src_file, Some(&vols[0].volume_id))
            .expect("copy_file_to_usb");
        assert_eq!(copy_res["copied_bytes"], 10);
        assert!(usb_dir.join("Budget_Q4_v3.pdf").is_file());

        store.eject_usb_volume(&vols[0].volume_id).expect("eject");
        assert!(store.list_usb_volumes().is_empty());
    }

    #[tokio::test]
    async fn bidirectional_cosmic_theme_sync_writes_ron_and_polls_external_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let cosmic_dir = tmp.path().join("cosmic");
        let store = MinosStateStore::open_with_cosmic_dir(
            tmp.path(),
            None,
            POP_UNDO_WINDOW_MS,
            false,
            Some(cosmic_dir.clone()),
        )
        .unwrap();

        // 1. AgentShell -> COSMIC RON files (`minosd.cosmic.update`)
        let updated = store
            .update_cosmic_theme(
                &PeerRole::TrustedUi,
                &CosmicThemePatch {
                    is_dark: Some(true),
                    is_frosted: Some(true),
                    accent_hex: Some("#22C55E".to_string()),
                    roundness: Some(crate::cosmic_theme::CosmicRoundness::SlightlyRound),
                    ..Default::default()
                },
                Some("Match green COSMIC accent and slightly round corners"),
            )
            .expect("update_cosmic_theme");
        assert_eq!(updated.accent_hex, "#22C55E");
        assert!(cosmic_dir
            .join("com.system76.CosmicTheme.Dark.Builder/v1/accent")
            .is_file());
        assert_eq!(
            fs::read_to_string(
                cosmic_dir.join("com.system76.CosmicTheme.Dark.Builder/v1/roundness")
            )
            .unwrap()
            .trim(),
            "SlightlyRound"
        );

        let snap = store.snapshot(&PeerRole::TrustedUi, Some("workspace"));
        assert_eq!(snap.cosmic_theme.accent_hex, "#22C55E");
        assert_eq!(snap.ui_profile.styles.palette.accent_primary, "#22C55E");

        // 2. External `cosmic-settings` RON edit -> polled & hot-reloaded into `minosd`
        std::thread::sleep(std::time::Duration::from_millis(15));
        fs::write(
            cosmic_dir.join("com.system76.CosmicTheme.Dark.Builder/v1/is_frosted"),
            "false\n",
        )
        .unwrap();
        fs::write(
            cosmic_dir.join("com.system76.CosmicTheme.Dark.Builder/v1/accent"),
            "Some((red: 0.976, green: 0.451, blue: 0.086))\n",
        )
        .unwrap();

        assert!(store.poll_external_cosmic_theme_changes());
        let snap2 = store.snapshot(&PeerRole::TrustedUi, Some("workspace"));
        assert!(!snap2.cosmic_theme.is_frosted);
        assert_eq!(snap2.cosmic_theme.glass_blur_px, 0);
        assert_eq!(snap2.cosmic_theme.accent_hex, "#F97316");
        assert_eq!(snap2.ui_profile.styles.glass_blur_px, 0);
    }
}

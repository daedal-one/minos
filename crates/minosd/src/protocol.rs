//! Wire protocol envelopes, canonical state schemas, error codes, and live `DaemonEvent`
//! definitions for `minosd` (`minosd/v1`).

use crate::cosmic_theme::CosmicThemeState;
use crate::ui_guardrails::{UiCspMeta, UiProfile};
use minos_harness::{HarnessKind, ModelTier};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uxp_mcp_bridge::policy::{CapabilityLease, ConsentTier, ToolDomain};

pub const PROTOCOL_VERSION: &str = "minosd/v1";
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const POP_UNDO_WINDOW_MS: u64 = 8_000;

// ============================================================================
// Canonical JSON-RPC 2.0 Error Codes
// ============================================================================

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

pub const ERR_NOT_FOUND: i64 = -32001;
pub const ERR_POP_EXPIRED: i64 = -32002;
pub const ERR_CROSS_BUBBLE_FORBIDDEN: i64 = -32003;
pub const ERR_PRIVILEGED_UI_ONLY: i64 = -32004;
pub const ERR_APPROVAL_TOKEN_INVALID: i64 = -32005;
pub const ERR_LEASE_DENIED: i64 = -32006;
pub const ERR_GUARDRAIL_CONTRAST: i64 = -32010;
pub const ERR_PROTECTED_CHROME: i64 = -32011;
pub const ERR_SANITIZATION_FAILED: i64 = -32012;
pub const ERR_ROLLBACK_EMPTY: i64 = -32013;
/// The connection has not authenticated, or presented an invalid credential.
pub const ERR_UNAUTHENTICATED: i64 = -32007;

pub type RoomId = String;
pub type BubbleId = String;
pub type TaskId = String;
pub type LensId = String;
pub type ApprovalId = String;
pub type PtyId = String;

/// Authenticated privilege level of a connected client stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerRole {
    /// A connection that has presented no valid credential. Every connection starts here
    /// and may do nothing beyond health checks and `minosd.auth`.
    Anonymous,
    /// OS-trusted UI client (`minos-launcher`, `cosmic-applet-uxp`, interactive `minosctl`,
    /// or `AgentShell` host chrome on `127.0.0.1:4319`). Eligible to receive out-of-band
    /// `confirm_token`s and call `minosd.approval.resolve`.
    TrustedUi,
    /// Unprivileged agent or MCP server subprocess (`minos-shell`, `minos-genui`) scoped to a
    /// single `bubble_id`. Never receives `confirm_token` and cannot resolve approvals.
    AgentMcp { bubble_id: BubbleId },
}

impl PeerRole {
    pub const fn is_trusted_ui(&self) -> bool {
        matches!(self, Self::TrustedUi)
    }

    pub fn actor_label(&self) -> String {
        match self {
            Self::Anonymous => "anonymous".to_string(),
            Self::TrustedUi => "user".to_string(),
            Self::AgentMcp { bubble_id } => format!("agent:{bubble_id}"),
        }
    }
}

// ============================================================================
// JSON-RPC 2.0 Request / Response / Event Envelopes
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcRequest {
    pub jsonrpc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl RpcRequest {
    pub fn new(id: impl Into<Value>, method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id: Some(id.into()),
            method: method.into(),
            params,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Value, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(RpcError::new(code, message)),
        }
    }

    pub fn from_rpc_error(id: Value, err: RpcError) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(err),
        }
    }
}

/// Live server-pushed event broadcast across subscribed Unix-socket and `/ws` clients.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonEvent {
    #[serde(rename = "type")]
    pub kind: String,
    pub topic: String,
    pub revision: u64,
    pub timestamp_ms: u64,
    pub data: Value,
}

impl DaemonEvent {
    pub fn new(
        topic: impl Into<String>,
        kind: impl Into<String>,
        revision: u64,
        timestamp_ms: u64,
        data: Value,
    ) -> Self {
        Self {
            kind: kind.into(),
            topic: topic.into(),
            revision,
            timestamp_ms,
            data,
        }
    }

    /// Whether this event may be delivered to `role` at all.
    pub fn visible_to(&self, role: &PeerRole) -> bool {
        match role {
            PeerRole::TrustedUi => true,
            PeerRole::Anonymous => false,
            PeerRole::AgentMcp { bubble_id } => {
                // PTY traffic may belong to the user's own shell on the same bubble.
                if self.topic == "pty" {
                    return false;
                }
                if self.topic == "ui" {
                    return true;
                }
                ["/bubble_id", "/bubble/bubble_id", "/task/bubble_id", "/lens/bubble_id"]
                    .iter()
                    .any(|p| {
                        self.data.pointer(p).and_then(Value::as_str) == Some(bubble_id.as_str())
                    })
            }
        }
    }

    /// Return a copy of this event safe for delivery to `role` (stripping any `confirm_token`
    /// fields whenever `role` is not `PeerRole::TrustedUi`).
    pub fn redacted_for(&self, role: &PeerRole) -> Self {
        if role.is_trusted_ui() {
            return self.clone();
        }
        let mut copy = self.clone();
        strip_confirm_tokens(&mut copy.data);
        copy
    }

    /// Encode as a dual-compatible JSON-RPC 2.0 `minosd.event` notification AND flat
    /// `{ "type": "...", "event": "...", "topic": "...", "data": ... }` WebSocket envelope.
    pub fn to_wire_json(&self, subscription_id: Option<&str>, role: &PeerRole) -> Value {
        let safe = self.redacted_for(role);
        let mut params = json!({
            "topic": safe.topic,
            "event": safe.kind,
            "revision": safe.revision,
            "timestamp_ms": safe.timestamp_ms,
            "data": safe.data,
        });
        if let Some(sub_id) = subscription_id {
            params["subscription_id"] = Value::String(sub_id.to_string());
        }

        let mut root = json!({
            "jsonrpc": "2.0",
            "method": "minosd.event",
            "type": safe.kind,
            "event": safe.kind,
            "topic": safe.topic,
            "revision": safe.revision,
            "timestamp_ms": safe.timestamp_ms,
            "data": safe.data,
            "params": params,
        });

        // For `pty.output`, expose `pty_id`, `seq_bytes`, and `data_b64` at top-level too for
        // zero-overhead terminal frame handlers (`GET /ws`).
        if safe.kind == "pty.output"
            && let Some(obj) = safe.data.as_object()
            && let Some(root_obj) = root.as_object_mut()
        {
            for key in ["pty_id", "seq_bytes", "data_b64", "text"] {
                if let Some(v) = obj.get(key) {
                    root_obj.insert(key.to_string(), v.clone());
                }
            }
        }
        root
    }
}

pub fn strip_confirm_tokens(val: &mut Value) {
    match val {
        Value::Object(map) => {
            map.remove("confirm_token");
            for v in map.values_mut() {
                strip_confirm_tokens(v);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                strip_confirm_tokens(item);
            }
        }
        _ => {}
    }
}

// ============================================================================
// Canonical Domain Data Structures
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Room {
    pub room_id: RoomId,
    pub title: String,
    pub icon: String,
    pub working_dir: String,
    #[serde(default)]
    pub default_rid_scope: Vec<String>,
    pub active_lens_id: Option<LensId>,
    pub perspective_name: Option<String>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BubbleStatus {
    Idle,
    Running,
    AwaitingApproval,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SedimentReason {
    UserArchived,
    AgentArchived,
    CapacityOverflow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tier", rename_all = "snake_case")]
pub enum BubbleResidency {
    Active {
        slot_index: u8,
        #[serde(default)]
        pinned: bool,
    },
    Sediment {
        archived_at_ms: u64,
        reason: SedimentReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
    System,
    Tool,
    Genui,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BubbleMessage {
    pub message_id: String,
    pub role: MessageRole,
    pub content: String,
    pub timestamp_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_tier: Option<ModelTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_lens_id: Option<LensId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bubble {
    pub bubble_id: BubbleId,
    pub room_id: RoomId,
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    pub status: BubbleStatus,
    pub focus_pct: u8,
    pub model_tier: ModelTier,
    pub harness: HarnessKind,
    pub archived: bool,
    pub residency: BubbleResidency,
    #[serde(default)]
    pub lease_ids: Vec<String>,
    #[serde(default)]
    pub pty_ids: Vec<PtyId>,
    #[serde(default)]
    pub lens_ids: Vec<LensId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_lens_id: Option<LensId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_model_context: Option<Value>,
    #[serde(default)]
    pub messages: Vec<BubbleMessage>,
    pub workspace_dir: String,
    pub created_at_ms: u64,
    pub last_active_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopSnapshotSummary {
    pub bubble_id: BubbleId,
    pub room_id: RoomId,
    pub title: String,
    pub previous_slot_index: Option<u8>,
    pub previous_focus_pct: u8,
    pub popped_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Todo,
    InProgress,
    Blocked,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    Low,
    Normal,
    High,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskItem {
    pub task_id: TaskId,
    pub room_id: RoomId,
    pub bubble_id: Option<BubbleId>,
    pub title: String,
    pub notes: Option<String>,
    pub status: TaskStatus,
    pub priority: TaskPriority,
    pub due_at_ms: Option<u64>,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogLensKind {
    Todo,
    Emails,
    Chart,
    Pdf,
    Diff,
    Trace,
    Terminal,
}

impl CatalogLensKind {
    pub fn parse_flexible(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "todo" | "todos" | "tasks" | "checklist" => Some(Self::Todo),
            "email" | "emails" | "inbox" | "mail" => Some(Self::Emails),
            "chart" | "charts" | "metrics" | "telemetry" => Some(Self::Chart),
            "pdf" | "doc" | "document" => Some(Self::Pdf),
            "diff" | "patch" => Some(Self::Diff),
            "trace" | "logs" => Some(Self::Trace),
            "terminal" | "pty" | "shell" => Some(Self::Terminal),
            _ => None,
        }
    }

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Emails => "emails",
            Self::Chart => "chart",
            Self::Pdf => "pdf",
            Self::Diff => "diff",
            Self::Trace => "trace",
            Self::Terminal => "terminal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LensSpec {
    Catalog {
        catalog_kind: CatalogLensKind,
        #[serde(default)]
        props: Value,
    },
    McpApp {
        view_uuid: String,
        resource_uri: String,
        mcp_server: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bound_tool_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_input: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_result: Option<Value>,
        #[serde(default)]
        csp: UiCspMeta,
        #[serde(default = "default_true")]
        prefers_border: bool,
    },
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LensInstance {
    pub lens_id: LensId,
    pub room_id: RoomId,
    pub bubble_id: Option<BubbleId>,
    pub title: String,
    pub spec: LensSpec,
    pub opened_at_ms: u64,
}

/// Stored SEP-1865 `ui://` HTML resource registered by `minos-genui` or `minosd.lens.open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpAppResource {
    pub view_uuid: String,
    pub uri: String,
    pub title: String,
    pub mime_type: String,
    pub html: String,
    pub structured_content: Value,
    pub csp: UiCspMeta,
    pub bubble_id: Option<BubbleId>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    #[serde(alias = "approve", alias = "allow")]
    AllowOnce,
    AllowForLease,
    #[serde(alias = "reject")]
    Deny,
}

impl ApprovalDecision {
    pub const fn is_approved(&self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowForLease)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalSeverity {
    Low,
    Medium,
    High,
    Critical,
}

impl ApprovalSeverity {
    pub fn parse_flexible(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "low" => Self::Low,
            "medium" | "normal" => Self::Medium,
            "critical" => Self::Critical,
            _ => Self::High,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalGate {
    pub approval_id: ApprovalId,
    pub bubble_id: BubbleId,
    pub room_id: RoomId,
    pub title: String,
    pub summary: String,
    pub severity: ApprovalSeverity,
    pub tool_name: String,
    pub domain: ToolDomain,
    pub consent_tier: ConsentTier,
    pub target_peer: String,
    #[serde(default)]
    pub requested_rids: Vec<String>,
    pub arguments_preview: Value,
    pub reason: String,
    pub status: ApprovalStatus,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    /// Out-of-band 128-bit secret populated EXCLUSIVELY for `PeerRole::TrustedUi` snapshots/events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_token: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtySize {
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub pixel_width: u16,
    #[serde(default)]
    pub pixel_height: u16,
}

impl Default for PtySize {
    fn default() -> Self {
        Self {
            cols: 100,
            rows: 30,
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtySessionSummary {
    pub pty_id: PtyId,
    pub room_id: RoomId,
    pub bubble_id: Option<BubbleId>,
    pub title: String,
    pub command: Vec<String>,
    pub cwd: String,
    pub pid: Option<u32>,
    pub alive: bool,
    pub exit_code: Option<i32>,
    pub size: PtySize,
    pub write_seq_bytes: u64,
    pub scrollback_capacity_bytes: usize,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusGovernorState {
    pub focus_pct: u8,
    pub active_tier: ModelTier,
    pub default_harness: HarnessKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NativeStageSlot {
    #[default]
    SplitDetail,
    FullStage,
    CornerPip,
}

impl NativeStageSlot {
    pub fn parse_flexible(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full_stage" | "full" | "fullscreen" => Self::FullStage,
            "corner_pip" | "pip" => Self::CornerPip,
            _ => Self::SplitDetail,
        }
    }
}

/// Real native Wayland / desktop application bound to an Activity (`Bubble`) and docked by the compositor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeAppSession {
    pub session_id: String,
    pub bubble_id: BubbleId,
    pub room_id: RoomId,
    pub app_id: String,
    pub app_name: String,
    pub exec_program: String,
    #[serde(default)]
    pub exec_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub stage_slot: NativeStageSlot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub spawn_mode: String,
    pub supports_mcp: bool,
    pub workspace_dir: String,
    pub started_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeAppDescriptor {
    pub app_id: String,
    pub name: String,
    pub summary: String,
    pub category: String,
    pub exec_program: String,
    pub supports_mcp: bool,
    pub default_slot: NativeStageSlot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbVolumeSummary {
    pub volume_id: String,
    pub label: String,
    pub device: String,
    pub mount_point: String,
    pub fs_type: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub file_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStateSnapshot {
    pub protocol_version: String,
    pub revision: u64,
    pub timestamp_ms: u64,
    pub active_room_id: RoomId,
    pub focused_bubble_id: Option<BubbleId>,
    pub rooms: Vec<Room>,
    pub bubbles: Vec<Bubble>,
    pub pop_undo_buffer: Vec<PopSnapshotSummary>,
    pub tasks: Vec<TaskItem>,
    pub lenses: Vec<LensInstance>,
    #[serde(default)]
    pub native_apps: Vec<NativeAppSession>,
    pub approvals: Vec<ApprovalGate>,
    pub ptys: Vec<PtySessionSummary>,
    pub focus_governor: FocusGovernorState,
    pub active_leases: Vec<CapabilityLease>,
    pub ui_profile: UiProfile,
    pub ui_revision: u64,
    #[serde(default)]
    pub cosmic_theme: CosmicThemeState,
}

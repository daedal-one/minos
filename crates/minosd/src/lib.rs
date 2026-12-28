//! Shared MinOS session, Organic Focus bubble, SEP-1865 MCP Apps / Generative UI,
//! persistent POSIX PTY, multi-harness, and guarded UI-adaptation daemon (`minosd`).

pub mod auth;
pub mod client;
pub mod cosmic_theme;
pub mod mcp_servers;
pub mod protocol;
pub mod pty;
pub mod server;
pub mod stage;
pub mod store;
pub mod system;
pub mod ui_guardrails;
pub mod uxp;

pub use auth::{Authority, TokenClaim, UI_TOKEN_FILE_NAME, read_ui_secret, ui_token_path};
pub use client::{ClientError, MinosdClient, UnixEventSubscription, default_minosd_socket_path};
pub use cosmic_theme::{
    COSMIC_ACCENT_SWATCHES, CosmicDensity, CosmicRoundness, CosmicThemePatch, CosmicThemeState,
    cosmic_swatches_json, read_cosmic_theme_from_dir, resolve_cosmic_config_root,
    write_cosmic_theme_to_dir,
};
pub use mcp_servers::{BuiltinMcpKind, BuiltinMcpServer};
pub use protocol::{
    ApprovalDecision, ApprovalGate, ApprovalSeverity, ApprovalStatus, Bubble, BubbleMessage,
    BubbleResidency, BubbleStatus, CatalogLensKind, DaemonEvent, DaemonStateSnapshot,
    FocusGovernorState, LensInstance, LensSpec, McpAppResource, MessageRole, NativeAppDescriptor,
    NativeAppSession, NativeStageSlot, POP_UNDO_WINDOW_MS, PROTOCOL_VERSION, PeerRole,
    PopSnapshotSummary, PtySessionSummary, PtySize, Room, RpcError, RpcRequest, RpcResponse,
    SedimentReason, TaskItem, TaskPriority, TaskStatus, UsbVolumeSummary,
};
pub use pty::{PTY_RING_CAPACITY_BYTES, PtyHistorySlice, PtyManager, PtyOutputChunk, PtySession, PtySpawnSpec};
pub use server::{
    MinosdServerHandle, SEP1865_GUEST_SDK_SCRIPT, ServerConfig, compute_websocket_accept,
    dispatch_rpc, encode_client_ws_frame, encode_client_ws_text_frame, encode_server_ws_frame,
    inject_sep1865_guest_sdk, read_ws_message, sha1_digest, spawn_server,
};
pub use store::MinosStateStore;
pub use ui_guardrails::{
    CardDensity, ComputedContrast, CspValidator, FontPreset, GuardrailError, GuardrailValidator,
    LandingLens, LayoutTopology, LensNavStyle, PROTECTED_ACTIONS, PROTECTED_SHORTCUTS,
    SavedPerspective, ShaderPreset, ThemeMode, UiAdaptationRecord, UiCspMeta, UiLayout, UiMotion,
    UiNavigation, UiPalette, UiProfile, UiProfileHistory, UiProfilePatch, UiStyles,
    UiTrustAnchors, UiTypography, ValidationReport,
};

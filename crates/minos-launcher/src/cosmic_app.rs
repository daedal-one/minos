//! Native `libcosmic` daemon hosting four purpose-built Wayland surfaces:
//!
//! 1. **Launcher Overlay** (`launcher_surface`): borderless `wlr-layer-shell` overlay
//!    (`Layer::Top`, `Anchor::TOP`, `KeyboardInteractivity::Exclusive`) with a single
//!    unified selectable action list where Row 0 (highlighted with a right-aligned `↵`
//!    action badge) is always what `Enter` does. When AI is disabled in Settings, behaves
//!    as a pure `pop-launcher` COSMIC Launcher.
//! 2. **Right-Side Assistant Drawer** (`drawer_surface`): `wlr-layer-shell` companion panel
//!    (`Layer::Top`, `Anchor::TOP | Anchor::RIGHT | Anchor::BOTTOM`, `420 px` wide,
//!    push-aside via `exclusive_zone`, `KeyboardInteractivity::OnDemand`) with multi-turn
//!    chat history and an inline past-conversation selector (`~/.local/share/minos/chats.json`).
//! 3. **Right-Edge Handle Bar** (`edge_tab_surface`): minimal pill anchored vertically
//!    centered on the right screen edge (`Anchor::RIGHT`, `14 × 84 px`) to reveal the
//!    chat drawer whenever AI is enabled and the drawer is hidden.
//! 4. **MinOS AI & UXP Settings** (`settings_window`): normal decorated XDG toplevel window.

use crate::agent::{AgentOutcome, confirm_tool_call, run_intent_with_history};
use crate::ble_quickstart::{
    execute_ble_quickstart_join, execute_ble_quickstart_pair,
    read_active_wifi_credentials_for_quickstart, scan_ble_quickstart_candidates,
    stop_ble_quickstart_scan, take_latest_ble_owner_hint,
};
use crate::chat::{ChatRole, ChatStore};
use crate::firstboot_net::{
    NetworkSummary, WifiNetwork, connect_wifi_network, query_network_summary, scan_wifi_networks,
};
use crate::hud::{
    FocusedWindow, HudAction, HudActionSource, fetch_hud_actions, filter_hud_actions,
    invoke_craft_hud_action, invoke_libcosmic_hud_action, spawn_focus_tracker,
};
use crate::intent::{
    EnterAction, IntentMode, ParsedIntent, action_verb_badge, is_quick_inline_intent,
    resolve_enter_action, should_suppress_pop_results,
};
use crate::llm::{AgentConfig, LlmClient, ProviderKind, ToolCall};
use crate::pop_ipc::{IconSource, PopActionOutcome, PopLauncherBridge, SearchResult};
use crate::uxp_identity::{
    AgentStatusSummary, EnrolInvite, FabricMembership, JoinCode, MirroredFabricProfile,
    PairingAgentSnapshot, PairingCandidate, PairingStatus, PendingEnrolItem, PendingQuickStartItem,
    UxpIdentity, agent_status_via_socket, clear_ble_nudge_via_socket, decide_enrol_via_socket,
    default_agent_socket, detect_local_user_profile, join_via_agent_socket,
    mirror_profile_via_socket, pair_peer_via_socket, pairing_snapshot_via_socket,
    pairing_status_via_socket, publish_profile_via_socket, quick_start_cancel_via_socket,
    quick_start_confirm_via_socket, quick_start_host_decide_via_socket, start_pairing_via_socket,
    stop_pairing_via_socket,
};
use crate::voice::{
    VoiceConsentReply, VoiceRecorder, VoiceRoute, discover_voice_peers, is_stt_model_cached,
    parse_voice_consent, select_voice_route, speak_reply_best_effort, transcribe_recorded_wav,
};
use cosmic::Element;
use cosmic::app::{Core, Settings, Task};
use cosmic::dbus_activation::Details as DbusDetails;
use cosmic::iced::core::text::Wrapping;
use cosmic::iced::event;
use cosmic::iced::keyboard::{self, Key, key::Named};
use cosmic::iced::platform_specific::runtime::wayland::layer_surface::{
    IcedMargin, IcedOutput, SctkLayerSurfaceSettings,
};
use cosmic::iced::platform_specific::runtime::wayland::CornerRadius;
use cosmic::iced::platform_specific::shell::commands::corner_radius::corner_radius;
use cosmic::iced::platform_specific::shell::commands::layer_surface::{
    Anchor, KeyboardInteractivity, Layer, destroy_layer_surface, get_layer_surface,
};
use cosmic::iced::{Alignment, Event, Length, Limits, Size, Subscription, window};
use cosmic::theme;
use cosmic::widget::{
    Id as WidgetId, autosize, button, checkbox, column, container, icon, row, scrollable, text, text_input,
};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use uxp_mcp_bridge::providers::cosmic::CosmicProvider;
use uxp_mcp_bridge::providers::ToolProvider;
use uxp_mcp_bridge::providers::sys::{DesktopApp, discover_desktop_apps, launch_desktop_app};

const APP_ID: &str = "com.minos.Launcher";
const LAUNCHER_WIDTH: u32 = 680;
/// Until the first layout; from then on the surface is as high as its content. Not 1: the corner
/// radius is limited to half the height the surface is created with.
const LAUNCHER_INITIAL_HEIGHT: u32 = 160;
const LAUNCHER_MAX_HEIGHT: u32 = 720;
const DRAWER_WIDTH: u32 = 420;
const DRAWER_EXCLUSIVE_ZONE: i32 = 432;
const EDGE_TAB_WIDTH: u32 = 16;
const EDGE_TAB_HEIGHT: u32 = 88;

#[derive(Debug, Clone, Default)]
pub struct LaunchFlags {
    pub background: bool,
    pub settings: bool,
    pub first_boot: bool,
    pub action: Option<String>,
}

impl cosmic::app::CosmicFlags for LaunchFlags {
    type SubCommand = String;
    type Args = Vec<String>;

    fn action(&self) -> Option<&Self::SubCommand> {
        self.action.as_ref()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsPage {
    Account,
    Ai,
    Uxp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UxpSetupMode {
    Standalone,
    Join,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstBootStep {
    ChoosePath,
    AddDevicePair,
    AddDeviceAccount,
    CreateNewAccount,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FbOskField {
    WifiPassword,
    DeviceName,
    InviteLink,
    RealName,
    Username,
    Password,
    PasswordConfirm,
}

impl FbOskField {
    fn label(self) -> &'static str {
        match self {
            Self::WifiPassword => "Wi-Fi Password",
            Self::DeviceName => "Device Name",
            Self::InviteLink => "Invite Link",
            Self::RealName => "Full Name",
            Self::Username => "Username",
            Self::Password => "Password",
            Self::PasswordConfirm => "Confirm",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FbOskLayer {
    Lower,
    Upper,
    Symbols,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DispatchTarget {
    InlineLauncher,
    ChatDrawer,
}

#[derive(Debug, Clone)]
struct PendingConsent {
    intent: ParsedIntent,
    call: ToolCall,
    tool: String,
    peer: String,
    target: DispatchTarget,
}

#[derive(Debug, Clone)]
enum UnifiedRow {
    HudItem(HudAction),
    PopItem(SearchResult),
    AiAction {
        intent: ParsedIntent,
        title: String,
        subtitle: String,
        badge: &'static str,
    },
    OpenAssistant,
}

pub struct MinosApp {
    core: Core,
    // Surfaces
    launcher_surface: Option<window::Id>,
    drawer_surface: Option<window::Id>,
    edge_tab_surface: Option<window::Id>,
    settings_window: Option<window::Id>,
    query_input_id: WidgetId,
    chat_input_id: WidgetId,
    // Settings / Onboarding state
    ai_enabled: bool,
    provider: ProviderKind,
    api_key: String,
    model_name: String,
    auto_intent: bool,
    confirm_comms: bool,
    voice_offload: bool,
    test_status: String,
    page: SettingsPage,
    uxp_device_name: String,
    uxp_mode: UxpSetupMode,
    uxp_invite: String,
    uxp_status: String,
    uxp_joining: bool,
    uxp_join_code: Option<JoinCode>,
    uxp_pairing_active: bool,
    uxp_local_can_invite: bool,
    uxp_pairing_baseline_peers: Vec<String>,
    uxp_pairing_candidates: Vec<PairingCandidate>,
    uxp_pending_enrols: Vec<PendingEnrolItem>,
    uxp_pending_quick_starts: Vec<PendingQuickStartItem>,
    uxp_ble_scan_inflight: bool,
    uxp_last_ble_scan: Option<Instant>,
    uxp_show_manual_invite: bool,
    uxp_identity: Option<UxpIdentity>,
    hardware_trust_summary: Option<String>,
    // First-Boot Encrypted Account Creation (`--first-boot`)
    first_boot: bool,
    fb_step: FirstBootStep,
    fb_paired_peer: Option<String>,
    fb_mirrored_authoritative: bool,
    fb_edit_mirrored: bool,
    fb_net_summary: NetworkSummary,
    fb_wifi_open: bool,
    fb_wifi_scanning: bool,
    fb_wifi_connecting: bool,
    fb_wifi_networks: Vec<WifiNetwork>,
    fb_wifi_selected_ssid: Option<String>,
    fb_wifi_password: String,
    fb_wifi_status: String,
    fb_real_name: String,
    fb_username: String,
    fb_username_touched: bool,
    fb_password: String,
    fb_password_confirm: String,
    fb_creating: bool,
    fb_status: String,
    fb_osk_visible: bool,
    fb_osk_field: FbOskField,
    fb_osk_layer: FbOskLayer,
    // Transient Launcher state
    query: String,
    inline_status: String,
    working: bool,
    pending_query: Option<String>,
    pending_consent: Option<PendingConsent>,
    installed_apps: Vec<DesktopApp>,
    pop_bridge: Option<PopLauncherBridge>,
    pop_results: Vec<SearchResult>,
    focus_tracker: Arc<RwLock<FocusedWindow>>,
    active_window: FocusedWindow,
    hud_actions: Vec<HudAction>,
    selected_index: usize,
    search_seq: u64,
    // Right-Side Assistant Drawer state
    chat_store: ChatStore,
    chat_input: String,
    show_history: bool,
    // Live Voice capture / STT / TTS state
    voice_recorder: Option<VoiceRecorder>,
    voice_transcribing: bool,
    voice_route: VoiceRoute,
    voice_waveform: String,
    last_input_was_voice: bool,
    agent_cfg_mtime: Option<std::time::SystemTime>,
}

#[derive(Debug, Clone)]
pub enum Message {
    OpenSettings,
    CloseSettings,
    WindowCloseRequested(window::Id),
    SurfaceFocused(window::Id),
    SurfaceUnfocused(window::Id),
    ToggleAiEnabled(bool),
    SelectProvider(ProviderKind),
    ApiKeyChanged(String),
    ModelChanged(String),
    ToggleAutoIntent(bool),
    ToggleConfirmComms(bool),
    ToggleVoiceOffload(bool),
    TestConnection,
    TestConnectionResult(String),
    SettingsNext,
    SettingsBack,
    UxpDeviceNameChanged(String),
    UxpModeSelected(UxpSetupMode),
    UxpInviteChanged(String),
    UxpCreateIdentity,
    UxpTogglePairingMode,
    UxpPairingUpdated(Result<PairingStatus, String>),
    UxpBleScanFinished,
    /// The user compared the Bluetooth pairing codes: `true` if they are the same.
    UxpConfirmJoinCode(bool),
    UxpDecidePendingEnrol(String, bool),
    UxpDecideQuickStartHost(String, bool),
    UxpHostDecisionDone(Result<String, String>),
    UxpPollPairing,
    UxpPollSnapshot(Option<PairingAgentSnapshot>),
    UxpPairCandidate(String),
    UxpToggleManualInvite,
    UxpJoinFinished(Result<(String, String, String, Option<AgentStatusSummary>), String>),
    HardwareVaultEscrowed(Option<String>),
    FbSelectPath(FirstBootStep),
    FbProfileMirrored(MirroredFabricProfile),
    FbToggleEditMirrored,
    FbNetworkUpdated(NetworkSummary, Option<Result<Vec<WifiNetwork>, String>>),
    FbWifiToggle,
    FbWifiScan,
    FbWifiSelectSsid(String),
    FbWifiPasswordChanged(String),
    FbWifiConnect,
    FbWifiConnected(Result<String, String>),
    FbRealNameChanged(String),
    FbUsernameChanged(String),
    FbPasswordChanged(String),
    FbPasswordConfirmChanged(String),
    FbCreateAccount,
    FbAccountCreated(Result<(), String>),
    FbToggleOsk,
    FbOskSelectField(FbOskField),
    FbOskKey(String),
    FbOskBackspace,
    FbOskToggleShift,
    FbOskToggleSymbols,
    FbOskNextField,
    SaveSettings,
    // Launcher
    QueryChanged(String),
    PopResults(u64, Vec<SearchResult>),
    PopAction(Option<PopActionOutcome>),
    HudActionsLoaded(Vec<HudAction>),
    HudActionDone(Result<String, String>),
    SelectNext,
    SelectPrev,
    EscapePressed,
    FillSample(String),
    SubmitQuery,
    ForceAskAi,
    ActivateRow(usize),
    IntentOutcome(DispatchTarget, ParsedIntent, Result<AgentOutcome, String>),
    ConfirmConsent,
    CancelConsent,
    ClearInline,
    // Voice
    ToggleVoiceCapture,
    VoiceWaveformTick,
    VoiceTranscribed(Result<(String, Option<String>), String>),
    // Right-Side Assistant Drawer
    OpenDrawer,
    HideDrawer,
    ToggleHistory,
    NewChat,
    SelectChat(String),
    DeleteChat(String),
    ChatInputChanged(String),
    SubmitChat,
    ReloadConfigTick,
}

impl cosmic::Application for MinosApp {
    type Executor = cosmic::executor::Default;
    type Flags = LaunchFlags;
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, flags: Self::Flags) -> (Self, Task<Message>) {
        let cfg = AgentConfig::load_from(&AgentConfig::default_path())
            .ok()
            .flatten();
        let uxp_identity = UxpIdentity::load_from(&UxpIdentity::default_path())
            .ok()
            .flatten();

        let (ai_enabled, provider, api_key, model_name, auto_intent, confirm_comms, voice_offload) =
            match &cfg {
                Some(c) => (
                    c.ai_enabled,
                    c.provider,
                    c.api_key.clone(),
                    c.model.clone(),
                    c.intent_mode == IntentMode::Automatic,
                    c.always_confirm_comms,
                    c.voice_auto_offload,
                ),
                None => (
                    true,
                    ProviderKind::Gemini,
                    String::new(),
                    ProviderKind::Gemini.default_model().into(),
                    true,
                    true,
                    true,
                ),
            };

        let is_configured = match &cfg {
            Some(c) if !c.ai_enabled => true,
            Some(_) => uxp_identity.is_some(),
            None => false,
        };

        let first_boot = flags.first_boot;
        let page = if first_boot {
            SettingsPage::Account
        } else if !is_configured && uxp_identity.is_some() {
            SettingsPage::Ai
        } else {
            SettingsPage::Uxp
        };
        let uxp_status = match &uxp_identity {
            Some(id) => identity_summary(id),
            None => String::new(),
        };

        let mut app = Self {
            core,
            launcher_surface: None,
            drawer_surface: None,
            edge_tab_surface: None,
            settings_window: None,
            query_input_id: WidgetId::unique(),
            chat_input_id: WidgetId::unique(),
            ai_enabled,
            provider,
            api_key,
            model_name,
            auto_intent,
            confirm_comms,
            voice_offload,
            test_status: String::new(),
            page,
            uxp_device_name: uxp_identity
                .as_ref()
                .map(|i| i.device_name.clone())
                .unwrap_or_else(UxpIdentity::default_device_name),
            uxp_mode: UxpSetupMode::Join,
            uxp_invite: String::new(),
            uxp_status,
            uxp_joining: false,
            uxp_join_code: None,
            uxp_pairing_active: false,
            uxp_local_can_invite: true,
            uxp_pairing_baseline_peers: Vec::new(),
            uxp_pairing_candidates: Vec::new(),
            uxp_pending_enrols: Vec::new(),
            uxp_pending_quick_starts: Vec::new(),
            uxp_ble_scan_inflight: false,
            uxp_last_ble_scan: None,
            uxp_show_manual_invite: false,
            uxp_identity,
            hardware_trust_summary: read_hardware_trust_summary(),
            first_boot,
            fb_step: FirstBootStep::ChoosePath,
            fb_paired_peer: None,
            fb_mirrored_authoritative: false,
            fb_edit_mirrored: false,
            fb_net_summary: NetworkSummary::default(),
            fb_wifi_open: false,
            fb_wifi_scanning: false,
            fb_wifi_connecting: false,
            fb_wifi_networks: Vec::new(),
            fb_wifi_selected_ssid: None,
            fb_wifi_password: String::new(),
            fb_wifi_status: String::new(),
            fb_real_name: String::new(),
            fb_username: String::new(),
            fb_username_touched: false,
            fb_password: String::new(),
            fb_password_confirm: String::new(),
            fb_creating: false,
            fb_status: String::new(),
            fb_osk_visible: first_boot && !detect_physical_keyboard(),
            fb_osk_field: FbOskField::RealName,
            fb_osk_layer: FbOskLayer::Lower,
            query: String::new(),
            inline_status: String::new(),
            working: false,
            pending_query: None,
            pending_consent: None,
            installed_apps: if first_boot {
                Vec::new()
            } else {
                discover_desktop_apps()
            },
            pop_bridge: if first_boot {
                None
            } else {
                PopLauncherBridge::spawn().ok()
            },
            pop_results: Vec::new(),
            focus_tracker: spawn_focus_tracker(),
            active_window: FocusedWindow::default(),
            hud_actions: Vec::new(),
            selected_index: 0,
            search_seq: 0,
            chat_store: ChatStore::load_from(&ChatStore::default_path()),
            chat_input: String::new(),
            show_history: false,
            voice_recorder: None,
            voice_transcribing: false,
            voice_route: VoiceRoute::Local,
            voice_waveform: "▂▃▅▃▂▁▂▃".into(),
            last_input_was_voice: false,
            agent_cfg_mtime: std::fs::metadata(AgentConfig::default_path())
                .and_then(|m| m.modified())
                .ok(),
        };

        let mut tasks = Vec::new();
        if first_boot {
            tasks.push(app.open_settings_window());
            return (app, Task::batch(tasks));
        }
        if app.ai_enabled && !app.api_key.trim().is_empty() {
            tasks.push(app.show_edge_tab());
        }
        // Do not pop up a duplicate Welcome/Settings window on `--background` login;
        // MinOS AI & UXP settings live inside native `cosmic-settings minos`.
        if flags.settings {
            tasks.push(app.open_settings_window());
        } else if !flags.background {
            tasks.push(app.show_launcher());
        }
        (app, Task::batch(tasks))
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::WindowCloseRequested(id))
    }

    fn dbus_activation(&mut self, msg: cosmic::dbus_activation::Message) -> Task<Message> {
        if let DbusDetails::ActivateAction { ref action, .. } = msg.msg {
            if action == "settings" {
                return self.open_settings_window();
            }
            if action == "chat" && self.ai_enabled {
                return self.show_drawer();
            }
            if action == "voice" {
                let show = if self.launcher_surface.is_none() {
                    self.show_launcher()
                } else {
                    Task::none()
                };
                let start = self.update(Message::ToggleVoiceCapture);
                return Task::batch([show, start]);
            }
        }
        if self.launcher_surface.is_some() {
            self.hide_launcher()
        } else {
            self.installed_apps = discover_desktop_apps();
            self.show_launcher()
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![window::close_requests().map(Message::WindowCloseRequested)];
        if self.uxp_joining
            || self.uxp_pairing_active
            || !self.uxp_pending_enrols.is_empty()
            || !self.uxp_pending_quick_starts.is_empty()
        {
            let interval_ms = if self.uxp_joining
                || !self.uxp_pending_enrols.is_empty()
                || !self.uxp_pending_quick_starts.is_empty()
            {
                400
            } else {
                800
            };
            subs.push(
                cosmic::iced::time::every(Duration::from_millis(interval_ms))
                    .map(|_| Message::UxpPollPairing),
            );
        }
        if self.voice_recorder.is_some() {
            subs.push(
                cosmic::iced::time::every(Duration::from_millis(180))
                    .map(|_| Message::VoiceWaveformTick),
            );
        }
        if self.launcher_surface.is_some() || self.drawer_surface.is_some() {
            subs.push(event::listen_with(|ev, _status, win_id| match ev {
                Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => match key {
                    Key::Named(Named::ArrowDown) => Some(Message::SelectNext),
                    Key::Named(Named::ArrowUp) => Some(Message::SelectPrev),
                    Key::Named(Named::Escape) => Some(Message::EscapePressed),
                    Key::Named(Named::Enter) if modifiers.shift() => Some(Message::ForceAskAi),
                    Key::Character(ref c) if c.as_str() == " " && modifiers.control() => {
                        Some(Message::ToggleVoiceCapture)
                    }
                    Key::Named(Named::F4) => Some(Message::ToggleVoiceCapture),
                    _ => None,
                },
                Event::Window(window::Event::Focused) => Some(Message::SurfaceFocused(win_id)),
                Event::Window(window::Event::Unfocused) => Some(Message::SurfaceUnfocused(win_id)),
                _ => None,
            }));
        }
        if !self.first_boot {
            subs.push(
                cosmic::iced::time::every(Duration::from_secs(2))
                    .map(|_| Message::ReloadConfigTick),
            );
        }
        Subscription::batch(subs)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ReloadConfigTick => {
                return self.reload_agent_config_if_changed();
            }
            Message::OpenSettings => {
                self.page = SettingsPage::Uxp;
                let hide = self.hide_launcher();
                let open = self.open_settings_window();
                return Task::batch([hide, open]);
            }
            Message::CloseSettings => {
                let close = self.close_settings_window();
                if self.uxp_pairing_active {
                    self.uxp_pairing_active = false;
                    self.uxp_pairing_candidates.clear();
                    return Task::batch([close, stop_pairing_task()]);
                }
                return close;
            }
            Message::WindowCloseRequested(id) => {
                if Some(id) == self.settings_window {
                    if self.first_boot {
                        return Task::none();
                    }
                    return self.close_settings_window();
                }
                if Some(id) == self.launcher_surface {
                    return self.hide_launcher();
                }
                if Some(id) == self.drawer_surface {
                    return self.hide_drawer();
                }
            }
            Message::SurfaceFocused(id) => {
                if Some(id) == self.launcher_surface {
                    return text_input::focus(self.query_input_id.clone());
                }
                if Some(id) == self.drawer_surface {
                    return text_input::focus(self.chat_input_id.clone());
                }
            }
            Message::SurfaceUnfocused(id) => {
                if Some(id) == self.launcher_surface {
                    return self.hide_launcher();
                }
            }
            Message::ToggleAiEnabled(v) => {
                self.ai_enabled = v;
            }
            Message::SettingsNext => self.page = SettingsPage::Ai,
            Message::SettingsBack => self.page = SettingsPage::Uxp,
            Message::UxpDeviceNameChanged(n) => self.uxp_device_name = n,
            Message::UxpModeSelected(m) => {
                self.uxp_mode = m;
                if !self.uxp_joining {
                    self.uxp_join_code = None;
                    self.uxp_status.clear();
                }
                if m == UxpSetupMode::Join {
                    self.uxp_pairing_candidates.clear();
                    self.uxp_status = "Opening Pairing Mode…".into();
                    return start_pairing_task(&self.uxp_device_name);
                } else if self.uxp_pairing_active {
                    self.uxp_pairing_active = false;
                    self.uxp_pairing_candidates.clear();
                    return stop_pairing_task();
                }
            }
            Message::UxpInviteChanged(i) => self.uxp_invite = i,
            Message::UxpTogglePairingMode => {
                if self.uxp_pairing_active {
                    self.uxp_pairing_active = false;
                    self.uxp_pairing_candidates.clear();
                    self.uxp_status = "Pairing Mode closed.".into();
                    return stop_pairing_task();
                } else {
                    self.uxp_status = "Opening Pairing Mode…".into();
                    return start_pairing_task(&self.uxp_device_name);
                }
            }
            Message::UxpPairingUpdated(res) => match res {
                Ok(status) => {
                    self.uxp_pairing_active = status.active;
                    self.uxp_pairing_candidates = status.candidates;
                    if let Some(snap) = pairing_snapshot_via_socket(&default_agent_socket()) {
                        self.uxp_local_can_invite = snap.can_invite;
                        self.uxp_pairing_baseline_peers =
                            snap.peers.into_iter().map(|(id, _)| id).collect();
                        self.uxp_pending_enrols = snap.pending_enrols;
                        self.uxp_pending_quick_starts = snap.pending_quick_starts;
                    }
                    if status.active && !self.uxp_joining {
                        self.uxp_status =
                            "Pairing Mode open — select a device on either screen when it appears."
                                .into();
                    }
                }
                Err(err) => {
                    self.uxp_pairing_active = false;
                    self.uxp_pairing_candidates.clear();
                    self.uxp_pending_enrols.clear();
                    self.uxp_pending_quick_starts.clear();
                    self.uxp_status = if is_socket_unavailable(&err) {
                        "UXP service isn't reachable yet — you can paste an invite link below.".into()
                    } else {
                        format!("✗ Could not open Pairing Mode: {err}")
                    };
                }
            },
            Message::UxpToggleManualInvite => {
                self.uxp_show_manual_invite = !self.uxp_show_manual_invite;
            }
            Message::UxpPairCandidate(device_id) => {
                if self.uxp_joining {
                    return Task::none();
                }
                let ble_cand = self
                    .uxp_pairing_candidates
                    .iter()
                    .find(|c| c.device_id == device_id && c.medium == "ble" && c.invite_uri.is_none())
                    .cloned();
                self.uxp_joining = true;
                self.uxp_join_code = None;
                if let Some(cand) = ble_cand {
                    self.uxp_status =
                        "Connecting via Bluetooth — compare the 6-digit code on both screens…"
                            .into();
                    let joiner_name = self.uxp_device_name.trim().to_string();
                    return spawn_ble_quickstart_pair_task(cand, joiner_name);
                }
                self.uxp_status =
                    "Connecting to selected device — compare the 6-digit code on both screens…"
                        .into();
                return spawn_join_rpc_task(move || {
                    pair_peer_via_socket(&default_agent_socket(), &device_id)
                });
            }
            Message::UxpCreateIdentity => {
                let name = self.uxp_device_name.trim();
                if name.is_empty() {
                    self.uxp_status = "Give this device a name first.".into();
                    return Task::none();
                }
                let path = UxpIdentity::default_path();
                let created = match self.uxp_mode {
                    UxpSetupMode::Standalone => {
                        if let Ok(mut summary) = agent_status_via_socket(&default_agent_socket()) {
                            if summary.device_name.trim().is_empty() {
                                summary.device_name = name.to_string();
                            }
                            let fabric_id = summary.fabric_id.clone();
                            UxpIdentity::from_agent_summary(
                                &summary,
                                FabricMembership::Standalone {
                                    fabric_id,
                                    root_public_key: String::new(),
                                },
                            )
                        } else {
                            UxpIdentity::create_standalone(name, &path)
                        }
                    }
                    UxpSetupMode::Join => EnrolInvite::parse(&self.uxp_invite)
                        .and_then(|inv| UxpIdentity::create_joining(name, &inv)),
                };
                match created.and_then(|id| id.save_to(&path).map(|()| id)) {
                    Ok(id) => {
                        if self.uxp_mode == UxpSetupMode::Join {
                            self.uxp_identity = Some(id);
                            self.uxp_joining = true;
                            self.uxp_join_code = None;
                            self.uxp_status = "Connecting to fabric admin…".into();
                            let invite_uri = self.uxp_invite.trim().to_string();
                            return spawn_join_rpc_task(move || {
                                join_via_agent_socket(&default_agent_socket(), &invite_uri)
                            });
                        }
                        self.uxp_status = identity_summary(&id);
                        self.uxp_identity = Some(id);
                    }
                    Err(e) => self.uxp_status = format!("✗ {e}"),
                }
            }
            Message::UxpBleScanFinished => {
                self.uxp_ble_scan_inflight = false;
                if self.uxp_pairing_active
                    && let Some(status) = pairing_status_via_socket(&default_agent_socket())
                {
                    self.uxp_pairing_active = status.active;
                    self.uxp_pairing_candidates = status.candidates;
                }
            }
            Message::UxpConfirmJoinCode(same) => {
                let sock = default_agent_socket();
                let Some(code) = self.uxp_join_code.as_mut() else {
                    return Task::none();
                };
                if !same {
                    // The join task then finds its session gone and finishes with an error.
                    quick_start_cancel_via_socket(&sock);
                    self.uxp_join_code = None;
                    self.uxp_status = "Stopping: the codes are different…".into();
                } else {
                    match quick_start_confirm_via_socket(&sock, &code.sas) {
                        Ok(()) => {
                            code.needs_confirmation = false;
                            self.uxp_status = "Waiting for approval on your other device…".into();
                        }
                        Err(e) => self.uxp_status = format!("✗ {e}"),
                    }
                }
            }
            Message::UxpDecidePendingEnrol(id, approve) => {
                self.uxp_pending_enrols.retain(|e| e.id != id);
                self.uxp_status = if approve {
                    "Approving device…".into()
                } else {
                    "Declined pairing request.".into()
                };
                return cosmic::task::future(async move {
                    let res = tokio::task::spawn_blocking(move || {
                        decide_enrol_via_socket(&default_agent_socket(), &id, approve)
                            .map(|()| {
                                if approve {
                                    "✓ Device approved — completing pairing…".to_string()
                                } else {
                                    "Pairing request declined.".to_string()
                                }
                            })
                            .map_err(|e| e.to_string())
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                    cosmic::Action::App(Message::UxpHostDecisionDone(res))
                });
            }
            Message::UxpDecideQuickStartHost(session_id, approve) => {
                self.uxp_pending_quick_starts
                    .retain(|q| q.session_id != session_id);
                self.uxp_status = if approve {
                    "Approving Bluetooth Quick-Start & sharing invite…".into()
                } else {
                    "Declined Bluetooth Quick-Start.".into()
                };
                return cosmic::task::future(async move {
                    let res = tokio::task::spawn_blocking(move || {
                        let (ssid, psk) = if approve {
                            read_active_wifi_credentials_for_quickstart()
                        } else {
                            (None, None)
                        };
                        let (user, full) = if approve {
                            detect_local_user_profile()
                        } else {
                            (None, None)
                        };
                        quick_start_host_decide_via_socket(
                            &default_agent_socket(),
                            &session_id,
                            approve,
                            ssid,
                            psk,
                            user,
                            full,
                        )
                        .map(|()| {
                            if approve {
                                "✓ Bluetooth code approved — waiting for peer to connect over Wi-Fi…"
                                    .to_string()
                            } else {
                                "Bluetooth pairing declined.".to_string()
                            }
                        })
                        .map_err(|e| e.to_string())
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                    cosmic::Action::App(Message::UxpHostDecisionDone(res))
                });
            }
            Message::UxpHostDecisionDone(res) => match res {
                Ok(msg) => self.uxp_status = msg,
                Err(err) => self.uxp_status = format!("✗ {err}"),
            },
            Message::UxpPollPairing => {
                return cosmic::task::future(async move {
                    let snap = tokio::task::spawn_blocking(|| {
                        pairing_snapshot_via_socket(&default_agent_socket())
                    })
                    .await
                    .ok()
                    .flatten();
                    cosmic::Action::App(Message::UxpPollSnapshot(snap))
                });
            }
            Message::UxpPollSnapshot(snap_opt) => {
                let Some(snap) = snap_opt else {
                    return Task::none();
                };
                self.uxp_local_can_invite = snap.can_invite;
                self.uxp_pending_enrols = snap.pending_enrols;
                self.uxp_pending_quick_starts = snap.pending_quick_starts;

                let was_pairing_active = self.uxp_pairing_active;
                if let Some(status) = snap.pairing {
                    self.uxp_pairing_active = status.active;
                    if status.active {
                        self.uxp_pairing_candidates = status.candidates;
                    } else {
                        self.uxp_pairing_candidates.clear();
                    }
                }

                // If a peer just enrolled onto this MinOS device while we hosted Pairing Mode,
                // complete the UI flow identically to an outbound join!
                if (was_pairing_active || self.uxp_pairing_active) && !self.uxp_joining {
                    if let Some((new_id, new_alias)) = snap
                        .peers
                        .iter()
                        .find(|(id, _)| !self.uxp_pairing_baseline_peers.contains(id))
                        .cloned()
                    {
                        self.uxp_pairing_baseline_peers.push(new_id.clone());
                        let summary = AgentStatusSummary {
                            device_name: snap.device_name.clone(),
                            device_id: snap.device_id.clone(),
                            fabric_id: snap.fabric_id.clone(),
                            algorithm: "ml-dsa-65".into(),
                        };
                        let stop_task = stop_pairing_task();
                        let finish_task = self.update(Message::UxpJoinFinished(Ok((
                            new_alias,
                            new_id,
                            snap.fabric_id,
                            Some(summary),
                        ))));
                        return Task::batch([stop_task, finish_task]);
                    }
                }

                if self.uxp_joining {
                    if let Some(code) = snap.active_join {
                        self.uxp_status = if code.needs_confirmation {
                            "Compare the codes, then confirm on both devices.".into()
                        } else {
                            "Waiting for approval on your other device…".into()
                        };
                        self.uxp_join_code = Some(code);
                    }
                    return Task::none();
                }

                // Handle an incoming reverse BLE nudge from a host that clicked "Pair" on us!
                if self.uxp_pairing_active
                    && let Some(nudge) = snap.ble_nudge
                {
                    let sock = default_agent_socket();
                    let host_id = nudge.host_device_id;
                    let host_name = if nudge.host_device_name.is_empty() {
                        "your other device".to_string()
                    } else {
                        nudge.host_device_name
                    };
                    clear_ble_nudge_via_socket(&sock, &host_id);
                    self.uxp_joining = true;
                    self.uxp_join_code = None;
                    self.uxp_status = format!(
                        "Connecting to {host_name} via Bluetooth — compare the 6-digit code…"
                    );
                    let joiner_name = self.uxp_device_name.trim().to_string();
                    return spawn_ble_quickstart_join_task(host_id, joiner_name);
                }

                if self.uxp_pairing_active && !self.uxp_joining && !self.uxp_ble_scan_inflight {
                    let due = self
                        .uxp_last_ble_scan
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(3500));
                    if due {
                        let sock = default_agent_socket();
                        self.uxp_ble_scan_inflight = true;
                        self.uxp_last_ble_scan = Some(Instant::now());
                        return cosmic::task::future(async move {
                            let _ = scan_ble_quickstart_candidates(&sock).await;
                            cosmic::Action::App(Message::UxpBleScanFinished)
                        });
                    }
                }
            }
            Message::UxpJoinFinished(res) => {
                self.uxp_joining = false;
                self.uxp_join_code = None;
                match res {
                    Ok((peer, peer_id, fabric_id, agent_summary)) => {
                        self.uxp_pairing_active = false;
                        self.uxp_pairing_candidates.clear();
                        let name = if self.uxp_device_name.trim().is_empty() {
                            UxpIdentity::default_device_name()
                        } else {
                            self.uxp_device_name.trim().to_string()
                        };
                        let created = if let Some(summary) = agent_summary {
                            let eff_name = if summary.device_name.trim().is_empty() {
                                name
                            } else {
                                summary.device_name
                            };
                            let eff_fabric = if summary.fabric_id.trim().is_empty() {
                                fabric_id
                            } else {
                                summary.fabric_id
                            };
                            UxpIdentity::create_enrolled_with_device_id(
                                &eff_name,
                                &summary.device_id,
                                &eff_fabric,
                                &peer,
                                &peer_id,
                            )
                        } else if let Some(existing) = self
                            .uxp_identity
                            .as_ref()
                            .filter(|id| !id.device_id.trim().is_empty())
                        {
                            UxpIdentity::create_enrolled_with_device_id(
                                &name,
                                &existing.device_id,
                                &fabric_id,
                                &peer,
                                &peer_id,
                            )
                        } else {
                            UxpIdentity::create_enrolled(&name, &fabric_id, &peer, &peer_id)
                        };
                        if let Ok(id) = created {
                            let _ = id.save_to(&UxpIdentity::default_path());
                            self.uxp_identity = Some(id);
                        }
                        if self.first_boot {
                            self.fb_paired_peer = Some(peer.clone());
                            self.uxp_status = format!(
                                "✓ Connected to {peer} — mirroring your account info…"
                            );
                            return mirror_firstboot_profile_task(peer);
                        }
                        self.uxp_status = format!(
                            "✓ Connected to {peer} — clipboard sync & UXP OS updates active. Escrowing hardware vault…"
                        );
                        spawn_publish_local_profile(
                            self.ai_enabled,
                            self.provider,
                            self.model_name.clone(),
                            self.auto_intent,
                            self.confirm_comms,
                            self.voice_offload,
                        );
                        return trigger_hardware_vault_escrow_task();
                    }
                    Err(err) => {
                        if is_socket_unavailable(&err) && self.uxp_identity.is_some() {
                            self.uxp_status = "✓ Identity saved locally (UXP service not reachable yet — you can retry or finish pairing from the UXP applet).".into();
                        } else {
                            self.uxp_status = format!("✗ Could not join fabric: {err}");
                        }
                    }
                }
            }
            Message::HardwareVaultEscrowed(updated_summary) => {
                if let Some(summary) = updated_summary {
                    self.hardware_trust_summary = Some(summary);
                    if self.uxp_status.contains("Escrowing hardware vault") {
                        self.uxp_status = self.uxp_status.replace(
                            "Escrowing hardware vault…",
                            "Hardware vault escrowed to your UXP fabric.",
                        );
                    }
                }
            }
            Message::FbSelectPath(step) => {
                self.fb_status.clear();
                self.fb_step = step;
                match step {
                    FirstBootStep::AddDevicePair => {
                        self.uxp_mode = UxpSetupMode::Join;
                        self.uxp_pairing_candidates.clear();
                        self.uxp_join_code = None;
                        self.uxp_status = "Opening Pairing Mode…".into();
                        return Task::batch([
                            refresh_firstboot_network_task(false),
                            start_pairing_task(&self.uxp_device_name),
                        ]);
                    }
                    FirstBootStep::ChoosePath | FirstBootStep::CreateNewAccount => {
                        if self.uxp_pairing_active {
                            self.uxp_pairing_active = false;
                            self.uxp_pairing_candidates.clear();
                            return stop_pairing_task();
                        }
                    }
                    FirstBootStep::AddDeviceAccount => {}
                }
            }
            Message::FbProfileMirrored(profile) => {
                if let Some(peer) = profile.source_peer.clone() {
                    self.fb_paired_peer = Some(peer);
                }
                if let Some(real) = profile.real_name.clone() {
                    self.fb_real_name = real;
                }
                if let Some(user) = profile.username.clone() {
                    self.fb_username = user;
                    self.fb_username_touched = true;
                }
                self.fb_mirrored_authoritative =
                    profile.authoritative_user && !self.fb_username.trim().is_empty();
                self.fb_edit_mirrored = !self.fb_mirrored_authoritative;

                // Mirror non-secret AI preferences if present on the fabric.
                let mut has_ai_prefs = false;
                if let Some(en) = profile.ai_enabled {
                    self.ai_enabled = en;
                    has_ai_prefs = true;
                }
                if let Some(ref prov_str) = profile.ai_provider
                    && let Ok(p) = serde_json::from_value::<ProviderKind>(
                        serde_json::Value::String(prov_str.clone()),
                    )
                {
                    self.provider = p;
                    self.model_name = p.default_model().into();
                    has_ai_prefs = true;
                }
                if let Some(ref m) = profile.ai_model
                    && !m.trim().is_empty()
                {
                    self.model_name = m.trim().to_string();
                    has_ai_prefs = true;
                }
                if let Some(ai) = profile.auto_intent {
                    self.auto_intent = ai;
                    has_ai_prefs = true;
                }
                if let Some(cc) = profile.confirm_comms {
                    self.confirm_comms = cc;
                    has_ai_prefs = true;
                }
                if let Some(vo) = profile.voice_offload {
                    self.voice_offload = vo;
                    has_ai_prefs = true;
                }
                if has_ai_prefs {
                    let mut cfg = AgentConfig::default_for(self.provider, String::new());
                    cfg.ai_enabled = self.ai_enabled;
                    if !self.model_name.trim().is_empty() {
                        cfg.model = self.model_name.trim().into();
                    }
                    cfg.intent_mode = if self.auto_intent {
                        IntentMode::Automatic
                    } else {
                        IntentMode::ExplicitOnly
                    };
                    cfg.always_confirm_comms = self.confirm_comms;
                    cfg.voice_auto_offload = self.voice_offload;
                    let _ = cfg.save_to(&AgentConfig::default_path());
                }

                self.fb_status.clear();
                self.fb_step = FirstBootStep::AddDeviceAccount;
            }
            Message::FbToggleEditMirrored => {
                self.fb_edit_mirrored = !self.fb_edit_mirrored;
            }
            Message::FbNetworkUpdated(summary, wifi_res) => {
                self.fb_wifi_scanning = false;
                self.fb_net_summary = summary;
                match wifi_res {
                    Some(Ok(nets)) => {
                        self.fb_wifi_networks = nets;
                        self.fb_wifi_status.clear();
                    }
                    Some(Err(e)) => {
                        self.fb_wifi_status = e;
                    }
                    None => {}
                }
            }
            Message::FbWifiToggle => {
                self.fb_wifi_open = !self.fb_wifi_open;
                if self.fb_wifi_open && self.fb_wifi_networks.is_empty() {
                    self.fb_wifi_scanning = true;
                    self.fb_wifi_status = "Scanning nearby Wi-Fi networks…".into();
                    return refresh_firstboot_network_task(true);
                }
            }
            Message::FbWifiScan => {
                if !self.fb_wifi_scanning {
                    self.fb_wifi_scanning = true;
                    self.fb_wifi_status = "Scanning nearby Wi-Fi networks…".into();
                    return refresh_firstboot_network_task(true);
                }
            }
            Message::FbWifiSelectSsid(ssid) => {
                let is_open = self
                    .fb_wifi_networks
                    .iter()
                    .find(|n| n.ssid == ssid)
                    .is_some_and(|n| !n.secured);
                self.fb_wifi_selected_ssid = Some(ssid.clone());
                self.fb_wifi_password.clear();
                self.fb_wifi_status.clear();
                if is_open && !self.fb_wifi_connecting {
                    self.fb_wifi_connecting = true;
                    self.fb_wifi_status = format!("Connecting to {ssid}…");
                    return connect_firstboot_wifi_task(ssid, String::new());
                }
                self.fb_osk_field = FbOskField::WifiPassword;
            }
            Message::FbWifiPasswordChanged(pw) => {
                self.fb_osk_field = FbOskField::WifiPassword;
                self.fb_wifi_password = pw;
            }
            Message::FbWifiConnect => {
                if self.fb_wifi_connecting {
                    return Task::none();
                }
                let Some(ssid) = self.fb_wifi_selected_ssid.clone() else {
                    self.fb_wifi_status = "Select a Wi-Fi network first.".into();
                    return Task::none();
                };
                let pw = self.fb_wifi_password.clone();
                self.fb_wifi_connecting = true;
                self.fb_wifi_status = format!("Connecting to {ssid}…");
                return connect_firstboot_wifi_task(ssid, pw);
            }
            Message::FbWifiConnected(res) => {
                self.fb_wifi_connecting = false;
                match res {
                    Ok(msg) => {
                        self.fb_wifi_status = format!("✓ {msg}");
                        self.fb_wifi_password.clear();
                        self.fb_wifi_open = false;
                        self.uxp_status = "Connected to Wi-Fi — refreshing Pairing Mode…".into();
                        return Task::batch([
                            refresh_firstboot_network_task(false),
                            start_pairing_task(&self.uxp_device_name),
                        ]);
                    }
                    Err(e) => {
                        self.fb_wifi_status = format!("✗ {e}");
                    }
                }
            }
            Message::FbRealNameChanged(v) => {
                if !self.fb_username_touched {
                    let derived: String = v
                        .trim()
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                        .map(|c| c.to_ascii_lowercase())
                        .take(24)
                        .collect();
                    if !derived.is_empty()
                        && derived
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
                    {
                        self.fb_username = derived;
                    }
                }
                self.fb_real_name = v;
            }
            Message::FbUsernameChanged(v) => {
                self.fb_username_touched = true;
                self.fb_username = v;
            }
            Message::FbToggleOsk => {
                self.fb_osk_visible = !self.fb_osk_visible;
                self.sync_firstboot_osk_field();
            }
            Message::FbOskSelectField(field) => {
                self.fb_osk_field = field;
            }
            Message::FbOskToggleShift => {
                self.fb_osk_layer = match self.fb_osk_layer {
                    FbOskLayer::Lower => FbOskLayer::Upper,
                    FbOskLayer::Upper | FbOskLayer::Symbols => FbOskLayer::Lower,
                };
            }
            Message::FbOskToggleSymbols => {
                self.fb_osk_layer = match self.fb_osk_layer {
                    FbOskLayer::Symbols => FbOskLayer::Lower,
                    FbOskLayer::Lower | FbOskLayer::Upper => FbOskLayer::Symbols,
                };
            }
            Message::FbOskKey(ch) => {
                self.sync_firstboot_osk_field();
                self.apply_osk_text(&ch);
                if self.fb_osk_layer == FbOskLayer::Upper {
                    self.fb_osk_layer = FbOskLayer::Lower;
                }
            }
            Message::FbOskBackspace => {
                self.sync_firstboot_osk_field();
                self.apply_osk_backspace();
            }
            Message::FbOskNextField => {
                let fields = self.active_firstboot_osk_fields();
                if let Some(pos) = fields.iter().position(|f| *f == self.fb_osk_field) {
                    if pos + 1 < fields.len() {
                        self.fb_osk_field = fields[pos + 1];
                    } else if self.fb_osk_field == FbOskField::WifiPassword {
                        return self.update(Message::FbWifiConnect);
                    } else if self.fb_osk_field == FbOskField::PasswordConfirm {
                        return self.update(Message::FbCreateAccount);
                    } else {
                        self.fb_osk_field = fields[0];
                    }
                } else if let Some(&first) = fields.first() {
                    self.fb_osk_field = first;
                }
            }
            Message::FbPasswordChanged(v) => {
                self.fb_osk_field = FbOskField::Password;
                self.fb_password = v;
            }
            Message::FbPasswordConfirmChanged(v) => {
                self.fb_osk_field = FbOskField::PasswordConfirm;
                self.fb_password_confirm = v;
            }
            Message::FbCreateAccount => {
                if self.fb_creating {
                    return Task::none();
                }
                let username = self.fb_username.trim().to_string();
                let real_name = self.fb_real_name.trim().to_string();
                let password = self.fb_password.clone();
                let adopt_pairing = self.fb_step == FirstBootStep::AddDeviceAccount
                    && self.fb_paired_peer.is_some();
                if username.is_empty() {
                    self.fb_status = "Please choose a username (e.g. carlo).".into();
                    self.fb_edit_mirrored = true;
                    return Task::none();
                }
                if password.chars().count() < 4 {
                    self.fb_status = "Password must be at least 4 characters.".into();
                    return Task::none();
                }
                if password != self.fb_password_confirm {
                    self.fb_status = "Passwords do not match.".into();
                    return Task::none();
                }
                self.fb_creating = true;
                self.fb_status = if adopt_pairing {
                    "Creating encrypted LUKS2 home & escrowing hardware recovery vault to UXP…".into()
                } else {
                    "Creating encrypted LUKS2 home container (systemd-homed)…".into()
                };
                let profile_to_publish = if adopt_pairing {
                    Some(MirroredFabricProfile {
                        username: Some(username.clone()),
                        real_name: Some(if real_name.is_empty() {
                            username.clone()
                        } else {
                            real_name.clone()
                        }),
                        source_peer: None,
                        authoritative_user: true,
                        ai_enabled: Some(self.ai_enabled),
                        ai_provider: serde_json::to_value(self.provider)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_string)),
                        ai_model: Some(self.model_name.clone()),
                        auto_intent: Some(self.auto_intent),
                        confirm_comms: Some(self.confirm_comms),
                        voice_offload: Some(self.voice_offload),
                    })
                } else {
                    None
                };
                return cosmic::task::future(async move {
                    let res = tokio::task::spawn_blocking(move || {
                        if let Some(ref prof) = profile_to_publish {
                            let _ = publish_profile_via_socket(&default_agent_socket(), prof);
                        }
                        request_firstboot_account_creation(
                            &username,
                            &real_name,
                            &password,
                            adopt_pairing,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                    cosmic::Action::App(Message::FbAccountCreated(res))
                });
            }
            Message::FbAccountCreated(res) => {
                self.fb_creating = false;
                match res {
                    Ok(()) => {
                        self.fb_status = "✓ Encrypted account ready — launching sign-in…".into();
                        std::process::exit(0);
                    }
                    Err(e) => {
                        self.fb_status = format!("✗ {e}");
                    }
                }
            }
            Message::SelectProvider(p) => {
                self.provider = p;
                self.model_name = p.default_model().into();
                self.test_status.clear();
            }
            Message::ApiKeyChanged(k) => self.api_key = k,
            Message::ModelChanged(m) => self.model_name = m,
            Message::ToggleAutoIntent(v) => self.auto_intent = v,
            Message::ToggleConfirmComms(v) => self.confirm_comms = v,
            Message::ToggleVoiceOffload(v) => self.voice_offload = v,
            Message::TestConnection => {
                if self.api_key.trim().is_empty() {
                    self.test_status = "Please enter an API key first.".into();
                    return Task::none();
                }
                self.test_status = format!("Testing {}…", self.provider.display_name());
                let mut cfg = AgentConfig::default_for(self.provider, self.api_key.trim().into());
                if !self.model_name.trim().is_empty() {
                    cfg.model = self.model_name.trim().into();
                }
                return cosmic::task::future(async move {
                    let client = LlmClient::new(cfg);
                    let msg = match client.test_connection().await {
                        Ok(ms) => format!("✓ Connected in {ms} ms"),
                        Err(e) => format!("✗ {e}"),
                    };
                    cosmic::Action::App(Message::TestConnectionResult(msg))
                });
            }
            Message::TestConnectionResult(msg) => self.test_status = msg,
            Message::SaveSettings => {
                if self.ai_enabled && self.uxp_identity.is_none() {
                    self.page = SettingsPage::Uxp;
                    self.uxp_status =
                        "Set up this device's fabric identity first (start a new fabric or join an existing one).".into();
                    return Task::none();
                }
                let mut cfg = AgentConfig::default_for(self.provider, self.api_key.trim().into());
                cfg.ai_enabled = self.ai_enabled;
                if !self.model_name.trim().is_empty() {
                    cfg.model = self.model_name.trim().into();
                }
                cfg.intent_mode = if self.auto_intent {
                    IntentMode::Automatic
                } else {
                    IntentMode::ExplicitOnly
                };
                cfg.always_confirm_comms = self.confirm_comms;
                cfg.voice_auto_offload = self.voice_offload;
                let _ = cfg.save_to(&AgentConfig::default_path());
                spawn_publish_local_profile(
                    self.ai_enabled,
                    self.provider,
                    self.model_name.clone(),
                    self.auto_intent,
                    self.confirm_comms,
                    self.voice_offload,
                );

                let mut tasks = vec![self.close_settings_window()];
                if self.ai_enabled {
                    if self.drawer_surface.is_none() {
                        tasks.push(self.show_edge_tab());
                    }
                    tasks.push(self.show_launcher());
                    if let Some(q) = self.pending_query.take() {
                        self.query = q;
                        tasks.push(self.update(Message::SubmitQuery));
                    }
                } else {
                    self.pending_query = None;
                    self.inline_status.clear();
                    self.pending_consent = None;
                    tasks.push(self.hide_drawer_without_tab());
                    tasks.push(self.hide_edge_tab());
                }
                return Task::batch(tasks);
            }
            Message::QueryChanged(q) => {
                self.query = q.clone();
                self.selected_index = 0;
                self.search_seq = self.search_seq.wrapping_add(1);
                let seq = self.search_seq;

                let trimmed = q.trim();
                if trimmed.is_empty() {
                    self.pop_results.clear();
                    return Task::none();
                }

                if self.ai_enabled {
                    if let Some(intent) = self.classify_current_query() {
                        if should_suppress_pop_results(&q, &intent) {
                            self.pop_results.clear();
                            return Task::none();
                        }
                    }
                }

                if let Some(bridge) = self.pop_bridge.clone() {
                    let mut rx = bridge.subscribe_results();
                    let _ = rx.borrow_and_update();
                    if bridge.search(&q).is_ok() {
                        return cosmic::task::future(async move {
                            let items = tokio::time::timeout(
                                Duration::from_millis(250),
                                rx.changed(),
                            )
                            .await
                            .ok()
                            .and_then(|r| r.ok())
                            .map(|()| rx.borrow().clone())
                            .unwrap_or_default();
                            cosmic::Action::App(Message::PopResults(seq, items))
                        });
                    }
                } else {
                    self.pop_results = match_installed_apps(&self.installed_apps, &q);
                }
            }
            Message::PopResults(seq, items) => {
                if seq == self.search_seq {
                    let suppress = self.ai_enabled
                        && self
                            .classify_current_query()
                            .is_some_and(|i| should_suppress_pop_results(&self.query, &i));
                    if suppress {
                        self.pop_results.clear();
                    } else {
                        self.pop_results = items.into_iter().take(6).collect();
                    }
                    let count = self.build_unified_rows().len();
                    if count == 0 || self.selected_index >= count {
                        self.selected_index = 0;
                    }
                }
            }
            Message::PopAction(outcome) => match outcome {
                Some(PopActionOutcome::Filled(text)) => {
                    return self.update(Message::QueryChanged(text));
                }
                Some(PopActionOutcome::Launched(_))
                | Some(PopActionOutcome::Closed)
                | None => return self.hide_launcher(),
            },
            Message::SelectNext => {
                if self.launcher_surface.is_some() {
                    let count = self.build_unified_rows().len();
                    if count > 0 {
                        self.selected_index = (self.selected_index + 1) % count;
                    }
                }
            }
            Message::SelectPrev => {
                if self.launcher_surface.is_some() {
                    let count = self.build_unified_rows().len();
                    if count > 0 {
                        self.selected_index = if self.selected_index == 0 {
                            count - 1
                        } else {
                            self.selected_index - 1
                        };
                    }
                }
            }
            Message::EscapePressed => {
                if let Some(rec) = self.voice_recorder.take() {
                    rec.cancel();
                    self.inline_status.clear();
                    return Task::none();
                }
                if self.launcher_surface.is_some() {
                    if self.pending_consent.is_some() {
                        return self.update(Message::CancelConsent);
                    }
                    return self.hide_launcher();
                }
                if self.drawer_surface.is_some() && self.show_history {
                    self.show_history = false;
                }
            }
            Message::FillSample(s) => {
                let t = self.update(Message::QueryChanged(s));
                return Task::batch([t, text_input::focus(self.query_input_id.clone())]);
            }
            Message::ForceAskAi => {
                if self.ai_enabled && self.launcher_surface.is_some() {
                    if let Some(intent) = self.classify_current_query() {
                        return self.route_intent_from_launcher(intent, true);
                    }
                }
            }
            Message::SubmitQuery => {
                if self.voice_recorder.is_some() {
                    return self.update(Message::ToggleVoiceCapture);
                }
                if self.working || self.voice_transcribing {
                    return Task::none();
                }
                return self.activate_unified_row(self.selected_index);
            }
            Message::ActivateRow(idx) => {
                return self.activate_unified_row(idx);
            }
            Message::IntentOutcome(target, intent, outcome) => {
                self.working = false;
                let speak_voice = self.last_input_was_voice;
                self.last_input_was_voice = false;
                let mut spoken_text: Option<String> = None;
                match outcome {
                    Ok(AgentOutcome::Answered(a)) => {
                        self.pending_consent = None;
                        if speak_voice {
                            spoken_text = Some(a.clone());
                        }
                        match target {
                            DispatchTarget::InlineLauncher => {
                                self.inline_status = a;
                            }
                            DispatchTarget::ChatDrawer => {
                                let badge = intent
                                    .suggested_tool
                                    .as_deref()
                                    .map(|t| format!("{t} (@{})", intent.target_peer));
                                self.chat_store.push_entry(ChatRole::Assistant, a, badge);
                                let _ = self.chat_store.save_to(&ChatStore::default_path());
                            }
                        }
                    }
                    Ok(AgentOutcome::ExecutedTool { tool, peer, result }) => {
                        self.pending_consent = None;
                        if speak_voice {
                            spoken_text = Some(result.clone());
                        }
                        match target {
                            DispatchTarget::InlineLauncher => {
                                self.inline_status = format!("✓ {tool} (@{peer})\n{result}");
                            }
                            DispatchTarget::ChatDrawer => {
                                self.chat_store.push_entry(
                                    ChatRole::Assistant,
                                    result,
                                    Some(format!("✓ {tool} (@{peer})")),
                                );
                                let _ = self.chat_store.save_to(&ChatStore::default_path());
                            }
                        }
                    }
                    Ok(AgentOutcome::NeedsConsent {
                        tool,
                        peer,
                        reason,
                        requested_scope,
                        call,
                    }) => {
                        let preview = format_consent_args_preview(&call.arguments)
                            .map(|p| format!(" [{p}]"))
                            .unwrap_or_default();
                        let msg = format!(
                            "⚠ Confirm {tool} on @{peer} ({requested_scope}): {reason}{preview}"
                        );
                        if speak_voice {
                            spoken_text = Some(format!(
                                "Please confirm {} on {}. Say allow or cancel.",
                                tool, peer
                            ));
                        }
                        self.pending_consent = Some(PendingConsent {
                            intent,
                            call,
                            tool,
                            peer,
                            target,
                        });
                        match target {
                            DispatchTarget::InlineLauncher => self.inline_status = msg,
                            DispatchTarget::ChatDrawer => {
                                self.chat_store.push_entry(ChatRole::Assistant, msg, None);
                            }
                        }
                    }
                    Err(e) => {
                        self.pending_consent = None;
                        match target {
                            DispatchTarget::InlineLauncher => {
                                self.inline_status = format!("Error: {e}");
                            }
                            DispatchTarget::ChatDrawer => {
                                self.chat_store
                                    .push_entry(ChatRole::Error, format!("Error: {e}"), None);
                                let _ = self.chat_store.save_to(&ChatStore::default_path());
                            }
                        }
                    }
                }
                if let Some(to_speak) = spoken_text {
                    tokio::spawn(speak_reply_best_effort(to_speak));
                }
            }
            Message::ConfirmConsent => {
                if self.working {
                    return Task::none();
                }
                let Some(pending) = self.pending_consent.take() else {
                    return Task::none();
                };
                let Some(cfg) = AgentConfig::load_from(&AgentConfig::default_path())
                    .ok()
                    .flatten()
                else {
                    self.inline_status = "AI config missing — open Settings.".into();
                    return Task::none();
                };
                self.working = true;
                if pending.target == DispatchTarget::InlineLauncher {
                    self.inline_status =
                        format!("⚡ Running {} on @{}…", pending.tool, pending.peer);
                }
                let sock = control_socket_path();
                let target = pending.target;
                return cosmic::task::future(async move {
                    let res =
                        confirm_tool_call(&cfg, &pending.intent, &pending.call, &sock).await;
                    cosmic::Action::App(Message::IntentOutcome(target, pending.intent, res))
                });
            }
            Message::CancelConsent => {
                let target = self
                    .pending_consent
                    .take()
                    .map(|p| p.target)
                    .unwrap_or(DispatchTarget::InlineLauncher);
                match target {
                    DispatchTarget::InlineLauncher => self.inline_status = "Cancelled.".into(),
                    DispatchTarget::ChatDrawer => {
                        self.chat_store
                            .push_entry(ChatRole::Assistant, "Cancelled.", None);
                    }
                }
            }
            Message::ClearInline => {
                self.query.clear();
                self.pop_results.clear();
                self.selected_index = 0;
                self.inline_status.clear();
                self.pending_consent = None;
            }
            Message::ToggleVoiceCapture => {
                if self.voice_transcribing {
                    return Task::none();
                }
                if let Some(rec) = self.voice_recorder.take() {
                    match rec.stop() {
                        Ok(wav_path) => {
                            self.voice_transcribing = true;
                            let allow_remote_offload = self.pending_consent.is_none();
                            let route = if allow_remote_offload {
                                self.voice_route.clone()
                            } else {
                                VoiceRoute::Local
                            };
                            let agent_sock = default_agent_socket();
                            if matches!(route, VoiceRoute::Local) && !is_stt_model_cached() {
                                self.inline_status =
                                    "✦ Downloading compact speech model (~75 MB, first use only)…".into();
                            } else {
                                self.inline_status =
                                    format!("✦ Transcribing ({})…", route.label());
                            }
                            return cosmic::task::future(async move {
                                let res = transcribe_recorded_wav(
                                    &wav_path,
                                    &route,
                                    &agent_sock,
                                    allow_remote_offload,
                                )
                                .await;
                                cosmic::Action::App(Message::VoiceTranscribed(res))
                            });
                        }
                        Err(e) => {
                            self.inline_status = format!("Voice capture error: {e}");
                        }
                    }
                    return Task::none();
                }

                let uxp_root =
                    PathBuf::from(std::env::var("UXP_ROOT").unwrap_or_else(|_| "/uxp".into()));
                self.voice_route = if self.voice_offload && self.pending_consent.is_none() {
                    let peers = discover_voice_peers(&uxp_root);
                    select_voice_route(&peers, 50)
                } else {
                    VoiceRoute::Local
                };

                match VoiceRecorder::start() {
                    Ok(rec) => {
                        self.voice_waveform = rec.sample_waveform();
                        self.voice_recorder = Some(rec);
                    }
                    Err(e) => {
                        self.inline_status = e;
                    }
                }
            }
            Message::VoiceWaveformTick => {
                if let Some(ref rec) = self.voice_recorder {
                    self.voice_waveform = rec.sample_waveform();
                }
            }
            Message::VoiceTranscribed(res) => {
                self.voice_transcribing = false;
                match res {
                    Ok((transcript, notice)) => {
                        if let Some(notice) = notice {
                            notify_refusal(notice);
                        }
                        if self.pending_consent.is_some()
                            && let Some(reply) = parse_voice_consent(&transcript)
                        {
                            self.last_input_was_voice = true;
                            return match reply {
                                VoiceConsentReply::AllowOnce | VoiceConsentReply::AllowSession => {
                                    self.update(Message::ConfirmConsent)
                                }
                                VoiceConsentReply::Deny => self.update(Message::CancelConsent),
                            };
                        }
                        self.inline_status.clear();
                        self.last_input_was_voice = true;
                        let q_task = self.update(Message::QueryChanged(transcript));
                        let sub_task = if self.ai_enabled {
                            if let Some(intent) = self.classify_current_query() {
                                self.route_intent_from_launcher(intent, true)
                            } else {
                                self.activate_unified_row(0)
                            }
                        } else {
                            self.activate_unified_row(0)
                        };
                        return Task::batch([q_task, sub_task]);
                    }
                    Err(e) => {
                        self.inline_status = format!("Voice: {e}");
                    }
                }
            }
            // Right-Side Assistant Drawer
            Message::OpenDrawer => {
                if !self.ai_enabled {
                    return Task::none();
                }
                let hide = self.hide_launcher();
                let show = self.show_drawer();
                return Task::batch([hide, show]);
            }
            Message::HideDrawer => return self.hide_drawer(),
            Message::ToggleHistory => self.show_history = !self.show_history,
            Message::NewChat => {
                self.chat_store.start_new("New conversation");
                let _ = self.chat_store.save_to(&ChatStore::default_path());
                self.show_history = false;
                return text_input::focus(self.chat_input_id.clone());
            }
            Message::SelectChat(id) => {
                self.chat_store.select(&id);
                let _ = self.chat_store.save_to(&ChatStore::default_path());
                self.show_history = false;
            }
            Message::DeleteChat(id) => {
                self.chat_store.delete(&id);
                let _ = self.chat_store.save_to(&ChatStore::default_path());
            }
            Message::ChatInputChanged(s) => self.chat_input = s,
            Message::SubmitChat => {
                if !self.ai_enabled || self.working {
                    return Task::none();
                }
                let q = self.chat_input.trim().to_string();
                if q.is_empty() {
                    return Task::none();
                }
                self.chat_input.clear();
                let ctx = self.active_window.to_active_context();
                let Some(EnterAction::RunIntent(intent)) =
                    resolve_enter_action(&q, &[], &ctx, IntentMode::Automatic)
                else {
                    return Task::none();
                };
                return self.dispatch_to_chat_drawer(intent, false);
            }
            Message::HudActionsLoaded(actions) => {
                self.hud_actions = actions;
                let total = self.build_unified_rows().len();
                if total == 0 {
                    self.selected_index = 0;
                } else if self.selected_index >= total {
                    self.selected_index = 0;
                }
            }
            Message::HudActionDone(res) => match res {
                Ok(_) => {}
                Err(err) => {
                    self.inline_status = format!("HUD action failed: {err}");
                }
            },
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        text::body("").into()
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        if Some(id) == self.edge_tab_surface {
            return self.view_edge_tab();
        }
        if Some(id) == self.launcher_surface {
            return self.view_launcher_overlay();
        }
        if Some(id) == self.drawer_surface {
            return self.view_chat_drawer();
        }
        if Some(id) == self.settings_window {
            return self.view_settings_window();
        }
        text::body("").into()
    }
}

impl MinosApp {
    fn intent_mode(&self) -> IntentMode {
        if self.auto_intent {
            IntentMode::Automatic
        } else {
            IntentMode::ExplicitOnly
        }
    }

    fn classify_current_query(&self) -> Option<ParsedIntent> {
        let q = self.query.trim();
        if q.is_empty() {
            return None;
        }
        let ctx = self.active_window.to_active_context();
        match resolve_enter_action(q, &[], &ctx, IntentMode::Automatic) {
            Some(EnterAction::RunIntent(i)) => Some(i),
            _ => None,
        }
    }

    fn build_unified_rows(&self) -> Vec<UnifiedRow> {
        let trimmed = self.query.trim();
        let hud_matches = filter_hud_actions(&self.hud_actions, trimmed, 5);

        if !self.ai_enabled {
            let mut rows: Vec<UnifiedRow> = hud_matches
                .into_iter()
                .map(UnifiedRow::HudItem)
                .collect();
            for item in &self.pop_results {
                rows.push(UnifiedRow::PopItem(item.clone()));
            }
            return rows;
        }

        if trimmed.is_empty() {
            let mut rows: Vec<UnifiedRow> = hud_matches
                .into_iter()
                .take(4)
                .map(UnifiedRow::HudItem)
                .collect();
            rows.push(UnifiedRow::OpenAssistant);
            return rows;
        }

        let intent = self.classify_current_query();
        let suppress_pop = (self.intent_mode() == IntentMode::Automatic
            || trimmed.starts_with('>'))
            && intent
                .as_ref()
                .is_some_and(|i| should_suppress_pop_results(trimmed, i));

        let ai_row = intent.map(|i| {
            let badge = action_verb_badge(&i);
            let title = if is_quick_inline_intent(&i) {
                i.enter_hint.trim_start_matches('↵').trim().to_string()
            } else {
                format!("Ask MinOS: \"{}\"", truncate_chars(&i.clean_text, 44))
            };
            let subtitle = match &i.suggested_tool {
                Some(_) if i.target_peer == "local" => "Runs on this device".into(),
                Some(_) => format!("Runs on {}", i.target_peer),
                None => "Opens MinOS Assistant".into(),
            };
            UnifiedRow::AiAction {
                intent: i,
                title,
                subtitle,
                badge,
            }
        });

        let q_low = trimmed.to_lowercase();
        let pop_exact_app = self.pop_results.first().is_some_and(|r| {
            let n = r.name.to_lowercase();
            n == q_low || n.starts_with(&q_low)
        });

        let mut rows = Vec::new();
        if suppress_pop {
            for act in hud_matches.into_iter().take(4) {
                rows.push(UnifiedRow::HudItem(act));
            }
            if let Some(ai) = ai_row {
                rows.push(ai);
            }
        } else if pop_exact_app {
            for item in self.pop_results.iter().take(4) {
                rows.push(UnifiedRow::PopItem(item.clone()));
            }
            for act in hud_matches.into_iter().take(3) {
                rows.push(UnifiedRow::HudItem(act));
            }
            if let Some(ai) = ai_row {
                rows.push(ai);
            }
        } else {
            for act in hud_matches.into_iter().take(4) {
                rows.push(UnifiedRow::HudItem(act));
            }
            for item in self.pop_results.iter().take(4) {
                rows.push(UnifiedRow::PopItem(item.clone()));
            }
            if let Some(ai) = ai_row {
                rows.push(ai);
            }
        }
        rows
    }

    fn activate_unified_row(&mut self, idx: usize) -> Task<Message> {
        let rows = self.build_unified_rows();
        let Some(row) = rows.get(idx).cloned() else {
            return Task::none();
        };
        match row {
            UnifiedRow::HudItem(act) => self.activate_hud_item(act),
            UnifiedRow::PopItem(item) => self.activate_pop_item(item.id),
            UnifiedRow::AiAction { intent, .. } => self.route_intent_from_launcher(intent, false),
            UnifiedRow::OpenAssistant => {
                if !self.ai_enabled {
                    return Task::none();
                }
                let hide = self.hide_launcher();
                let show = self.show_drawer();
                Task::batch([hide, show])
            }
        }
    }

    fn activate_hud_item(&mut self, act: HudAction) -> Task<Message> {
        let hide = self.hide_launcher();
        let run = Task::future(async move {
            let res = tokio::task::spawn_blocking(move || match act.source {
                HudActionSource::CraftControl { app, invoke_method } => {
                    invoke_craft_hud_action(&app, &invoke_method, &act.id)
                        .map(|_| format!("Executed {} in {app}", act.label))
                }
                HudActionSource::LibcosmicSocket { socket_path } => {
                    invoke_libcosmic_hud_action(&socket_path, &act.id)
                        .map(|_| format!("Executed {}", act.label))
                }
                HudActionSource::CosmicBridge { tool, args } => {
                    let uxp_root = std::env::var("UXP_ROOT").unwrap_or_else(|_| "/uxp".into());
                    let provider = CosmicProvider::new(uxp_root);
                    provider
                        .call(&tool, "local", &args)
                        .map(|_| format!("Executed {}", act.label))
                        .map_err(|e| e.to_string())
                }
            })
            .await
            .unwrap_or_else(|e| Err(format!("task join error: {e}")));
            cosmic::Action::App(Message::HudActionDone(res))
        });
        Task::batch([hide, run])
    }

    fn route_intent_from_launcher(
        &mut self,
        intent: ParsedIntent,
        force_chat: bool,
    ) -> Task<Message> {
        if !self.ai_enabled {
            return Task::none();
        }
        if !force_chat && is_quick_inline_intent(&intent) {
            self.dispatch_inline_launcher(intent)
        } else {
            self.dispatch_to_chat_drawer(intent, true)
        }
    }

    fn dispatch_inline_launcher(&mut self, intent: ParsedIntent) -> Task<Message> {
        let Some(cfg) = AgentConfig::load_from(&AgentConfig::default_path())
            .ok()
            .flatten()
        else {
            self.pending_query = Some(self.query.trim().to_string());
            return Task::batch([self.hide_launcher(), self.open_settings_window()]);
        };
        self.working = true;
        self.pending_consent = None;
        self.inline_status = format!("⚡ {}…", intent.clean_text);
        let sock = control_socket_path();
        cosmic::task::future(async move {
            let res = run_intent_with_history(&cfg, &intent, None, false, &sock).await;
            cosmic::Action::App(Message::IntentOutcome(
                DispatchTarget::InlineLauncher,
                intent,
                res,
            ))
        })
    }

    fn dispatch_to_chat_drawer(
        &mut self,
        intent: ParsedIntent,
        start_new_if_from_launcher: bool,
    ) -> Task<Message> {
        let Some(cfg) = AgentConfig::load_from(&AgentConfig::default_path())
            .ok()
            .flatten()
        else {
            self.pending_query = Some(intent.raw_query.clone());
            return Task::batch([self.hide_launcher(), self.open_settings_window()]);
        };

        if start_new_if_from_launcher
            && self
                .chat_store
                .active()
                .is_none_or(|c| !c.entries.is_empty())
        {
            self.chat_store.start_new(&intent.clean_text);
        }
        let history = self.chat_store.recent_context(6);
        self.chat_store
            .push_entry(ChatRole::User, intent.raw_query.clone(), None);
        let _ = self.chat_store.save_to(&ChatStore::default_path());
        self.show_history = false;

        self.working = true;
        self.pending_consent = None;

        let hide = if start_new_if_from_launcher {
            self.hide_launcher()
        } else {
            Task::none()
        };
        let show = self.show_drawer();
        let sock = control_socket_path();
        let run = cosmic::task::future(async move {
            let res =
                run_intent_with_history(&cfg, &intent, history.as_deref(), false, &sock).await;
            cosmic::Action::App(Message::IntentOutcome(
                DispatchTarget::ChatDrawer,
                intent,
                res,
            ))
        });
        Task::batch([hide, show, run])
    }

    fn show_launcher(&mut self) -> Task<Message> {
        if self.launcher_surface.is_some() {
            return text_input::focus(self.query_input_id.clone());
        }
        // Snapshot the focused Wayland window before our exclusive layer surface grabs focus.
        self.active_window = self
            .focus_tracker
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        self.hud_actions.clear();
        let focused_for_hud = self.active_window.clone();
        let load_hud = if focused_for_hud.is_empty() {
            Task::none()
        } else {
            Task::future(async move {
                let actions = tokio::task::spawn_blocking(move || fetch_hud_actions(&focused_for_hud))
                    .await
                    .unwrap_or_default();
                cosmic::Action::App(Message::HudActionsLoaded(actions))
            })
        };

        let id = window::Id::unique();
        self.launcher_surface = Some(id);
        let w = LAUNCHER_WIDTH as f32;
        let create = get_layer_surface(SctkLayerSurfaceSettings {
            id,
            layer: Layer::Top,
            keyboard_interactivity: KeyboardInteractivity::Exclusive,
            input_zone: None,
            anchor: Anchor::TOP,
            output: IcedOutput::Active,
            namespace: "minos-launcher".into(),
            margin: IcedMargin {
                top: 72,
                right: 0,
                bottom: 0,
                left: 0,
            },
            size: Some((Some(LAUNCHER_WIDTH), Some(LAUNCHER_INITIAL_HEIGHT))),
            exclusive_zone: 0,
            size_limits: Limits::NONE
                .min_width(w)
                .max_width(w)
                .min_height(1.0)
                .max_height(LAUNCHER_MAX_HEIGHT as f32),
        });
        Task::batch([
            round_blur(id),
            create.chain(text_input::focus(self.query_input_id.clone())),
            load_hud,
        ])
    }

    fn hide_launcher(&mut self) -> Task<Message> {
        if let Some(rec) = self.voice_recorder.take() {
            rec.cancel();
        }
        let Some(id) = self.launcher_surface.take() else {
            return Task::none();
        };
        self.search_seq = self.search_seq.wrapping_add(1);
        self.query.clear();
        self.pop_results.clear();
        self.selected_index = 0;
        if !self.working && self.pending_consent.is_none() {
            self.inline_status.clear();
        }
        destroy_layer_surface(id)
    }

    fn show_edge_tab(&mut self) -> Task<Message> {
        if !self.ai_enabled
            || self.api_key.trim().is_empty()
            || self.edge_tab_surface.is_some()
            || self.drawer_surface.is_some()
        {
            return Task::none();
        }
        let id = window::Id::unique();
        self.edge_tab_surface = Some(id);
        let w = EDGE_TAB_WIDTH as f32;
        let h = EDGE_TAB_HEIGHT as f32;
        get_layer_surface(SctkLayerSurfaceSettings {
            id,
            layer: Layer::Top,
            keyboard_interactivity: KeyboardInteractivity::None,
            input_zone: None,
            anchor: Anchor::RIGHT,
            output: IcedOutput::Active,
            namespace: "minos-assistant-handle".into(),
            margin: IcedMargin {
                top: 0,
                right: 2,
                bottom: 0,
                left: 0,
            },
            size: Some((Some(EDGE_TAB_WIDTH), Some(EDGE_TAB_HEIGHT))),
            exclusive_zone: 0,
            size_limits: Limits::NONE
                .min_width(w)
                .max_width(w)
                .min_height(h)
                .max_height(h),
        })
    }

    fn hide_edge_tab(&mut self) -> Task<Message> {
        let Some(id) = self.edge_tab_surface.take() else {
            return Task::none();
        };
        destroy_layer_surface(id)
    }

    fn show_drawer(&mut self) -> Task<Message> {
        if !self.ai_enabled {
            return Task::none();
        }
        let hide_tab = self.hide_edge_tab();
        if self.drawer_surface.is_some() {
            return Task::batch([hide_tab, text_input::focus(self.chat_input_id.clone())]);
        }
        let id = window::Id::unique();
        self.drawer_surface = Some(id);
        let w = DRAWER_WIDTH as f32;
        let create = get_layer_surface(SctkLayerSurfaceSettings {
            id,
            layer: Layer::Top,
            keyboard_interactivity: KeyboardInteractivity::OnDemand,
            input_zone: None,
            anchor: Anchor::TOP | Anchor::RIGHT | Anchor::BOTTOM,
            output: IcedOutput::Active,
            namespace: "minos-assistant-drawer".into(),
            margin: IcedMargin {
                top: 40,
                right: 12,
                bottom: 12,
                left: 0,
            },
            size: Some((Some(DRAWER_WIDTH), None)),
            exclusive_zone: DRAWER_EXCLUSIVE_ZONE,
            size_limits: Limits::NONE.min_width(w).max_width(w),
        });
        Task::batch([
            hide_tab,
            round_blur(id),
            create.chain(text_input::focus(self.chat_input_id.clone())),
        ])
    }

    fn hide_drawer(&mut self) -> Task<Message> {
        let hide = self.hide_drawer_without_tab();
        let tab = if self.ai_enabled {
            self.show_edge_tab()
        } else {
            Task::none()
        };
        Task::batch([hide, tab])
    }

    fn hide_drawer_without_tab(&mut self) -> Task<Message> {
        let Some(id) = self.drawer_surface.take() else {
            return Task::none();
        };
        self.show_history = false;
        destroy_layer_surface(id)
    }

    fn reload_agent_config_if_changed(&mut self) -> Task<Message> {
        let path = AgentConfig::default_path();
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if mtime == self.agent_cfg_mtime {
            return Task::none();
        }
        self.agent_cfg_mtime = mtime;
        if let Ok(Some(c)) = AgentConfig::load_from(&path) {
            self.ai_enabled = c.ai_enabled;
            self.provider = c.provider;
            self.api_key = c.api_key;
            self.model_name = c.model;
            self.auto_intent = c.intent_mode == IntentMode::Automatic;
            self.confirm_comms = c.always_confirm_comms;
            self.voice_offload = c.voice_auto_offload;
        }
        if self.ai_enabled && !self.api_key.trim().is_empty() {
            if self.drawer_surface.is_none() {
                self.show_edge_tab()
            } else {
                Task::none()
            }
        } else {
            Task::batch([self.hide_drawer_without_tab(), self.hide_edge_tab()])
        }
    }

    fn open_settings_window(&mut self) -> Task<Message> {
        if !self.first_boot
            && std::env::var("XDG_SESSION_DESKTOP").as_deref() != Ok("minos-agentshell")
            && std::process::Command::new("cosmic-settings")
                .arg("minos")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok()
        {
            return Task::none();
        }
        if let Some(id) = self.settings_window {
            return window::gain_focus(id);
        }
        let (id, open_task) = window::open(window::Settings {
            size: Size::new(660.0, 640.0),
            resizable: true,
            decorations: true,
            exit_on_close_request: false,
            ..Default::default()
        });
        self.settings_window = Some(id);
        open_task.discard()
    }

    fn close_settings_window(&mut self) -> Task<Message> {
        let Some(id) = self.settings_window.take() else {
            return Task::none();
        };
        window::close(id)
    }

    fn activate_pop_item(&mut self, id: u32) -> Task<Message> {
        if let Some(bridge) = self.pop_bridge.clone() {
            let mut rx = bridge.subscribe_actions();
            let _ = rx.borrow_and_update();
            if bridge.activate(id).is_ok() {
                return cosmic::task::future(async move {
                    let outcome = tokio::time::timeout(
                        Duration::from_millis(500),
                        rx.changed(),
                    )
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .and_then(|()| rx.borrow().clone());
                    cosmic::Action::App(Message::PopAction(outcome))
                });
            }
        }
        self.launch_app_by_id(id)
    }

    fn launch_app_by_id(&mut self, id: u32) -> Task<Message> {
        let Some(app) = self.installed_apps.get(id as usize) else {
            self.inline_status = "App no longer available.".into();
            return Task::none();
        };
        match launch_desktop_app(app) {
            Ok(()) => self.hide_launcher(),
            Err(e) => {
                self.inline_status = format!("Error: {e}");
                Task::none()
            }
        }
    }

    fn view_edge_tab(&self) -> Element<'_, Message> {
        let grip = container(text::caption("‹"))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center);
        button::custom(grip)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(0)
            .class(theme::Button::Standard)
            .on_press(Message::OpenDrawer)
            .into()
    }

    fn view_launcher_overlay(&self) -> Element<'_, Message> {
        let placeholder = if self.ai_enabled {
            "Search apps, commands, or ask MinOS…"
        } else {
            "Search apps, windows, files, = calc…"
        };
        let mut top = row::with_capacity(3)
            .spacing(8)
            .align_y(Alignment::Center);
        if let Some(app_name) = self.active_window.display_name() {
            top = top.push(
                container(text::caption(truncate_chars(&app_name, 18)).wrapping(Wrapping::None))
                    .padding([5, 10])
                    .class(theme::Container::Card),
            );
        }
        let mic_icon = if self.voice_recorder.is_some() {
            "media-playback-stop-symbolic"
        } else {
            "audio-input-microphone-symbolic"
        };
        top = top
            .push(
                text_input::search_input(placeholder, &self.query)
                    .id(self.query_input_id.clone())
                    .on_input(Message::QueryChanged)
                    .on_submit(|_| Message::SubmitQuery),
            )
            .push(button::icon(icon::from_name(mic_icon)).on_press(Message::ToggleVoiceCapture))
            .push(
                button::icon(icon::from_name("preferences-system-symbolic"))
                    .on_press(Message::OpenSettings),
            );

        let mut col = column::with_capacity(9).spacing(10).padding(16).push(top);

        if self.voice_recorder.is_some() {
            let pill = row::with_capacity(3)
                .spacing(12)
                .align_y(Alignment::Center)
                .width(Length::Fill)
                .push(text::body(format!(
                    "● Listening ({})   {}",
                    self.voice_route.label(),
                    self.voice_waveform
                )))
                .push(
                    text::caption("Press Enter or click stop to finish · Esc to cancel")
                        .width(Length::Fill),
                );
            col = col.push(
                container(pill)
                    .padding([8, 12])
                    .width(Length::Fill)
                    .class(theme::Container::Card),
            );
        }

        let rows = self.build_unified_rows();
        if !rows.is_empty() {
            let mut list = column::with_capacity(rows.len()).spacing(4);
            for (idx, item) in rows.iter().enumerate() {
                let is_sel = idx == self.selected_index;
                let (icon_name, title, subtitle, badge) = match item {
                    UnifiedRow::HudItem(act) => {
                        let app_prefix = self.active_window.display_name().unwrap_or_default();
                        let title = act.progression_title();
                        let full_sub = match (&act.shortcut, app_prefix.is_empty()) {
                            (Some(sc), false) if !sc.trim().is_empty() => format!("{app_prefix} · {sc}"),
                            (Some(sc), true) if !sc.trim().is_empty() => sc.clone(),
                            _ => app_prefix,
                        };
                        (
                            "applications-utilities-symbolic",
                            title,
                            full_sub,
                            if is_sel { "↵ Run" } else { "HUD" },
                        )
                    }
                    UnifiedRow::PopItem(r) => {
                        let ic = r
                            .icon
                            .as_ref()
                            .map(IconSource::as_name)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("application-x-executable");
                        let desc = if r.description.is_empty()
                            || r.description.eq_ignore_ascii_case(&r.name)
                        {
                            String::new()
                        } else {
                            r.description.clone()
                        };
                        (ic, r.name.clone(), desc, if is_sel { "↵ Open" } else { "" })
                    }
                    UnifiedRow::AiAction {
                        title,
                        subtitle,
                        badge,
                        ..
                    } => (
                        "system-search-symbolic",
                        title.clone(),
                        subtitle.clone(),
                        if is_sel { *badge } else { "⇧↵ Ask AI" },
                    ),
                    UnifiedRow::OpenAssistant => {
                        let n = self.chat_store.conversations.len();
                        let sub = if n == 0 {
                            format!("Open right-side Assistant drawer · {}", self.model_name)
                        } else {
                            format!(
                                "{n} saved conversation{} · {}",
                                if n == 1 { "" } else { "s" },
                                self.model_name
                            )
                        };
                        (
                            "mail-unread-symbolic",
                            "Open MinOS Assistant".into(),
                            sub,
                            if is_sel { "↵ Open" } else { "" },
                        )
                    }
                };

                let mut text_col = column::with_capacity(2)
                    .spacing(2)
                    .width(Length::Fill)
                    .push(text::body(truncate_chars(&title, 48)).wrapping(Wrapping::None));
                if !subtitle.is_empty() {
                    text_col = text_col.push(
                        text::caption(truncate_chars(&subtitle, 66)).wrapping(Wrapping::None),
                    );
                }

                let mut row_content = row::with_capacity(3)
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .push(icon::from_name(icon_name).size(26))
                    .push(text_col);

                if !badge.is_empty() {
                    row_content = row_content.push(
                        container(text::caption(badge))
                            .padding([3, 8])
                            .class(theme::Container::Card),
                    );
                }

                let btn = button::custom(row_content)
                    .width(Length::Fill)
                    .height(Length::Fixed(52.0))
                    .padding([6, 12])
                    .class(theme::Button::ListItem([8.0; 4]))
                    .selected(is_sel)
                    .on_press(Message::ActivateRow(idx));
                list = list.push(btn);
            }
            col = col.push(list);
        }

        if self.ai_enabled && self.query.trim().is_empty() && self.inline_status.is_empty() {
            let samples = row::with_capacity(4)
                .spacing(6)
                .push(sample_btn("brightness 70%"))
                .push(sample_btn("call Mom"))
                .push(sample_btn("is the build on @builder done?"))
                .push(sample_btn("What installed apps do we have?"))
                .wrap();
            col = col.push(samples);
        }

        if !self.inline_status.is_empty() {
            col = col.push(
                container(text::body(&self.inline_status))
                    .padding(10)
                    .width(Length::Fill)
                    .class(theme::Container::Card),
            );
            if let Some(ref pending) = self.pending_consent {
                if pending.target == DispatchTarget::InlineLauncher {
                    let mut consent_col = column::with_capacity(2).spacing(6);
                    if let Some(preview) = format_consent_args_preview(&pending.call.arguments) {
                        consent_col = consent_col.push(text::caption(format!(
                            "{} on @{}: {}",
                            pending.tool, pending.peer, preview
                        )));
                    }
                    let consent_row = row::with_capacity(2)
                        .spacing(8)
                        .push(
                            button::suggested(format!(
                                "Confirm & Run {} (@{})",
                                pending.tool, pending.peer
                            ))
                            .on_press(Message::ConfirmConsent),
                        )
                        .push(button::standard("Cancel").on_press(Message::CancelConsent));
                    col = col.push(consent_col.push(consent_row));
                }
            }
            col = col.push(button::text("Clear").on_press(Message::ClearInline));
        }

        let card = container(col)
            .class(theme::Container::Dialog(false))
            .width(Length::Fill)
            .height(Length::Shrink);
        // The compositor blurs all of the surface, so it must not be larger than the card.
        let w = LAUNCHER_WIDTH as f32;
        autosize::autosize(card, WidgetId::new("minos-launcher-autosize"))
            .limits(
                Limits::NONE
                    .min_width(w)
                    .max_width(w)
                    .max_height(LAUNCHER_MAX_HEIGHT as f32),
            )
            .into()
    }

    fn view_chat_drawer(&self) -> Element<'_, Message> {
        let header = row::with_capacity(4)
            .spacing(8)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .push(
                text::title4("✦ MinOS")
                    .wrapping(Wrapping::None)
                    .width(Length::Fill),
            )
            .push(button::standard("History").on_press(Message::ToggleHistory))
            .push(button::standard("+ New").on_press(Message::NewChat))
            .push(button::standard("Hide ›").on_press(Message::HideDrawer));

        let body: Element<'_, Message> = if self.show_history {
            let mut list = column::with_capacity(self.chat_store.conversations.len() + 1)
                .spacing(6)
                .width(Length::Fill);
            if self.chat_store.conversations.is_empty() {
                list = list.push(text::caption("No past conversations yet."));
            } else {
                for conv in &self.chat_store.conversations {
                    let is_active = self.chat_store.active_id.as_deref() == Some(conv.id.as_str());
                    let sub = format!(
                        "{} message{}",
                        conv.entries.len(),
                        if conv.entries.len() == 1 { "" } else { "s" }
                    );
                    let info = column::with_capacity(2)
                        .spacing(2)
                        .width(Length::Fill)
                        .push(text::body(truncate_chars(&conv.title, 34)).wrapping(Wrapping::None))
                        .push(text::caption(sub));
                    let select_btn = button::custom(info)
                        .width(Length::Fill)
                        .height(Length::Fixed(48.0))
                        .padding([6, 10])
                        .class(theme::Button::ListItem([8.0; 4]))
                        .selected(is_active)
                        .on_press(Message::SelectChat(conv.id.clone()));
                    let del_btn =
                        button::text("✕").on_press(Message::DeleteChat(conv.id.clone()));
                    list = list.push(
                        row::with_capacity(2)
                            .spacing(4)
                            .align_y(Alignment::Center)
                            .push(select_btn)
                            .push(del_btn),
                    );
                }
            }
            scrollable(list)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            let mut msgs = column::with_capacity(16).spacing(10).width(Length::Fill);
            if let Some(conv) = self.chat_store.active() {
                if conv.entries.is_empty() {
                    msgs = msgs.push(text::caption(
                        "Ask anything, adjust settings, or work with your open apps.",
                    ));
                }
                for entry in &conv.entries {
                    let header_lbl = match entry.role {
                        ChatRole::User => "You",
                        ChatRole::Assistant => "✦ MinOS",
                        ChatRole::Error => "⚠ Error",
                    };
                    let mut card_col = column::with_capacity(3)
                        .spacing(4)
                        .push(text::caption(header_lbl));
                    if let Some(ref badge) = entry.tool_badge {
                        card_col = card_col.push(text::caption(badge));
                    }
                    card_col = card_col.push(text::body(&entry.text));
                    let bubble = container(card_col)
                        .padding(10)
                        .width(Length::Fill)
                        .class(theme::Container::Card);
                    msgs = msgs.push(bubble);
                }
            } else {
                msgs = msgs.push(text::caption(
                    "Start a conversation below or pick one from History.",
                ));
            }
            if self.working {
                msgs = msgs.push(text::caption("⚡ Thinking…"));
            }
            if let Some(ref pending) = self.pending_consent {
                if pending.target == DispatchTarget::ChatDrawer {
                    let mut consent_col = column::with_capacity(2).spacing(6);
                    if let Some(preview) = format_consent_args_preview(&pending.call.arguments) {
                        consent_col = consent_col.push(text::caption(format!(
                            "{} on @{}: {}",
                            pending.tool, pending.peer, preview
                        )));
                    }
                    consent_col = consent_col.push(
                        row::with_capacity(2)
                            .spacing(8)
                            .push(
                                button::suggested(format!(
                                    "Confirm {} (@{})",
                                    pending.tool, pending.peer
                                ))
                                .on_press(Message::ConfirmConsent),
                            )
                            .push(button::standard("Cancel").on_press(Message::CancelConsent)),
                    );
                    msgs = msgs.push(
                        container(consent_col)
                            .padding(10)
                            .width(Length::Fill)
                            .class(theme::Container::Card),
                    );
                }
            }
            scrollable(msgs)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };

        let composer = row::with_capacity(2)
            .spacing(8)
            .align_y(Alignment::Center)
            .push(
                text_input::text_input("Message MinOS…", &self.chat_input)
                    .id(self.chat_input_id.clone())
                    .on_input(Message::ChatInputChanged)
                    .on_submit(|_| Message::SubmitChat),
            )
            .push(button::suggested("Send").on_press(Message::SubmitChat));

        let content = column::with_capacity(3)
            .spacing(12)
            .padding(14)
            .width(Length::Fill)
            .height(Length::Fill)
            .push(header)
            .push(body)
            .push(composer);

        container(content)
            .class(theme::Container::Dialog(false))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_settings_window(&self) -> Element<'_, Message> {
        let inner = match self.page {
            SettingsPage::Account => self.view_firstboot_account(),
            SettingsPage::Uxp => self.view_uxp_settings(),
            SettingsPage::Ai => self.view_ai_settings(),
        };
        let scroll = scrollable(inner).width(Length::Fill).height(Length::Fill);
        let content: Element<'_, Message> = if self.page == SettingsPage::Account
            && self.fb_osk_visible
            && !self.active_firstboot_osk_fields().is_empty()
        {
            column::with_capacity(2)
                .spacing(0)
                .width(Length::Fill)
                .height(Length::Fill)
                .push(scroll)
                .push(self.view_firstboot_osk())
                .into()
        } else {
            scroll.into()
        };
        container(content)
            .class(theme::Container::Background)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn active_firstboot_osk_fields(&self) -> Vec<FbOskField> {
        let mut fields = Vec::new();
        match self.fb_step {
            FirstBootStep::ChoosePath => {}
            FirstBootStep::AddDevicePair => {
                if self.fb_wifi_open && self.fb_wifi_selected_ssid.is_some() {
                    fields.push(FbOskField::WifiPassword);
                }
                fields.push(FbOskField::DeviceName);
                if self.uxp_show_manual_invite {
                    fields.push(FbOskField::InviteLink);
                }
            }
            FirstBootStep::AddDeviceAccount => {
                if self.fb_edit_mirrored {
                    fields.push(FbOskField::RealName);
                    fields.push(FbOskField::Username);
                }
                fields.push(FbOskField::Password);
                fields.push(FbOskField::PasswordConfirm);
            }
            FirstBootStep::CreateNewAccount => {
                fields.push(FbOskField::RealName);
                fields.push(FbOskField::Username);
                fields.push(FbOskField::Password);
                fields.push(FbOskField::PasswordConfirm);
            }
        }
        fields
    }

    fn sync_firstboot_osk_field(&mut self) {
        let fields = self.active_firstboot_osk_fields();
        if !fields.contains(&self.fb_osk_field)
            && let Some(&first) = fields.first()
        {
            self.fb_osk_field = first;
        }
    }

    fn apply_osk_text(&mut self, text: &str) {
        match self.fb_osk_field {
            FbOskField::WifiPassword => self.fb_wifi_password.push_str(text),
            FbOskField::DeviceName => self.uxp_device_name.push_str(text),
            FbOskField::InviteLink => self.uxp_invite.push_str(text),
            FbOskField::RealName => {
                self.fb_real_name.push_str(text);
                if !self.fb_username_touched {
                    let derived: String = self
                        .fb_real_name
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                        .map(|c| c.to_ascii_lowercase())
                        .take(24)
                        .collect();
                    if !derived.is_empty()
                        && derived
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
                    {
                        self.fb_username = derived;
                    }
                }
            }
            FbOskField::Username => {
                self.fb_username_touched = true;
                self.fb_username.push_str(text);
            }
            FbOskField::Password => self.fb_password.push_str(text),
            FbOskField::PasswordConfirm => self.fb_password_confirm.push_str(text),
        }
    }

    fn apply_osk_backspace(&mut self) {
        match self.fb_osk_field {
            FbOskField::WifiPassword => {
                self.fb_wifi_password.pop();
            }
            FbOskField::DeviceName => {
                self.uxp_device_name.pop();
            }
            FbOskField::InviteLink => {
                self.uxp_invite.pop();
            }
            FbOskField::RealName => {
                self.fb_real_name.pop();
            }
            FbOskField::Username => {
                self.fb_username_touched = true;
                self.fb_username.pop();
            }
            FbOskField::Password => {
                self.fb_password.pop();
            }
            FbOskField::PasswordConfirm => {
                self.fb_password_confirm.pop();
            }
        }
    }

    fn view_firstboot_osk(&self) -> Element<'_, Message> {
        let fields = self.active_firstboot_osk_fields();
        let active_field = if fields.contains(&self.fb_osk_field) {
            self.fb_osk_field
        } else {
            fields.first().copied().unwrap_or(FbOskField::RealName)
        };

        let mut field_row = row::with_capacity(fields.len() + 1)
            .spacing(6)
            .align_y(Alignment::Center)
            .push(text::caption("Typing into:"));
        for f in fields {
            let btn: Element<'_, Message> = if f == active_field {
                button::suggested(f.label())
                    .on_press(Message::FbOskSelectField(f))
                    .into()
            } else {
                button::standard(f.label())
                    .on_press(Message::FbOskSelectField(f))
                    .into()
            };
            field_row = field_row.push(btn);
        }

        let (r1, r2, r3): (&[&str], &[&str], &[&str]) = match self.fb_osk_layer {
            FbOskLayer::Lower => (
                &["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"],
                &["a", "s", "d", "f", "g", "h", "j", "k", "l"],
                &["z", "x", "c", "v", "b", "n", "m"],
            ),
            FbOskLayer::Upper => (
                &["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"],
                &["A", "S", "D", "F", "G", "H", "J", "K", "L"],
                &["Z", "X", "C", "V", "B", "N", "M"],
            ),
            FbOskLayer::Symbols => (
                &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
                &["!", "@", "#", "$", "%", "^", "&", "*", "(", ")"],
                &["-", "_", "=", "+", ".", "/", ":", "?"],
            ),
        };

        let make_key = |label: &'static str, msg: Message, portion: u16, suggested: bool| {
            let inner = container(text::body(label))
                .width(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center);
            let cls = if suggested {
                theme::Button::Suggested
            } else {
                theme::Button::Standard
            };
            button::custom(inner)
                .width(Length::FillPortion(portion))
                .padding([8, 4])
                .class(cls)
                .on_press(msg)
        };

        let make_key_row = |keys: &[&'static str]| {
            let mut r = row::with_capacity(keys.len()).spacing(4).width(Length::Fill);
            for &k in keys {
                r = r.push(make_key(k, Message::FbOskKey(k.to_string()), 1, false));
            }
            r
        };

        let shift_label = match self.fb_osk_layer {
            FbOskLayer::Upper => "SHIFT",
            _ => "Shift",
        };
        let shift_btn = make_key(
            shift_label,
            Message::FbOskToggleShift,
            2,
            self.fb_osk_layer == FbOskLayer::Upper,
        );

        let mut row3 = row::with_capacity(r3.len() + 2)
            .spacing(4)
            .width(Length::Fill)
            .push(shift_btn);
        for &k in r3 {
            row3 = row3.push(make_key(k, Message::FbOskKey(k.to_string()), 1, false));
        }
        row3 = row3.push(make_key("Del", Message::FbOskBackspace, 2, false));

        let sym_label = if self.fb_osk_layer == FbOskLayer::Symbols {
            "ABC"
        } else {
            "123"
        };
        let row4 = row::with_capacity(5)
            .spacing(4)
            .width(Length::Fill)
            .push(make_key(sym_label, Message::FbOskToggleSymbols, 2, false))
            .push(make_key("-", Message::FbOskKey("-".into()), 1, false))
            .push(make_key("Space", Message::FbOskKey(" ".into()), 5, false))
            .push(make_key(".", Message::FbOskKey(".".into()), 1, false))
            .push(make_key("Next", Message::FbOskNextField, 2, true));

        let kb = column::with_capacity(5)
            .spacing(6)
            .width(Length::Fill)
            .push(field_row)
            .push(make_key_row(r1))
            .push(make_key_row(r2))
            .push(row3)
            .push(row4);

        container(kb)
            .padding(10)
            .width(Length::Fill)
            .class(theme::Container::Card)
            .into()
    }

    fn view_firstboot_account(&self) -> Element<'_, Message> {
        let osk_btn = if self.fb_osk_visible {
            button::suggested("Hide Keyboard").on_press(Message::FbToggleOsk)
        } else {
            button::standard("On-Screen Keyboard").on_press(Message::FbToggleOsk)
        };
        let top_bar = container(
            row::with_capacity(2)
                .align_y(Alignment::Center)
                .push(
                    container(text::caption("MinOS · First-Boot Setup"))
                        .width(Length::Fill),
                )
                .push(osk_btn),
        )
        .padding([12, 28, 0, 28])
        .width(Length::Fill);

        let body = match self.fb_step {
            FirstBootStep::ChoosePath => self.view_firstboot_choice(),
            FirstBootStep::AddDevicePair => self.view_firstboot_add_device_pair(),
            FirstBootStep::AddDeviceAccount => self.view_firstboot_add_device_account(),
            FirstBootStep::CreateNewAccount => self.view_firstboot_create_new(),
        };

        column::with_capacity(2)
            .spacing(0)
            .push(top_bar)
            .push(body)
            .into()
    }

    fn view_firstboot_choice(&self) -> Element<'_, Message> {
        let mut col = column::with_capacity(12)
            .spacing(16)
            .padding(28)
            .push(text::title2("Welcome to MinOS"))
            .push(text::body("How would you like to set up this device?"));

        if let Some(ref hw) = self.hardware_trust_summary {
            col = col.push(
                container(text::caption(format!("Hardware Trust · {hw}")))
                    .padding(10)
                    .width(Length::Fill)
                    .class(theme::Container::Card),
            );
        }

        let add_device_card = container(
            column::with_capacity(3)
                .spacing(8)
                .width(Length::Fill)
                .push(text::title4("Add this to my devices"))
                .push(text::caption(
                    "Pair with one of your existing MinOS or UXP devices to mirror your account info and escrow your hardware recovery keys automatically.",
                ))
                .push(
                    button::suggested("Add this to my devices")
                        .on_press(Message::FbSelectPath(FirstBootStep::AddDevicePair)),
                ),
        )
        .padding(16)
        .width(Length::Fill)
        .class(theme::Container::Card);

        let create_account_card = container(
            column::with_capacity(3)
                .spacing(8)
                .width(Length::Fill)
                .push(text::title4("Create a new account"))
                .push(text::caption(
                    "Choose this if you never used a MinOS or UXP-enabled device before.",
                ))
                .push(
                    button::standard("Create a new account")
                        .on_press(Message::FbSelectPath(FirstBootStep::CreateNewAccount)),
                ),
        )
        .padding(16)
        .width(Length::Fill)
        .class(theme::Container::Card);

        col.push(add_device_card).push(create_account_card).into()
    }

    fn view_firstboot_wifi_panel(&self) -> Element<'_, Message> {
        let net_label = if self.fb_net_summary.label.is_empty() {
            "Checking network…".to_string()
        } else {
            format!("Network · {}", self.fb_net_summary.label)
        };
        let toggle_label = if self.fb_wifi_open {
            "Hide Wi-Fi"
        } else {
            "Wi-Fi…"
        };
        let header = row::with_capacity(2)
            .spacing(8)
            .align_y(Alignment::Center)
            .push(column::with_capacity(1).width(Length::Fill).push(text::caption(net_label)))
            .push(button::text(toggle_label).on_press(Message::FbWifiToggle));

        let mut box_col = column::with_capacity(10).spacing(8).push(header);

        if self.fb_wifi_open {
            let scan_lbl = if self.fb_wifi_scanning {
                "Scanning…"
            } else {
                "Rescan"
            };
            box_col = box_col.push(
                row::with_capacity(2)
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .push(
                        column::with_capacity(1)
                            .width(Length::Fill)
                            .push(text::caption("Select a Wi-Fi network to discover LAN UXP peers:")),
                    )
                    .push(button::standard(scan_lbl).on_press(Message::FbWifiScan)),
            );

            if self.fb_wifi_networks.is_empty() && !self.fb_wifi_scanning {
                box_col = box_col.push(text::caption("No Wi-Fi networks found yet."));
            } else {
                for net in &self.fb_wifi_networks {
                    let lock = if net.secured { "Secured" } else { "Open" };
                    let active = if net.in_use { " · Connected" } else { "" };
                    let label = format!("{} ({}%, {lock}{active})", net.ssid, net.signal);
                    let is_selected =
                        self.fb_wifi_selected_ssid.as_deref() == Some(net.ssid.as_str());
                    let btn: Element<'_, Message> = if is_selected {
                        button::suggested(label)
                            .on_press(Message::FbWifiSelectSsid(net.ssid.clone()))
                            .into()
                    } else {
                        button::standard(label)
                            .on_press(Message::FbWifiSelectSsid(net.ssid.clone()))
                            .into()
                    };
                    box_col = box_col.push(btn);
                }
            }

            if let Some(ref ssid) = self.fb_wifi_selected_ssid {
                let needs_pw = self
                    .fb_wifi_networks
                    .iter()
                    .find(|n| &n.ssid == ssid)
                    .map(|n| n.secured)
                    .unwrap_or(true);
                if needs_pw {
                    let conn_btn = if self.fb_wifi_connecting {
                        button::suggested("Connecting…")
                    } else {
                        button::suggested("Connect").on_press(Message::FbWifiConnect)
                    };
                    box_col = box_col.push(
                        row::with_capacity(2)
                            .spacing(8)
                            .align_y(Alignment::Center)
                            .push(
                                text_input::secure_input(
                                    "Wi-Fi password…",
                                    &self.fb_wifi_password,
                                    None,
                                    true,
                                )
                                .on_input(Message::FbWifiPasswordChanged)
                                .on_submit(|_| Message::FbWifiConnect),
                            )
                            .push(conn_btn),
                    );
                }
            }

            if !self.fb_wifi_status.is_empty() {
                box_col = box_col.push(text::caption(&self.fb_wifi_status));
            }
        }

        container(box_col)
            .padding(10)
            .width(Length::Fill)
            .class(theme::Container::Card)
            .into()
    }

    fn view_firstboot_add_device_pair(&self) -> Element<'_, Message> {
        let mut col = column::with_capacity(18)
            .spacing(12)
            .padding(28)
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .push(
                        button::text("← Back")
                            .on_press(Message::FbSelectPath(FirstBootStep::ChoosePath)),
                    ),
            )
            .push(text::title2("Add This to My Devices"))
            .push(text::caption(
                "Open Pairing Mode on one of your existing UXP or MinOS devices, then select it below. If this laptop isn't online yet, Bluetooth Quick Start will connect your Wi-Fi and mirror your account automatically.",
            ))
            .push(self.view_firstboot_wifi_panel())
            .push(text::title4("Name for this device"))
            .push(
                text_input::text_input("e.g. minos-laptop", &self.uxp_device_name)
                    .on_input(Message::UxpDeviceNameChanged),
            );

        let toggle_label = if self.uxp_pairing_active {
            "Restart Pairing Scan"
        } else {
            "Open Pairing Mode"
        };
        let toggle_msg = if self.uxp_pairing_active {
            Message::UxpModeSelected(UxpSetupMode::Join)
        } else {
            Message::UxpTogglePairingMode
        };
        col = col.push(
            row::with_capacity(2)
                .spacing(8)
                .align_y(Alignment::Center)
                .push(
                    column::with_capacity(1)
                        .width(Length::Fill)
                        .push(text::title4("Nearby UXP Devices")),
                )
                .push(button::standard(toggle_label).on_press(toggle_msg)),
        );

        if self.uxp_pairing_active {
            if self.uxp_pairing_candidates.is_empty() {
                col = col.push(text::caption("Searching for devices in Pairing Mode…"));
            } else {
                for cand in &self.uxp_pairing_candidates {
                    let short_id: String = cand.device_id.chars().take(12).collect();
                    let meta = format!("{short_id} · {}", friendly_medium(&cand.medium));
                    let mut cand_row = row::with_capacity(2)
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .push(
                            column::with_capacity(2)
                                .spacing(2)
                                .width(Length::Fill)
                                .push(text::body(&cand.device_name))
                                .push(text::caption(meta)),
                        );
                    if self.uxp_local_can_invite || cand.can_invite || cand.role == "invite" {
                        let pair_btn = if self.uxp_joining {
                            button::suggested("Pairing…")
                        } else {
                            button::suggested("Pair")
                                .on_press(Message::UxpPairCandidate(cand.device_id.clone()))
                        };
                        cand_row = cand_row.push(pair_btn);
                    } else {
                        cand_row = cand_row.push(text::caption("Set a UXP PIN on one device first"));
                    }
                    col = col.push(
                        container(cand_row)
                            .padding(10)
                            .width(Length::Fill)
                            .class(theme::Container::Card),
                    );
                }
            }
        }

        for qs in &self.uxp_pending_quick_starts {
            col = col.push(
                container(host_approval_card_view(
                    &qs.joiner_device_name,
                    &qs.sas,
                    true,
                    Message::UxpDecideQuickStartHost(qs.session_id.clone(), true),
                    Message::UxpDecideQuickStartHost(qs.session_id.clone(), false),
                ))
                .padding(12)
                .width(Length::Fill)
                .class(theme::Container::Card),
            );
        }
        for enrol in &self.uxp_pending_enrols {
            col = col.push(
                container(host_approval_card_view(
                    &enrol.device_name,
                    &enrol.sas,
                    false,
                    Message::UxpDecidePendingEnrol(enrol.id.clone(), true),
                    Message::UxpDecidePendingEnrol(enrol.id.clone(), false),
                ))
                .padding(12)
                .width(Length::Fill)
                .class(theme::Container::Card),
            );
        }

        if let Some(code) = &self.uxp_join_code {
            col = col.push(
                container(join_code_view(code))
                    .padding(12)
                    .width(Length::Fill)
                    .class(theme::Container::Card),
            );
        }

        if !self.uxp_status.is_empty() {
            col = col.push(text::caption(&self.uxp_status));
        }

        let link_toggle = if self.uxp_show_manual_invite {
            "Hide invite link"
        } else {
            "Paste invite link instead"
        };
        col = col.push(button::text(link_toggle).on_press(Message::UxpToggleManualInvite));

        if self.uxp_show_manual_invite {
            let link_btn = if self.uxp_joining {
                button::standard("Connecting…")
            } else {
                button::standard("Join with Link").on_press(Message::UxpCreateIdentity)
            };
            col = col
                .push(
                    text_input::text_input("uxp-enrol:…", &self.uxp_invite)
                        .on_input(Message::UxpInviteChanged),
                )
                .push(link_btn);
        }

        col.into()
    }

    fn view_firstboot_add_device_account(&self) -> Element<'_, Message> {
        let peer_name = self
            .fb_paired_peer
            .as_deref()
            .unwrap_or("your UXP fabric");

        let mut col = column::with_capacity(16)
            .spacing(12)
            .padding(28)
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .push(
                        button::text("← Back to Pairing")
                            .on_press(Message::FbSelectPath(FirstBootStep::AddDevicePair)),
                    ),
            )
            .push(text::title2("Device Paired · Confirm Local Unlock"));

        let summary_title = if !self.fb_username.trim().is_empty() {
            let disp = if self.fb_real_name.trim().is_empty() {
                self.fb_username.trim()
            } else {
                self.fb_real_name.trim()
            };
            format!("✓ Mirrored from {peer_name}: {disp} (@{})", self.fb_username.trim())
        } else {
            format!("✓ Paired with {peer_name}")
        };
        let edit_lbl = if self.fb_edit_mirrored {
            "Hide details"
        } else {
            "Edit"
        };

        let mut mirrored_card = row::with_capacity(2)
            .spacing(8)
            .align_y(Alignment::Center)
            .push(
                column::with_capacity(2)
                    .spacing(2)
                    .width(Length::Fill)
                    .push(text::body(summary_title))
                    .push(text::caption(
                        "Your UXP fabric membership & hardware recovery vault will carry over automatically into your encrypted home.",
                    )),
            );
        if self.fb_mirrored_authoritative {
            mirrored_card =
                mirrored_card.push(button::text(edit_lbl).on_press(Message::FbToggleEditMirrored));
        }

        col = col.push(
            container(mirrored_card)
                .padding(12)
                .width(Length::Fill)
                .class(theme::Container::Card),
        );

        if self.fb_edit_mirrored || self.fb_username.trim().is_empty() {
            col = col
                .push(text::title4("Full Name"))
                .push(
                    text_input::text_input("e.g. Carlo", &self.fb_real_name)
                        .on_input(Message::FbRealNameChanged),
                )
                .push(text::title4("Username"))
                .push(
                    text_input::text_input("e.g. carlo", &self.fb_username)
                        .on_input(Message::FbUsernameChanged),
                );
        }

        let submit_btn = if self.fb_creating {
            button::suggested("Creating Encrypted Home…")
        } else {
            button::suggested("Finish Setup & Sign In").on_press(Message::FbCreateAccount)
        };

        col = col
            .push(text::title4("Local Login & Home Encryption Password"))
            .push(text::caption(
                "Choose the local password that unlocks this device's LUKS2-encrypted systemd-homed container (never transmitted over the network).",
            ))
            .push(
                text_input::secure_input("Choose a password…", &self.fb_password, None, true)
                    .on_input(Message::FbPasswordChanged),
            )
            .push(
                text_input::secure_input(
                    "Confirm password…",
                    &self.fb_password_confirm,
                    None,
                    true,
                )
                .on_input(Message::FbPasswordConfirmChanged)
                .on_submit(|_| Message::FbCreateAccount),
            );

        if !self.fb_status.is_empty() {
            col = col.push(text::caption(&self.fb_status));
        }

        col.push(submit_btn).into()
    }

    fn view_firstboot_create_new(&self) -> Element<'_, Message> {
        let mut col = column::with_capacity(18)
            .spacing(12)
            .padding(28)
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .push(
                        button::text("← Back")
                            .on_press(Message::FbSelectPath(FirstBootStep::ChoosePath)),
                    ),
            )
            .push(text::title2("Create Your Account"))
            .push(text::caption(
                "Your home folder is stored in its own LUKS2-encrypted systemd-homed container on /mnt/state/home and suspends encryption keys automatically when your laptop sleeps.",
            ));

        if let Some(ref hw) = self.hardware_trust_summary {
            col = col.push(
                container(text::caption(format!("Hardware Trust · {hw}")))
                    .padding(10)
                    .width(Length::Fill)
                    .class(theme::Container::Card),
            );
        }

        let submit_btn = if self.fb_creating {
            button::suggested("Creating Encrypted Home…")
        } else {
            button::suggested("Create Encrypted Account & Continue")
                .on_press(Message::FbCreateAccount)
        };

        col = col
            .push(text::title4("Full Name"))
            .push(
                text_input::text_input("e.g. Carlo", &self.fb_real_name)
                    .on_input(Message::FbRealNameChanged),
            )
            .push(text::title4("Username"))
            .push(
                text_input::text_input("e.g. carlo", &self.fb_username)
                    .on_input(Message::FbUsernameChanged),
            )
            .push(text::title4("Login & Home Encryption Password"))
            .push(
                text_input::secure_input("Choose a password…", &self.fb_password, None, true)
                    .on_input(Message::FbPasswordChanged),
            )
            .push(
                text_input::secure_input(
                    "Confirm password…",
                    &self.fb_password_confirm,
                    None,
                    true,
                )
                .on_input(Message::FbPasswordConfirmChanged)
                .on_submit(|_| Message::FbCreateAccount),
            );

        if !self.fb_status.is_empty() {
            col = col.push(text::caption(&self.fb_status));
        }

        col.push(submit_btn).into()
    }

    fn view_ai_settings(&self) -> Element<'_, Message> {
        let mut col = column::with_capacity(16)
            .spacing(12)
            .padding(24)
            .push(text::title2("MinOS AI Settings · 2 of 2"))
            .push(
                checkbox(self.ai_enabled)
                    .label("Enable MinOS AI assistant, right-side chat drawer & smart intents")
                    .on_toggle(Message::ToggleAiEnabled),
            );

        if !self.ai_enabled {
            return col
                .push(text::caption(
                    "AI features are disabled. The launcher will run purely as a fast COSMIC app/window/file/calculator launcher, and the right-side chat panel is hidden.",
                ))
                .push(
                    row::with_capacity(2)
                        .spacing(8)
                        .push(
                            button::text("Back · Device & Fabric")
                                .on_press(Message::SettingsBack),
                        )
                        .push(button::suggested("Save").on_press(Message::SaveSettings)),
                )
                .into();
        }

        let providers = row::with_capacity(3)
            .spacing(8)
            .push(provider_btn(
                "Google Gemini",
                ProviderKind::Gemini,
                self.provider,
            ))
            .push(provider_btn(
                "Anthropic Claude",
                ProviderKind::Claude,
                self.provider,
            ))
            .push(provider_btn(
                "OpenAI / Compatible",
                ProviderKind::OpenAiCompatible,
                self.provider,
            ));

        col = col
            .push(text::caption(
                "Your API key stays private (0600) in ~/.config/minos/agent.json. If your fabric is connected, you can copy keys on another device and paste them right here.",
            ))
            .push(text::title4("Step 1 · Choose Provider"))
            .push(providers)
            .push(text::title4("Step 2 · Connect API Key"))
            .push(
                text_input::secure_input("Paste API key…", &self.api_key, None, true)
                    .on_input(Message::ApiKeyChanged),
            )
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .push(
                        text_input::text_input("Model", &self.model_name)
                            .on_input(Message::ModelChanged),
                    )
                    .push(button::standard("Test Connection").on_press(Message::TestConnection)),
            )
            .push(text::caption(&self.test_status))
            .push(text::title4("Step 3 · Trust & Voice Defaults"))
            .push(
                checkbox(self.auto_intent)
                    .label("Automatic intent detection (always shows what Enter does)")
                    .on_toggle(Message::ToggleAutoIntent),
            )
            .push(
                checkbox(self.confirm_comms)
                    .label("Always confirm before placing calls or sending messages")
                    .on_toggle(Message::ToggleConfirmComms),
            )
            .push(
                checkbox(self.voice_offload)
                    .label("Voice: local-first with automatic UXP offload")
                    .on_toggle(Message::ToggleVoiceOffload),
            )
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .push(
                        button::text("Back · Device & Fabric")
                            .on_press(Message::SettingsBack),
                    )
                    .push(
                        button::suggested("Save & Open Launcher").on_press(Message::SaveSettings),
                    ),
            );
        col.into()
    }

    fn view_uxp_settings(&self) -> Element<'_, Message> {
        let mode_btn = |label: &'static str, m: UxpSetupMode| -> Element<'static, Message> {
            if self.uxp_mode == m {
                button::suggested(label)
                    .on_press(Message::UxpModeSelected(m))
                    .into()
            } else {
                button::standard(label)
                    .on_press(Message::UxpModeSelected(m))
                    .into()
            }
        };

        let mut content = column::with_capacity(18)
            .spacing(12)
            .padding(24)
            .push(text::title2("This Device & Your Fabric · 1 of 2"))
            .push(text::caption(
                "MinOS creates a private device key that stays on this machine (~/.config/minos/uxp-identity.json, 0600). Connecting your fabric enables shared clipboard, automatic LUKS2 & Secure Boot vault escrow, and personal UXP OS updates.",
            ));

        if let Some(ref hw) = self.hardware_trust_summary {
            content = content.push(
                container(text::caption(format!("Hardware Trust · {hw}")))
                    .padding(10)
                    .width(Length::Fill)
                    .class(theme::Container::Card),
            );
        }

        content = content
            .push(text::title4("Device name"))
            .push(
                text_input::text_input("e.g. minos-desktop", &self.uxp_device_name)
                    .on_input(Message::UxpDeviceNameChanged),
            )
            .push(text::title4("Fabric"))
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .push(mode_btn("Start a new fabric here", UxpSetupMode::Standalone))
                    .push(mode_btn("Join an existing fabric", UxpSetupMode::Join)),
            );

        match self.uxp_mode {
            UxpSetupMode::Standalone => {
                content = content.push(text::caption(
                    "This device becomes the first admin. The fabric root key is written to uxp-fabric-root.json — move it offline afterwards.",
                ));
                let create_label = if self.uxp_identity.is_some() {
                    "Re-create identity"
                } else {
                    "Create device identity"
                };
                content = content
                    .push(button::standard(create_label).on_press(Message::UxpCreateIdentity));
            }
            UxpSetupMode::Join => {
                let toggle_label = if self.uxp_pairing_active {
                    "Stop Pairing Mode"
                } else {
                    "Open Pairing Mode"
                };
                content = content
                    .push(text::caption(
                        "Open Pairing Mode on your other device (e.g. UXP on your Mac), then select it below. Confirm the 6-digit code on both screens.",
                    ))
                    .push(button::standard(toggle_label).on_press(Message::UxpTogglePairingMode));

                if self.uxp_pairing_active {
                    if self.uxp_pairing_candidates.is_empty() {
                        content = content.push(text::caption("Searching for devices in Pairing Mode…"));
                    } else {
                        for cand in &self.uxp_pairing_candidates {
                            let short_id: String = cand.device_id.chars().take(12).collect();
                            let meta = format!("{short_id} · {}", friendly_medium(&cand.medium));
                            let mut cand_row = row::with_capacity(2)
                                .spacing(8)
                                .align_y(Alignment::Center)
                                .push(
                                    column::with_capacity(2)
                                        .spacing(2)
                                        .width(Length::Fill)
                                        .push(text::body(&cand.device_name))
                                        .push(text::caption(meta)),
                                );
                            if self.uxp_local_can_invite || cand.can_invite || cand.role == "invite"
                            {
                                let pair_btn = if self.uxp_joining {
                                    button::suggested("Pairing…")
                                } else {
                                    button::suggested("Pair")
                                        .on_press(Message::UxpPairCandidate(cand.device_id.clone()))
                                };
                                cand_row = cand_row.push(pair_btn);
                            } else {
                                cand_row = cand_row
                                    .push(text::caption("Set a UXP PIN on one device first"));
                            }
                            content = content.push(cand_row);
                        }
                    }
                }

                for qs in &self.uxp_pending_quick_starts {
                    content = content.push(
                        container(host_approval_card_view(
                            &qs.joiner_device_name,
                            &qs.sas,
                            true,
                            Message::UxpDecideQuickStartHost(qs.session_id.clone(), true),
                            Message::UxpDecideQuickStartHost(qs.session_id.clone(), false),
                        ))
                        .padding(12)
                        .width(Length::Fill)
                        .class(theme::Container::Card),
                    );
                }
                for enrol in &self.uxp_pending_enrols {
                    content = content.push(
                        container(host_approval_card_view(
                            &enrol.device_name,
                            &enrol.sas,
                            false,
                            Message::UxpDecidePendingEnrol(enrol.id.clone(), true),
                            Message::UxpDecidePendingEnrol(enrol.id.clone(), false),
                        ))
                        .padding(12)
                        .width(Length::Fill)
                        .class(theme::Container::Card),
                    );
                }

                let link_toggle = if self.uxp_show_manual_invite {
                    "Hide manual invite link"
                } else {
                    "Paste invite link instead"
                };
                content = content
                    .push(button::text(link_toggle).on_press(Message::UxpToggleManualInvite));

                if self.uxp_show_manual_invite {
                    let link_btn = if self.uxp_joining {
                        button::standard("Connecting…")
                    } else {
                        button::standard("Join with Link").on_press(Message::UxpCreateIdentity)
                    };
                    content = content
                        .push(
                            text_input::text_input("uxp-enrol:…", &self.uxp_invite)
                                .on_input(Message::UxpInviteChanged),
                        )
                        .push(link_btn);
                }
            }
        }

        content = content.push(text::caption(&self.uxp_status));

        if let Some(code) = &self.uxp_join_code {
            content = content.push(join_code_view(code));
        }

        content
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .push(button::text("Close").on_press(Message::CloseSettings))
                    .push(
                        button::suggested("Next · AI Assistant")
                            .on_press(Message::SettingsNext),
                    ),
            )
            .into()
    }
}

fn is_socket_unavailable(err: &str) -> bool {
    err.contains("No such file") || err.contains("Connection refused") || err.contains("not found")
}

fn friendly_medium(medium: &str) -> &'static str {
    match medium {
        "ble" => "Bluetooth",
        "mdns" | "lan" => "Local Wi-Fi",
        "network" => "Network",
        "nfc" => "NFC",
        "wifi_aware" => "Wi-Fi Aware",
        _ => "Nearby",
    }
}

/// The confirmation code of a join. After a Bluetooth quick start the user also answers here: a fake
/// host would "approve" on its own, so approval on the other device proves nothing to this one.
fn join_code_view(code: &JoinCode) -> Element<'_, Message> {
    let mut col = column::with_capacity(3)
        .spacing(8)
        .push(text::title3(format!("Confirmation code: {}", code.sas)));
    if code.needs_confirmation {
        col = col
            .push(text::caption(
                "Does your other device show the same code? If not, someone nearby may be interfering.",
            ))
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .push(
                        button::suggested("Same code").on_press(Message::UxpConfirmJoinCode(true)),
                    )
                    .push(
                        button::destructive("Different")
                            .on_press(Message::UxpConfirmJoinCode(false)),
                    ),
            );
    } else {
        col = col.push(text::caption(
            "Check that this 6-digit code matches the approval prompt on your other device.",
        ));
    }
    col.into()
}

fn host_approval_card_view<'a>(
    peer_name: &'a str,
    sas: &'a str,
    via_ble: bool,
    on_approve: Message,
    on_decline: Message,
) -> Element<'a, Message> {
    let channel = if via_ble { "Bluetooth" } else { "Wi-Fi" };
    column::with_capacity(3)
        .spacing(8)
        .push(text::title3(format!(
            "Pair {peer_name} ({channel}) · Code: {sas}"
        )))
        .push(text::caption(
            "Confirm only if your other device displays this exact 6-digit code.",
        ))
        .push(
            row::with_capacity(2)
                .spacing(8)
                .push(button::suggested("Same code — Approve").on_press(on_approve))
                .push(button::destructive("Different — Decline").on_press(on_decline)),
        )
        .into()
}

fn start_pairing_task(device_name: &str) -> Task<Message> {
    let dev_name = device_name.trim().to_string();
    cosmic::task::future(async move {
        let sock = default_agent_socket();
        let sock_for_start = sock.clone();
        let res = tokio::task::spawn_blocking(move || {
            let arg = if dev_name.is_empty() {
                None
            } else {
                Some(dev_name.as_str())
            };
            start_pairing_via_socket(&sock_for_start, "invite", 120, arg)
        })
        .await;
        let msg = match res {
            Ok(Ok(mut status)) => {
                let _ = scan_ble_quickstart_candidates(&sock).await;
                if let Some(refreshed) = pairing_status_via_socket(&sock) {
                    status = refreshed;
                }
                Message::UxpPairingUpdated(Ok(status))
            }
            Ok(Err(e)) => Message::UxpPairingUpdated(Err(e.to_string())),
            Err(e) => Message::UxpPairingUpdated(Err(e.to_string())),
        };
        cosmic::Action::App(msg)
    })
}

fn stop_pairing_task() -> Task<Message> {
    cosmic::task::future(async move {
        stop_ble_quickstart_scan().await;
        let _ = tokio::task::spawn_blocking(move || {
            let _ = stop_pairing_via_socket(&default_agent_socket());
        })
        .await;
        cosmic::Action::App(Message::UxpPairingUpdated(Ok(PairingStatus {
            active: false,
            role: None,
            expires_at: None,
            candidates: Vec::new(),
        })))
    })
}

fn spawn_ble_quickstart_pair_task(
    candidate: PairingCandidate,
    joiner_name: String,
) -> Task<Message> {
    cosmic::task::future(async move {
        let sock = default_agent_socket();
        let name_opt = if joiner_name.is_empty() {
            None
        } else {
            Some(joiner_name.as_str())
        };
        let join_res = execute_ble_quickstart_pair(candidate, name_opt, &sock).await;
        let msg = match join_res {
            Ok(val) => {
                let sock_status = sock.clone();
                let summary = tokio::task::spawn_blocking(move || {
                    agent_status_via_socket(&sock_status).ok()
                })
                .await
                .ok()
                .flatten();
                let peer = val
                    .get("joined_peer")
                    .and_then(|v| v.as_str())
                    .unwrap_or("fabric peer")
                    .to_string();
                let peer_id = val
                    .get("device_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let fabric_id = val
                    .get("fabric_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                Message::UxpJoinFinished(Ok((peer, peer_id, fabric_id, summary)))
            }
            Err(e) => Message::UxpJoinFinished(Err(e.to_string())),
        };
        cosmic::Action::App(msg)
    })
}

fn spawn_ble_quickstart_join_task(host_device_id: String, joiner_name: String) -> Task<Message> {
    cosmic::task::future(async move {
        let sock = default_agent_socket();
        let name_opt = if joiner_name.is_empty() {
            None
        } else {
            Some(joiner_name.as_str())
        };
        let join_res = execute_ble_quickstart_join(&host_device_id, name_opt, &sock).await;
        let msg = match join_res {
            Ok(val) => {
                let sock_status = sock.clone();
                let summary = tokio::task::spawn_blocking(move || {
                    agent_status_via_socket(&sock_status).ok()
                })
                .await
                .ok()
                .flatten();
                let peer = val
                    .get("joined_peer")
                    .and_then(|v| v.as_str())
                    .unwrap_or("fabric peer")
                    .to_string();
                let peer_id = val
                    .get("device_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let fabric_id = val
                    .get("fabric_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                Message::UxpJoinFinished(Ok((peer, peer_id, fabric_id, summary)))
            }
            Err(e) => Message::UxpJoinFinished(Err(e.to_string())),
        };
        cosmic::Action::App(msg)
    })
}

fn format_consent_args_preview(args: &serde_json::Value) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(obj) = args.as_object() {
        for key in ["command", "cwd", "to", "path", "body"] {
            if let Some(val) = obj.get(key) {
                let rendered = match val {
                    serde_json::Value::String(s) => s.trim().to_string(),
                    other => other.to_string(),
                };
                if !rendered.is_empty() {
                    parts.push(format!("{key}: {rendered}"));
                }
            }
        }
        if parts.is_empty() && !obj.is_empty() {
            if let Ok(raw) = serde_json::to_string(obj) {
                parts.push(raw);
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(truncate_chars(&parts.join(" · "), 160))
    }
}

fn spawn_join_rpc_task<F>(op: F) -> Task<Message>
where
    F: FnOnce() -> Result<serde_json::Value, crate::uxp_identity::IdentityError> + Send + 'static,
{
    cosmic::task::future(async move {
        let res = tokio::task::spawn_blocking(move || {
            let val = op()?;
            let summary = agent_status_via_socket(&default_agent_socket()).ok();
            Ok::<_, crate::uxp_identity::IdentityError>((val, summary))
        })
        .await;
        let msg = match res {
            Ok(Ok((val, summary))) => {
                let peer = val
                    .get("joined_peer")
                    .and_then(|v| v.as_str())
                    .unwrap_or("fabric peer")
                    .to_string();
                let peer_id = val
                    .get("device_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let fabric_id = val
                    .get("fabric_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                Message::UxpJoinFinished(Ok((peer, peer_id, fabric_id, summary)))
            }
            Ok(Err(e)) => Message::UxpJoinFinished(Err(e.to_string())),
            Err(e) => Message::UxpJoinFinished(Err(e.to_string())),
        };
        cosmic::Action::App(msg)
    })
}

fn identity_summary(id: &UxpIdentity) -> String {
    match &id.fabric {
        FabricMembership::Standalone { fabric_id, .. } => format!(
            "✓ {} is {} · admin of new fabric {}",
            id.device_name,
            id.short_device_id(),
            fabric_id.chars().take(12).collect::<String>()
        ),
        FabricMembership::PendingEnrol {
            admin_device_id,
            endpoints,
            ..
        } => format!(
            "✓ {} is {} · waiting to enrol with {} at {}:{}",
            id.device_name,
            id.short_device_id(),
            admin_device_id.chars().take(12).collect::<String>(),
            endpoints.first().map(|e| e.addr.as_str()).unwrap_or("?"),
            endpoints.first().map(|e| e.port).unwrap_or(0)
        ),
        FabricMembership::Enrolled { peer_name, .. } => format!(
            "✓ {} is {} · connected to {}",
            id.device_name,
            id.short_device_id(),
            peer_name
        ),
    }
}

fn provider_btn(
    label: &'static str,
    kind: ProviderKind,
    current: ProviderKind,
) -> Element<'static, Message> {
    if kind == current {
        button::suggested(label)
            .on_press(Message::SelectProvider(kind))
            .into()
    } else {
        button::standard(label)
            .on_press(Message::SelectProvider(kind))
            .into()
    }
}

fn control_socket_path() -> PathBuf {
    uxp_mcp_bridge::control::default_control_socket_path().unwrap_or_else(|e| {
        tracing::warn!(error = %e, "failed to resolve uxp-mcp-bridge control socket path");
        PathBuf::new()
    })
}

fn match_installed_apps(apps: &[DesktopApp], query: &str) -> Vec<SearchResult> {
    let q = query.trim().to_lowercase();
    if q.is_empty() || q.starts_with('>') || q.contains('@') || q.contains('!') {
        return Vec::new();
    }
    let mut ranked: Vec<(u8, usize, &DesktopApp)> = apps
        .iter()
        .enumerate()
        .filter_map(|(idx, app)| {
            let name = app.name.to_lowercase();
            let id = app.id.to_lowercase();
            let rank = if name == q || id == q {
                0
            } else if name.starts_with(&q) || id.starts_with(&q) {
                1
            } else if name.contains(&q) || id.contains(&q) {
                2
            } else {
                return None;
            };
            Some((rank, idx, app))
        })
        .collect();
    ranked.sort_by_key(|(rank, _, app)| (*rank, app.name.to_lowercase()));
    ranked
        .into_iter()
        .take(5)
        .map(|(_, idx, app)| SearchResult {
            id: idx as u32,
            name: app.name.clone(),
            description: app.comment.clone(),
            icon: app.icon.clone().map(IconSource::Plain),
        })
        .collect()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

/// Round the blur behind a surface like the `Dialog` container that fills it. libcosmic does this
/// only for the surfaces it creates itself.
fn round_blur(id: window::Id) -> Task<Message> {
    let [top_left, top_right, bottom_right, bottom_left] = theme::active()
        .cosmic()
        .corner_radii
        .radius_m
        .map(|r| r.round() as u32);
    corner_radius(
        id,
        Some(CornerRadius {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }),
    )
    .discard()
}

fn sample_btn(sample: &'static str) -> Element<'static, Message> {
    button::text(sample)
        .on_press(Message::FillSample(sample.into()))
        .into()
}

fn read_hardware_trust_summary() -> Option<String> {
    for p in [
        "/run/minos/hardware-trust.json",
        "/mnt/state/persist/current/var/lib/uxp/hardware-trust.json",
    ] {
        if let Ok(raw) = std::fs::read_to_string(p)
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw)
        {
            let sb = match v
                .get("secure_boot_posture")
                .and_then(|s| s.as_str())
                .unwrap_or("uninitialized")
            {
                "enrolled_custom" => "Secure Boot Enrolled (Device Key)",
                "staged_for_setup_mode" => "Secure Boot Staged (/boot/loader/keys/auto)",
                "generated_local_only" => "Device Keys Ready",
                _ => "Secure Boot Uninitialized",
            };
            let tpm = if v
                .get("tpm2_sealed")
                .and_then(|b| b.as_bool())
                .unwrap_or(false)
            {
                "TPM 2.0 Sealed"
            } else {
                "Disk not sealed: run sudo minos-reseal-tpm2"
            };
            let vault = if v
                .get("recovery_key_escrowed")
                .and_then(|b| b.as_bool())
                .unwrap_or(false)
            {
                "Recovery Vault Escrowed to UXP"
            } else if v
                .get("has_recovery_key")
                .and_then(|b| b.as_bool())
                .unwrap_or(false)
            {
                "Recovery Vault Ready (Escrows on UXP Pair)"
            } else {
                "Local Keyring"
            };
            return Some(format!("{sb} · {tpm} · {vault}"));
        }
    }
    None
}

/// Shown as a notification because the launcher's status line is replaced by the next result.
fn notify_refusal(notice: String) {
    let body = notice.replace(['<', '>', '&'], "");
    std::thread::spawn(move || {
        let _ = std::process::Command::new("notify-send")
            .args(["--app-name", "MinOS", "Another device refused", &body])
            .status();
    });
}

fn mirror_firstboot_profile_task(peer_name: String) -> Task<Message> {
    cosmic::task::future(async move {
        let profile = tokio::task::spawn_blocking(move || {
            let mut prof = mirror_profile_via_socket(&default_agent_socket(), Some(&peer_name));
            if let Some(ble_hint) = take_latest_ble_owner_hint() {
                if !prof.authoritative_user
                    && let Some(u) = ble_hint.username
                {
                    prof.username = Some(u);
                    prof.authoritative_user = true;
                }
                if prof.real_name.is_none()
                    && let Some(r) = ble_hint.real_name
                {
                    prof.real_name = Some(r);
                }
            }
            prof
        })
        .await
        .unwrap_or_default();
        cosmic::Action::App(Message::FbProfileMirrored(profile))
    })
}

fn refresh_firstboot_network_task(force_wifi_scan: bool) -> Task<Message> {
    cosmic::task::future(async move {
        let (summary, nets) = tokio::task::spawn_blocking(move || {
            let sum = query_network_summary();
            let wifi = if force_wifi_scan || (!sum.online && sum.wifi_available) {
                Some(scan_wifi_networks(force_wifi_scan))
            } else {
                None
            };
            (sum, wifi)
        })
        .await
        .unwrap_or_else(|e| (NetworkSummary::default(), Some(Err(e.to_string()))));
        cosmic::Action::App(Message::FbNetworkUpdated(summary, nets))
    })
}

fn connect_firstboot_wifi_task(ssid: String, password: String) -> Task<Message> {
    cosmic::task::future(async move {
        let res = tokio::task::spawn_blocking(move || connect_wifi_network(&ssid, &password))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        cosmic::Action::App(Message::FbWifiConnected(res))
    })
}

fn spawn_publish_local_profile(
    ai_enabled: bool,
    provider: ProviderKind,
    model_name: String,
    auto_intent: bool,
    confirm_comms: bool,
    voice_offload: bool,
) {
    tokio::task::spawn_blocking(move || {
        let (username, real_name) = detect_local_user_profile();
        if username.is_none() && real_name.is_none() {
            return;
        }
        let prof = MirroredFabricProfile {
            username: username.clone(),
            real_name: real_name.or(username),
            source_peer: None,
            authoritative_user: true,
            ai_enabled: Some(ai_enabled),
            ai_provider: serde_json::to_value(provider)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string)),
            ai_model: Some(model_name),
            auto_intent: Some(auto_intent),
            confirm_comms: Some(confirm_comms),
            voice_offload: Some(voice_offload),
        };
        let _ = publish_profile_via_socket(&default_agent_socket(), &prof);
    });
}

fn trigger_hardware_vault_escrow_task() -> Task<Message> {
    cosmic::task::future(async move {
        let summary = tokio::task::spawn_blocking(|| {
            let _ = std::process::Command::new("systemctl")
                .args(["start", "minos-vault-escrow.service"])
                .status();
            read_hardware_trust_summary()
        })
        .await
        .ok()
        .flatten();
        cosmic::Action::App(Message::HardwareVaultEscrowed(summary))
    })
}

#[cfg(unix)]
fn request_firstboot_account_creation(
    username: &str,
    real_name: &str,
    password: &str,
    adopt_uxp_pairing: bool,
) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    let sock_path = std::env::var("MINOS_SETUP_SOCK")
        .unwrap_or_else(|_| "/run/minos-setup/setup.sock".into());
    let mut stream = UnixStream::connect(&sock_path)
        .map_err(|e| format!("Setup service unreachable ({sock_path}): {e}"))?;
    let payload = serde_json::json!({
        "username": username,
        "real_name": real_name,
        "password": password,
        "adopt_uxp_pairing": adopt_uxp_pairing,
    });
    let mut line = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("Failed sending setup request: {e}"))?;
    stream.flush().ok();

    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(|e| format!("Failed reading setup reply: {e}"))?;
    let v: serde_json::Value =
        serde_json::from_str(reply.trim()).map_err(|e| format!("Invalid setup reply: {e}"))?;
    if v.get("ok").and_then(|b| b.as_bool()) == Some(true) {
        Ok(())
    } else {
        let err = v
            .get("error")
            .and_then(|s| s.as_str())
            .unwrap_or("Account creation failed");
        Err(err.to_string())
    }
}

#[cfg(not(unix))]
fn request_firstboot_account_creation(
    _username: &str,
    _real_name: &str,
    _password: &str,
    _adopt_uxp_pairing: bool,
) -> Result<(), String> {
    Err("Unix domain sockets required".into())
}

/// Detect whether at least one physical typing keyboard is currently connected via Linux sysfs
/// (`/sys/class/input/event*/device`), ignoring virtual keyboards (`wvkbd`, `BUS_VIRTUAL`),
/// power/sleep buttons, and hotkeys.
fn detect_physical_keyboard() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/input") else {
        return true;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("event") {
            continue;
        }
        let dev_dir = entry.path().join("device");
        let Ok(key_caps) = std::fs::read_to_string(dev_dir.join("capabilities/key")) else {
            continue;
        };
        let dev_name = std::fs::read_to_string(dev_dir.join("name"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        const IGNORED: &[&str] = &[
            "virtual", "wvkbd", "power", "sleep", "video", "consumer", "hotkey", "wmi", "acpi",
            "gpio", "button", "avrcp",
        ];
        if IGNORED.iter().any(|tok| dev_name.contains(tok)) {
            continue;
        }
        let bustype = std::fs::read_to_string(dev_dir.join("id/bustype"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if bustype == "0006" {
            continue;
        }
        let Some(last_word) = key_caps.split_whitespace().last() else {
            continue;
        };
        let low32 = if last_word.len() > 8 {
            &last_word[last_word.len() - 8..]
        } else {
            last_word
        };
        if let Ok(bits) = u32::from_str_radix(low32, 16)
            && (bits & 0x1003_0000) == 0x1003_0000
        {
            return true;
        }
    }
    false
}

pub fn run(flags: LaunchFlags) -> cosmic::iced::Result {
    let settings = Settings::default()
        .no_main_window(true)
        .is_daemon(true)
        .exit_on_close(false)
        .transparent(true);
    cosmic::app::run_single_instance::<MinosApp>(settings, flags)
}

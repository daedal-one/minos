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
use crate::chat::{ChatRole, ChatStore};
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
    EnrolInvite, FabricMembership, PairingCandidate, PairingStatus, UxpIdentity, active_join_sas,
    default_agent_socket, join_via_agent_socket, pair_peer_via_socket, pairing_status_via_socket,
    start_pairing_via_socket, stop_pairing_via_socket,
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
use cosmic::iced::platform_specific::shell::commands::layer_surface::{
    Anchor, KeyboardInteractivity, Layer, destroy_layer_surface, get_layer_surface,
};
use cosmic::iced::{Alignment, Event, Length, Limits, Size, Subscription, window};
use cosmic::theme;
use cosmic::widget::{
    Id as WidgetId, button, checkbox, column, container, icon, row, scrollable, text, text_input,
};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use uxp_mcp_bridge::providers::cosmic::CosmicProvider;
use uxp_mcp_bridge::providers::ToolProvider;
use uxp_mcp_bridge::providers::sys::{DesktopApp, discover_desktop_apps, launch_desktop_app};

const APP_ID: &str = "com.minos.Launcher";
const LAUNCHER_WIDTH: u32 = 680;
const LAUNCHER_HEIGHT: u32 = 480;
const DRAWER_WIDTH: u32 = 420;
const DRAWER_EXCLUSIVE_ZONE: i32 = 432;
const EDGE_TAB_WIDTH: u32 = 16;
const EDGE_TAB_HEIGHT: u32 = 88;

#[derive(Debug, Clone, Default)]
pub struct LaunchFlags {
    pub background: bool,
    pub settings: bool,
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
    Ai,
    Uxp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UxpSetupMode {
    Standalone,
    Join,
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
    uxp_join_sas: Option<String>,
    uxp_pairing_active: bool,
    uxp_pairing_candidates: Vec<PairingCandidate>,
    uxp_show_manual_invite: bool,
    uxp_identity: Option<UxpIdentity>,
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
    UxpPollPairing,
    UxpPairCandidate(String),
    UxpToggleManualInvite,
    UxpJoinFinished(Result<(String, String, String), String>),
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
    // Right-Side Assistant Drawer
    OpenDrawer,
    HideDrawer,
    ToggleHistory,
    NewChat,
    SelectChat(String),
    DeleteChat(String),
    ChatInputChanged(String),
    SubmitChat,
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

        let page = if !is_configured && uxp_identity.is_some() {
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
            uxp_mode: UxpSetupMode::Standalone,
            uxp_invite: String::new(),
            uxp_status,
            uxp_joining: false,
            uxp_join_sas: None,
            uxp_pairing_active: false,
            uxp_pairing_candidates: Vec::new(),
            uxp_show_manual_invite: false,
            uxp_identity,
            query: String::new(),
            inline_status: String::new(),
            working: false,
            pending_query: None,
            pending_consent: None,
            installed_apps: discover_desktop_apps(),
            pop_bridge: PopLauncherBridge::spawn().ok(),
            pop_results: Vec::new(),
            focus_tracker: spawn_focus_tracker(),
            active_window: FocusedWindow::default(),
            hud_actions: Vec::new(),
            selected_index: 0,
            search_seq: 0,
            chat_store: ChatStore::load_from(&ChatStore::default_path()),
            chat_input: String::new(),
            show_history: false,
        };

        let mut tasks = Vec::new();
        if app.ai_enabled {
            tasks.push(app.show_edge_tab());
        }
        if flags.settings || !is_configured {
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
        if self.uxp_joining || self.uxp_pairing_active {
            let interval_ms = if self.uxp_joining { 400 } else { 800 };
            subs.push(
                cosmic::iced::time::every(Duration::from_millis(interval_ms))
                    .map(|_| Message::UxpPollPairing),
            );
        }
        if self.launcher_surface.is_some() || self.drawer_surface.is_some() {
            subs.push(event::listen_with(|ev, _status, win_id| match ev {
                Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => match key {
                    Key::Named(Named::ArrowDown) => Some(Message::SelectNext),
                    Key::Named(Named::ArrowUp) => Some(Message::SelectPrev),
                    Key::Named(Named::Escape) => Some(Message::EscapePressed),
                    Key::Named(Named::Enter) if modifiers.shift() => Some(Message::ForceAskAi),
                    _ => None,
                },
                Event::Window(window::Event::Focused) => Some(Message::SurfaceFocused(win_id)),
                Event::Window(window::Event::Unfocused) => Some(Message::SurfaceUnfocused(win_id)),
                _ => None,
            }));
        }
        Subscription::batch(subs)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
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
                    self.uxp_join_sas = None;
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
                    if status.active && !self.uxp_joining {
                        self.uxp_status =
                            "Pairing Mode open — select a device below when it appears.".into();
                    }
                }
                Err(err) => {
                    self.uxp_pairing_active = false;
                    self.uxp_pairing_candidates.clear();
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
                self.uxp_joining = true;
                self.uxp_join_sas = None;
                self.uxp_status = "Connecting to selected device…".into();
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
                    UxpSetupMode::Standalone => UxpIdentity::create_standalone(name, &path),
                    UxpSetupMode::Join => EnrolInvite::parse(&self.uxp_invite)
                        .and_then(|inv| UxpIdentity::create_joining(name, &inv)),
                };
                match created.and_then(|id| id.save_to(&path).map(|()| id)) {
                    Ok(id) => {
                        if self.uxp_mode == UxpSetupMode::Join {
                            self.uxp_identity = Some(id);
                            self.uxp_joining = true;
                            self.uxp_join_sas = None;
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
            Message::UxpPollPairing => {
                let sock = default_agent_socket();
                if self.uxp_pairing_active {
                    if let Some(status) = pairing_status_via_socket(&sock) {
                        self.uxp_pairing_active = status.active;
                        self.uxp_pairing_candidates = status.candidates;
                    }
                }
                if self.uxp_joining {
                    if let Some(sas) = active_join_sas(&sock) {
                        self.uxp_join_sas = Some(sas);
                        self.uxp_status = "Waiting for approval on your other device…".into();
                    }
                }
            }
            Message::UxpJoinFinished(res) => {
                self.uxp_joining = false;
                self.uxp_join_sas = None;
                match res {
                    Ok((peer, peer_id, fabric_id)) => {
                        self.uxp_pairing_active = false;
                        self.uxp_pairing_candidates.clear();
                        let name = if self.uxp_device_name.trim().is_empty() {
                            UxpIdentity::default_device_name()
                        } else {
                            self.uxp_device_name.trim().to_string()
                        };
                        if let Ok(id) = UxpIdentity::create_enrolled(&name, &fabric_id, &peer, &peer_id) {
                            let _ = id.save_to(&UxpIdentity::default_path());
                            self.uxp_identity = Some(id);
                        }
                        self.uxp_status = format!(
                            "✓ Connected to {peer} — clipboard sync is active. Copy keys on {peer} and paste them in the next step."
                        );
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
                if self.working {
                    return Task::none();
                }
                return self.activate_unified_row(self.selected_index);
            }
            Message::ActivateRow(idx) => {
                return self.activate_unified_row(idx);
            }
            Message::IntentOutcome(target, intent, outcome) => {
                self.working = false;
                match outcome {
                    Ok(AgentOutcome::Answered(a)) => {
                        self.pending_consent = None;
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
                        let msg = format!(
                            "⚠ Confirm {tool} on @{peer} ({requested_scope}): {reason}"
                        );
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
        let h = LAUNCHER_HEIGHT as f32;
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
            size: Some((Some(LAUNCHER_WIDTH), Some(LAUNCHER_HEIGHT))),
            exclusive_zone: 0,
            size_limits: Limits::NONE
                .min_width(w)
                .max_width(w)
                .min_height(h)
                .max_height(h),
        });
        Task::batch([
            create.chain(text_input::focus(self.query_input_id.clone())),
            load_hud,
        ])
    }

    fn hide_launcher(&mut self) -> Task<Message> {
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
        if !self.ai_enabled || self.edge_tab_surface.is_some() || self.drawer_surface.is_some() {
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

    fn open_settings_window(&mut self) -> Task<Message> {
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
        top = top
            .push(
                text_input::search_input(placeholder, &self.query)
                    .id(self.query_input_id.clone())
                    .on_input(Message::QueryChanged)
                    .on_submit(|_| Message::SubmitQuery),
            )
            .push(
                button::icon(icon::from_name("preferences-system-symbolic"))
                    .on_press(Message::OpenSettings),
            );

        let mut col = column::with_capacity(8).spacing(10).padding(16).push(top);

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
                .push(sample_btn("What installed apps do we have?"));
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
                    col = col.push(consent_row);
                }
            }
            col = col.push(button::text("Clear").on_press(Message::ClearInline));
        }

        container(col)
            .class(theme::Container::Dialog(false))
            .width(Length::Fill)
            .height(Length::Shrink)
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
                    msgs = msgs.push(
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
            SettingsPage::Uxp => self.view_uxp_settings(),
            SettingsPage::Ai => self.view_ai_settings(),
        };
        container(scrollable(inner).width(Length::Fill).height(Length::Fill))
            .class(theme::Container::Background)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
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

        let mut content = column::with_capacity(16)
            .spacing(12)
            .padding(24)
            .push(text::title2("This Device & Your Fabric · 1 of 2"))
            .push(text::caption(
                "MinOS creates a private device key that stays on this machine (~/.config/minos/uxp-identity.json, 0600). Connecting your fabric first enables shared clipboard so you can paste API keys in the next step.",
            ))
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
                            if cand.role == "invite" {
                                let pair_btn = if self.uxp_joining {
                                    button::suggested("Pairing…")
                                } else {
                                    button::suggested("Pair")
                                        .on_press(Message::UxpPairCandidate(cand.device_id.clone()))
                                };
                                cand_row = cand_row.push(pair_btn);
                            } else {
                                cand_row = cand_row.push(text::caption("Looking to join"));
                            }
                            content = content.push(cand_row);
                        }
                    }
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

        if let Some(sas) = &self.uxp_join_sas {
            content = content
                .push(text::title3(format!("Confirmation code: {sas}")))
                .push(text::caption(
                    "Check that this 6-digit code matches the approval prompt on your other device.",
                ));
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

fn start_pairing_task(device_name: &str) -> Task<Message> {
    let dev_name = device_name.trim().to_string();
    cosmic::task::future(async move {
        let res = tokio::task::spawn_blocking(move || {
            let arg = if dev_name.is_empty() {
                None
            } else {
                Some(dev_name.as_str())
            };
            start_pairing_via_socket(&default_agent_socket(), "join", 120, arg)
        })
        .await;
        let msg = match res {
            Ok(Ok(status)) => Message::UxpPairingUpdated(Ok(status)),
            Ok(Err(e)) => Message::UxpPairingUpdated(Err(e.to_string())),
            Err(e) => Message::UxpPairingUpdated(Err(e.to_string())),
        };
        cosmic::Action::App(msg)
    })
}

fn stop_pairing_task() -> Task<Message> {
    cosmic::task::future(async move {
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

fn spawn_join_rpc_task<F>(op: F) -> Task<Message>
where
    F: FnOnce() -> Result<serde_json::Value, crate::uxp_identity::IdentityError> + Send + 'static,
{
    cosmic::task::future(async move {
        let res = tokio::task::spawn_blocking(op).await;
        let msg = match res {
            Ok(Ok(val)) => {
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
                Message::UxpJoinFinished(Ok((peer, peer_id, fabric_id)))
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
    std::env::var("XDG_RUNTIME_DIR")
        .map(|d| PathBuf::from(d).join("minos/uxp-mcp-bridge.sock"))
        .unwrap_or_else(|_| PathBuf::from("/tmp/minos-bridge.sock"))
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

fn sample_btn(sample: &'static str) -> Element<'static, Message> {
    button::text(sample)
        .on_press(Message::FillSample(sample.into()))
        .into()
}

pub fn run(flags: LaunchFlags) -> cosmic::iced::Result {
    let settings = Settings::default()
        .no_main_window(true)
        .is_daemon(true)
        .exit_on_close(false)
        .transparent(true);
    cosmic::app::run_single_instance::<MinosApp>(settings, flags)
}

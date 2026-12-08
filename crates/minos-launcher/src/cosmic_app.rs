//! Native `libcosmic` daemon hosting four purpose-built Wayland surfaces:
//!
//! 1. **Launcher Overlay** (`launcher_surface`): borderless `wlr-layer-shell` overlay
//!    (`Layer::Top`, `Anchor::TOP`, `KeyboardInteractivity::Exclusive`) with a single
//!    unified selectable action list where Row 0 (highlighted with a right-aligned `↵`
//!    action badge) is always what `Enter` does. Irrelevant fuzzy `pop-launcher` matches
//!    are suppressed on natural-language / UXP intents. Quick device/UXP actions run inline.
//! 2. **Right-Side Assistant Drawer** (`drawer_surface`): `wlr-layer-shell` companion panel
//!    (`Layer::Top`, `Anchor::TOP | Anchor::RIGHT | Anchor::BOTTOM`, `420 px` wide,
//!    `KeyboardInteractivity::OnDemand`) with push-aside (`exclusive_zone`) + Float toggle,
//!    multi-turn chat history, and an inline past-conversation selector (`~/.local/share/minos/chats.json`).
//! 3. **Working Orb** (`orb_surface`): transparent, draggable `wlr-layer-shell` overlay
//!    (`Layer::Overlay`, `Anchor::TOP | Anchor::RIGHT`, `KeyboardInteractivity::None`).
//! 4. **MinOS AI & UXP Settings** (`settings_window`): normal decorated XDG toplevel window.

use crate::agent::{AgentOutcome, confirm_tool_call, run_intent_with_history};
use crate::chat::{ChatRole, ChatStore};
use crate::intent::{
    ActiveContext, EnterAction, IntentMode, ParsedIntent, action_verb_badge,
    is_quick_inline_intent, resolve_enter_action, should_suppress_pop_results,
};
use crate::llm::{AgentConfig, LlmClient, ProviderKind, ToolCall};
use crate::orb::{ORB_SURFACE, OrbCanvas, OrbEvent, OrbPosition, OrbStatus};
use crate::pop_ipc::{IconSource, PopActionOutcome, PopLauncherBridge, SearchResult};
use crate::uxp_identity::{EnrolInvite, FabricMembership, UxpIdentity};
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
    set_exclusive_zone, set_margin,
};
use cosmic::iced::widget::Canvas;
use cosmic::iced::{Alignment, Event, Length, Limits, Size, Subscription, window};
use cosmic::theme;
use cosmic::widget::{
    Id as WidgetId, button, checkbox, column, container, icon, row, scrollable, text, text_input,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use uxp_mcp_bridge::providers::sys::{DesktopApp, discover_desktop_apps, launch_desktop_app};

const APP_ID: &str = "com.minos.Launcher";
const LAUNCHER_WIDTH: u32 = 680;
const LAUNCHER_HEIGHT: u32 = 480;
const DRAWER_WIDTH: u32 = 420;
const DRAWER_EXCLUSIVE_ZONE: i32 = 432;
const ORB_PERIOD: Duration = Duration::from_millis(2400);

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
    orb_surface: Option<window::Id>,
    settings_window: Option<window::Id>,
    query_input_id: WidgetId,
    chat_input_id: WidgetId,
    // Settings / Onboarding state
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
    selected_index: usize,
    search_seq: u64,
    // Right-Side Assistant Drawer state
    chat_store: ChatStore,
    chat_input: String,
    drawer_docked: bool,
    show_history: bool,
    orb_return_to_drawer: bool,
    // WorkingOrb state
    orb_pos: OrbPosition,
    orb_status: OrbStatus,
    orb_anim_start: Instant,
    orb_phase: f32,
}

#[derive(Debug, Clone)]
pub enum Message {
    OpenSettings,
    CloseSettings,
    WindowCloseRequested(window::Id),
    SurfaceFocused(window::Id),
    SurfaceUnfocused(window::Id),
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
    SaveSettings,
    // Launcher
    QueryChanged(String),
    PopResults(u64, Vec<SearchResult>),
    PopAction(Option<PopActionOutcome>),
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
    CloseDrawer,
    ToggleDrawerDocked,
    ToggleHistory,
    NewChat,
    SelectChat(String),
    DeleteChat(String),
    ChatInputChanged(String),
    SubmitChat,
    // Working Orb
    MinimizeToOrb(bool),
    ExpandFromOrb,
    Orb(OrbEvent),
    OrbAnimateTick,
}

impl From<OrbEvent> for Message {
    fn from(e: OrbEvent) -> Self {
        Message::Orb(e)
    }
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
        let is_configured = cfg.is_some() && uxp_identity.is_some();

        let (provider, api_key, model_name, auto_intent, confirm_comms, voice_offload) = match cfg {
            Some(c) => (
                c.provider,
                c.api_key,
                c.model,
                c.intent_mode == IntentMode::Automatic,
                c.always_confirm_comms,
                c.voice_auto_offload,
            ),
            None => (
                ProviderKind::Gemini,
                String::new(),
                ProviderKind::Gemini.default_model().into(),
                true,
                true,
                true,
            ),
        };

        let page = if !is_configured && !api_key.is_empty() {
            SettingsPage::Uxp
        } else {
            SettingsPage::Ai
        };
        let uxp_status = match &uxp_identity {
            Some(id) => identity_summary(id),
            None => String::new(),
        };

        let mut app = Self {
            core,
            launcher_surface: None,
            drawer_surface: None,
            orb_surface: None,
            settings_window: None,
            query_input_id: WidgetId::unique(),
            chat_input_id: WidgetId::unique(),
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
            uxp_identity,
            query: String::new(),
            inline_status: String::new(),
            working: false,
            pending_query: None,
            pending_consent: None,
            installed_apps: discover_desktop_apps(),
            pop_bridge: PopLauncherBridge::spawn().ok(),
            pop_results: Vec::new(),
            selected_index: 0,
            search_seq: 0,
            chat_store: ChatStore::load_from(&ChatStore::default_path()),
            chat_input: String::new(),
            drawer_docked: true,
            show_history: false,
            orb_return_to_drawer: false,
            orb_pos: OrbPosition::default(),
            orb_status: OrbStatus::Done,
            orb_anim_start: Instant::now(),
            orb_phase: 0.0,
        };

        let task = if flags.settings || !is_configured {
            app.open_settings_window()
        } else if !flags.background {
            app.show_launcher()
        } else {
            Task::none()
        };
        (app, task)
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::WindowCloseRequested(id))
    }

    fn dbus_activation(&mut self, msg: cosmic::dbus_activation::Message) -> Task<Message> {
        if let DbusDetails::ActivateAction { ref action, .. } = msg.msg {
            if action == "settings" {
                return self.open_settings_window();
            }
            if action == "chat" {
                return self.show_drawer();
            }
        }
        if self.orb_surface.is_some() {
            return self.expand_from_orb();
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
        if self.orb_surface.is_some() && self.orb_status.animated() {
            subs.push(
                cosmic::iced::time::every(Duration::from_millis(33))
                    .map(|_| Message::OrbAnimateTick),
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
                self.page = SettingsPage::Ai;
                let hide = self.hide_launcher();
                let open = self.open_settings_window();
                return Task::batch([hide, open]);
            }
            Message::CloseSettings => return self.close_settings_window(),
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
                if Some(id) == self.orb_surface {
                    self.orb_surface = None;
                    return destroy_layer_surface(id);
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
                // Transient launcher closes on click-outside (1-to-1 with COSMIC Launcher).
                // Right-side Assistant drawer stays pinned so you can work alongside it.
                if Some(id) == self.launcher_surface {
                    return self.hide_launcher();
                }
            }
            Message::SettingsNext => self.page = SettingsPage::Uxp,
            Message::SettingsBack => self.page = SettingsPage::Ai,
            Message::UxpDeviceNameChanged(n) => self.uxp_device_name = n,
            Message::UxpModeSelected(m) => {
                self.uxp_mode = m;
                self.uxp_status.clear();
            }
            Message::UxpInviteChanged(i) => self.uxp_invite = i,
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
                        self.uxp_status = identity_summary(&id);
                        self.uxp_identity = Some(id);
                    }
                    Err(e) => self.uxp_status = format!("✗ {e}"),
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
                if self.uxp_identity.is_none() {
                    self.uxp_status =
                        "Create this device's UXP identity first (standalone or join).".into();
                    return Task::none();
                }
                let mut cfg = AgentConfig::default_for(self.provider, self.api_key.trim().into());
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

                let mut tasks = vec![self.close_settings_window(), self.show_launcher()];
                if let Some(q) = self.pending_query.take() {
                    self.query = q;
                    tasks.push(self.update(Message::SubmitQuery));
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

                // Suppress irrelevant fuzzy pop-launcher matches on natural-language / UXP intents.
                if let Some(intent) = self.classify_current_query() {
                    if should_suppress_pop_results(&q, &intent) {
                        self.pop_results.clear();
                        return Task::none();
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
                    let suppress = self
                        .classify_current_query()
                        .is_some_and(|i| should_suppress_pop_results(&self.query, &i));
                    if suppress {
                        self.pop_results.clear();
                    } else {
                        self.pop_results = items.into_iter().take(5).collect();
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
                if self.launcher_surface.is_some() {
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
                        self.orb_status = OrbStatus::Done;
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
                        self.orb_status = OrbStatus::Done;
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
                        self.orb_status = OrbStatus::NeedsConsent;
                        match target {
                            DispatchTarget::InlineLauncher => self.inline_status = msg,
                            DispatchTarget::ChatDrawer => {
                                self.chat_store.push_entry(ChatRole::Assistant, msg, None);
                            }
                        }
                    }
                    Err(e) => {
                        self.pending_consent = None;
                        self.orb_status = OrbStatus::Failed;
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
                self.orb_status = OrbStatus::Working;
                self.orb_anim_start = Instant::now();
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
                self.orb_status = OrbStatus::Done;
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
                let hide = self.hide_launcher();
                let show = self.show_drawer();
                return Task::batch([hide, show]);
            }
            Message::CloseDrawer => return self.hide_drawer(),
            Message::ToggleDrawerDocked => {
                self.drawer_docked = !self.drawer_docked;
                if let Some(id) = self.drawer_surface {
                    let zone = if self.drawer_docked {
                        DRAWER_EXCLUSIVE_ZONE
                    } else {
                        0
                    };
                    return set_exclusive_zone(id, zone);
                }
            }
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
                if self.working {
                    return Task::none();
                }
                let q = self.chat_input.trim().to_string();
                if q.is_empty() {
                    return Task::none();
                }
                self.chat_input.clear();
                let Some(EnterAction::RunIntent(intent)) =
                    resolve_enter_action(&q, &[], &ActiveContext::default(), IntentMode::Automatic)
                else {
                    return Task::none();
                };
                return self.dispatch_to_chat_drawer(intent, false);
            }
            // Working Orb
            Message::MinimizeToOrb(from_drawer) => {
                self.orb_return_to_drawer = from_drawer;
                return self.show_orb();
            }
            Message::ExpandFromOrb => return self.expand_from_orb(),
            Message::Orb(OrbEvent::Drag(delta)) => {
                let Some(id) = self.orb_surface else {
                    return Task::none();
                };
                self.orb_pos.apply(delta, None);
                let (top, right) = self.orb_pos.margins();
                return set_margin(id, top, right, 0, 0);
            }
            Message::Orb(OrbEvent::Released { click }) => {
                if click {
                    return self.expand_from_orb();
                }
            }
            Message::OrbAnimateTick => {
                let t = self.orb_anim_start.elapsed().as_secs_f32();
                self.orb_phase = (t / ORB_PERIOD.as_secs_f32()).fract();
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        text::body("").into()
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        if Some(id) == self.orb_surface {
            let size = Length::Fixed(ORB_SURFACE as f32);
            return Canvas::new(OrbCanvas {
                status: self.orb_status,
                phase: self.orb_phase,
            })
            .width(size)
            .height(size)
            .into();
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
        match resolve_enter_action(q, &[], &ActiveContext::default(), IntentMode::Automatic) {
            Some(EnterAction::RunIntent(i)) => Some(i),
            _ => None,
        }
    }

    /// Build the single unified selectable row list for the launcher overlay.
    /// Row 0 is ALWAYS what pressing `Enter` will execute.
    fn build_unified_rows(&self) -> Vec<UnifiedRow> {
        let trimmed = self.query.trim();
        if trimmed.is_empty() {
            return vec![UnifiedRow::OpenAssistant];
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
                Some(tool) => format!("UXP tool: {tool} (@{})", i.target_peer),
                None => format!("Opens MinOS Assistant · {}", self.model_name),
            };
            UnifiedRow::AiAction {
                intent: i,
                title,
                subtitle,
                badge,
            }
        });

        let mut rows = Vec::new();
        if suppress_pop || self.pop_results.is_empty() {
            if let Some(ai) = ai_row {
                rows.push(ai);
            }
        } else {
            for item in &self.pop_results {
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
            UnifiedRow::PopItem(item) => self.activate_pop_item(item.id),
            UnifiedRow::AiAction { intent, .. } => self.route_intent_from_launcher(intent, false),
            UnifiedRow::OpenAssistant => {
                let hide = self.hide_launcher();
                let show = self.show_drawer();
                Task::batch([hide, show])
            }
        }
    }

    fn route_intent_from_launcher(
        &mut self,
        intent: ParsedIntent,
        force_chat: bool,
    ) -> Task<Message> {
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
        self.orb_status = OrbStatus::Working;
        self.orb_anim_start = Instant::now();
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
        self.orb_status = OrbStatus::Working;
        self.orb_anim_start = Instant::now();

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
        create.chain(text_input::focus(self.query_input_id.clone()))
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

    fn show_drawer(&mut self) -> Task<Message> {
        if self.drawer_surface.is_some() {
            return text_input::focus(self.chat_input_id.clone());
        }
        let id = window::Id::unique();
        self.drawer_surface = Some(id);
        let w = DRAWER_WIDTH as f32;
        let zone = if self.drawer_docked {
            DRAWER_EXCLUSIVE_ZONE
        } else {
            0
        };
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
            exclusive_zone: zone,
            size_limits: Limits::NONE.min_width(w).max_width(w),
        });
        create.chain(text_input::focus(self.chat_input_id.clone()))
    }

    fn hide_drawer(&mut self) -> Task<Message> {
        let Some(id) = self.drawer_surface.take() else {
            return Task::none();
        };
        self.show_history = false;
        destroy_layer_surface(id)
    }

    fn show_orb(&mut self) -> Task<Message> {
        let mut tasks = vec![self.hide_launcher(), self.hide_drawer()];
        if self.orb_surface.is_some() {
            return Task::batch(tasks);
        }
        let id = window::Id::unique();
        self.orb_surface = Some(id);
        self.orb_anim_start = Instant::now();
        let (top, right) = self.orb_pos.margins();
        let s = ORB_SURFACE as f32;
        tasks.push(get_layer_surface(SctkLayerSurfaceSettings {
            id,
            layer: Layer::Overlay,
            keyboard_interactivity: KeyboardInteractivity::None,
            input_zone: None,
            anchor: Anchor::TOP | Anchor::RIGHT,
            output: IcedOutput::Active,
            namespace: "minos-working-orb".into(),
            margin: IcedMargin {
                top,
                right,
                bottom: 0,
                left: 0,
            },
            size: Some((Some(ORB_SURFACE), Some(ORB_SURFACE))),
            exclusive_zone: 0,
            size_limits: Limits::NONE
                .min_width(s)
                .min_height(s)
                .max_width(s)
                .max_height(s),
        }));
        Task::batch(tasks)
    }

    fn expand_from_orb(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        if let Some(id) = self.orb_surface.take() {
            tasks.push(destroy_layer_surface(id));
        }
        if self.orb_return_to_drawer {
            tasks.push(self.show_drawer());
        } else {
            tasks.push(self.show_launcher());
        }
        Task::batch(tasks)
    }

    fn open_settings_window(&mut self) -> Task<Message> {
        if let Some(id) = self.settings_window {
            return window::gain_focus(id);
        }
        let (id, open_task) = window::open(window::Settings {
            size: Size::new(660.0, 620.0),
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

    fn view_launcher_overlay(&self) -> Element<'_, Message> {
        let top = row::with_capacity(2)
            .spacing(8)
            .align_y(Alignment::Center)
            .push(
                text_input::search_input(
                    "Search apps, commands, @peer, or ask MinOS…",
                    &self.query,
                )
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

        if self.query.trim().is_empty() && self.inline_status.is_empty() {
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
            let actions = row::with_capacity(2)
                .spacing(8)
                .push(
                    button::standard("Minimize to Orb")
                        .on_press(Message::MinimizeToOrb(false)),
                )
                .push(button::text("Clear").on_press(Message::ClearInline));
            col = col.push(actions);
        }

        container(col)
            .class(theme::Container::Dialog(false))
            .width(Length::Fill)
            .height(Length::Shrink)
            .into()
    }

    fn view_chat_drawer(&self) -> Element<'_, Message> {
        let dock_label = if self.drawer_docked { "Push" } else { "Float" };
        let header = row::with_capacity(6)
            .spacing(6)
            .align_y(Alignment::Center)
            .push(text::title4("✦ MinOS").width(Length::Fill))
            .push(button::standard("History").on_press(Message::ToggleHistory))
            .push(button::standard("+ New").on_press(Message::NewChat))
            .push(button::standard(dock_label).on_press(Message::ToggleDrawerDocked))
            .push(button::standard("Orb").on_press(Message::MinimizeToOrb(true)))
            .push(button::text("✕").on_press(Message::CloseDrawer));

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
                        "Ask anything, check @builder, or run !photocraft / UXP tools.",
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
                text_input::text_input("Follow up, @peer, !app…", &self.chat_input)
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

        column::with_capacity(14)
            .spacing(12)
            .padding(24)
            .push(text::title2("MinOS AI & UXP Settings · 1 of 2"))
            .push(text::caption(
                "Your API key stays private (0600) in ~/.config/minos/agent.json. Every device action is gated by UXP capability leases.",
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
                    .push(button::text("Close").on_press(Message::CloseSettings))
                    .push(
                        button::suggested("Next · This Device & Fabric")
                            .on_press(Message::SettingsNext),
                    ),
            )
            .into()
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

        let mut content = column::with_capacity(12)
            .spacing(12)
            .padding(24)
            .push(text::title2("This Device & Your Fabric · 2 of 2"))
            .push(text::caption(
                "MinOS creates an Ed25519 device key that never leaves this machine (~/.config/minos/uxp-identity.json, 0600). Other devices reach this one only through UXP capability grants.",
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

        content = match self.uxp_mode {
            UxpSetupMode::Standalone => content.push(text::caption(
                "This device becomes the first admin. The fabric root key is written to uxp-fabric-root.json — move it offline afterwards.",
            )),
            UxpSetupMode::Join => content
                .push(text::caption(
                    "On an admin device (e.g. your Mac or @builder) run `uxpctl enrol invite`, then paste the uxp-enrol: link here. Compare the 6-digit code on both screens when the daemon connects.",
                ))
                .push(
                    text_input::text_input("uxp-enrol:…", &self.uxp_invite)
                        .on_input(Message::UxpInviteChanged),
                ),
        };

        let create_label = if self.uxp_identity.is_some() {
            "Re-create identity"
        } else {
            "Create device identity"
        };
        content
            .push(button::standard(create_label).on_press(Message::UxpCreateIdentity))
            .push(text::caption(&self.uxp_status))
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .push(button::text("Back").on_press(Message::SettingsBack))
                    .push(
                        button::suggested("Save & Open Launcher").on_press(Message::SaveSettings),
                    ),
            )
            .into()
    }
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

//! Native `libcosmic` daemon hosting three distinct Wayland surfaces:
//!
//! 1. **Launcher HUD** (`launcher_surface`): borderless, floating `wlr-layer-shell` overlay
//!    (`Layer::Top`, `Anchor::TOP`, `KeyboardInteractivity::Exclusive`), matching stock
//!    COSMIC Launcher ergonomics (`pop-launcher` live results + `Up`/`Down`/`Enter`/`Esc`)
//!    with MinOS AI & UXP actions built in. Never appears in the dock.
//! 2. **Working Orb** (`orb_surface`): tiny transparent, draggable `wlr-layer-shell` overlay
//!    (`Layer::Overlay`, `Anchor::TOP | Anchor::RIGHT`, `KeyboardInteractivity::None`) that
//!    floats above every workspace without stealing focus.
//! 3. **MinOS AI & UXP Settings** (`settings_window`): a normal decorated XDG toplevel
//!    window opened only for first-run onboarding, from the launcher's Settings button, or
//!    via `minos-launcher --settings` (`com.minos.Settings.desktop`).

use crate::agent::{AgentOutcome, confirm_tool_call, run_intent};
use crate::intent::{ActiveContext, EnterAction, IntentMode, ParsedIntent, resolve_enter_action};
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
    Anchor, KeyboardInteractivity, Layer, destroy_layer_surface, get_layer_surface, set_margin,
    set_size,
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
const ORB_PERIOD: Duration = Duration::from_millis(2400);

/// Start-up flags.
/// - `--background`: stay hidden until Super (still opens Settings on first run if unconfigured).
/// - `--settings`: open the normal MinOS AI & UXP Settings window directly.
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

#[derive(Debug, Clone)]
struct PendingConsent {
    intent: ParsedIntent,
    call: ToolCall,
    tool: String,
    peer: String,
}

pub struct MinosApp {
    core: Core,
    // Surfaces
    launcher_surface: Option<window::Id>,
    orb_surface: Option<window::Id>,
    settings_window: Option<window::Id>,
    query_input_id: WidgetId,
    // Settings / Onboarding state (rendered in normal `settings_window`)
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
    // Omnibar state (rendered in floating layer-shell `launcher_surface`)
    query: String,
    enter_hint: String,
    output_text: String,
    working: bool,
    pending_query: Option<String>,
    pending_consent: Option<PendingConsent>,
    installed_apps: Vec<DesktopApp>,
    pop_bridge: Option<PopLauncherBridge>,
    pop_results: Vec<SearchResult>,
    selected_index: usize,
    search_seq: u64,
    // WorkingOrb state (rendered in floating layer-shell `orb_surface`)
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
    QueryChanged(String),
    PopResults(u64, Vec<SearchResult>),
    PopAction(Option<PopActionOutcome>),
    SelectNext,
    SelectPrev,
    EscapePressed,
    FillSample(String),
    SubmitQuery,
    AskAi,
    ActivatePopItem(u32),
    IntentOutcome(ParsedIntent, Result<AgentOutcome, String>),
    ConfirmConsent,
    CancelConsent,
    ClearOutput,
    MinimizeToOrb,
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
            orb_surface: None,
            settings_window: None,
            query_input_id: WidgetId::unique(),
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
            enter_hint: "↵ Type an app, command, or question".into(),
            output_text: String::new(),
            working: false,
            pending_query: None,
            pending_consent: None,
            installed_apps: discover_desktop_apps(),
            pop_bridge: PopLauncherBridge::spawn().ok(),
            pop_results: Vec::new(),
            selected_index: 0,
            search_seq: 0,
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

    /// Re-activating `minos-launcher` (Super key or `.desktop` entry) over D-Bus:
    /// - `--settings` action opens the normal Settings window.
    /// - Default activation toggles the floating layer-shell Launcher HUD (or expands the Orb).
    fn dbus_activation(&mut self, msg: cosmic::dbus_activation::Message) -> Task<Message> {
        if let DbusDetails::ActivateAction { ref action, .. } = msg.msg {
            if action == "settings" {
                return self.open_settings_window();
            }
        }
        if self.orb_surface.is_some() {
            return self.hide_orb_and_show_launcher();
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
        if self.launcher_surface.is_some() {
            subs.push(event::listen_with(|ev, _status, win_id| match ev {
                Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => match key {
                    Key::Named(Named::ArrowDown) => Some(Message::SelectNext),
                    Key::Named(Named::ArrowUp) => Some(Message::SelectPrev),
                    Key::Named(Named::Escape) => Some(Message::EscapePressed),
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
            Message::CloseSettings => {
                return self.close_settings_window();
            }
            Message::WindowCloseRequested(id) => {
                if Some(id) == self.settings_window {
                    return self.close_settings_window();
                }
                if Some(id) == self.launcher_surface {
                    return self.hide_launcher();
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
            }
            Message::SurfaceUnfocused(id) => {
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
            Message::TestConnectionResult(msg) => {
                self.test_status = msg;
            }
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
                if trimmed.is_empty() || trimmed.starts_with('>') {
                    self.pop_results.clear();
                    self.refresh_enter_hint();
                    return self.sync_launcher_height();
                }

                self.pop_results = match_installed_apps(&self.installed_apps, &q);
                self.refresh_enter_hint();
                let resize = self.sync_launcher_height();

                if let Some(bridge) = self.pop_bridge.clone() {
                    let mut rx = bridge.subscribe_results();
                    let _ = rx.borrow_and_update();
                    if bridge.search(&q).is_ok() {
                        let fetch = cosmic::task::future(async move {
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
                        return Task::batch([resize, fetch]);
                    }
                }
                return resize;
            }
            Message::PopResults(seq, items) => {
                if seq == self.search_seq && !items.is_empty() {
                    self.pop_results = items.into_iter().take(6).collect();
                    if self.selected_index >= self.pop_results.len() {
                        self.selected_index = 0;
                    }
                    self.refresh_enter_hint();
                    return self.sync_launcher_height();
                }
            }
            Message::PopAction(outcome) => match outcome {
                Some(PopActionOutcome::Filled(text)) => {
                    return self.update(Message::QueryChanged(text));
                }
                Some(PopActionOutcome::Launched(_))
                | Some(PopActionOutcome::Closed)
                | None => {
                    return self.hide_launcher();
                }
            },
            Message::SelectNext => {
                if !self.pop_results.is_empty() {
                    self.selected_index = (self.selected_index + 1) % self.pop_results.len();
                    self.refresh_enter_hint();
                }
            }
            Message::SelectPrev => {
                if !self.pop_results.is_empty() {
                    self.selected_index = if self.selected_index == 0 {
                        self.pop_results.len() - 1
                    } else {
                        self.selected_index - 1
                    };
                    self.refresh_enter_hint();
                }
            }
            Message::EscapePressed => {
                if self.pending_consent.is_some() {
                    return self.update(Message::CancelConsent);
                }
                return self.hide_launcher();
            }
            Message::FillSample(s) => {
                let t = self.update(Message::QueryChanged(s));
                return Task::batch([t, text_input::focus(self.query_input_id.clone())]);
            }
            Message::ActivatePopItem(id) => {
                return self.activate_pop_item(id);
            }
            Message::AskAi => {
                return self.submit_ai_intent();
            }
            Message::SubmitQuery => {
                if self.working {
                    return Task::none();
                }
                let q = self.query.trim().to_string();
                if q.is_empty() {
                    return Task::none();
                }
                let selected_slice = self.selected_pop_slice();
                let action = resolve_enter_action(
                    &q,
                    selected_slice,
                    &ActiveContext::default(),
                    self.intent_mode(),
                );
                match action {
                    Some(EnterAction::PopLauncherItem { id, .. }) => {
                        return self.activate_pop_item(id);
                    }
                    Some(EnterAction::RunIntent(intent)) => {
                        return self.dispatch_intent(intent);
                    }
                    None => return Task::none(),
                }
            }
            Message::IntentOutcome(intent, outcome) => {
                self.working = false;
                match outcome {
                    Ok(AgentOutcome::Answered(a)) => {
                        self.pending_consent = None;
                        self.output_text = a;
                        self.orb_status = OrbStatus::Done;
                    }
                    Ok(AgentOutcome::ExecutedTool { tool, peer, result }) => {
                        self.pending_consent = None;
                        self.output_text = format!("✓ {tool} (@{peer})\n{result}");
                        self.orb_status = OrbStatus::Done;
                    }
                    Ok(AgentOutcome::NeedsConsent {
                        tool,
                        peer,
                        reason,
                        requested_scope,
                        call,
                    }) => {
                        self.output_text = format!(
                            "⚠ Confirm {tool} on @{peer} ({requested_scope}): {reason}"
                        );
                        self.pending_consent = Some(PendingConsent {
                            intent,
                            call,
                            tool,
                            peer,
                        });
                        self.orb_status = OrbStatus::NeedsConsent;
                    }
                    Err(e) => {
                        self.pending_consent = None;
                        self.output_text = format!("Error: {e}");
                        self.orb_status = OrbStatus::Failed;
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
                    self.output_text = "AI config missing — open Settings.".into();
                    return Task::none();
                };
                self.working = true;
                self.orb_status = OrbStatus::Working;
                self.orb_anim_start = Instant::now();
                self.output_text = format!("⚡ Running {} on @{}…", pending.tool, pending.peer);
                let sock = control_socket_path();
                return cosmic::task::future(async move {
                    let res =
                        confirm_tool_call(&cfg, &pending.intent, &pending.call, &sock).await;
                    cosmic::Action::App(Message::IntentOutcome(pending.intent, res))
                });
            }
            Message::CancelConsent => {
                self.pending_consent = None;
                self.output_text = "Cancelled.".into();
                self.orb_status = OrbStatus::Done;
            }
            Message::ClearOutput => {
                self.query.clear();
                self.pop_results.clear();
                self.selected_index = 0;
                self.output_text.clear();
                self.pending_consent = None;
                self.enter_hint = "↵ Type an app, command, or question".into();
                return self.sync_launcher_height();
            }
            Message::MinimizeToOrb => return self.show_orb(),
            Message::ExpandFromOrb => return self.hide_orb_and_show_launcher(),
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
                    return self.hide_orb_and_show_launcher();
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

    fn selected_pop_slice(&self) -> &[SearchResult] {
        if self.selected_index < self.pop_results.len() {
            &self.pop_results[self.selected_index..=self.selected_index]
        } else {
            &self.pop_results
        }
    }

    fn refresh_enter_hint(&mut self) {
        self.enter_hint = match resolve_enter_action(
            &self.query,
            self.selected_pop_slice(),
            &ActiveContext::default(),
            self.intent_mode(),
        ) {
            Some(EnterAction::RunIntent(i)) => i.enter_hint,
            Some(EnterAction::PopLauncherItem { enter_hint, .. }) => enter_hint,
            None => "↵ Type an app, command, or question".into(),
        };
    }

    fn desired_launcher_height(&self) -> u32 {
        if !self.output_text.is_empty() {
            460
        } else if !self.pop_results.is_empty() {
            (108 + (self.pop_results.len() as u32) * 56).min(460)
        } else {
            144
        }
    }

    fn sync_launcher_height(&self) -> Task<Message> {
        let Some(id) = self.launcher_surface else {
            return Task::none();
        };
        set_size(id, Some(LAUNCHER_WIDTH), Some(self.desired_launcher_height()))
    }

    /// Open the floating COSMIC-style layer-shell Launcher HUD and focus its search input.
    fn show_launcher(&mut self) -> Task<Message> {
        if self.launcher_surface.is_some() {
            return text_input::focus(self.query_input_id.clone());
        }
        let id = window::Id::unique();
        self.launcher_surface = Some(id);
        let w = LAUNCHER_WIDTH as f32;
        let h = self.desired_launcher_height();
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
            size: Some((Some(LAUNCHER_WIDTH), Some(h))),
            exclusive_zone: 0,
            size_limits: Limits::NONE
                .min_width(w)
                .max_width(w)
                .min_height(120.0)
                .max_height(560.0),
        });
        let focus = text_input::focus(self.query_input_id.clone());
        create.chain(focus)
    }

    fn hide_launcher(&mut self) -> Task<Message> {
        let Some(id) = self.launcher_surface.take() else {
            return Task::none();
        };
        self.search_seq = self.search_seq.wrapping_add(1);
        self.query.clear();
        self.pop_results.clear();
        self.selected_index = 0;
        self.enter_hint = "↵ Type an app, command, or question".into();
        if !self.working && self.pending_consent.is_none() {
            self.output_text.clear();
        }
        destroy_layer_surface(id)
    }

    /// Show the draggable Working Orb as a transparent `Layer::Overlay` anchored TOP | RIGHT,
    /// and dismiss the launcher overlay.
    fn show_orb(&mut self) -> Task<Message> {
        let mut tasks = vec![self.hide_launcher()];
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

    fn hide_orb_and_show_launcher(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        if let Some(id) = self.orb_surface.take() {
            tasks.push(destroy_layer_surface(id));
        }
        tasks.push(self.show_launcher());
        Task::batch(tasks)
    }

    /// Open MinOS AI & UXP Settings as a normal decorated XDG window.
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

    fn submit_ai_intent(&mut self) -> Task<Message> {
        if self.working {
            return Task::none();
        }
        let q = self.query.trim().to_string();
        if q.is_empty() {
            return Task::none();
        }
        let Some(EnterAction::RunIntent(intent)) =
            resolve_enter_action(&q, &[], &ActiveContext::default(), IntentMode::Automatic)
        else {
            return Task::none();
        };
        self.dispatch_intent(intent)
    }

    fn dispatch_intent(&mut self, intent: ParsedIntent) -> Task<Message> {
        let Some(cfg) = AgentConfig::load_from(&AgentConfig::default_path())
            .ok()
            .flatten()
        else {
            self.pending_query = Some(self.query.trim().to_string());
            let hide = self.hide_launcher();
            let open = self.open_settings_window();
            return Task::batch([hide, open]);
        };
        self.working = true;
        self.pending_consent = None;
        self.orb_status = OrbStatus::Working;
        self.orb_anim_start = Instant::now();
        self.output_text = format!("⚡ Working on: {}…", intent.clean_text);
        let sock = control_socket_path();
        let resize = self.sync_launcher_height();
        let run = cosmic::task::future(async move {
            let res = run_intent(&cfg, &intent, false, &sock).await;
            cosmic::Action::App(Message::IntentOutcome(intent, res))
        });
        Task::batch([resize, run])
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
            self.output_text = "App no longer available.".into();
            return Task::none();
        };
        match launch_desktop_app(app) {
            Ok(()) => self.hide_launcher(),
            Err(e) => {
                self.output_text = format!("Error: {e}");
                self.sync_launcher_height()
            }
        }
    }

    fn view_launcher_overlay(&self) -> Element<'_, Message> {
        let top = row::with_capacity(3)
            .spacing(8)
            .align_y(Alignment::Center)
            .push(
                text_input::search_input(
                    "Search apps, windows, files, = calc, @peer, or ask MinOS…",
                    &self.query,
                )
                .id(self.query_input_id.clone())
                .on_input(Message::QueryChanged)
                .on_submit(|_| Message::SubmitQuery),
            )
            .push(button::suggested("Ask AI").on_press(Message::AskAi))
            .push(button::standard("Settings").on_press(Message::OpenSettings));

        let mut col = column::with_capacity(10)
            .spacing(10)
            .padding(16)
            .push(top)
            .push(text::caption(&self.enter_hint));

        if !self.pop_results.is_empty() {
            let prefer_pop = matches!(
                resolve_enter_action(
                    &self.query,
                    self.selected_pop_slice(),
                    &ActiveContext::default(),
                    self.intent_mode(),
                ),
                Some(EnterAction::PopLauncherItem { .. })
            );
            let mut list = column::with_capacity(self.pop_results.len()).spacing(4);
            for (idx, item) in self.pop_results.iter().enumerate() {
                let icon_name = item
                    .icon
                    .as_ref()
                    .map(IconSource::as_name)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("application-x-executable");
                let app_icon = icon::from_name(icon_name).size(28);

                let mut text_col = column::with_capacity(2).spacing(2).width(Length::Fill).push(
                    text::body(truncate_chars(&item.name, 52)).wrapping(Wrapping::None),
                );
                if !item.description.is_empty()
                    && !item.description.eq_ignore_ascii_case(&item.name)
                {
                    text_col = text_col.push(
                        text::caption(truncate_chars(&item.description, 72))
                            .wrapping(Wrapping::None),
                    );
                }

                let row_content = row::with_capacity(2)
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .push(app_icon)
                    .push(text_col);

                let btn = button::custom(row_content)
                    .width(Length::Fill)
                    .height(Length::Fixed(52.0))
                    .padding([6, 12])
                    .class(theme::Button::ListItem([8.0; 4]))
                    .selected(prefer_pop && idx == self.selected_index)
                    .on_press(Message::ActivatePopItem(item.id));
                list = list.push(btn);
            }
            col = col.push(list);
        } else if self.output_text.is_empty() {
            let samples = row::with_capacity(4)
                .spacing(6)
                .push(sample_btn("is the build on @builder done?"))
                .push(sample_btn("pause music on @laptop"))
                .push(sample_btn("call Mom"))
                .push(sample_btn("brightness 70%"));
            col = col.push(samples);
        }

        if !self.output_text.is_empty() {
            col = col.push(
                scrollable(text::body(&self.output_text))
                    .width(Length::Fill)
                    .height(Length::Shrink),
            );
            if let Some(ref pending) = self.pending_consent {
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
            let actions = row::with_capacity(2)
                .spacing(8)
                .push(
                    button::standard("Minimize to Working Orb").on_press(Message::MinimizeToOrb),
                )
                .push(button::text("Clear").on_press(Message::ClearOutput));
            col = col.push(actions);
        }

        container(col)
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

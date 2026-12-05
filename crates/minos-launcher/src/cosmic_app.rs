//! Native `libcosmic` unified Launcher + 3-Step LLM Onboarding + Animated Draggable WorkingOrb.

use crate::agent::{AgentOutcome, run_intent};
use crate::intent::{ActiveContext, EnterAction, IntentMode, resolve_enter_action};
use crate::llm::{AgentConfig, LlmClient, ProviderKind};
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length, Subscription};
use cosmic::widget::{button, checkbox, column, container, row, text, text_input};
use cosmic::Element;
use std::path::PathBuf;
use std::time::Duration;

const APP_ID: &str = "com.minos.Launcher";

#[derive(Debug, Clone, PartialEq, Eq)]
enum ViewMode {
    Onboarding,
    Omnibar,
    WorkingOrb,
}

pub struct MinosApp {
    core: Core,
    mode: ViewMode,
    // Onboarding state
    provider: ProviderKind,
    api_key: String,
    model_name: String,
    auto_intent: bool,
    confirm_comms: bool,
    voice_offload: bool,
    test_status: String,
    // Omnibar state
    query: String,
    enter_hint: String,
    output_text: String,
    working: bool,
    pending_query: Option<String>,
    // Animated orb pulse phase (0..20)
    orb_tick: u8,
}

#[derive(Debug, Clone)]
pub enum Message {
    OpenOnboarding,
    SkipOnboarding,
    SelectProvider(ProviderKind),
    ApiKeyChanged(String),
    ModelChanged(String),
    ToggleAutoIntent(bool),
    ToggleConfirmComms(bool),
    ToggleVoiceOffload(bool),
    TestConnection,
    TestConnectionResult(String),
    SaveOnboarding,
    QueryChanged(String),
    FillSample(String),
    SubmitQuery,
    IntentFinished(String),
    MinimizeToOrb,
    ExpandFromOrb,
    OrbAnimateTick,
}

impl cosmic::Application for MinosApp {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _flags: Self::Flags) -> (Self, Task<Message>) {
        let cfg = AgentConfig::load_from(&AgentConfig::default_path())
            .ok()
            .flatten();
        let (mode, provider, api_key, model_name, auto_intent, confirm_comms, voice_offload) =
            match cfg {
                Some(c) => (
                    ViewMode::Omnibar,
                    c.provider,
                    c.api_key,
                    c.model,
                    c.intent_mode == IntentMode::Automatic,
                    c.always_confirm_comms,
                    c.voice_auto_offload,
                ),
                None => (
                    ViewMode::Onboarding,
                    ProviderKind::Gemini,
                    String::new(),
                    ProviderKind::Gemini.default_model().into(),
                    true,
                    true,
                    true,
                ),
            };

        (
            Self {
                core,
                mode,
                provider,
                api_key,
                model_name,
                auto_intent,
                confirm_comms,
                voice_offload,
                test_status: String::new(),
                query: String::new(),
                enter_hint: "↵ Type an app, command, or question".into(),
                output_text: String::new(),
                working: false,
                pending_query: None,
                orb_tick: 0,
            },
            Task::none(),
        )
    }

    fn subscription(&self) -> Subscription<Message> {
        if self.mode == ViewMode::WorkingOrb || self.working {
            cosmic::iced::time::every(Duration::from_millis(80)).map(|_| Message::OrbAnimateTick)
        } else {
            Subscription::none()
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::OpenOnboarding => {
                self.mode = ViewMode::Onboarding;
            }
            Message::SkipOnboarding => {
                self.mode = ViewMode::Omnibar;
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
            Message::SaveOnboarding => {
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
                self.mode = ViewMode::Omnibar;
                if let Some(q) = self.pending_query.take() {
                    self.query = q;
                    return self.update(Message::SubmitQuery);
                }
            }
            Message::QueryChanged(q) => {
                self.query = q.clone();
                self.enter_hint = match resolve_enter_action(
                    &q,
                    &[],
                    &ActiveContext::default(),
                    if self.auto_intent {
                        IntentMode::Automatic
                    } else {
                        IntentMode::ExplicitOnly
                    },
                ) {
                    Some(EnterAction::RunIntent(i)) => i.enter_hint,
                    Some(EnterAction::PopLauncherItem { enter_hint, .. }) => enter_hint,
                    None => "↵ Type an app, command, or question".into(),
                };
            }
            Message::FillSample(s) => {
                return self.update(Message::QueryChanged(s));
            }
            Message::SubmitQuery => {
                let q = self.query.trim().to_string();
                if q.is_empty() {
                    return Task::none();
                }
                let Some(cfg) = AgentConfig::load_from(&AgentConfig::default_path())
                    .ok()
                    .flatten()
                else {
                    self.pending_query = Some(q);
                    self.mode = ViewMode::Onboarding;
                    return Task::none();
                };
                let Some(EnterAction::RunIntent(intent)) =
                    resolve_enter_action(&q, &[], &ActiveContext::default(), IntentMode::Automatic)
                else {
                    return Task::none();
                };
                self.working = true;
                self.output_text = format!("⚡ Working on: {q}…");
                let sock = std::env::var("XDG_RUNTIME_DIR")
                    .map(|d| PathBuf::from(d).join("minos/uxp-mcp-bridge.sock"))
                    .unwrap_or_else(|_| PathBuf::from("/tmp/minos-bridge.sock"));
                return cosmic::task::future(async move {
                    let text = match run_intent(&cfg, &intent, false, &sock).await {
                        Ok(AgentOutcome::Answered(a)) => a,
                        Ok(AgentOutcome::ExecutedTool { tool, peer, result }) => {
                            format!("✓ {tool} (@{peer})\n{result}")
                        }
                        Ok(AgentOutcome::NeedsConsent {
                            tool,
                            peer,
                            reason,
                            requested_scope,
                            ..
                        }) => format!("⚠ Confirm {tool} on @{peer} ({requested_scope}): {reason}"),
                        Err(e) => format!("Error: {e}"),
                    };
                    cosmic::Action::App(Message::IntentFinished(text))
                });
            }
            Message::IntentFinished(out) => {
                self.working = false;
                self.output_text = out;
            }
            Message::MinimizeToOrb => {
                self.mode = ViewMode::WorkingOrb;
            }
            Message::ExpandFromOrb => {
                self.mode = ViewMode::Omnibar;
            }
            Message::OrbAnimateTick => {
                self.orb_tick = (self.orb_tick + 1) % 16;
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        match self.mode {
            ViewMode::WorkingOrb => {
                let pulse = if self.working {
                    if self.orb_tick < 8 { "◉ ⚡" } else { "◎ ⚡" }
                } else {
                    "● ✓"
                };
                container(
                    button::suggested(pulse)
                        .on_press(Message::ExpandFromOrb),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center)
                .into()
            }
            ViewMode::Onboarding => {
                let providers = row::with_capacity(3)
                    .spacing(8)
                    .push(provider_btn("Google Gemini", ProviderKind::Gemini, self.provider))
                    .push(provider_btn("Anthropic Claude", ProviderKind::Claude, self.provider))
                    .push(provider_btn(
                        "OpenAI / Compatible",
                        ProviderKind::OpenAiCompatible,
                        self.provider,
                    ));

                let content = column::with_capacity(14)
                    .spacing(12)
                    .padding(20)
                    .push(text::title2("Welcome to MinOS AI"))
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
                            .push(
                                button::standard("Test Connection")
                                    .on_press(Message::TestConnection),
                            ),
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
                            .push(button::text("Skip").on_press(Message::SkipOnboarding))
                            .push(
                                button::suggested("Save & Start Using MinOS")
                                    .on_press(Message::SaveOnboarding),
                            ),
                    );

                container(content).width(Length::Fill).height(Length::Fill).into()
            }
            ViewMode::Omnibar => {
                let top = row::with_capacity(2)
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .push(
                        text_input::text_input(
                            "Open an app, control a device, check @builder, or ask anything…",
                            &self.query,
                        )
                        .on_input(Message::QueryChanged)
                        .on_submit(|_| Message::SubmitQuery),
                    )
                    .push(button::standard("AI Setup").on_press(Message::OpenOnboarding));

                let samples = row::with_capacity(4)
                    .spacing(6)
                    .push(sample_btn("is the build on @builder done?"))
                    .push(sample_btn("pause music on @laptop"))
                    .push(sample_btn("call Mom"))
                    .push(sample_btn("brightness 70%"));

                let mut col = column::with_capacity(6)
                    .spacing(12)
                    .padding(18)
                    .push(top)
                    .push(text::caption(&self.enter_hint))
                    .push(samples);

                if !self.output_text.is_empty() {
                    col = col
                        .push(text::body(&self.output_text))
                        .push(
                            button::standard("Minimize to Working Orb")
                                .on_press(Message::MinimizeToOrb),
                        );
                }

                container(col).width(Length::Fill).height(Length::Fill).into()
            }
        }
    }
}

fn provider_btn(label: &'static str, kind: ProviderKind, current: ProviderKind) -> Element<'static, Message> {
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

fn sample_btn(sample: &'static str) -> Element<'static, Message> {
    button::text(sample)
        .on_press(Message::FillSample(sample.into()))
        .into()
}

pub fn run() -> cosmic::iced::Result {
    let settings = Settings::default().size(cosmic::iced::Size::new(640.0, 440.0));
    cosmic::app::run::<MinosApp>(settings, ())
}

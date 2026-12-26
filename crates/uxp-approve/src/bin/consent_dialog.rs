//! GNOME-style graphical confirmation & authentication dialog shared by COSMIC and AgentShell.
//!
//! Connects to both `/run/uxp-approve/session.sock` (`SO_PEERCRED`-scoped `uxp-keyd` requests)
//! and `uxp-agent`'s control socket (`pending_consents`, `pending_quick_starts`, `pending_enrols`,
//! `active_join`), presenting a single centered Wayland confirmation modal on `cosmic-comp`.

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::core::text::Wrapping;
use cosmic::iced::futures::SinkExt;
use cosmic::iced::keyboard::{self, Key, key::Named};
use cosmic::iced::{
    Alignment, Background, Border, Event, Length, Limits, Size, Subscription, event,
};
use cosmic::widget::{button, checkbox, column, container, divider, icon, row, scrollable, text};
use cosmic::{Element, theme};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use tokio::io::BufReader;
use tokio::sync::mpsc;
use uxp_approve::consent_agent::{
    AgentActiveJoin, AgentPendingConsent, AgentPendingEnrol, AgentPendingQuickStart,
    AgentPromptSnapshot, confirm_agent_join_sas, decide_agent_consent, decide_agent_enrol,
    decide_agent_quick_start, describe_service_ui, fetch_agent_prompts, format_duration_human,
    format_peer_display, resolve_agent_socket,
};
use uxp_approve::form::{Form, Purpose};
use uxp_approve::protocol::{Ask, FromScreen, Item, Lines, SOCKET_DIR, Secret, Status, View, send};

/// Prevents an unexpected popup or card transition from capturing an in-flight click/tap.
const SETTLE_DURATION: Duration = Duration::from_millis(800);
const INITIAL_GRACE: Duration = Duration::from_millis(2500);
const IDLE_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Debug, Clone)]
enum Message {
    BrokerConnected(mpsc::UnboundedSender<FromScreen>),
    BrokerView(View),
    BrokerDisconnected,
    AgentPolled(Option<AgentPromptSnapshot>),
    AgentActionFinished(Result<(), String>),
    DecideAgentConsent {
        shown: AgentPendingConsent,
        approve: bool,
    },
    DecideAgentEnrol {
        id: String,
        approve: bool,
    },
    ToggleEnrolService {
        id: String,
        service: String,
        enabled: bool,
    },
    DecideQuickStart {
        session_id: String,
        approve: bool,
    },
    ConfirmJoinSas {
        sas: String,
        same: bool,
    },
    KeydConfirm(u64),
    KeydRefuse(u64),
    KeydSubmitPin,
    KeyText(Secret),
    KeyErase,
    ToggleReveal,
    Dismiss,
    Tick,
}

#[derive(Clone, PartialEq, Eq)]
enum ActivePromptKey {
    None,
    Keyd(u64),
    Consent(String, u64),
    JoinSas(String),
    QuickStart(String),
    Enrol(String),
}

struct ConsentDialog {
    core: Core,
    broker_tx: Option<mpsc::UnboundedSender<FromScreen>>,
    keyd_view: View,
    broker_ready: bool,
    agent_snap: AgentPromptSnapshot,
    agent_ready: bool,
    enrol_unchecked: HashSet<(String, String)>,
    form: Form,
    reveal_pin: bool,
    busy_label: Option<String>,
    error_banner: Option<String>,
    /// One-shot `(peer_device_id, service, expires_at)` pre-authorized by clicking Allow on an
    /// `AgentPendingConsent` in this dialog so the immediately following `uxp-keyd` `Ask::Confirm`
    /// completes seamlessly without prompting the user twice.
    preapproved_keyd: Option<(String, String, Instant)>,
    active_key: ActivePromptKey,
    prompt_shown_at: Instant,
    started_at: Instant,
    last_interaction: Instant,
    polling_agent: bool,
}

impl ConsentDialog {
    fn current_key(&self) -> ActivePromptKey {
        if let Some(item) = self.keyd_view.items.first() {
            return ActivePromptKey::Keyd(item.id);
        }
        if let Some(c) = self.agent_snap.pending_consents.first() {
            return ActivePromptKey::Consent(c.id.clone(), c.created_at);
        }
        if let Some(ref j) = self.agent_snap.active_join {
            return ActivePromptKey::JoinSas(j.sas.clone());
        }
        if let Some(q) = self.agent_snap.pending_quick_starts.first() {
            return ActivePromptKey::QuickStart(q.session_id.clone());
        }
        if let Some(e) = self.agent_snap.pending_enrols.first() {
            return ActivePromptKey::Enrol(e.id.clone());
        }
        ActivePromptKey::None
    }

    fn sync_active_prompt(&mut self) {
        self.try_auto_fulfill_preapproved_keyd();
        let next = self.current_key();
        if next != self.active_key {
            self.active_key = next;
            self.prompt_shown_at = Instant::now();
            self.form = Form::default();
            self.reveal_pin = false;
            self.error_banner = None;
        }
    }

    fn try_auto_fulfill_preapproved_keyd(&mut self) {
        let Some((ref want_dev, ref want_svc, deadline)) = self.preapproved_keyd else {
            return;
        };
        if Instant::now() > deadline {
            self.preapproved_keyd = None;
            return;
        }
        let Some(item) = self.keyd_view.items.first() else {
            return;
        };
        if item.request.ask != Ask::Confirm || item.status == Status::Checking {
            return;
        }
        let dev_matches = item
            .request
            .details
            .iter()
            .any(|d| d.label == "Device ID" && &d.value == want_dev);
        let svc_matches = item
            .request
            .details
            .iter()
            .any(|d| d.label == "Service" && &d.value == want_svc);
        if dev_matches && svc_matches {
            let id = item.id;
            self.preapproved_keyd = None;
            if let Some(ref tx) = self.broker_tx {
                let _ = tx.send(FromScreen::Answer {
                    id,
                    secret: Secret::new("confirm".into()),
                });
            }
        }
    }

    fn settled(&self) -> bool {
        self.prompt_shown_at.elapsed() >= SETTLE_DURATION
    }

    fn keyd_purpose(&self) -> Option<Purpose> {
        let item = self.keyd_view.items.first()?;
        if matches!(item.request.ask, Ask::Confirm | Ask::Wait) || item.status == Status::Checking {
            return None;
        }
        Some(Purpose::Request(item.request.ask))
    }

    fn poll_agent_task(&mut self) -> Task<Message> {
        if self.polling_agent {
            return Task::none();
        }
        self.polling_agent = true;
        let sock = resolve_agent_socket();
        cosmic::task::future(async move {
            let snap = fetch_agent_prompts(&sock).await;
            cosmic::Action::App(Message::AgentPolled(snap))
        })
    }
}

fn broker_subscription() -> impl cosmic::iced::futures::Stream<Item = Message> {
    cosmic::iced::stream::channel(16, async |mut ui| {
        if let Ok(stream) =
            tokio::net::UnixStream::connect(format!("{SOCKET_DIR}/session.sock")).await
        {
            let (input, mut out) = stream.into_split();
            let mut lines = Lines::new(BufReader::new(input));
            let (tx, mut rx) = mpsc::unbounded_channel();
            let _ = ui.send(Message::BrokerConnected(tx)).await;
            loop {
                tokio::select! {
                    view = lines.next::<View>() => match view {
                        Ok(Some(v)) => { let _ = ui.send(Message::BrokerView(v)).await; }
                        _ => break,
                    },
                    msg = rx.recv() => {
                        let Some(msg) = msg else { break };
                        if send(&mut out, &msg).await.is_err() { break }
                    }
                }
            }
        }
        let _ = ui.send(Message::BrokerDisconnected).await;
        std::future::pending::<()>().await;
    })
}

fn on_key_event(event: Event, _: event::Status, _: cosmic::iced::window::Id) -> Option<Message> {
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            text,
            modifiers,
            ..
        }) => match key {
            Key::Named(Named::Escape) if modifiers.is_empty() => Some(Message::Dismiss),
            Key::Named(Named::Backspace) => Some(Message::KeyErase),
            Key::Named(Named::Enter) => Some(Message::KeydSubmitPin),
            _ if modifiers.control() || modifiers.logo() || modifiers.alt() => None,
            _ => text.map(|t| Message::KeyText(Secret::new(t.to_string()))),
        },
        _ => None,
    }
}

/// Pointer-press-only primary approval button: never fires on stray `Enter` keystrokes.
fn approve_button<'a>(label: &'a str, enabled: bool, msg: Message) -> Element<'a, Message> {
    let inner = container(text::heading(label))
        .center_x(Length::Fill)
        .padding([6, 12]);
    let mut btn = button::custom(inner)
        .width(Length::FillPortion(1))
        .class(theme::Button::Suggested);
    if enabled {
        btn = btn.on_press_down(msg);
    }
    btn.into()
}

fn cancel_button<'a>(label: &'a str, enabled: bool, msg: Message) -> Element<'a, Message> {
    let inner = container(text::heading(label))
        .center_x(Length::Fill)
        .padding([6, 12]);
    let mut btn = button::custom(inner)
        .width(Length::FillPortion(1))
        .class(theme::Button::Standard);
    if enabled {
        btn = btn.on_press(msg);
    }
    btn.into()
}

fn icon_badge<'a>(icon_name: &'a str) -> Element<'a, Message> {
    container(icon::from_name(icon_name).size(28).symbolic(true))
        .padding(14)
        .class(theme::Container::custom(|theme| {
            let cosmic = theme.cosmic();
            let mut bg: cosmic::iced::Color = cosmic.accent_color().into();
            bg.a = 0.16;
            cosmic::iced::widget::container::Style {
                background: Some(Background::Color(bg)),
                icon_color: Some(cosmic.accent_color().into()),
                border: Border {
                    radius: 28.0.into(),
                    width: 1.0,
                    color: {
                        let mut c: cosmic::iced::Color = cosmic.accent_color().into();
                        c.a = 0.35;
                        c
                    },
                },
                ..Default::default()
            }
        }))
        .into()
}

fn kv_row<'a>(label: String, value: String) -> Element<'a, Message> {
    row::with_capacity(2)
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(
            container(text::caption(label).wrapping(Wrapping::WordOrGlyph))
                .width(Length::Fixed(104.0)),
        )
        .push(
            container(text::heading(value).wrapping(Wrapping::WordOrGlyph)).width(Length::Fill),
        )
        .into()
}

fn details_box<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .class(theme::Container::List)
        .padding([12, 14])
        .width(Length::Fill)
        .into()
}

fn format_sas_spaced(sas: &str) -> String {
    let trimmed = sas.trim();
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        format!("{} {}", &trimmed[..3], &trimmed[3..])
    } else {
        trimmed.to_string()
    }
}

impl cosmic::Application for ConsentDialog {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "com.minos.ConsentDialog";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, (): ()) -> (Self, Task<Message>) {
        core.window.show_headerbar = false;
        core.window.show_maximize = false;
        core.window.show_minimize = false;
        core.window.content_container = true;
        let now = Instant::now();
        let mut app = Self {
            core,
            broker_tx: None,
            keyd_view: View::default(),
            broker_ready: false,
            agent_snap: AgentPromptSnapshot::default(),
            agent_ready: false,
            enrol_unchecked: HashSet::new(),
            form: Form::default(),
            reveal_pin: false,
            busy_label: None,
            error_banner: None,
            preapproved_keyd: None,
            active_key: ActivePromptKey::None,
            prompt_shown_at: now,
            started_at: now,
            last_interaction: now,
            polling_agent: false,
        };
        let init_poll = app.poll_agent_task();
        (app, init_poll)
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(broker_subscription),
            event::listen_with(on_key_event),
            cosmic::iced::time::every(Duration::from_millis(650)).map(|_| Message::Tick),
        ])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::BrokerConnected(tx) => {
                self.broker_tx = Some(tx);
                self.broker_ready = true;
            }
            Message::BrokerView(view) => {
                self.broker_ready = true;
                self.keyd_view = view;
                self.sync_active_prompt();
            }
            Message::BrokerDisconnected => {
                self.broker_ready = true;
                self.broker_tx = None;
                self.keyd_view.items.clear();
                self.sync_active_prompt();
            }
            Message::AgentPolled(snap_opt) => {
                self.polling_agent = false;
                self.agent_ready = true;
                if let Some(snap) = snap_opt {
                    self.agent_snap = snap;
                }
                self.sync_active_prompt();
                if self.busy_label.is_none()
                    && self.active_key == ActivePromptKey::None
                    && self.started_at.elapsed() >= INITIAL_GRACE
                {
                    return cosmic::iced::exit();
                }
            }
            Message::Tick => {
                if self.last_interaction.elapsed() > IDLE_TIMEOUT {
                    return cosmic::iced::exit();
                }
                if self.busy_label.is_none()
                    && self.broker_ready
                    && self.agent_ready
                    && self.active_key == ActivePromptKey::None
                    && self.started_at.elapsed() >= INITIAL_GRACE
                {
                    return cosmic::iced::exit();
                }
                return self.poll_agent_task();
            }
            Message::Dismiss => {
                if self.busy_label.is_none() {
                    return cosmic::iced::exit();
                }
            }
            Message::DecideAgentConsent { shown, approve } => {
                self.last_interaction = Instant::now();
                if approve && !self.settled() {
                    self.error_banner =
                        Some("Prompt just appeared — press Allow once more to confirm.".into());
                    return Task::none();
                }
                self.error_banner = None;
                if approve {
                    self.preapproved_keyd = Some((
                        shown.peer_device_id.clone(),
                        shown.service.clone(),
                        Instant::now() + Duration::from_secs(12),
                    ));
                    self.busy_label = Some("Granting access…".into());
                } else {
                    self.busy_label = Some("Declining…".into());
                }
                let sock = resolve_agent_socket();
                return cosmic::task::future(async move {
                    let res = decide_agent_consent(&sock, &shown, approve).await;
                    cosmic::Action::App(Message::AgentActionFinished(res))
                });
            }
            Message::ToggleEnrolService {
                id,
                service,
                enabled,
            } => {
                self.last_interaction = Instant::now();
                let key = (id, service);
                if enabled {
                    self.enrol_unchecked.remove(&key);
                } else {
                    self.enrol_unchecked.insert(key);
                }
            }
            Message::DecideAgentEnrol { id, approve } => {
                self.last_interaction = Instant::now();
                if approve && !self.settled() {
                    self.error_banner =
                        Some("Prompt just appeared — press Pair once more to confirm.".into());
                    return Task::none();
                }
                let consent = if approve {
                    self.agent_snap
                        .pending_enrols
                        .iter()
                        .find(|e| e.id == id)
                        .and_then(|e| e.default_consent.as_ref())
                        .map(|offered| {
                            offered
                                .iter()
                                .filter(|s| {
                                    !self.enrol_unchecked.contains(&(id.clone(), (*s).clone()))
                                })
                                .cloned()
                                .collect::<Vec<_>>()
                        })
                } else {
                    None
                };
                self.busy_label = Some(if approve {
                    "Completing pairing…".into()
                } else {
                    "Declining pairing…".into()
                });
                let sock = resolve_agent_socket();
                return cosmic::task::future(async move {
                    let res = decide_agent_enrol(&sock, &id, approve, consent).await;
                    cosmic::Action::App(Message::AgentActionFinished(res))
                });
            }
            Message::DecideQuickStart {
                session_id,
                approve,
            } => {
                self.last_interaction = Instant::now();
                if approve && !self.settled() {
                    self.error_banner =
                        Some("Prompt just appeared — press Pair once more to confirm.".into());
                    return Task::none();
                }
                self.busy_label = Some(if approve {
                    "Approving Bluetooth Quick Start…".into()
                } else {
                    "Declining…".into()
                });
                let sock = resolve_agent_socket();
                return cosmic::task::future(async move {
                    let res = decide_agent_quick_start(&sock, &session_id, approve).await;
                    cosmic::Action::App(Message::AgentActionFinished(res))
                });
            }
            Message::ConfirmJoinSas { sas, same } => {
                self.last_interaction = Instant::now();
                if same && !self.settled() {
                    self.error_banner =
                        Some("Code just appeared — press Same Code once more.".into());
                    return Task::none();
                }
                self.busy_label = Some(if same {
                    "Confirming pairing code…".into()
                } else {
                    "Cancelling pairing…".into()
                });
                let sock = resolve_agent_socket();
                return cosmic::task::future(async move {
                    let res = confirm_agent_join_sas(&sock, &sas, same).await;
                    cosmic::Action::App(Message::AgentActionFinished(res))
                });
            }
            Message::AgentActionFinished(res) => {
                self.busy_label = None;
                self.preapproved_keyd = None;
                match res {
                    Ok(()) => {
                        self.error_banner = None;
                        return self.poll_agent_task();
                    }
                    Err(e) => {
                        self.error_banner = Some(e);
                        return self.poll_agent_task();
                    }
                }
            }
            Message::KeydConfirm(id) => {
                self.last_interaction = Instant::now();
                if !self.settled() {
                    self.error_banner =
                        Some("Prompt just appeared — press Allow once more to confirm.".into());
                    return Task::none();
                }
                if let Some(ref tx) = self.broker_tx {
                    let _ = tx.send(FromScreen::Answer {
                        id,
                        secret: Secret::new("confirm".into()),
                    });
                }
            }
            Message::KeydRefuse(id) => {
                self.last_interaction = Instant::now();
                if let Some(ref tx) = self.broker_tx {
                    let _ = tx.send(FromScreen::Refuse { id });
                }
            }
            Message::KeydSubmitPin => {
                self.last_interaction = Instant::now();
                let Some(purpose) = self.keyd_purpose() else {
                    return Task::none();
                };
                if let Some(secret) = self.form.submit(purpose)
                    && let Some(item) = self.keyd_view.items.first()
                    && let Some(ref tx) = self.broker_tx
                {
                    let _ = tx.send(FromScreen::Answer {
                        id: item.id,
                        secret,
                    });
                }
            }
            Message::KeyText(secret) => {
                self.last_interaction = Instant::now();
                if let Some(purpose) = self.keyd_purpose() {
                    self.form.push(purpose, secret.expose());
                }
            }
            Message::KeyErase => {
                self.last_interaction = Instant::now();
                if self.keyd_purpose().is_some() {
                    self.form.erase();
                }
            }
            Message::ToggleReveal => {
                self.reveal_pin = !self.reveal_pin;
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let body: Element<'_, Message> = if let Some(item) = self.keyd_view.items.first() {
            self.view_keyd_item(item)
        } else if let Some(consent) = self.agent_snap.pending_consents.first() {
            self.view_agent_consent(consent)
        } else if let Some(ref join) = self.agent_snap.active_join {
            self.view_active_join(join)
        } else if let Some(qs) = self.agent_snap.pending_quick_starts.first() {
            self.view_quick_start(qs)
        } else if let Some(enrol) = self.agent_snap.pending_enrols.first() {
            self.view_pending_enrol(enrol)
        } else {
            column::with_capacity(2)
                .spacing(10)
                .align_x(Alignment::Center)
                .width(Length::Fill)
                .push(icon_badge("emblem-ok-symbolic"))
                .push(text::heading(
                    self.busy_label.as_deref().unwrap_or("All set"),
                ))
                .into()
        };

        let mut outer = column::with_capacity(3)
            .spacing(14)
            .padding([22, 24])
            .width(Length::Fill)
            .push(body);

        if let Some(ref err) = self.error_banner {
            outer = outer.push(
                details_box(
                    text::caption(err.clone()).wrapping(Wrapping::WordOrGlyph),
                ),
            );
        }

        container(scrollable(outer))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_y(Length::Fill)
            .class(theme::Container::WindowBackground)
            .into()
    }
}

impl ConsentDialog {
    fn view_agent_consent<'a>(&'a self, c: &'a AgentPendingConsent) -> Element<'a, Message> {
        let (peer_name, short_id) = format_peer_display(&c.peer_alias, &c.peer_device_id);
        let (cap_title, icon_name, explanation) = describe_service_ui(&c.service);
        let duration = format_duration_human(c.duration_secs.max(60));
        let busy = self.busy_label.is_some();

        let headline = format!("Allow “{peer_name}” to {}?", cap_title.to_lowercase());

        let mut meta = column::with_capacity(4)
            .spacing(8)
            .width(Length::Fill)
            .push(kv_row("Device".into(), format!("{peer_name} ({short_id})")))
            .push(divider::horizontal::light())
            .push(kv_row("Permission".into(), cap_title.into()))
            .push(divider::horizontal::light())
            .push(kv_row(
                "Duration".into(),
                format!("{duration} · Revocable anytime"),
            ));

        if let Some(ref reason) = c.reason
            && !reason.trim().is_empty()
        {
            meta = meta
                .push(divider::horizontal::light())
                .push(kv_row("Message".into(), format!("“{}”", reason.trim())));
        }

        let actions: Element<'_, Message> = if let Some(ref lbl) = self.busy_label {
            container(text::body(lbl.clone()))
                .center_x(Length::Fill)
                .padding([8, 0])
                .into()
        } else {
            row::with_capacity(2)
                .spacing(12)
                .width(Length::Fill)
                .push(cancel_button(
                    "Deny",
                    !busy,
                    Message::DecideAgentConsent {
                        shown: c.clone(),
                        approve: false,
                    },
                ))
                .push(approve_button(
                    "Allow",
                    !busy,
                    Message::DecideAgentConsent {
                        shown: c.clone(),
                        approve: true,
                    },
                ))
                .into()
        };

        column::with_capacity(5)
            .spacing(14)
            .align_x(Alignment::Center)
            .width(Length::Fill)
            .push(icon_badge(icon_name))
            .push(
                text::title4(headline)
                    .align_x(Alignment::Center)
                    .wrapping(Wrapping::WordOrGlyph),
            )
            .push(
                text::body(explanation)
                    .align_x(Alignment::Center)
                    .wrapping(Wrapping::WordOrGlyph),
            )
            .push(details_box(meta))
            .push(actions)
            .into()
    }

    fn view_active_join<'a>(&'a self, join: &'a AgentActiveJoin) -> Element<'a, Message> {
        let sas_display = format_sas_spaced(&join.sas);
        let busy = self.busy_label.is_some();
        let peer_desc = if join.peer_hint.trim().is_empty() {
            "Confirm that your other device shows this exact 6-digit code:".to_string()
        } else {
            format!(
                "Confirm that “{}” shows this exact 6-digit code:",
                join.peer_hint.trim()
            )
        };

        let code_box = details_box(
            container(text::title2(sas_display))
                .center_x(Length::Fill)
                .padding([8, 0]),
        );

        let actions: Element<'_, Message> = if let Some(ref lbl) = self.busy_label {
            container(text::body(lbl.clone()))
                .center_x(Length::Fill)
                .padding([8, 0])
                .into()
        } else {
            row::with_capacity(2)
                .spacing(12)
                .width(Length::Fill)
                .push(cancel_button(
                    "Codes Differ",
                    !busy,
                    Message::ConfirmJoinSas {
                        sas: join.sas.clone(),
                        same: false,
                    },
                ))
                .push(approve_button(
                    "Same Code",
                    !busy,
                    Message::ConfirmJoinSas {
                        sas: join.sas.clone(),
                        same: true,
                    },
                ))
                .into()
        };

        column::with_capacity(5)
            .spacing(14)
            .align_x(Alignment::Center)
            .width(Length::Fill)
            .push(icon_badge("bluetooth-active-symbolic"))
            .push(text::title4("Confirm Pairing Code").align_x(Alignment::Center))
            .push(
                text::body(peer_desc)
                    .align_x(Alignment::Center)
                    .wrapping(Wrapping::WordOrGlyph),
            )
            .push(code_box)
            .push(actions)
            .into()
    }

    fn view_quick_start<'a>(&'a self, qs: &'a AgentPendingQuickStart) -> Element<'a, Message> {
        let (peer_name, short_id) =
            format_peer_display(&qs.joiner_device_name, &qs.joiner_device_id);
        let sas_display = format_sas_spaced(&qs.sas);
        let busy = self.busy_label.is_some();

        let meta = column::with_capacity(3)
            .spacing(8)
            .width(Length::Fill)
            .push(kv_row("Device".into(), format!("{peer_name} ({short_id})")))
            .push(divider::horizontal::light())
            .push(kv_row("Channel".into(), "Bluetooth Quick Start".into()))
            .push(divider::horizontal::light())
            .push(
                container(text::title2(sas_display))
                    .center_x(Length::Fill)
                    .padding([6, 0]),
            );

        let actions: Element<'_, Message> = if let Some(ref lbl) = self.busy_label {
            container(text::body(lbl.clone()))
                .center_x(Length::Fill)
                .padding([8, 0])
                .into()
        } else {
            row::with_capacity(2)
                .spacing(12)
                .width(Length::Fill)
                .push(cancel_button(
                    "Decline",
                    !busy,
                    Message::DecideQuickStart {
                        session_id: qs.session_id.clone(),
                        approve: false,
                    },
                ))
                .push(approve_button(
                    "Confirm & Pair",
                    !busy,
                    Message::DecideQuickStart {
                        session_id: qs.session_id.clone(),
                        approve: true,
                    },
                ))
                .into()
        };

        column::with_capacity(5)
            .spacing(14)
            .align_x(Alignment::Center)
            .width(Length::Fill)
            .push(icon_badge("bluetooth-active-symbolic"))
            .push(
                text::title4(format!("Pair with “{peer_name}”?"))
                    .align_x(Alignment::Center)
                    .wrapping(Wrapping::WordOrGlyph),
            )
            .push(
                text::body("Verify that both screens display the same 6-digit code before pairing.")
                    .align_x(Alignment::Center)
                    .wrapping(Wrapping::WordOrGlyph),
            )
            .push(details_box(meta))
            .push(actions)
            .into()
    }

    fn view_pending_enrol<'a>(&'a self, enrol: &'a AgentPendingEnrol) -> Element<'a, Message> {
        let (peer_name, short_id) = format_peer_display(&enrol.device_name, &enrol.device_id);
        let sas_display = format_sas_spaced(&enrol.sas);
        let busy = self.busy_label.is_some();

        let mut meta = column::with_capacity(6)
            .spacing(8)
            .width(Length::Fill)
            .push(kv_row("Device".into(), format!("{peer_name} ({short_id})")))
            .push(divider::horizontal::light())
            .push(
                container(text::title2(sas_display))
                    .center_x(Length::Fill)
                    .padding([6, 0]),
            );

        if let Some(services) = enrol.default_consent.as_ref().filter(|s| !s.is_empty()) {
            meta = meta
                .push(divider::horizontal::light())
                .push(text::caption("Allow this device to use:"));
            for svc in services {
                let (svc_title, _, _) = describe_service_ui(svc);
                let checked = !self
                    .enrol_unchecked
                    .contains(&(enrol.id.clone(), svc.clone()));
                let eid = enrol.id.clone();
                let sname = svc.clone();
                meta = meta.push(checkbox(checked).label(svc_title).on_toggle(move |en| {
                    Message::ToggleEnrolService {
                        id: eid.clone(),
                        service: sname.clone(),
                        enabled: en,
                    }
                }));
            }
        }

        let actions: Element<'_, Message> = if let Some(ref lbl) = self.busy_label {
            container(text::body(lbl.clone()))
                .center_x(Length::Fill)
                .padding([8, 0])
                .into()
        } else {
            row::with_capacity(2)
                .spacing(12)
                .width(Length::Fill)
                .push(cancel_button(
                    "Decline",
                    !busy,
                    Message::DecideAgentEnrol {
                        id: enrol.id.clone(),
                        approve: false,
                    },
                ))
                .push(approve_button(
                    "Confirm & Pair",
                    !busy,
                    Message::DecideAgentEnrol {
                        id: enrol.id.clone(),
                        approve: true,
                    },
                ))
                .into()
        };

        column::with_capacity(5)
            .spacing(14)
            .align_x(Alignment::Center)
            .width(Length::Fill)
            .push(icon_badge("network-workgroup-symbolic"))
            .push(
                text::title4(format!("Pair with “{peer_name}”?"))
                    .align_x(Alignment::Center)
                    .wrapping(Wrapping::WordOrGlyph),
            )
            .push(
                text::body("Verify that both screens display the same code to add this device to your UXP fabric.")
                    .align_x(Alignment::Center)
                    .wrapping(Wrapping::WordOrGlyph),
            )
            .push(details_box(meta))
            .push(actions)
            .into()
    }

    fn view_keyd_item<'a>(&'a self, item: &'a Item) -> Element<'a, Message> {
        let req = &item.request;
        let checking = item.status == Status::Checking;
        let icon_name = if req.ask == Ask::Confirm {
            "security-high-symbolic"
        } else {
            "dialog-password-symbolic"
        };

        let mut col = column::with_capacity(7)
            .spacing(14)
            .align_x(Alignment::Center)
            .width(Length::Fill)
            .push(icon_badge(icon_name))
            .push(
                text::title4(req.title.clone())
                    .align_x(Alignment::Center)
                    .wrapping(Wrapping::WordOrGlyph),
            );

        if !req.details.is_empty() || req.code.is_some() {
            let mut meta = column::with_capacity(req.details.len() * 2 + 2)
                .spacing(8)
                .width(Length::Fill);
            for (idx, d) in req.details.iter().enumerate() {
                if idx > 0 {
                    meta = meta.push(divider::horizontal::light());
                }
                meta = meta.push(kv_row(d.label.clone(), d.value.clone()));
            }
            if let Some(ref code) = req.code {
                if !req.details.is_empty() {
                    meta = meta.push(divider::horizontal::light());
                }
                meta = meta.push(
                    container(text::title2(format_sas_spaced(code)))
                        .center_x(Length::Fill)
                        .padding([6, 0]),
                );
            }
            col = col.push(details_box(meta));
        }

        if let Status::Wrong { ref message } = item.status
            && self.form.error.is_none()
        {
            col = col.push(
                text::heading(message.clone())
                    .align_x(Alignment::Center)
                    .wrapping(Wrapping::WordOrGlyph),
            );
        }

        match req.ask {
            Ask::Confirm => {
                let subtitle = req.hint.as_deref().unwrap_or(
                    "Confirm whether to authorize this UXP security operation.",
                );
                col = col.push(
                    text::body(subtitle)
                        .align_x(Alignment::Center)
                        .wrapping(Wrapping::WordOrGlyph),
                );
                if checking {
                    col = col.push(text::body("Authorizing…"));
                } else {
                    col = col.push(
                        row::with_capacity(2)
                            .spacing(12)
                            .width(Length::Fill)
                            .push(cancel_button(
                                "Deny",
                                true,
                                Message::KeydRefuse(item.id),
                            ))
                            .push(approve_button(
                                "Allow",
                                true,
                                Message::KeydConfirm(item.id),
                            )),
                    );
                }
            }
            Ask::Wait => {
                col = col
                    .push(
                        text::body(
                            req.hint
                                .as_deref()
                                .unwrap_or("Touch your fingerprint reader or security key."),
                        )
                        .align_x(Alignment::Center),
                    )
                    .push(cancel_button(
                        "Cancel",
                        !checking,
                        Message::KeydRefuse(item.id),
                    ));
            }
            Ask::Pin | Ask::NewPin | Ask::Passphrase | Ask::NewPassphrase => {
                let prompt = match (req.ask, self.form.repeating()) {
                    (Ask::Pin, _) => "Enter your UXP admin PIN to continue.",
                    (Ask::Passphrase, _) => "Enter your passphrase to continue.",
                    (Ask::NewPin, false) => "Choose a new PIN of at least 6 digits.",
                    (Ask::NewPassphrase, false) => "Choose a new passphrase.",
                    (Ask::NewPin | Ask::NewPassphrase, true) => "Re-enter to confirm.",
                    _ => "",
                };
                col = col.push(
                    text::body(req.hint.as_deref().unwrap_or(prompt))
                        .align_x(Alignment::Center)
                        .wrapping(Wrapping::WordOrGlyph),
                );

                let typed = self.form.typed();
                let masked = if self.reveal_pin {
                    typed.to_string()
                } else {
                    "● ".repeat(typed.chars().count())
                };
                let entry_row = row::with_capacity(2)
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .push(
                        container(text::title4(format!("{masked}▏")))
                            .padding([10, 14])
                            .width(Length::Fill)
                            .class(theme::Container::List),
                    )
                    .push(
                        button::text(if self.reveal_pin { "Hide" } else { "Show" })
                            .on_press(Message::ToggleReveal),
                    );
                col = col.push(entry_row);

                if let Some(err) = self.form.error {
                    col = col.push(text::heading(err).align_x(Alignment::Center));
                }

                if req.ask.is_pin() {
                    col = col.push(self.view_touch_numpad());
                }

                if checking {
                    col = col.push(text::body("Verifying…"));
                } else {
                    let can_submit = !self.form.typed().is_empty();
                    let submit_lbl = if req.ask.is_new() {
                        "Continue"
                    } else {
                        "Authenticate"
                    };
                    let mut submit_btn = button::custom(
                        container(text::heading(submit_lbl))
                            .center_x(Length::Fill)
                            .padding([6, 12]),
                    )
                    .width(Length::FillPortion(1))
                    .class(theme::Button::Suggested);
                    if can_submit {
                        submit_btn = submit_btn.on_press(Message::KeydSubmitPin);
                    }
                    col = col.push(
                        row::with_capacity(2)
                            .spacing(12)
                            .width(Length::Fill)
                            .push(cancel_button(
                                "Cancel",
                                true,
                                Message::KeydRefuse(item.id),
                            ))
                            .push(submit_btn),
                    );
                }
            }
        }

        col.into()
    }

    fn view_touch_numpad(&self) -> Element<'_, Message> {
        let digit = |d: &'static str| -> Element<'_, Message> {
            button::custom(container(text::heading(d)).center_x(Length::Fill))
                .padding([10, 4])
                .width(Length::FillPortion(1))
                .class(theme::Button::Standard)
                .on_press(Message::KeyText(Secret::new(d.into())))
                .into()
        };
        let erase: Element<'_, Message> =
            button::custom(container(text::body("⌫")).center_x(Length::Fill))
                .padding([10, 4])
                .width(Length::FillPortion(1))
                .class(theme::Button::Standard)
                .on_press(Message::KeyErase)
                .into();
        let blank: Element<'_, Message> = container(text::body("")).width(Length::FillPortion(1)).into();

        column::with_capacity(4)
            .spacing(6)
            .max_width(280)
            .push(
                row::with_capacity(3)
                    .spacing(6)
                    .push(digit("1"))
                    .push(digit("2"))
                    .push(digit("3")),
            )
            .push(
                row::with_capacity(3)
                    .spacing(6)
                    .push(digit("4"))
                    .push(digit("5"))
                    .push(digit("6")),
            )
            .push(
                row::with_capacity(3)
                    .spacing(6)
                    .push(digit("7"))
                    .push(digit("8"))
                    .push(digit("9")),
            )
            .push(
                row::with_capacity(3)
                    .spacing(6)
                    .push(blank)
                    .push(digit("0"))
                    .push(erase),
            )
            .into()
    }
}

fn main() -> cosmic::iced::Result {
    let settings = Settings::default()
        .size(Size::new(490.0, 520.0))
        .size_limits(
            Limits::NONE
                .min_width(450.0)
                .max_width(540.0)
                .min_height(320.0)
                .max_height(720.0),
        )
        .resizable(None)
        .client_decorations(true)
        .transparent(false)
        .exit_on_close(true)
        .is_daemon(false);
    cosmic::app::run::<ConsentDialog>(settings, ())
}

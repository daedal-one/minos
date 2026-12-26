//! The `Ctrl+Alt+Shift+Esc` MinOS Fleet Diagnostic & Recovery Console.
//!
//! Runs in its own isolated Wayland compositor (`cage`) on VT12 so operators can inspect
//! deployment state, machine/TPM/Secure Boot posture, UXP fabric connectivity, and invoke
//! recovery actions even if a graphical session is unresponsive or at the login greeter.

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::core::text::Wrapping;
use cosmic::iced::keyboard::{self, Key, key::Named};
use cosmic::iced::{
    Alignment, Background, Color, Event, Length, Subscription, event, mouse, touch,
};
use cosmic::widget::{button, column, container, divider, row, scrollable, text};
use cosmic::{Element, theme};
use std::time::{Duration, Instant};
use uxp_approve::diagnostics::{
    FleetDiagnostics, OpsRequest, OpsResponse, RecoveryAction, collect_fleet_diagnostics,
    request_ops,
};
use uxp_approve::protocol::{SOCKET_DIR, Secret};

/// Signature deep-emerald engineering console backdrop (`#0b4a3a`).
const CONSOLE_BG: Color = Color::from_rgb8(0x0b, 0x4a, 0x3a);
/// Auto-return to the user's session if left unattended for 5 minutes.
const IDLE_CLOSE: Duration = Duration::from_secs(300);

#[derive(Debug, Clone)]
enum Message {
    Refresh,
    SnapshotLoaded(Box<FleetDiagnostics>),
    TriggerAction(RecoveryAction),
    CancelConfirm,
    ActionFinished {
        ok: bool,
        message: String,
    },
    ToggleRecoveryKey,
    RecoveryKeyLoaded(Result<Secret, String>),
    Activity,
    Tick,
    Close,
}

struct FleetConsole {
    core: Core,
    diag: Option<FleetDiagnostics>,
    loading: bool,
    action_busy: Option<RecoveryAction>,
    pending_confirm: Option<RecoveryAction>,
    banner: Option<(bool, String)>,
    recovery_key: Option<Secret>,
    loading_key: bool,
    last_activity: Instant,
    _broker_hold: Option<std::os::unix::net::UnixStream>,
}

impl FleetConsole {
    fn fetch_snapshot_task(&mut self) -> Task<Message> {
        self.loading = true;
        cosmic::task::future(async move {
            let snap = match request_ops(&OpsRequest::Snapshot).await {
                Ok(OpsResponse::Snapshot { diagnostics }) => diagnostics,
                _ => Box::new(collect_fleet_diagnostics().await),
            };
            cosmic::Action::App(Message::SnapshotLoaded(snap))
        })
    }
}

fn on_input_event(event: Event, _: event::Status, _: cosmic::iced::window::Id) -> Option<Message> {
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key, modifiers, ..
        }) => match key {
            Key::Named(Named::Escape) if modifiers.is_empty() => Some(Message::Close),
            Key::Character(ref c) if modifiers.is_empty() && (c == "r" || c == "R") => {
                Some(Message::Refresh)
            }
            _ => Some(Message::Activity),
        },
        Event::Mouse(mouse::Event::ButtonPressed(_))
        | Event::Touch(touch::Event::FingerPressed { .. }) => Some(Message::Activity),
        _ => None,
    }
}

fn kv_line<'a>(label: &'a str, value: String) -> Element<'a, Message> {
    row::with_capacity(2)
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(container(text::caption(label)).width(Length::Fixed(132.0)))
        .push(container(text::heading(value).wrapping(Wrapping::WordOrGlyph)).width(Length::Fill))
        .into()
}

fn console_card<'a>(
    title: &'a str,
    body: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let inner = column::with_capacity(3)
        .spacing(10)
        .width(Length::Fill)
        .push(text::title4(title))
        .push(divider::horizontal::default())
        .push(body);
    container(inner)
        .padding(18)
        .width(Length::Fill)
        .class(theme::Container::Card)
        .into()
}

impl cosmic::Application for FleetConsole {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "com.minos.FleetDiagnostics";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, (): ()) -> (Self, Task<Message>) {
        core.window.show_headerbar = false;
        core.window.content_container = false;
        core.window.sharp_corners = true;

        // Hold `screen.sock` while open so `uxp-approve-broker` suppresses duplicate SAK starts.
        let hold =
            std::os::unix::net::UnixStream::connect(format!("{SOCKET_DIR}/screen.sock")).ok();

        let mut app = Self {
            core,
            diag: None,
            loading: false,
            action_busy: None,
            pending_confirm: None,
            banner: None,
            recovery_key: None,
            loading_key: false,
            last_activity: Instant::now(),
            _broker_hold: hold,
        };
        let task = app.fetch_snapshot_task();
        (app, task)
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            event::listen_with(on_input_event),
            cosmic::iced::time::every(Duration::from_secs(5)).map(|_| Message::Tick),
        ])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        if !matches!(message, Message::Tick | Message::SnapshotLoaded(_)) {
            self.last_activity = Instant::now();
        }
        match message {
            Message::Close => return cosmic::iced::exit(),
            Message::Activity => {}
            Message::Tick => {
                if self.last_activity.elapsed() > IDLE_CLOSE {
                    return cosmic::iced::exit();
                }
            }
            Message::Refresh => {
                if !self.loading {
                    return self.fetch_snapshot_task();
                }
            }
            Message::SnapshotLoaded(diag) => {
                self.loading = false;
                if !diag.can_reveal_recovery_key {
                    self.recovery_key = None;
                }
                self.diag = Some(*diag);
            }
            Message::CancelConfirm => {
                self.pending_confirm = None;
            }
            Message::TriggerAction(action) => {
                if self.action_busy.is_some() {
                    return Task::none();
                }
                if action.needs_confirmation() && self.pending_confirm != Some(action) {
                    self.pending_confirm = Some(action);
                    return Task::none();
                }
                self.pending_confirm = None;
                self.action_busy = Some(action);
                self.banner = Some((true, format!("Running {}…", action.label())));
                return cosmic::task::future(async move {
                    let (ok, message) = match request_ops(&OpsRequest::Action { action }).await {
                        Ok(OpsResponse::ActionResult { ok, message }) => (ok, message),
                        Ok(OpsResponse::Error { message }) => (false, message),
                        Ok(_) => (false, "Unexpected response from ops daemon.".into()),
                        Err(e) => (false, format!("Ops daemon unavailable: {e}")),
                    };
                    cosmic::Action::App(Message::ActionFinished { ok, message })
                });
            }
            Message::ActionFinished { ok, message } => {
                self.action_busy = None;
                self.banner = Some((ok, message));
                return self.fetch_snapshot_task();
            }
            Message::ToggleRecoveryKey => {
                if self.recovery_key.is_some() {
                    self.recovery_key = None;
                    return Task::none();
                }
                if self.loading_key {
                    return Task::none();
                }
                self.loading_key = true;
                return cosmic::task::future(async move {
                    let res = match request_ops(&OpsRequest::RevealRecoveryKey).await {
                        Ok(OpsResponse::RecoveryKey { key }) => Ok(key),
                        Ok(OpsResponse::Error { message }) => Err(message),
                        Ok(_) => Err("Unexpected response.".into()),
                        Err(e) => Err(format!("Ops daemon unavailable: {e}")),
                    };
                    cosmic::Action::App(Message::RecoveryKeyLoaded(res))
                });
            }
            Message::RecoveryKeyLoaded(res) => {
                self.loading_key = false;
                match res {
                    Ok(secret) => {
                        self.recovery_key = Some(secret);
                    }
                    Err(err) => {
                        self.banner = Some((false, err));
                    }
                }
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let subtitle = match &self.diag {
            Some(d) => format!(
                "{} ({}) · Kernel {} · Uptime {} · Active session: {} ({}{})",
                d.hostname,
                d.arch,
                d.kernel,
                d.uptime,
                d.active_user,
                d.session_desktop,
                if d.session_locked { ", locked" } else { "" },
            ),
            None => "Collecting live machine, deployment, and UXP fabric telemetry…".into(),
        };

        let header_actions = row::with_capacity(2)
            .spacing(10)
            .align_y(Alignment::Center)
            .push(
                button::standard(if self.loading {
                    "Refreshing…"
                } else {
                    "Refresh (R)"
                })
                .on_press(Message::Refresh),
            )
            .push(button::suggested("Return to Session (Esc)").on_press(Message::Close));

        let header = row::with_capacity(2)
            .spacing(16)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .push(
                column::with_capacity(2)
                    .spacing(4)
                    .width(Length::Fill)
                    .push(text::title3("MinOS Fleet Diagnostic & Recovery Console"))
                    .push(text::caption(subtitle).wrapping(Wrapping::WordOrGlyph)),
            )
            .push(container(header_actions).width(Length::Shrink));

        let mut page = column::with_capacity(5)
            .spacing(14)
            .max_width(1060)
            .width(Length::Fill)
            .push(header);

        if let Some((ok, ref msg)) = self.banner {
            let prefix = if ok { "Status" } else { "Alert" };
            page = page.push(
                container(
                    text::heading(format!("{prefix}: {msg}")).wrapping(Wrapping::WordOrGlyph),
                )
                .padding([10, 14])
                .width(Length::Fill)
                .class(theme::Container::Card),
            );
        }

        if let Some(ref d) = self.diag {
            let left_col = column::with_capacity(2)
                .spacing(14)
                .width(Length::FillPortion(1))
                .push(self.view_deployment_card(d))
                .push(self.view_machine_card(d));

            let right_col = column::with_capacity(2)
                .spacing(14)
                .width(Length::FillPortion(1))
                .push(self.view_uxp_card(d))
                .push(self.view_recovery_card(d));

            page = page.push(
                row::with_capacity(2)
                    .spacing(14)
                    .width(Length::Fill)
                    .push(left_col)
                    .push(right_col),
            );
        } else {
            page = page.push(
                container(text::body("Loading telemetry…"))
                    .padding(24)
                    .width(Length::Fill)
                    .class(theme::Container::Card),
            );
        }

        let centered = container(page).center_x(Length::Fill).padding(20);
        container(scrollable(centered))
            .width(Length::Fill)
            .height(Length::Fill)
            .class(theme::Container::custom(|theme| {
                cosmic::iced::widget::container::Style {
                    background: Some(Background::Color(CONSOLE_BG)),
                    text_color: Some(theme.cosmic().on_bg_color().into()),
                    ..Default::default()
                }
            }))
            .into()
    }
}

impl FleetConsole {
    fn view_deployment_card<'a>(&self, d: &'a FleetDiagnostics) -> Element<'a, Message> {
        let failures = if d.boot_failures.is_empty() {
            "None recorded".into()
        } else {
            d.boot_failures.join(", ")
        };
        let body = column::with_capacity(6)
            .spacing(8)
            .width(Length::Fill)
            .push(kv_line("Booted Generation", d.current_generation.clone()))
            .push(kv_line("Root EROFS CID", d.root_cid.clone()))
            .push(kv_line("OTA Staging", d.staged_update.clone()))
            .push(kv_line("Rollback Target", d.rollback_generation.clone()))
            .push(kv_line("Boot Assessment", d.boot_blessed.clone()))
            .push(kv_line("Boot Failure Logs", failures));
        console_card("Deployment & Boot Integrity", body)
    }

    fn view_machine_card<'a>(&self, d: &'a FleetDiagnostics) -> Element<'a, Message> {
        let nets = if d.network_interfaces.is_empty() {
            "No active network interfaces".into()
        } else {
            d.network_interfaces.join("\n")
        };
        let body = column::with_capacity(8)
            .spacing(8)
            .width(Length::Fill)
            .push(kv_line("Machine ID", d.machine_id.clone()))
            .push(kv_line("Secure Boot", d.secure_boot.clone()))
            .push(kv_line("TPM 2.0", d.tpm2_posture.clone()))
            .push(kv_line("Vault Escrow", d.vault_escrow.clone()))
            .push(kv_line("CPU & Load", d.cpu_summary.clone()))
            .push(kv_line("Memory", d.memory_summary.clone()))
            .push(kv_line("State Volume", d.storage_summary.clone()))
            .push(kv_line("Network", nets));
        console_card("Machine, Hardware Security & Network", body)
    }

    fn view_uxp_card<'a>(&self, d: &'a FleetDiagnostics) -> Element<'a, Message> {
        let mut body = column::with_capacity(10)
            .spacing(8)
            .width(Length::Fill)
            .push(kv_line(
                "Node Identity",
                format!("{} ({})", d.uxp_device_name, d.uxp_device_id),
            ))
            .push(kv_line("Fabric ID", d.uxp_fabric_id.clone()))
            .push(kv_line("QUIC Endpoint", d.uxp_listen_addr.clone()))
            .push(kv_line("Key Service", d.keyd_posture.clone()))
            .push(kv_line(
                "Active Consents",
                format!("{} granted", d.uxp_consents_count),
            ));

        body = body.push(divider::horizontal::light());
        if d.uxp_peers.is_empty() {
            body = body.push(text::caption("Paired Peers: None"));
        } else {
            body = body.push(text::caption(format!("Paired Peers ({}):", d.uxp_peers.len())));
            for p in &d.uxp_peers {
                let status = if p.online {
                    match p.rtt_ms {
                        Some(ms) => format!("Online · {ms} ms · {}", p.endpoint),
                        None => format!("Online · {}", p.endpoint),
                    }
                } else {
                    format!("Offline · {}", p.endpoint)
                };
                body = body.push(kv_line("Peer", format!("{} ({status})", p.alias)));
            }
        }

        body = body.push(divider::horizontal::light());
        let units_line = d
            .units
            .iter()
            .map(|u| {
                let short = u.unit.trim_end_matches(".service");
                format!("{short}: {}", u.state)
            })
            .collect::<Vec<_>>()
            .join("  ·  ");
        body = body.push(text::caption(units_line).wrapping(Wrapping::WordOrGlyph));

        console_card("UXP Fabric & Core Services", body)
    }

    fn view_recovery_card<'a>(&'a self, d: &'a FleetDiagnostics) -> Element<'a, Message> {
        let busy = self.action_busy.is_some();

        let action_btn = |action: RecoveryAction, destructive: bool| -> Element<'_, Message> {
            let mut b = if destructive {
                button::destructive(action.label())
            } else {
                button::standard(action.label())
            };
            if !busy {
                b = b.on_press(Message::TriggerAction(action));
            }
            b.into()
        };

        let mut body = column::with_capacity(7)
            .spacing(10)
            .width(Length::Fill)
            .push(text::caption(
                "Maintenance & emergency recovery actions execute through the privileged system ops broker:",
            ))
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .push(action_btn(RecoveryAction::CheckOtaUpdate, false))
                    .push(action_btn(RecoveryAction::RestartUxpStack, false)),
            )
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .push(action_btn(RecoveryAction::EscrowAndReseal, false))
                    .push(action_btn(RecoveryAction::RestartGraphicalSession, false)),
            )
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .push(action_btn(RecoveryAction::RebootSystem, true))
                    .push(action_btn(RecoveryAction::RebootFirmwareSetup, true)),
            );

        if let Some(confirm_act) = self.pending_confirm {
            body = body.push(divider::horizontal::light()).push(
                row::with_capacity(3)
                    .spacing(10)
                    .align_y(Alignment::Center)
                    .push(
                        container(
                            text::heading(format!("Confirm {}?", confirm_act.label()))
                                .wrapping(Wrapping::WordOrGlyph),
                        )
                        .width(Length::Fill),
                    )
                    .push(button::standard("Cancel").on_press(Message::CancelConfirm))
                    .push(
                        button::destructive("Confirm")
                            .on_press(Message::TriggerAction(confirm_act)),
                    ),
            );
        }

        if d.can_reveal_recovery_key {
            body = body.push(divider::horizontal::light());
            let lbl = if self.recovery_key.is_some() {
                "Hide LUKS2 Recovery Key"
            } else if self.loading_key {
                "Loading…"
            } else {
                "Reveal LUKS2 Recovery Key"
            };
            body = body.push(button::standard(lbl).on_press(Message::ToggleRecoveryKey));
            if let Some(ref secret) = self.recovery_key {
                body = body.push(
                    container(
                        text::monotext(secret.expose().to_owned())
                            .wrapping(Wrapping::WordOrGlyph),
                    )
                    .padding([10, 12])
                    .width(Length::Fill)
                    .class(theme::Container::List),
                );
            }
        }

        console_card("Recovery & Fleet Maintenance", body)
    }
}

fn main() -> cosmic::iced::Result {
    let settings = Settings::default()
        .theme(cosmic::Theme::dark())
        .transparent(false)
        .client_decorations(true)
        .resizable(None);
    cosmic::app::run::<FleetConsole>(settings, ())
}

//! Native `libcosmic` panel applet for `cosmic-applet-uxp`.

use crate::model::{
    AppletModel, GuestShareKind, PendingConsent, REQUESTABLE, RefreshSnapshot, default_agent_sock,
    device_label, request_consent,
};
use crate::ui::render_sections;
use cosmic::Element;
use cosmic::app::{Core, Task};
use cosmic::iced::core::window;
use cosmic::iced::window::Id;
use cosmic::iced::{Rectangle, Subscription};
use cosmic::surface::action::{app_popup, destroy_popup};
use cosmic::widget::{
    button, column, container, flex_row, list_column, row, settings, text, toggler,
};
use std::path::PathBuf;
use std::time::Duration;
use uxp_mcp_bridge::consent::{display_text, service_label};
use uxp_mcp_bridge::control::{ControlClient, default_control_socket_path};
use uxp_mcp_bridge::policy::unix_now;

const APP_ID: &str = "com.minos.CosmicAppletUxp";
/// Keeps the popup on screen; the rest follow as these are answered.
const MAX_SHOWN_REQUESTS: usize = 3;

pub struct UxpApplet {
    core: Core,
    popup: Option<Id>,
    model: AppletModel,
    control: ControlClient,
    uxp_root: PathBuf,
    updating_os: bool,
    refreshing: bool,
    consent_note: Option<String>,
    /// Device whose "Allowed access" or "Request access" section is open.
    grants_open: Option<String>,
    request_open: Option<String>,
    requesting: bool,
}

#[derive(Clone, Debug)]
pub enum Message {
    Tick,
    RefreshDone(Option<RefreshSnapshot>),
    PopupClosed(Id),
    Surface(cosmic::surface::Action<Message>),
    ToggleMaster(bool),
    PanicRevokeAll,
    RevokeLease(String),
    DecideEnrol { id: String, approve: bool },
    ShareOnPairing { id: String, service: String, share: bool },
    DecideConsent { shown: PendingConsent, approve: bool },
    RevokeConsent(String),
    ToggleGrants(String),
    ToggleRequest(String),
    RequestAccess { peer_id: String, peer_name: String, service: &'static str },
    RequestDone(String),
    CreateDropBox,
    CreatePublicReadOnly,
    RevokeGuest(String),
    CheckOsUpdate,
    OsUpdateDone(Result<String, String>),
}

impl UxpApplet {
    fn spawn_refresh_task(&mut self) -> Task<Message> {
        if self.refreshing {
            return Task::none();
        }
        self.refreshing = true;
        let control = self.control.clone();
        let uxp_root = self.uxp_root.clone();
        let default_compute_peer = self.model.default_compute_peer.clone();
        cosmic::task::future(async move {
            let snapshot = tokio::task::spawn_blocking(move || {
                AppletModel::collect_refresh_snapshot(&control, &uxp_root, default_compute_peer)
            })
            .await
            .ok();
            cosmic::Action::App(Message::RefreshDone(snapshot))
        })
    }
}

/// A button that only a pointer or finger press activates: it has no `on_press`, so Enter
/// aimed at something else can never approve.
fn press_only<'a>(
    label: &'a str,
    class: cosmic::theme::Button,
    message: Message,
) -> Element<'a, Message> {
    button::custom(text::body(label))
        .padding([4, 16])
        .class(class)
        .on_press_down(message)
        .into()
}

fn request_card(request: &PendingConsent) -> Element<'_, Message> {
    let mut card = column::with_capacity(3)
        .spacing(6)
        .push(text::body(request.title()));
    if let Some(reason) = request.reason_line() {
        card = card.push(text::caption(reason));
    }
    let decide = |approve| Message::DecideConsent {
        shown: request.clone(),
        approve,
    };
    card.push(
        row::with_capacity(2)
            .spacing(24)
            .push(button::standard("Deny").on_press(decide(false)))
            .push(press_only(
                "Allow",
                cosmic::theme::Button::Standard,
                decide(true),
            )),
    )
    .into()
}

/// What each device may use here, one collapsible group per device.
fn add_grants<'a>(
    mut content: cosmic::widget::ListColumn<'a, Message>,
    state: &'a UxpApplet,
) -> cosmic::widget::ListColumn<'a, Message> {
    let mut devices: Vec<&str> = state
        .model
        .consents
        .iter()
        .map(|c| c.peer_device_id.as_str())
        .collect();
    devices.sort_unstable();
    devices.dedup();
    for device in devices {
        let grants: Vec<_> = state
            .model
            .consents
            .iter()
            .filter(|c| c.peer_device_id == device)
            .collect();
        let name = device_label(grants[0].peer_alias.as_deref().unwrap_or(""), device);
        let open = state.grants_open.as_deref() == Some(device);
        content = content.add(settings::item(
            format!("{name} may use {} things here", grants.len()),
            button::standard(if open { "Hide" } else { "Show" })
                .on_press(Message::ToggleGrants(device.to_string())),
        ));
        if open {
            for grant in grants {
                content = content.add(settings::item(
                    service_label(&grant.service),
                    button::destructive("Revoke")
                        .on_press(Message::RevokeConsent(grant.id.clone())),
                ));
            }
        }
    }
    content
}

fn add_request_access<'a>(
    mut content: cosmic::widget::ListColumn<'a, Message>,
    state: &'a UxpApplet,
) -> cosmic::widget::ListColumn<'a, Message> {
    for peer in &state.model.agent_peers {
        let name = device_label(&peer.alias, &peer.device_id);
        let open = state.request_open.as_deref() == Some(peer.device_id.as_str());
        let mut toggle = button::standard("Request access");
        if !state.requesting {
            toggle = toggle.on_press(Message::ToggleRequest(peer.device_id.clone()));
        }
        content = content.add(settings::item(format!("Use {name}"), toggle));
        if open && !state.requesting {
            let choices = REQUESTABLE
                .iter()
                .map(|(service, label)| {
                    button::standard(*label)
                        .on_press(Message::RequestAccess {
                            peer_id: peer.device_id.clone(),
                            peer_name: name.clone(),
                            service,
                        })
                        .into()
                })
                .collect();
            content = content.add(flex_row(choices).row_spacing(6).column_spacing(6));
        }
    }
    content
}

/// The agent's own notification predates this UI, so say where to answer. The reason is left
/// out: notification daemons may read markup in it.
fn notify_request(request: &PendingConsent) {
    let body = format!("{}. Allow or deny it from the UXP icon in the panel.", request.title())
        .replace(['<', '>', '&'], "");
    std::thread::spawn(move || {
        let _ = std::process::Command::new("notify-send")
            .args(["--app-name", "MinOS", "Access requested", &body])
            .status();
    });
}

impl cosmic::Application for UxpApplet {
    type Executor = cosmic::SingleThreadExecutor;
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
        let uxp_root = PathBuf::from(std::env::var("UXP_ROOT").unwrap_or_else(|_| "/uxp".into()));
        let sock = default_control_socket_path().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "failed to resolve uxp-mcp-bridge control socket path");
            PathBuf::new()
        });
        let control = ControlClient::new(sock);
        let model = AppletModel::new();

        let mut app = Self {
            core,
            popup: None,
            model,
            control,
            uxp_root,
            updating_os: false,
            refreshing: false,
            consent_note: None,
            grants_open: None,
            request_open: None,
            requesting: false,
        };
        let init_refresh = app.spawn_refresh_task();
        (app, init_refresh)
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn subscription(&self) -> Subscription<Message> {
        cosmic::iced::time::every(Duration::from_secs(3)).map(|_| Message::Tick)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                self.model.prune_expired_consents(unix_now());
                return self.spawn_refresh_task();
            }
            Message::RefreshDone(snapshot) => {
                self.refreshing = false;
                if let Some(snap) = snapshot {
                    self.model.apply_refresh_snapshot(snap);
                }
                for request in self.model.take_unannounced() {
                    notify_request(&request);
                }
            }
            Message::PopupClosed(id) => {
                if self.popup.as_ref() == Some(&id) {
                    self.popup = None;
                    if !self.requesting {
                        self.consent_note = None;
                    }
                }
            }
            Message::Surface(a) => {
                return cosmic::task::message(cosmic::Action::Surface(a));
            }
            Message::ToggleMaster(enabled) => {
                let _ = self.model.set_master_enabled(&self.control, enabled);
            }
            Message::PanicRevokeAll => {
                let _ = self.model.panic_revoke_all(&self.control);
            }
            Message::RevokeLease(lease_id) => {
                let _ = self.model.revoke_lease(&self.control, &lease_id);
            }
            Message::DecideEnrol { id, approve } => {
                let sock = default_agent_sock();
                let _ = self.model.decide_enrol(&sock, &id, approve);
            }
            Message::ShareOnPairing { id, service, share } => {
                self.model.set_enrol_share(&id, &service, share);
            }
            Message::DecideConsent { shown, approve } => {
                if approve && !self.model.requests_settled(std::time::Instant::now()) {
                    self.consent_note = Some("The list just changed. Press Allow again.".into());
                    return Task::none();
                }
                let sock = default_agent_sock();
                self.consent_note = self
                    .model
                    .decide_consent(&sock, &shown, approve)
                    .err()
                    .map(|e| display_text(&e.to_string(), 160));
                return self.spawn_refresh_task();
            }
            Message::RevokeConsent(id) => {
                let sock = default_agent_sock();
                self.consent_note = self
                    .model
                    .revoke_consent(&sock, &id)
                    .err()
                    .map(|e| display_text(&e.to_string(), 160));
            }
            Message::ToggleGrants(peer) => {
                self.grants_open = (self.grants_open.as_ref() != Some(&peer)).then_some(peer);
            }
            Message::ToggleRequest(peer) => {
                self.request_open = (self.request_open.as_ref() != Some(&peer)).then_some(peer);
            }
            Message::RequestAccess {
                peer_id,
                peer_name,
                service,
            } => {
                if self.requesting {
                    return Task::none();
                }
                self.requesting = true;
                self.request_open = None;
                self.consent_note = Some(format!(
                    "Waiting for {peer_name}. Press Allow on that device."
                ));
                return cosmic::task::future(async move {
                    let outcome = tokio::task::spawn_blocking(move || {
                        request_consent(&default_agent_sock(), &peer_id, &peer_name, service)
                    })
                    .await
                    .unwrap_or_else(|e| e.to_string());
                    cosmic::Action::App(Message::RequestDone(outcome))
                });
            }
            Message::RequestDone(outcome) => {
                self.requesting = false;
                self.consent_note = Some(outcome);
            }
            Message::CreateDropBox => {
                self.model.create_guest_share(GuestShareKind::DropBox, 900);
            }
            Message::CreatePublicReadOnly => {
                let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
                let public_dir = format!("{home}/Public");
                self.model.create_guest_share(
                    GuestShareKind::ReadOnlyFolder { rid: public_dir },
                    900,
                );
            }
            Message::RevokeGuest(token_id) => {
                self.model.revoke_guest_share(&token_id);
            }
            Message::CheckOsUpdate => {
                if self.updating_os {
                    return Task::none();
                }
                self.updating_os = true;
                self.model.os_update_note = Some("Checking & staging updates…".into());
                return cosmic::task::future(async move {
                    let res = tokio::task::spawn_blocking(|| {
                        let mut tmp_model = AppletModel::new();
                        tmp_model.trigger_os_update_pull()
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                    cosmic::Action::App(Message::OsUpdateDone(res))
                });
            }
            Message::OsUpdateDone(res) => {
                self.updating_os = false;
                match res {
                    Ok(msg) => self.model.os_update_note = Some(msg),
                    Err(e) => self.model.os_update_note = Some(format!("Update check: {e}")),
                }
                return self.spawn_refresh_task();
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let have_popup = self.popup;
        let pill_label = self.model.pill().label;

        // The label is only a tooltip, so the icon itself has to show that something waits.
        let icon = if self.model.attention_count() > 0 {
            "dialog-password-symbolic"
        } else {
            "network-workgroup-symbolic"
        };
        let btn = self
            .core
            .applet
            .icon_button(icon)
            .on_press_with_rectangle(move |offset, bounds| {
                if let Some(id) = have_popup {
                    Message::Surface(destroy_popup(id))
                } else {
                    Message::Surface(app_popup::<UxpApplet>(
                        |_| Default::default(),
                        move |state: &mut UxpApplet| {
                            let new_id = Id::unique();
                            state.popup = Some(new_id);
                            let mut popup_settings = state.core.applet.get_popup_settings(
                                state.core.main_window_id().unwrap(),
                                new_id,
                                None,
                                None,
                                None,
                            );
                            popup_settings.positioner.anchor_rect = Rectangle {
                                x: (bounds.x - offset.x) as i32,
                                y: (bounds.y - offset.y) as i32,
                                width: bounds.width as i32,
                                height: bounds.height as i32,
                            };
                            popup_settings
                        },
                        Some(Box::new(move |state: &UxpApplet| {
                            let sections = render_sections(&state.model);
                            let mut content = list_column();
                            let now = unix_now();

                            // Requests come first because they expire.
                            let waiting: Vec<_> = state
                                .model
                                .pending_consents
                                .iter()
                                .filter(|c| c.expires_at > now)
                                .collect();
                            for request in waiting.iter().take(MAX_SHOWN_REQUESTS) {
                                content = content.add(request_card(request));
                            }
                            if waiting.len() > MAX_SHOWN_REQUESTS {
                                content = content.add(text::body(format!(
                                    "{} more requests waiting",
                                    waiting.len() - MAX_SHOWN_REQUESTS
                                )));
                            }
                            if let Some(note) = &state.consent_note {
                                content = content.add(text::body(note.clone()));
                            }

                            content = content
                                .add(settings::item(
                                    "UXP Fabric & AI Trust",
                                    text::body(sections.pill.label),
                                ))
                                .add(settings::item(
                                    "AI Agent Access (Master)",
                                    container(
                                        toggler(state.model.ai_master_enabled)
                                            .on_toggle(Message::ToggleMaster),
                                    ),
                                ))
                                .add(settings::item(
                                    "Emergency Revocation",
                                    button::destructive("Panic Revoke All")
                                        .on_press(Message::PanicRevokeAll),
                                ));

                            for enrol in &state.model.pending_enrols {
                                let actions = row::with_capacity(2)
                                    .spacing(6)
                                    .push(press_only(
                                        "Approve",
                                        cosmic::theme::Button::Suggested,
                                        Message::DecideEnrol {
                                            id: enrol.id.clone(),
                                            approve: true,
                                        },
                                    ))
                                    .push(button::destructive("Reject").on_press(
                                        Message::DecideEnrol {
                                            id: enrol.id.clone(),
                                            approve: false,
                                        },
                                    ));
                                content = content.add(settings::item(
                                    format!(
                                        "Pair {} · SAS {}",
                                        display_text(&enrol.device_name, 40),
                                        display_text(&enrol.sas, 16)
                                    ),
                                    actions,
                                ));
                                for service in enrol.default_consent.iter().flatten() {
                                    let id = enrol.id.clone();
                                    let name = service.clone();
                                    content = content.add(
                                        settings::item::builder(format!(
                                            "Share with it: {}",
                                            service_label(service)
                                        ))
                                        .checkbox(
                                            state.model.enrol_shares(&enrol.id, service),
                                            move |share| Message::ShareOnPairing {
                                                id: id.clone(),
                                                service: name.clone(),
                                                share,
                                            },
                                        ),
                                    );
                                }
                            }

                            content = add_grants(content, state);
                            content = add_request_access(content, state);

                            for lease in &state.model.active_leases {
                                let lid = lease.lease_id.clone();
                                content = content.add(settings::item(
                                    format!("{} · {}", lease.principal, lease.allowed_tools.join(", ")),
                                    button::destructive("Revoke")
                                        .on_press(Message::RevokeLease(lid)),
                                ));
                            }

                            for peer_row in sections.peer_rows {
                                content =
                                    content.add(settings::item("Fabric Peer", text::body(peer_row)));
                            }

                            let guest_btns = row::with_capacity(2)
                                .spacing(6)
                                .push(
                                    button::standard("Drop-box (15m)")
                                        .on_press(Message::CreateDropBox),
                                )
                                .push(
                                    button::standard("Share Public")
                                        .on_press(Message::CreatePublicReadOnly),
                                );
                            content = content.add(settings::item("Profile-U Guest Share", guest_btns));

                            for guest in &state.model.guest_invitations {
                                let tid = guest.token_id.clone();
                                let mode_tag = if guest.is_live() {
                                    "live · copied"
                                } else {
                                    "local"
                                };
                                content = content.add(settings::item(
                                    format!("{} ({mode_tag})", guest.oob_uri),
                                    button::standard("Revoke").on_press(Message::RevokeGuest(tid)),
                                ));
                            }

                            let update_label = if state.updating_os {
                                "Checking…"
                            } else {
                                "Check & Update"
                            };
                            content = content.add(settings::item(
                                format!("System · {}", sections.os_status_line),
                                button::standard(update_label).on_press(Message::CheckOsUpdate),
                            ));

                            if let Some(hw) = sections.hardware_trust_line {
                                content = content
                                    .add(settings::item("Hardware Security", text::body(hw)));
                            }

                            Element::from(state.core.applet.popup_container(content))
                                .map(cosmic::Action::App)
                        })),
                    ))
                }
            });

        Element::from(self.core.applet.applet_tooltip::<Message>(
            btn,
            pill_label,
            self.popup.is_some(),
            Message::Surface,
            None,
        ))
    }

    fn view_window(&self, _id: Id) -> Element<'_, Message> {
        text::body("MinOS UXP").into()
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}

pub fn run() -> cosmic::iced::Result {
    cosmic::applet::run::<UxpApplet>(())
}

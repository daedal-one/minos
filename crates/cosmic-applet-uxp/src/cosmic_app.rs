//! Native `libcosmic` panel applet for `cosmic-applet-uxp`.

use crate::model::{
    AppletModel, GuestShareKind, PendingConsent, REQUESTABLE, RefreshSnapshot,
    decide_consent_blocking, decide_enrol_blocking, default_agent_sock, request_consent,
};
use crate::ui::{PopupSections, UnifiedDeviceView, render_sections};
use cosmic::Element;
use cosmic::app::{Core, Task};
use cosmic::applet::{menu_button, padded_control};
use cosmic::iced::core::text::Wrapping;
use cosmic::iced::core::window;
use cosmic::iced::window::Id;
use cosmic::iced::{Alignment, Length, Limits, Rectangle, Subscription};
use cosmic::surface::action::{app_popup, destroy_popup};
use cosmic::widget::{
    button, checkbox, column, container, divider, flex_row, icon, row, scrollable, text, toggler,
};
use minos_launcher::ble_quickstart::{
    execute_ble_quickstart_join, execute_ble_quickstart_pair,
    read_active_wifi_credentials_for_quickstart, scan_ble_quickstart_candidates,
    stop_ble_quickstart_scan,
};
use minos_launcher::uxp_identity::{
    PairingCandidate, clear_ble_nudge_via_socket, detect_local_user_profile, pair_peer_via_socket,
    quick_start_cancel_via_socket, quick_start_confirm_via_socket,
    quick_start_host_decide_via_socket, start_pairing_via_socket, stop_pairing_via_socket,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use uxp_mcp_bridge::consent::{display_text, service_label};
use uxp_mcp_bridge::control::{ControlClient, default_control_socket_path};
use uxp_mcp_bridge::policy::unix_now;

const APP_ID: &str = "com.minos.CosmicAppletUxp";
/// Keeps the popup scannable; remaining requests appear as current ones are answered.
const MAX_SHOWN_REQUESTS: usize = 3;
const POPUP_WIDTH: f32 = 420.0;
const POPUP_MAX_HEIGHT: f32 = 660.0;

pub struct UxpApplet {
    core: Core,
    popup: Option<Id>,
    model: AppletModel,
    control: ControlClient,
    uxp_root: PathBuf,
    updating_os: bool,
    refreshing: bool,
    consent_note: Option<String>,
    /// Device key whose "Shared" or "Request…" drawer is open.
    grants_open: Option<String>,
    request_open: Option<String>,
    /// Whether the active AI session leases list is expanded.
    leases_open: bool,
    requesting: bool,
    pairing_joining: bool,
    ble_scan_inflight: bool,
    last_ble_scan: Option<Instant>,
    ble_owned_by_applet: bool,
}

#[derive(Clone, Debug)]
pub enum Message {
    Tick,
    RefreshDone(Option<RefreshSnapshot>),
    PopupClosed(Id),
    Surface(cosmic::surface::Action<Message>),
    ToggleMaster(bool),
    ToggleLeases,
    PanicRevokeAll,
    RevokeLease(String),
    DecideEnrol {
        id: String,
        approve: bool,
    },
    DecideQuickStart {
        session_id: String,
        approve: bool,
    },
    ConfirmJoinCode {
        sas: String,
        same: bool,
    },
    TogglePairingMode,
    PairCandidate(PairingCandidate),
    PairFinished(Result<String, String>),
    BleScanFinished,
    DecisionDone(Option<String>),
    ShareOnPairing {
        id: String,
        service: String,
        share: bool,
    },
    DecideConsent {
        shown: PendingConsent,
        approve: bool,
    },
    RevokeConsent(String),
    ToggleGrants(String),
    ToggleRequest(String),
    RequestAccess {
        peer_id: String,
        peer_name: String,
        service: &'static str,
    },
    RequestDone(String),
    CreateDropBox,
    CreatePublicReadOnly,
    RevokeGuest(String),
    CheckOsUpdate,
    OsUpdateDone(Result<String, String>),
    OpenPath(PathBuf),
    OpenSettings,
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

fn popup_limits() -> Limits {
    Limits::NONE
        .min_width(POPUP_WIDTH)
        .max_width(POPUP_WIDTH)
        .min_height(1.0)
        .max_height(POPUP_MAX_HEIGHT)
}

/// Two-column row where the trailing `Length::Shrink` controls are measured first at full width
/// and the leading `Length::Fill` column wraps cleanly into the remaining space—preventing long
/// identifiers from ever squishing or clipping trailing buttons.
fn split_row<'a>(
    left: impl Into<Element<'a, Message>>,
    right: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    row::with_capacity(2)
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(container(left).width(Length::Fill))
        .push(container(right).width(Length::Shrink))
        .into()
}

fn title_with_caption<'a>(title: String, caption: String) -> Element<'a, Message> {
    column::with_capacity(2)
        .spacing(2)
        .width(Length::Fill)
        .push(text::body(title).wrapping(Wrapping::WordOrGlyph))
        .push(text::caption(caption).wrapping(Wrapping::WordOrGlyph))
        .into()
}

fn card_box<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .class(cosmic::theme::Container::List)
        .padding([10, 12])
        .width(Length::Fill)
        .into()
}

fn section_heading<'a>(label: &'a str) -> Element<'a, Message> {
    container(text::caption_heading(label))
        .padding([6, 4, 2, 4])
        .width(Length::Fill)
        .into()
}

/// A button that only a pointer or touch press activates: it has no `on_press`, so `Enter`
/// aimed elsewhere can never approve a pairing or permission request.
fn press_only<'a>(
    label: &'a str,
    class: cosmic::theme::Button,
    message: Message,
) -> Element<'a, Message> {
    button::custom(text::body(label))
        .padding([6, 14])
        .class(class)
        .on_press_down(message)
        .into()
}

fn request_card(request: &PendingConsent) -> Element<'_, Message> {
    let mut inner = column::with_capacity(3)
        .spacing(8)
        .width(Length::Fill)
        .push(text::heading(request.title()).wrapping(Wrapping::WordOrGlyph));
    if let Some(reason) = request.reason_line() {
        inner = inner.push(text::caption(reason).wrapping(Wrapping::WordOrGlyph));
    }
    let decide = |approve| Message::DecideConsent {
        shown: request.clone(),
        approve,
    };
    inner = inner.push(
        row::with_capacity(2)
            .spacing(8)
            .push(button::standard("Deny").on_press(decide(false)))
            .push(press_only(
                "Allow",
                cosmic::theme::Button::Suggested,
                decide(true),
            )),
    );
    card_box(inner)
}

fn render_device_card<'a>(
    dev: &UnifiedDeviceView,
    state: &'a UxpApplet,
) -> Element<'a, Message> {
    let icon_name = if dev.online {
        "network-transmit-receive-symbolic"
    } else {
        "computer-symbolic"
    };
    let lead = row::with_capacity(2)
        .spacing(10)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(icon::from_name(icon_name).size(16).symbolic(true))
        .push(
            column::with_capacity(2)
                .spacing(2)
                .width(Length::Fill)
                .push(text::heading(dev.title.clone()).wrapping(Wrapping::WordOrGlyph))
                .push(text::caption(dev.subtitle.clone()).wrapping(Wrapping::WordOrGlyph)),
        );

    let grants_open = state.grants_open.as_deref() == Some(dev.key.as_str());
    let req_open = state.request_open.as_deref() == Some(dev.key.as_str());

    let mut actions = row::with_capacity(2).spacing(6).align_y(Alignment::Center);
    if !dev.grants.is_empty() {
        let lbl = if grants_open {
            "Hide".to_string()
        } else {
            format!("Shared ({})", dev.grants.len())
        };
        actions = actions.push(
            button::standard(lbl).on_press(Message::ToggleGrants(dev.key.clone())),
        );
    }
    if dev.can_request_access {
        let req_lbl = if req_open { "Close" } else { "Request…" };
        let mut btn = button::standard(req_lbl);
        if !state.requesting {
            btn = btn.on_press(Message::ToggleRequest(dev.key.clone()));
        }
        actions = actions.push(btn);
    }

    let mut card_col = column::with_capacity(5)
        .spacing(8)
        .width(Length::Fill)
        .push(split_row(lead, actions));

    if grants_open && !dev.grants.is_empty() {
        card_col = card_col.push(divider::horizontal::light());
        let mut grant_list = column::with_capacity(dev.grants.len() + 1)
            .spacing(6)
            .width(Length::Fill)
            .push(text::caption("Allowed on this MinOS device:"));
        for grant in &dev.grants {
            grant_list = grant_list.push(split_row(
                text::body(service_label(&grant.service)).wrapping(Wrapping::WordOrGlyph),
                button::standard("Revoke").on_press(Message::RevokeConsent(grant.id.clone())),
            ));
        }
        card_col = card_col.push(grant_list);
    }

    if req_open
        && !state.requesting
        && let Some(ref peer_id) = dev.peer_device_id
    {
        card_col = card_col.push(divider::horizontal::light());
        let peer_name = dev.title.clone();
        let choices: Vec<Element<'_, Message>> = REQUESTABLE
            .iter()
            .map(|(service, label)| {
                button::standard(*label)
                    .on_press(Message::RequestAccess {
                        peer_id: peer_id.clone(),
                        peer_name: peer_name.clone(),
                        service,
                    })
                    .into()
            })
            .collect();
        card_col = card_col.push(
            column::with_capacity(2)
                .spacing(6)
                .width(Length::Fill)
                .push(text::caption(format!("Ask {} for access to:", dev.title)))
                .push(flex_row(choices).row_spacing(6).column_spacing(6)),
        );
    }

    card_box(card_col)
}

fn render_urgent_alerts<'a>(state: &'a UxpApplet, now: u64) -> Option<Element<'a, Message>> {
    let mut alerts = column::with_capacity(6).spacing(8).width(Length::Fill);
    let mut has_any = false;

    if let Some(note) = &state.consent_note {
        has_any = true;
        alerts = alerts.push(card_box(
            text::caption(note.clone()).wrapping(Wrapping::WordOrGlyph),
        ));
    }

    let waiting: Vec<_> = state
        .model
        .pending_consents
        .iter()
        .filter(|c| c.expires_at > now)
        .collect();
    for request in waiting.iter().take(MAX_SHOWN_REQUESTS) {
        has_any = true;
        alerts = alerts.push(request_card(request));
    }
    if waiting.len() > MAX_SHOWN_REQUESTS {
        has_any = true;
        alerts = alerts.push(text::caption(format!(
            "+{} more access requests waiting",
            waiting.len() - MAX_SHOWN_REQUESTS
        )));
    }

    if let Some(ref join_code) = state.model.active_join {
        has_any = true;
        let sas_txt = display_text(&join_code.sas, 16);
        let mut col = column::with_capacity(3)
            .spacing(8)
            .width(Length::Fill)
            .push(split_row(
                text::heading("Verify pairing code"),
                text::monotext(sas_txt),
            ));
        if join_code.needs_confirmation {
            col = col.push(
                row::with_capacity(2)
                    .spacing(8)
                    .push(press_only(
                        "Same code",
                        cosmic::theme::Button::Suggested,
                        Message::ConfirmJoinCode {
                            sas: join_code.sas.clone(),
                            same: true,
                        },
                    ))
                    .push(button::standard("Different").on_press(Message::ConfirmJoinCode {
                        sas: join_code.sas.clone(),
                        same: false,
                    })),
            );
        } else {
            col = col.push(text::caption("Waiting for confirmation on the other device…"));
        }
        alerts = alerts.push(card_box(col));
    }

    for qs in &state.model.pending_quick_starts {
        has_any = true;
        let dev = display_text(&qs.joiner_device_name, 32);
        let sas = display_text(&qs.sas, 16);
        let col = column::with_capacity(3)
            .spacing(8)
            .width(Length::Fill)
            .push(split_row(
                title_with_caption(format!("Pair {dev}"), "Bluetooth Quick Start".into()),
                text::monotext(sas),
            ))
            .push(
                row::with_capacity(2)
                    .spacing(8)
                    .push(press_only(
                        "Approve",
                        cosmic::theme::Button::Suggested,
                        Message::DecideQuickStart {
                            session_id: qs.session_id.clone(),
                            approve: true,
                        },
                    ))
                    .push(button::standard("Decline").on_press(Message::DecideQuickStart {
                        session_id: qs.session_id.clone(),
                        approve: false,
                    })),
            );
        alerts = alerts.push(card_box(col));
    }

    for enrol in &state.model.pending_enrols {
        has_any = true;
        let dev = display_text(&enrol.device_name, 32);
        let sas = display_text(&enrol.sas, 16);
        let mut col = column::with_capacity(4)
            .spacing(8)
            .width(Length::Fill)
            .push(split_row(
                title_with_caption(format!("Pair {dev}"), "Compare 6-digit code".into()),
                text::monotext(sas),
            ));

        if let Some(services) = enrol.default_consent.as_ref().filter(|s| !s.is_empty()) {
            let mut checks = column::with_capacity(services.len() + 1)
                .spacing(4)
                .width(Length::Fill)
                .push(text::caption("Allow this device to use:"));
            for service in services {
                let id = enrol.id.clone();
                let svc = service.clone();
                checks = checks.push(
                    checkbox(state.model.enrol_shares(&enrol.id, service))
                        .label(service_label(service))
                        .on_toggle(move |share| Message::ShareOnPairing {
                            id: id.clone(),
                            service: svc.clone(),
                            share,
                        }),
                );
            }
            col = col.push(checks);
        }

        col = col.push(
            row::with_capacity(2)
                .spacing(8)
                .push(press_only(
                    "Approve",
                    cosmic::theme::Button::Suggested,
                    Message::DecideEnrol {
                        id: enrol.id.clone(),
                        approve: true,
                    },
                ))
                .push(button::standard("Decline").on_press(Message::DecideEnrol {
                    id: enrol.id.clone(),
                    approve: false,
                })),
        );
        alerts = alerts.push(card_box(col));
    }

    if state.model.pairing_active {
        has_any = true;
        let mut disc = column::with_capacity(state.model.pairing_candidates.len().max(1) + 1)
            .spacing(8)
            .width(Length::Fill);
        if state.model.pairing_candidates.is_empty() {
            disc = disc.push(text::caption(
                "Scanning Wi-Fi & Bluetooth for nearby devices in Pairing Mode…",
            ));
        } else {
            disc = disc.push(text::caption("Nearby devices ready to pair:"));
            for cand in &state.model.pairing_candidates {
                let medium_lbl = match cand.medium.as_str() {
                    "ble" => "Bluetooth",
                    "lan" | "mdns" => "Wi-Fi",
                    _ => "Network",
                };
                let can_pair =
                    state.model.can_invite || cand.can_invite || cand.role == "invite";
                let right_el: Element<'_, Message> = if !can_pair {
                    text::caption("PIN required").into()
                } else if state.pairing_joining {
                    button::standard("Pairing…").into()
                } else {
                    button::suggested("Pair")
                        .on_press(Message::PairCandidate(cand.clone()))
                        .into()
                };
                disc = disc.push(split_row(
                    title_with_caption(display_text(&cand.device_name, 32), medium_lbl.into()),
                    right_el,
                ));
            }
        }
        alerts = alerts.push(card_box(disc));
    }

    has_any.then(|| padded_control(alerts).into())
}

fn render_scrollable_body<'a>(
    state: &'a UxpApplet,
    sections: &PopupSections,
) -> Element<'a, Message> {
    let mut body = column::with_capacity(8).spacing(8).width(Length::Fill);

    // 1. Paired Devices
    body = body.push(section_heading("Paired Devices"));
    if sections.devices.is_empty() {
        body = body.push(card_box(
            text::caption(
                "No paired devices yet. Use Pair Device above to connect your Mac, phone, or tablet.",
            )
            .wrapping(Wrapping::WordOrGlyph),
        ));
    } else {
        for dev in &sections.devices {
            body = body.push(render_device_card(dev, state));
        }
    }

    // 2. AI Agent Trust (progressive disclosure for active bubble/MCP leases)
    body = body.push(section_heading("AI Agent Trust"));
    let lease_count = sections.lease_rows.len();
    let ai_sub = if !state.model.ai_master_enabled {
        "Paused — tool calls blocked".to_string()
    } else if lease_count == 0 {
        "Enabled · No active leases".to_string()
    } else if lease_count == 1 {
        "1 active session lease".to_string()
    } else {
        format!("{lease_count} active session leases")
    };

    let mut ai_card = column::with_capacity(4)
        .spacing(8)
        .width(Length::Fill)
        .push(split_row(
            title_with_caption("AI Agent Access".into(), ai_sub),
            toggler(state.model.ai_master_enabled).on_toggle(Message::ToggleMaster),
        ));

    if lease_count > 0 {
        ai_card = ai_card.push(divider::horizontal::light());
        let toggle_lbl = if state.leases_open {
            "Hide leases".to_string()
        } else {
            format!("Show leases ({lease_count})")
        };
        ai_card = ai_card.push(split_row(
            button::standard(toggle_lbl).on_press(Message::ToggleLeases),
            button::destructive("Revoke All").on_press(Message::PanicRevokeAll),
        ));

        if state.leases_open {
            let mut lease_col = column::with_capacity(lease_count)
                .spacing(6)
                .width(Length::Fill);
            for lease in &sections.lease_rows {
                lease_col = lease_col.push(split_row(
                    title_with_caption(lease.title.clone(), lease.subtitle.clone()),
                    button::standard("Revoke")
                        .on_press(Message::RevokeLease(lease.lease_id.clone())),
                ));
            }
            ai_card = ai_card.push(lease_col);
        }
    }
    body = body.push(card_box(ai_card));

    // 3. Guest Sharing & System Status
    body = body.push(section_heading("Sharing & System"));
    let guest_btns = row::with_capacity(2)
        .spacing(6)
        .align_y(Alignment::Center)
        .push(button::standard("Drop-box").on_press(Message::CreateDropBox))
        .push(button::standard("Public").on_press(Message::CreatePublicReadOnly));

    let mut sys_card = column::with_capacity(5)
        .spacing(8)
        .width(Length::Fill)
        .push(split_row(
            title_with_caption("Guest Link".into(), "Temporary 15-minute access".into()),
            guest_btns,
        ));

    for guest in &state.model.guest_invitations {
        let tid = guest.token_id.clone();
        let kind_lbl = match &guest.kind {
            GuestShareKind::DropBox => "Drop-box",
            GuestShareKind::ReadOnlyFolder { .. } => "Public folder",
        };
        let status_lbl = if guest.is_live() {
            "Live · Link copied to clipboard"
        } else {
            "Local invite"
        };
        sys_card = sys_card.push(split_row(
            title_with_caption(
                format!("{kind_lbl} ({})", display_text(&guest.token_id, 16)),
                status_lbl.into(),
            ),
            button::standard("Revoke").on_press(Message::RevokeGuest(tid)),
        ));
    }

    sys_card = sys_card.push(divider::horizontal::light());

    let os_title = format!("MinOS · {}", sections.os_status_line);
    let os_caption = match (&state.model.os_update_note, &sections.hardware_trust_line) {
        (Some(note), _) => display_text(note, 96),
        (None, Some(hw)) => hw.clone(),
        (None, None) => "Atomic generation updates".into(),
    };
    let update_label = if state.updating_os {
        "Checking…"
    } else {
        "Update"
    };
    let mut update_btn = button::standard(update_label);
    if !state.updating_os {
        update_btn = update_btn.on_press(Message::CheckOsUpdate);
    }
    sys_card = sys_card.push(split_row(
        title_with_caption(os_title, os_caption),
        update_btn,
    ));
    body = body.push(card_box(sys_card));

    scrollable(padded_control(body)).into()
}

fn footer_menu_item<'a>(
    icon_name: &'a str,
    label: &'a str,
    msg: Message,
) -> Element<'a, Message> {
    menu_button(
        row::with_capacity(2)
            .spacing(10)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .push(icon::from_name(icon_name).size(16).symbolic(true))
            .push(text::body(label)),
    )
    .on_press(msg)
    .into()
}

fn render_popup<'a>(
    state: &'a UxpApplet,
    sections: &PopupSections,
) -> Element<'a, cosmic::Action<Message>> {
    let now = unix_now();

    let pair_btn = if state.model.pairing_active {
        button::suggested("Stop Pairing").on_press(Message::TogglePairingMode)
    } else {
        button::standard("Pair Device").on_press(Message::TogglePairingMode)
    };

    let header = padded_control(split_row(
        column::with_capacity(2)
            .spacing(2)
            .width(Length::Fill)
            .push(text::heading("UXP Fabric"))
            .push(text::caption(sections.fabric_subtitle.clone())),
        pair_btn,
    ));

    let mut root = column::with_capacity(7)
        .spacing(4)
        .padding([8, 0])
        .width(Length::Fill)
        .push(header);

    if let Some(alerts) = render_urgent_alerts(state, now) {
        root = root.push(alerts);
    }

    root = root
        .push(padded_control(divider::horizontal::default()))
        .push(render_scrollable_body(state, sections))
        .push(padded_control(divider::horizontal::default()));

    let home_dir = std::env::var("HOME").unwrap_or_else(|_| "/home".into());
    let footer = column::with_capacity(3)
        .spacing(0)
        .width(Length::Fill)
        .push(footer_menu_item(
            "folder-remote-symbolic",
            "Open Shared Folder",
            Message::OpenPath(PathBuf::from(format!("{home_dir}/UXP-Shared"))),
        ))
        .push(footer_menu_item(
            "user-home-symbolic",
            "Open Synced Home",
            Message::OpenPath(PathBuf::from("/uxp/home")),
        ))
        .push(footer_menu_item(
            "emblem-system-symbolic",
            "MinOS & UXP Settings…",
            Message::OpenSettings,
        ));

    root = root.push(footer);

    Element::from(
        state
            .core
            .applet
            .popup_container(root)
            .limits(popup_limits()),
    )
    .map(cosmic::Action::App)
}

/// The agent's own notification predates this UI, so say where to answer. The reason is left
/// out: notification daemons may read markup in it.
fn notify_request(request: &PendingConsent) {
    let body = format!(
        "{}. Allow or deny it from the UXP icon in the panel.",
        request.title()
    )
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
            leases_open: false,
            requesting: false,
            pairing_joining: false,
            ble_scan_inflight: false,
            last_ble_scan: None,
            ble_owned_by_applet: false,
        };
        let init_refresh = app.spawn_refresh_task();
        (app, init_refresh)
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn subscription(&self) -> Subscription<Message> {
        let fast = self.model.pairing_active
            || self.pairing_joining
            || !self.model.pending_enrols.is_empty()
            || !self.model.pending_quick_starts.is_empty()
            || self.model.active_join.is_some();
        let period = if fast {
            Duration::from_millis(800)
        } else {
            Duration::from_secs(3)
        };
        cosmic::iced::time::every(period).map(|_| Message::Tick)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                self.model.prune_expired_consents(unix_now());
                return self.spawn_refresh_task();
            }
            Message::RefreshDone(snapshot) => {
                self.refreshing = false;
                let was_pairing = self.model.pairing_active;
                if let Some(snap) = snapshot {
                    self.model.apply_refresh_snapshot(snap);
                }
                if self.model.active_leases.is_empty() {
                    self.leases_open = false;
                }
                for request in self.model.take_unannounced() {
                    notify_request(&request);
                }
                if was_pairing && !self.model.pairing_active && self.ble_owned_by_applet {
                    self.ble_owned_by_applet = false;
                    return cosmic::task::future(async move {
                        stop_ble_quickstart_scan().await;
                        cosmic::Action::App(Message::BleScanFinished)
                    });
                }
                if self.model.pairing_active
                    && !self.pairing_joining
                    && let Some(nudge) = self.model.ble_nudge.take()
                {
                    let sock = default_agent_sock();
                    let host_id = nudge.host_device_id;
                    let host_name = if nudge.host_device_name.is_empty() {
                        "your other device".to_string()
                    } else {
                        display_text(&nudge.host_device_name, 40)
                    };
                    clear_ble_nudge_via_socket(&sock, &host_id);
                    self.pairing_joining = true;
                    self.consent_note = Some(format!(
                        "Connecting to {host_name} via Bluetooth — compare the 6-digit code…"
                    ));
                    return cosmic::task::future(async move {
                        let res = execute_ble_quickstart_join(&host_id, None, &sock)
                            .await
                            .map(|v| {
                                let peer = v
                                    .get("joined_peer")
                                    .and_then(|p| p.as_str())
                                    .unwrap_or("device");
                                format!("Paired with {}", display_text(peer, 40))
                            })
                            .map_err(|e| display_text(&e.to_string(), 160));
                        cosmic::Action::App(Message::PairFinished(res))
                    });
                }
                if self.model.pairing_active && !self.pairing_joining && !self.ble_scan_inflight {
                    let due = self
                        .last_ble_scan
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(3500));
                    if due {
                        self.ble_scan_inflight = true;
                        self.last_ble_scan = Some(Instant::now());
                        self.ble_owned_by_applet = true;
                        let sock = default_agent_sock();
                        return cosmic::task::future(async move {
                            let _ = scan_ble_quickstart_candidates(&sock).await;
                            cosmic::Action::App(Message::BleScanFinished)
                        });
                    }
                }
            }
            Message::BleScanFinished => {
                self.ble_scan_inflight = false;
            }
            Message::TogglePairingMode => {
                let sock = default_agent_sock();
                if self.model.pairing_active {
                    self.model.pairing_active = false;
                    self.model.pairing_candidates.clear();
                    self.ble_owned_by_applet = false;
                    self.consent_note = Some("Pairing Mode closed.".into());
                    return cosmic::task::future(async move {
                        stop_ble_quickstart_scan().await;
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = stop_pairing_via_socket(&sock);
                        })
                        .await;
                        cosmic::Action::App(Message::DecisionDone(None))
                    });
                } else {
                    self.ble_owned_by_applet = true;
                    self.consent_note = Some(
                        "Pairing Mode open (Wi-Fi & Bluetooth) — select a device on either screen."
                            .into(),
                    );
                    return cosmic::task::future(async move {
                        let sock_start = sock.clone();
                        let res = tokio::task::spawn_blocking(move || {
                            start_pairing_via_socket(&sock_start, "invite", 120, None)
                                .map_err(|e| display_text(&e.to_string(), 160))
                        })
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()));
                        if res.is_ok() {
                            let _ = scan_ble_quickstart_candidates(&sock).await;
                        }
                        cosmic::Action::App(Message::DecisionDone(res.err()))
                    });
                }
            }
            Message::PairCandidate(cand) => {
                if self.pairing_joining {
                    return Task::none();
                }
                self.pairing_joining = true;
                let dev_name = display_text(&cand.device_name, 40);
                self.consent_note = Some(format!(
                    "Connecting to {dev_name} — compare the 6-digit code on both screens…"
                ));
                let sock = default_agent_sock();
                let is_ble = cand.medium == "ble" && cand.invite_uri.is_none();
                return cosmic::task::future(async move {
                    let res = if is_ble {
                        execute_ble_quickstart_pair(cand, None, &sock).await
                    } else {
                        let target_id = cand.device_id;
                        tokio::task::spawn_blocking(move || pair_peer_via_socket(&sock, &target_id))
                            .await
                            .unwrap_or_else(|e| {
                                Err(minos_launcher::uxp_identity::IdentityError::Invite(
                                    e.to_string(),
                                ))
                            })
                    };
                    let mapped = res
                        .map(|v| {
                            let peer = v
                                .get("joined_peer")
                                .and_then(|p| p.as_str())
                                .unwrap_or("device");
                            format!("Paired with {}", display_text(peer, 40))
                        })
                        .map_err(|e| display_text(&e.to_string(), 160));
                    cosmic::Action::App(Message::PairFinished(mapped))
                });
            }
            Message::PairFinished(res) => {
                self.pairing_joining = false;
                self.ble_owned_by_applet = false;
                match res {
                    Ok(msg) => {
                        self.consent_note = Some(msg);
                        std::thread::spawn(|| {
                            let _ = std::process::Command::new("systemctl")
                                .args(["start", "minos-vault-escrow.service"])
                                .status();
                        });
                    }
                    Err(err) => {
                        self.consent_note = Some(format!("Pairing failed: {err}"));
                    }
                }
                return self.spawn_refresh_task();
            }
            Message::ConfirmJoinCode { sas, same } => {
                let sock = default_agent_sock();
                if same {
                    if let Some(ref mut j) = self.model.active_join {
                        j.needs_confirmation = false;
                    }
                    self.consent_note =
                        Some("Code confirmed — waiting for approval on your other device…".into());
                } else {
                    self.model.active_join = None;
                    self.consent_note = Some("Cancelled pairing because codes differed.".into());
                }
                return cosmic::task::future(async move {
                    let err = tokio::task::spawn_blocking(move || {
                        if same {
                            quick_start_confirm_via_socket(&sock, &sas)
                                .err()
                                .map(|e| display_text(&e.to_string(), 160))
                        } else {
                            quick_start_cancel_via_socket(&sock);
                            None
                        }
                    })
                    .await
                    .ok()
                    .flatten();
                    cosmic::Action::App(Message::DecisionDone(err))
                });
            }
            Message::DecideQuickStart {
                session_id,
                approve,
            } => {
                self.model
                    .pending_quick_starts
                    .retain(|q| q.session_id != session_id);
                self.consent_note = Some(if approve {
                    "Approved Bluetooth code — sharing invite…".into()
                } else {
                    "Declined Bluetooth pairing.".into()
                });
                let sock = default_agent_sock();
                return cosmic::task::future(async move {
                    let err = tokio::task::spawn_blocking(move || {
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
                            &sock,
                            &session_id,
                            approve,
                            ssid,
                            psk,
                            user,
                            full,
                        )
                        .err()
                        .map(|e| display_text(&e.to_string(), 160))
                    })
                    .await
                    .ok()
                    .flatten();
                    cosmic::Action::App(Message::DecisionDone(err))
                });
            }
            Message::DecisionDone(err_opt) => {
                if let Some(err) = err_opt {
                    self.consent_note = Some(err);
                }
                return self.spawn_refresh_task();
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
            Message::ToggleLeases => {
                self.leases_open = !self.leases_open;
            }
            Message::PanicRevokeAll => {
                let _ = self.model.panic_revoke_all(&self.control);
                self.leases_open = false;
            }
            Message::RevokeLease(lease_id) => {
                let _ = self.model.revoke_lease(&self.control, &lease_id);
                if self.model.active_leases.is_empty() {
                    self.leases_open = false;
                }
            }
            Message::DecideEnrol { id, approve } => {
                let consent = if approve {
                    self.model.enrol_consent_for(&id)
                } else {
                    None
                };
                self.model.pending_enrols.retain(|p| p.id != id);
                let sock = default_agent_sock();
                return cosmic::task::future(async move {
                    let err = tokio::task::spawn_blocking(move || {
                        decide_enrol_blocking(&sock, &id, approve, consent)
                            .err()
                            .map(|e| display_text(&e.to_string(), 160))
                    })
                    .await
                    .ok()
                    .flatten();
                    cosmic::Action::App(Message::DecisionDone(err))
                });
            }
            Message::ShareOnPairing { id, service, share } => {
                self.model.set_enrol_share(&id, &service, share);
            }
            Message::DecideConsent { shown, approve } => {
                if approve && !self.model.requests_settled(std::time::Instant::now()) {
                    self.consent_note = Some("The list just changed. Press Allow again.".into());
                    return Task::none();
                }
                self.model
                    .pending_consents
                    .retain(|c| !c.id.eq(&shown.id) || c.created_at != shown.created_at);
                let sock = default_agent_sock();
                return cosmic::task::future(async move {
                    let err = tokio::task::spawn_blocking(move || {
                        decide_consent_blocking(&sock, &shown, approve)
                            .err()
                            .map(|e| display_text(&e.to_string(), 160))
                    })
                    .await
                    .ok()
                    .flatten();
                    cosmic::Action::App(Message::DecisionDone(err))
                });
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
            Message::OpenPath(path) => {
                let _ = std::fs::create_dir_all(&path);
                let _ = std::process::Command::new("cosmic-files")
                    .arg(&path)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                if let Some(id) = self.popup.take() {
                    return cosmic::task::message(cosmic::Action::Surface(destroy_popup(id)));
                }
            }
            Message::OpenSettings => {
                let launched = std::process::Command::new("cosmic-settings")
                    .arg("minos")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .is_ok();
                if !launched {
                    let _ = std::process::Command::new("minos-launcher")
                        .arg("--settings")
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn();
                }
                if let Some(id) = self.popup.take() {
                    return cosmic::task::message(cosmic::Action::Surface(destroy_popup(id)));
                }
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let have_popup = self.popup;
        let pill_label = self.model.pill().label;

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
                            popup_settings.positioner.size_limits = popup_limits();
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
                            render_popup(state, &sections)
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

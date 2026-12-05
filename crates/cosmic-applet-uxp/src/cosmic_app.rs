//! Native `libcosmic` panel applet for `cosmic-applet-uxp`.

use crate::model::{AppletModel, GuestShareKind};
use crate::ui::render_sections;
use cosmic::app::{Core, Task};
use cosmic::iced::core::window;
use cosmic::iced::window::Id;
use cosmic::iced::{Rectangle, Subscription};
use cosmic::surface::action::{app_popup, destroy_popup};
use cosmic::widget::{button, container, list_column, settings, text, toggler};
use cosmic::Element;
use std::path::PathBuf;
use std::time::Duration;
use uxp_mcp_bridge::control::ControlClient;

const APP_ID: &str = "com.minos.CosmicAppletUxp";

pub struct UxpApplet {
    core: Core,
    popup: Option<Id>,
    model: AppletModel,
    control: ControlClient,
    uxp_root: PathBuf,
}

#[derive(Clone, Debug)]
pub enum Message {
    Tick,
    PopupClosed(Id),
    Surface(cosmic::surface::Action<Message>),
    ToggleMaster(bool),
    PanicRevokeAll,
    CreateDropBox,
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
        let sock = std::env::var("MINOS_CONTROL_SOCK")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
                PathBuf::from(dir).join("minos/uxp-mcp-bridge.sock")
            });
        let control = ControlClient::new(sock);
        let mut model = AppletModel::new();
        let _ = model.refresh(&control, &uxp_root);

        (
            Self {
                core,
                popup: None,
                model,
                control,
                uxp_root,
            },
            Task::none(),
        )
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
                let _ = self.model.refresh(&self.control, &self.uxp_root);
            }
            Message::PopupClosed(id) => {
                if self.popup.as_ref() == Some(&id) {
                    self.popup = None;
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
            Message::CreateDropBox => {
                self.model.create_guest_share(GuestShareKind::DropBox, 900);
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let have_popup = self.popup;
        let pill_label = self.model.pill().label;

        let btn = self
            .core
            .applet
            .icon_button("network-workgroup-symbolic")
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
                            let mut content = list_column()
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

                            for row in sections.active_lease_rows {
                                content = content.add(settings::item("Active Lease", text::body(row)));
                            }
                            for row in sections.peer_rows {
                                content = content.add(settings::item("Fabric Peer", text::body(row)));
                            }
                            content = content.add(settings::item(
                                "Profile-U Guest Share",
                                button::standard("Create Drop-box (15m)")
                                    .on_press(Message::CreateDropBox),
                            ));
                            for row in sections.guest_rows {
                                content = content.add(settings::item("Guest", text::caption(row)));
                            }
                            content = content.add(settings::item(
                                "System & Store",
                                text::body(sections.os_status_line),
                            ));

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

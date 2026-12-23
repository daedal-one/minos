//! The approval screen. Runs alone in its own compositor on its own terminal.

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::futures::SinkExt;
use cosmic::iced::keyboard::{self, Key, key::Named};
use cosmic::iced::{
    Alignment, Background, Color, Event, Length, Subscription, event, mouse, touch,
};
use cosmic::widget::{button, column, container, row, scrollable, space, text};
use cosmic::{Element, theme};
use std::time::{Duration, Instant};
use tokio::io::BufReader;
use tokio::sync::mpsc;
use uxp_approve::form::{Form, Purpose};
use uxp_approve::protocol::{Ask, FromScreen, Item, Lines, SOCKET_DIR, Secret, Status, View, send};

/// Unlike any desktop's, and looked for by the test.
const BACKGROUND: Color = Color::from_rgb8(0x0b, 0x4a, 0x3a);
/// Left alone, the screen closes, since nothing else can be shown meanwhile.
const IDLE: Duration = Duration::from_secs(120);
const CLOSE_AFTER: Duration = Duration::from_millis(1500);
/// When one request replaces another, what the user is still typing was meant for the first.
const PAUSE: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone)]
enum Message {
    Connected(mpsc::UnboundedSender<FromScreen>),
    View(View),
    Disconnected,
    /// Typed text; a secret so that it never shows up in a log.
    Text(Secret),
    Erase,
    Submit,
    Refuse,
    Close,
    ToggleKeyboard,
    ToggleShift,
    ToggleSymbols,
    ToggleReveal,
    Activity,
    Tick,
}

#[derive(Clone, Copy, PartialEq)]
enum Layer {
    Lower,
    Upper,
    Symbols,
}

struct Screen {
    core: Core,
    broker: Option<mpsc::UnboundedSender<FromScreen>>,
    view: Option<View>,
    form: Form,
    keyboard: bool,
    layer: Layer,
    reveal: bool,
    last_activity: Instant,
    paused_until: Option<Instant>,
    close_at: Option<Instant>,
}

impl Screen {
    fn item(&self) -> Option<&Item> {
        self.view.as_ref()?.items.first()
    }

    /// What the user is typing now, if anything.
    fn purpose(&self) -> Option<Purpose> {
        let view = self.view.as_ref()?;
        view.user.as_ref()?;
        if view.phrase.is_none() {
            return Some(Purpose::Phrase);
        }
        let item = view.items.first()?;
        (item.status != Status::Checking).then_some(Purpose::Request(item.request.ask))
    }

    fn paused(&self) -> bool {
        self.paused_until.is_some_and(|t| Instant::now() < t)
    }

    fn tell(&self, message: FromScreen) {
        if let Some(broker) = &self.broker {
            let _ = broker.send(message);
        }
    }

    fn show(&mut self, view: View) {
        let before = self.item().map(|i| i.id);
        let now = view.items.first().map(|i| i.id);
        if before != now {
            self.form = Form::default();
            self.reveal = false;
        }
        if before.is_some() && before != now {
            match now {
                Some(_) => self.paused_until = Some(Instant::now() + PAUSE),
                None => self.close_at = Some(Instant::now() + CLOSE_AFTER),
            }
        }
        if now.is_some() {
            self.close_at = None;
        }
        self.view = Some(view);
    }

    fn submit(&mut self) {
        let Some(purpose) = self.purpose() else {
            return;
        };
        let Some(entry) = self.form.submit(purpose) else {
            return;
        };
        match purpose {
            Purpose::Phrase => {
                self.keyboard = false;
                self.tell(FromScreen::SetPhrase {
                    phrase: entry.expose().to_owned(),
                });
            }
            Purpose::Request(_) => {
                if let Some(id) = self.item().map(|i| i.id) {
                    self.tell(FromScreen::Answer { id, secret: entry });
                }
            }
        }
    }
}

/// The connection to the broker. It ends when the broker does.
fn connection() -> impl cosmic::iced::futures::Stream<Item = Message> {
    cosmic::iced::stream::channel(16, async |mut ui| {
        if let Ok(stream) =
            tokio::net::UnixStream::connect(format!("{SOCKET_DIR}/screen.sock")).await
        {
            let (input, mut out) = stream.into_split();
            let mut lines = Lines::new(BufReader::new(input));
            let (tx, mut rx) = mpsc::unbounded_channel();
            let _ = ui.send(Message::Connected(tx)).await;
            loop {
                tokio::select! {
                    view = lines.next::<View>() => match view {
                        Ok(Some(view)) => { let _ = ui.send(Message::View(view)).await; }
                        _ => break,
                    },
                    message = rx.recv() => {
                        let Some(message) = message else { break };
                        if send(&mut out, &message).await.is_err() { break }
                    }
                }
            }
        }
        let _ = ui.send(Message::Disconnected).await;
        std::future::pending::<()>().await;
    })
}

fn on_event(event: Event, _: event::Status, _: cosmic::iced::window::Id) -> Option<Message> {
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            text,
            modifiers,
            ..
        }) => match key {
            Key::Named(Named::Enter) => Some(Message::Submit),
            Key::Named(Named::Backspace) => Some(Message::Erase),
            Key::Named(Named::Escape) if modifiers.is_empty() => Some(Message::Close),
            _ if modifiers.control() || modifiers.logo() => None,
            _ => text.map(|t| Message::Text(Secret::new(t.to_string()))),
        },
        Event::Mouse(mouse::Event::ButtonPressed(_))
        | Event::Touch(touch::Event::FingerPressed { .. }) => Some(Message::Activity),
        _ => None,
    }
}

impl cosmic::Application for Screen {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "com.minos.Approve";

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
        let screen = Self {
            core,
            broker: None,
            view: None,
            form: Form::default(),
            keyboard: false,
            layer: Layer::Lower,
            reveal: false,
            last_activity: Instant::now(),
            paused_until: None,
            close_at: None,
        };
        (screen, Task::none())
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(connection),
            event::listen_with(on_event),
            cosmic::iced::time::every(Duration::from_millis(500)).map(|_| Message::Tick),
        ])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        if !matches!(
            message,
            Message::Connected(_) | Message::View(_) | Message::Tick
        ) {
            self.last_activity = Instant::now();
        }
        match message {
            Message::Connected(broker) => self.broker = Some(broker),
            Message::View(view) => self.show(view),
            Message::Disconnected | Message::Close => return cosmic::iced::exit(),
            Message::Text(_) | Message::Erase | Message::Submit | Message::Refuse
                if self.paused() => {}
            Message::Text(t) => {
                if let Some(purpose) = self.purpose() {
                    self.form.push(purpose, t.expose());
                }
                if self.layer == Layer::Upper {
                    self.layer = Layer::Lower;
                }
            }
            Message::Erase => self.form.erase(),
            Message::Submit => self.submit(),
            Message::Refuse => {
                if let Some(id) = self.item().map(|i| i.id) {
                    self.tell(FromScreen::Refuse { id });
                }
            }
            Message::ToggleKeyboard => self.keyboard = !self.keyboard,
            Message::ToggleShift => {
                self.layer = if self.layer == Layer::Upper {
                    Layer::Lower
                } else {
                    Layer::Upper
                }
            }
            Message::ToggleSymbols => {
                self.layer = if self.layer == Layer::Symbols {
                    Layer::Lower
                } else {
                    Layer::Symbols
                }
            }
            Message::ToggleReveal => self.reveal = !self.reveal,
            Message::Activity => {}
            Message::Tick => {
                if self.close_at.is_some_and(|t| Instant::now() >= t)
                    || self.last_activity.elapsed() > IDLE
                {
                    return cosmic::iced::exit();
                }
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let mut page = column::with_capacity(4)
            .spacing(10)
            .align_x(Alignment::Center)
            .max_width(600);
        page = page.push(text::caption("MinOS approval screen"));
        let phrase = self.view.as_ref().and_then(|v| v.phrase.as_deref());
        if let Some(phrase) = phrase {
            page = page.push(text::title3(phrase)).push(text::caption(
                "Your phrase. If it is missing or wrong, this is not the real screen.",
            ));
        }
        page = page.push(
            container(self.view_card())
                .padding(24)
                .width(Length::Fill)
                .class(theme::Container::Card),
        );
        let page = container(page).center_x(Length::Fill).padding(12);
        container(scrollable(page))
            .center(Length::Fill)
            .class(theme::Container::custom(|theme| {
                cosmic::iced::widget::container::Style {
                    background: Some(Background::Color(BACKGROUND)),
                    text_color: Some(theme.cosmic().on_bg_color().into()),
                    ..Default::default()
                }
            }))
            .into()
    }
}

impl Screen {
    fn view_card(&self) -> Element<'_, Message> {
        let mut card = column::with_capacity(16).spacing(12).width(Length::Fill);
        let Some(view) = &self.view else {
            return card.push(text::body("One moment…")).into();
        };
        let Some(user) = &view.user else {
            return card
                .push(text::title4("Nothing to approve"))
                .push(text::body(
                    "Log in first. Requests are shown to the user they are for.",
                ))
                .push(button::standard("Close").on_press(Message::Close))
                .into();
        };
        if self.purpose() == Some(Purpose::Phrase) {
            card = card
                .push(text::title4("Choose your phrase"))
                .push(text::body(
                    "A few words that only you know, such as “blue goat on a bicycle”. This screen \
                     always shows them. A program that imitates it cannot, so never type your PIN \
                     where your phrase is missing. Do not use a password.",
                ))
                .push(self.view_entry(true));
            card = self.push_keys(card);
            let mut buttons = row::with_capacity(3).spacing(8);
            buttons = buttons.push(button::suggested("Save").on_press(Message::Submit));
            return card
                .push(buttons.push(button::standard("Not now").on_press(Message::Close)))
                .into();
        }
        let Some(item) = view.items.first() else {
            let title = match &view.notice {
                Some(notice) => notice.as_str(),
                None if self.close_at.is_some() => "This request has ended",
                None => "Nothing is waiting",
            };
            return card
                .push(text::title4(title))
                .push(button::suggested("Close").on_press(Message::Close))
                .into();
        };

        let request = &item.request;
        card = card.push(text::caption(match view.items.len() {
            1 => format!("For {}", user.name),
            n => format!("For {} · 1 of {n}", user.name),
        }));
        card = card.push(text::title4(&request.title));
        for d in &request.details {
            card = card.push(
                row::with_capacity(2)
                    .spacing(12)
                    .push(text::body(&d.label).width(Length::Fixed(140.0)))
                    .push(text::heading(&d.value).width(Length::Fill)),
            );
        }
        if let Some(code) = &request.code {
            card = card
                .push(text::body(
                    "Check that the other device shows the same code:",
                ))
                .push(text::title2(code));
        }
        if self.paused() {
            return card
                .push(text::body(
                    "The previous request has ended. This is another one.",
                ))
                .into();
        }
        match &item.status {
            Status::Checking => return card.push(text::body("Checking…")).into(),
            Status::Wrong { message } if self.form.error.is_none() => {
                card = card.push(text::heading(message))
            }
            _ => {}
        }
        let what = match (request.ask, self.form.repeating()) {
            (Ask::Pin, _) => "Type your PIN to approve.",
            (Ask::Passphrase, _) => "Type your passphrase to approve.",
            (Ask::NewPin, false) => "Choose a PIN with six or more digits.",
            (Ask::NewPassphrase, false) => "Choose a passphrase.",
            (Ask::NewPin | Ask::NewPassphrase, true) => "Type it again.",
            (Ask::Wait, _) => "Use your fingerprint or security key.",
        };
        card = card.push(text::body(request.hint.as_deref().unwrap_or(what)));
        if request.hint.is_some() && self.form.repeating() {
            card = card.push(text::body(what));
        }
        let approve = button::suggested(if request.ask.is_new() {
            "Continue"
        } else {
            "Approve"
        })
        .on_press_maybe((!self.form.typed().is_empty()).then_some(Message::Submit));
        let refuse = button::destructive("Refuse").on_press(Message::Refuse);
        let later = button::standard("Decide later").on_press(Message::Close);
        if request.ask != Ask::Wait {
            card = card.push(self.view_entry(self.reveal));
        }
        // Beside the number pad, so that all of it fits on a low screen.
        if request.ask.is_pin() {
            let buttons = column::with_capacity(4)
                .spacing(8)
                .push(approve)
                .push(refuse)
                .push(later);
            return card
                .push(
                    row::with_capacity(2)
                        .spacing(24)
                        .push(self.view_pad())
                        .push(buttons),
                )
                .into();
        }
        let mut buttons = row::with_capacity(4).spacing(8);
        if request.ask != Ask::Wait {
            card = self.push_keys(card);
            buttons = buttons.push(approve);
        }
        card.push(buttons.push(refuse).push(space::horizontal()).push(later))
            .into()
    }

    fn view_pad(&self) -> Element<'_, Message> {
        column::with_capacity(4)
            .spacing(4)
            .width(Length::Fixed(280.0))
            .push(key_row(&["1", "2", "3"]))
            .push(key_row(&["4", "5", "6"]))
            .push(key_row(&["7", "8", "9"]))
            .push(
                row::with_capacity(2)
                    .spacing(4)
                    .push(key("0", Message::Text(Secret::new("0".into())), 1))
                    .push(key("Delete", Message::Erase, 2)),
            )
            .into()
    }

    fn view_entry(&self, reveal: bool) -> Element<'_, Message> {
        let typed = self.form.typed();
        let shown = if reveal {
            typed.to_owned()
        } else {
            "●".repeat(typed.chars().count())
        };
        let field = container(text::title4(shown + "▏"))
            .padding([10, 14])
            .width(Length::Fill)
            .class(theme::Container::Secondary);
        match self.form.error {
            None => field.into(),
            Some(error) => column::with_capacity(2)
                .spacing(6)
                .push(field)
                .push(text::heading(error))
                .into(),
        }
    }

    fn push_keys<'a>(
        &'a self,
        card: cosmic::widget::Column<'a, Message, cosmic::Theme, cosmic::Renderer>,
    ) -> cosmic::widget::Column<'a, Message, cosmic::Theme, cosmic::Renderer> {
        let mut toggles = row::with_capacity(2).spacing(8);
        toggles = toggles.push(
            button::text(if self.keyboard {
                "Hide keyboard"
            } else {
                "Show keyboard"
            })
            .on_press(Message::ToggleKeyboard),
        );
        if self.purpose() != Some(Purpose::Phrase) {
            toggles = toggles.push(
                button::text(if self.reveal {
                    "Hide text"
                } else {
                    "Show text"
                })
                .on_press(Message::ToggleReveal),
            );
        }
        let card = card.push(toggles);
        if !self.keyboard {
            return card;
        }
        let rows: [&[&str]; 3] = match self.layer {
            Layer::Lower => [
                &["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"],
                &["a", "s", "d", "f", "g", "h", "j", "k", "l"],
                &["z", "x", "c", "v", "b", "n", "m"],
            ],
            Layer::Upper => [
                &["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"],
                &["A", "S", "D", "F", "G", "H", "J", "K", "L"],
                &["Z", "X", "C", "V", "B", "N", "M"],
            ],
            Layer::Symbols => [
                &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
                &["!", "@", "#", "$", "%", "&", "*", "(", ")", "'"],
                &["-", "_", "=", "+", "/", ":", ";", "?"],
            ],
        };
        let shift = row::with_capacity(9)
            .spacing(4)
            .width(Length::Fill)
            .push(key("Shift", Message::ToggleShift, 2))
            .push(key_row(rows[2]).width(Length::FillPortion(7)))
            .push(key("Delete", Message::Erase, 2));
        let bottom = row::with_capacity(4)
            .spacing(4)
            .width(Length::Fill)
            .push(key(
                if self.layer == Layer::Symbols {
                    "abc"
                } else {
                    "123"
                },
                Message::ToggleSymbols,
                2,
            ))
            .push(key(",", Message::Text(Secret::new(",".into())), 1))
            .push(key("Space", Message::Text(Secret::new(" ".into())), 6))
            .push(key(".", Message::Text(Secret::new(".".into())), 1));
        card.push(
            column::with_capacity(4)
                .spacing(4)
                .push(key_row(rows[0]))
                .push(key_row(rows[1]))
                .push(shift)
                .push(bottom),
        )
    }
}

fn key_row<'a>(
    keys: &[&'static str],
) -> cosmic::widget::Row<'a, Message, cosmic::Theme, cosmic::Renderer> {
    keys.iter().fold(
        row::with_capacity(keys.len())
            .spacing(4)
            .width(Length::Fill),
        |r, k| r.push(key(k, Message::Text(Secret::new((*k).into())), 1)),
    )
}

fn key<'a>(label: &'static str, message: Message, portion: u16) -> Element<'a, Message> {
    button::custom(container(text::body(label)).center_x(Length::Fill))
        .width(Length::FillPortion(portion))
        .padding([12, 2])
        .class(theme::Button::Standard)
        .on_press(message)
        .into()
}

fn main() -> cosmic::iced::Result {
    let settings = Settings::default()
        .theme(cosmic::Theme::dark())
        .transparent(false)
        .client_decorations(true)
        .resizable(None);
    cosmic::app::run::<Screen>(settings, ())
}

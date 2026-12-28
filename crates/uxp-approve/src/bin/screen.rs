//! The `Ctrl+Alt+Shift+Esc` MinOS Fleet Diagnostic & Recovery Console.
//!
//! Runs in its own isolated Wayland compositor (`cage`) on VT12 so operators can inspect
//! deployment state, machine/TPM/Secure Boot posture, UXP fabric connectivity, and invoke
//! recovery actions even if a graphical session is unresponsive or at the login greeter.
//!
//! Everything works with a mouse, with the keyboard alone, and with touch alone: there is no
//! on-screen keyboard outside this program, so the password prompt brings its own.

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::core::text::{LineHeight, Wrapping};
use cosmic::iced::core::widget::operation::{Focusable, Operation, Outcome, Scrollable};
use cosmic::iced::core::widget::operation::{focusable, scrollable::AbsoluteOffset};
use cosmic::iced::core::{Rectangle, Vector};
use cosmic::iced::keyboard::{self, Key, key::Named};
use cosmic::iced::runtime::{task, widget::operation};
use cosmic::iced::{
    Alignment, Background, Border, Color, Event, Length, Subscription, event, mouse, touch, window,
};
use cosmic::widget::{Id, button, column, container, divider, icon, mouse_area, qr_code, row, scrollable, text};
use cosmic::{Element, theme};
use std::time::{Duration, Instant};
use uxp_approve::diagnostics::{
    ConfirmAs, Confirmation, FleetDiagnostics, OpsRequest, OpsResponse, RecoveryAction, Risk,
    collect_fleet_diagnostics, request_ops,
};
use uxp_approve::form::{Form, KEY_PAGES, Purpose};
use uxp_approve::owner::AssignedOwner;
use uxp_approve::protocol::{Ask, SOCKET_DIR, Secret};
use uxp_approve::report::device_report;

/// Signature deep-emerald engineering console backdrop (`#0b4a3a`).
const CONSOLE_BG: Color = Color::from_rgb8(0x0b, 0x4a, 0x3a);
/// Auto-return to the user's session if left unattended for 5 minutes.
const IDLE_CLOSE: Duration = Duration::from_secs(300);
/// Below this width the cards stack in one column.
const NARROW: f32 = 900.0;
const PAGE: &str = "page";
const PASSWORD: Purpose = Purpose::Request(Ask::Passphrase);

type AppAction = cosmic::Action<Message>;

/// Everything that can be pressed, by pointer, finger, `Enter`, `Space` or shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Refresh,
    Close,
    Code(Code),
    Ask(Step),
    HideKey,
    Cancel,
    Confirm,
    ShowPassword,
    Keyboard,
    Letter(char),
    KeyPage(usize),
    Erase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Code {
    Device,
    Owner,
}

/// Something that may need confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Run(RecoveryAction),
    RevealKey,
    /// Shows the details of a limited view.
    Unlock,
}

impl Step {
    fn risk(self) -> Risk {
        match self {
            Self::Run(action) => action.risk(),
            // Not destructive, but whoever has the key can read the disk.
            Self::RevealKey => Risk::Destructive,
            Self::Unlock => Risk::Routine,
        }
    }
    fn needs_password(self) -> bool {
        self == Self::Unlock || self.risk() == Risk::Destructive
    }
    fn label(self) -> &'static str {
        match self {
            Self::Run(action) => action.label(),
            Self::RevealKey => "Reveal LUKS2 Recovery Key",
            Self::Unlock => "Show Details",
        }
    }
    fn consequence(self) -> &'static str {
        match self {
            Self::Run(action) => action.consequence(),
            Self::RevealKey => "Shows the key on this screen. Anyone who has it can read this disk.",
            Self::Unlock => "Shows the owner, user, peers, addresses and IDs.",
        }
    }
}

impl Control {
    fn id(self) -> Id {
        Id::from(format!("{self:?}"))
    }

    /// The controls outside the prompts, to find the one `Space` was pressed on.
    fn on_page() -> impl Iterator<Item = Self> {
        [
            Self::Refresh,
            Self::Close,
            Self::Code(Code::Device),
            Self::Code(Code::Owner),
            Self::HideKey,
            Self::Ask(Step::RevealKey),
            Self::Ask(Step::Unlock),
            Self::Cancel,
            Self::Confirm,
        ]
        .into_iter()
        .chain(RecoveryAction::ALL.map(|a| Self::Ask(Step::Run(a))))
    }

    fn shortcut(key: &str) -> Option<Self> {
        match key {
            "r" | "R" => Some(Self::Refresh),
            "d" | "D" => Some(Self::Code(Code::Device)),
            "u" | "U" => Some(Self::Ask(Step::Unlock)),
            "o" | "O" => Some(Self::Code(Code::Owner)),
            n => n
                .parse::<usize>()
                .ok()
                .and_then(|n| RecoveryAction::ALL.get(n.checked_sub(1)?))
                .map(|a| Self::Ask(Step::Run(*a))),
        }
    }
}

#[derive(Debug, Clone)]
enum Message {
    Press(Control),
    Key {
        key: Key,
        shift: bool,
        text: Option<Secret>,
    },
    SpaceOn(Id),
    ScrollBy(f32),
    SnapshotLoaded(Box<FleetDiagnostics>),
    Finished(Step, Result<OpsResponse, String>),
    Resized(f32),
    Touched,
    Activity,
    Tick,
}

struct Prompt {
    step: Step,
    /// Whose password it asks for, if it does.
    user: Option<String>,
    form: Form,
    error: Option<String>,
    checking: bool,
    show_password: bool,
    keyboard: bool,
    key_page: usize,
}

enum Dialog {
    Prompt(Prompt),
    Code(Code),
}

struct Codes {
    device: Option<qr_code::Data>,
    owner: Option<qr_code::Data>,
}

struct FleetConsole {
    core: Core,
    diag: Option<FleetDiagnostics>,
    codes: Codes,
    loading: bool,
    busy: Option<Step>,
    dialog: Option<Dialog>,
    /// Gets the focus back when the dialog closes.
    opened_from: Option<Control>,
    banner: Option<(bool, String)>,
    recovery_key: Option<Secret>,
    /// Lets this console see the details although the session is not open.
    unlock: Option<Secret>,
    layout: String,
    /// Changes whenever `layout` does.
    flipped: bool,
    touch: bool,
    width: f32,
    last_activity: Instant,
    _broker_hold: Option<std::os::unix::net::UnixStream>,
}

/// Finds how far to scroll so that the focused control is in view.
#[derive(Default)]
struct IntoView {
    view: Option<(Rectangle, Vector)>,
    focused: Option<Rectangle>,
}

impl Operation<f32> for IntoView {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<f32>)) {
        operate(self);
    }
    fn scrollable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        self.view = Some((bounds, translation));
    }
    fn focusable(&mut self, _: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        if state.is_focused() {
            self.focused = Some(bounds);
        }
    }
    fn finish(&self) -> Outcome<f32> {
        const MARGIN: f32 = 24.0;
        let (Some((view, scrolled)), Some(control)) = (self.view, self.focused) else {
            return Outcome::None;
        };
        let above = control.y - scrolled.y - MARGIN - view.y;
        let below = control.y + control.height - scrolled.y + MARGIN - (view.y + view.height);
        if above < 0.0 {
            Outcome::Some(above)
        } else if below > 0.0 {
            Outcome::Some(below)
        } else {
            Outcome::None
        }
    }
}

fn then_show(focus: Task<Message>) -> Task<Message> {
    focus.chain(task::widget(IntoView::default()).map(|by| app(Message::ScrollBy(by))))
}

fn app(message: Message) -> AppAction {
    cosmic::Action::App(message)
}

fn on_input_event(event: Event, status: event::Status, _: window::Id) -> Option<Message> {
    match event {
        // A focused button has already taken its `Enter`.
        Event::Keyboard(keyboard::Event::KeyPressed { .. })
            if status == event::Status::Captured =>
        {
            Some(Message::Activity)
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            text,
            ..
        }) => {
            if modifiers.control() || modifiers.logo() || modifiers.alt() {
                return Some(Message::Activity);
            }
            Some(Message::Key {
                key,
                shift: modifiers.shift(),
                text: text.map(|t| Secret::new(t.to_string())),
            })
        }
        Event::Touch(touch::Event::FingerPressed { .. }) => Some(Message::Touched),
        Event::Mouse(mouse::Event::ButtonPressed(_)) => Some(Message::Activity),
        Event::Window(window::Event::Opened { size, .. } | window::Event::Resized(size)) => {
            Some(Message::Resized(size.width))
        }
        _ => None,
    }
}

async fn ask_ops(request: OpsRequest) -> Result<OpsResponse, String> {
    request_ops(&request)
        .await
        .map_err(|e| format!("Ops daemon unavailable: {e}"))
}

impl FleetConsole {
    fn fetch_snapshot_task(&mut self) -> Task<Message> {
        self.loading = true;
        let token = self.unlock.clone();
        cosmic::task::future(async move {
            let snap = match request_ops(&OpsRequest::Snapshot { token }).await {
                Ok(OpsResponse::Snapshot { diagnostics }) => diagnostics,
                // This user cannot tell whether the session is locked.
                _ => Box::new(collect_fleet_diagnostics().await.without_details()),
            };
            app(Message::SnapshotLoaded(snap))
        })
    }

    fn load(&mut self, diag: FleetDiagnostics) {
        self.loading = false;
        self.touch |= diag.has_touchscreen;
        if !diag.can_reveal_recovery_key {
            self.recovery_key = None;
        }
        let code = |text: String| {
            qr_code::Data::with_error_correction(text, qr_code::ErrorCorrection::Low).ok()
        };
        self.codes = Codes {
            device: code(device_report(&diag)),
            owner: diag
                .owner
                .as_ref()
                .filter(|_| !diag.limited)
                .and_then(|o| code(o.vcard(&diag.hostname))),
        };
        self.diag = Some(diag);
    }

    fn code(&self, code: Code) -> Option<&qr_code::Data> {
        match code {
            Code::Device => self.codes.device.as_ref(),
            Code::Owner => self.codes.owner.as_ref(),
        }
    }

    fn open(&mut self, dialog: Dialog, from: Control) -> Task<Message> {
        // `Enter` must not confirm by itself, so the focus starts on Cancel. A password prompt
        // starts without focus: keys go to the password, and `Enter` sends it.
        let focus = match &dialog {
            Dialog::Prompt(p) if p.user.is_some() => Id::unique(),
            _ => Control::Cancel.id(),
        };
        self.dialog = Some(dialog);
        self.opened_from = Some(from);
        operation::focus(focus)
    }

    fn close_dialog(&mut self) -> Task<Message> {
        self.dialog = None;
        match self.opened_from.take() {
            Some(control) => then_show(operation::focus(control.id())),
            None => Task::none(),
        }
    }

    fn ask(&mut self, step: Step) -> Task<Message> {
        if self.busy.is_some() || self.dialog.is_some() {
            return Task::none();
        }
        let Some(diag) = &self.diag else {
            return Task::none();
        };
        if step == Step::Unlock && !diag.limited {
            return Task::none();
        }
        let user = match (step.risk(), &diag.confirm_as) {
            (Risk::Routine, _) if !step.needs_password() => return self.run(step, None),
            (Risk::Disruptive, _) | (_, ConfirmAs::NoAccountYet) => None,
            (_, ConfirmAs::Account(name)) => Some(name.clone()),
            // The ops daemon refuses and says why.
            (_, ConfirmAs::Unknown) => return self.run(step, None),
        };
        let prompt = Prompt {
            step,
            user,
            form: Form::default(),
            error: None,
            checking: false,
            show_password: false,
            keyboard: self.touch,
            key_page: 0,
        };
        self.open(Dialog::Prompt(prompt), Control::Ask(step))
    }

    fn run(&mut self, step: Step, confirmation: Option<Confirmation>) -> Task<Message> {
        self.busy = Some(step);
        self.banner = Some((true, format!("{}…", step.label())));
        let request = match step {
            Step::Run(action) => OpsRequest::Action {
                action,
                confirmation,
            },
            Step::RevealKey => OpsRequest::RevealRecoveryKey { confirmation },
            Step::Unlock => OpsRequest::Unlock { confirmation },
        };
        cosmic::task::future(async move { app(Message::Finished(step, ask_ops(request).await)) })
    }

    fn confirm(&mut self) -> Task<Message> {
        let Some(Dialog::Prompt(prompt)) = &mut self.dialog else {
            return Task::none();
        };
        if prompt.checking {
            return Task::none();
        }
        let confirmation = match &prompt.user {
            None => None,
            Some(user) => {
                let Some(password) = prompt.form.submit(PASSWORD) else {
                    prompt.error = Some("Enter the password first.".into());
                    return Task::none();
                };
                Some(Confirmation {
                    user: user.clone(),
                    password,
                })
            }
        };
        prompt.checking = true;
        prompt.error = None;
        let step = prompt.step;
        self.run(step, confirmation)
    }

    fn finished(&mut self, step: Step, result: Result<OpsResponse, String>) -> Task<Message> {
        self.busy = None;
        self.banner = None;
        let (ok, message) = match result {
            Ok(OpsResponse::NotConfirmed { message }) => {
                if let Some(Dialog::Prompt(prompt)) = &mut self.dialog
                    && prompt.step == step
                {
                    prompt.checking = false;
                    prompt.error = Some(message);
                    return Task::none();
                }
                (false, message)
            }
            Ok(OpsResponse::RecoveryKey { key }) => {
                self.recovery_key = Some(key);
                return self.close_dialog();
            }
            Ok(OpsResponse::Unlocked { token }) => {
                self.unlock = Some(token);
                let close = self.close_dialog();
                return Task::batch([close, self.fetch_snapshot_task()]);
            }
            Ok(OpsResponse::ActionResult { ok, message }) => (ok, message),
            Ok(OpsResponse::Error { message }) | Err(message) => (false, message),
            Ok(OpsResponse::Snapshot { .. }) => (false, "Unexpected answer.".into()),
        };
        if ok && step == Step::Run(RecoveryAction::RestartGraphicalSession) {
            // The login screen is behind this console.
            return cosmic::iced::exit();
        }
        self.banner = Some((ok, message));
        let close = self.close_dialog();
        Task::batch([close, self.fetch_snapshot_task()])
    }

    fn press(&mut self, control: Control) -> Task<Message> {
        match control {
            Control::Refresh if !self.loading => return self.fetch_snapshot_task(),
            Control::Refresh => {}
            Control::Close => return cosmic::iced::exit(),
            Control::Code(code) => {
                if self.dialog.is_none() && self.code(code).is_some() {
                    return self.open(Dialog::Code(code), control);
                }
            }
            Control::Ask(step) => return self.ask(step),
            Control::HideKey => self.recovery_key = None,
            Control::Cancel => return self.close_dialog(),
            Control::Confirm => return self.confirm(),
            Control::ShowPassword
            | Control::Keyboard
            | Control::Letter(_)
            | Control::KeyPage(_)
            | Control::Erase => {
                if let Some(Dialog::Prompt(p)) = &mut self.dialog {
                    match control {
                        Control::ShowPassword => p.show_password ^= true,
                        Control::Keyboard => p.keyboard ^= true,
                        Control::KeyPage(page) => p.key_page = page,
                        Control::Erase if !p.checking => p.form.erase(),
                        Control::Letter(c) if !p.checking => {
                            p.form.push(PASSWORD, c.encode_utf8(&mut [0; 4]));
                            // Shift counts for one letter.
                            if p.key_page == 1 {
                                p.key_page = 0;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Task::none()
    }

    fn key(&mut self, key: Key, shift: bool, text: Option<Secret>) -> Task<Message> {
        let page = |by: f32| {
            operation::scroll_by(Id::new(PAGE), AbsoluteOffset { x: 0.0, y: by })
        };
        match key {
            Key::Named(Named::Escape) if self.dialog.is_some() => return self.close_dialog(),
            Key::Named(Named::Escape) => return cosmic::iced::exit(),
            Key::Named(Named::Tab) if shift => return then_show(operation::focus_previous()),
            Key::Named(Named::ArrowUp | Named::ArrowLeft) => {
                return then_show(operation::focus_previous());
            }
            Key::Named(Named::Tab | Named::ArrowDown | Named::ArrowRight) => {
                return then_show(operation::focus_next());
            }
            Key::Named(Named::PageUp) => return page(-500.0),
            Key::Named(Named::PageDown) => return page(500.0),
            Key::Named(Named::Home) => return page(-100_000.0),
            Key::Named(Named::End) => return page(100_000.0),
            _ => {}
        }
        if let Some(Dialog::Prompt(prompt)) = &mut self.dialog
            && prompt.user.is_some()
        {
            match key {
                Key::Named(Named::Enter) => return self.confirm(),
                _ if prompt.checking => {}
                Key::Named(Named::Backspace) => prompt.form.erase(),
                _ => {
                    if let Some(text) = text {
                        prompt.form.push(PASSWORD, text.expose());
                        prompt.error = None;
                    }
                }
            }
            return Task::none();
        }
        match key {
            Key::Character(c) if c == " " => {
                task::widget(focusable::find_focused()).map(|id| app(Message::SpaceOn(id)))
            }
            Key::Character(c) if self.dialog.is_none() => match Control::shortcut(&c) {
                Some(control) => self.press(control),
                None => Task::none(),
            },
            _ => Task::none(),
        }
    }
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
        // `key` moves the focus, because it also has to scroll there.
        core.set_keyboard_nav(false);

        // Hold `screen.sock` while open so `uxp-approve-broker` suppresses duplicate SAK starts.
        let hold =
            std::os::unix::net::UnixStream::connect(format!("{SOCKET_DIR}/screen.sock")).ok();

        let mut app = Self {
            core,
            diag: None,
            codes: Codes {
                device: None,
                owner: None,
            },
            loading: false,
            busy: None,
            dialog: None,
            opened_from: None,
            banner: None,
            recovery_key: None,
            unlock: None,
            layout: String::new(),
            flipped: false,
            touch: false,
            width: 1280.0,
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
        let task = self.handle(message);
        let layout = self.layout();
        if layout != self.layout {
            self.layout = layout;
            self.flipped ^= true;
        }
        task
    }

    fn view(&self) -> Element<'_, Message> {
        self.view_window()
    }
}

impl FleetConsole {
    fn handle(&mut self, message: Message) -> Task<Message> {
        if matches!(
            message,
            Message::Press(_) | Message::Key { .. } | Message::Touched | Message::Activity
        ) {
            self.last_activity = Instant::now();
        }
        match message {
            Message::Press(control) => return self.press(control),
            Message::Key { key, shift, text } => return self.key(key, shift, text),
            Message::SpaceOn(id) => {
                if let Some(control) = Control::on_page().find(|c| c.id() == id) {
                    return self.press(control);
                }
            }
            Message::ScrollBy(y) => {
                return operation::scroll_by(Id::new(PAGE), AbsoluteOffset { x: 0.0, y });
            }
            Message::SnapshotLoaded(diag) => self.load(*diag),
            Message::Finished(step, result) => return self.finished(step, result),
            Message::Resized(width) => self.width = width,
            Message::Touched => self.touch = true,
            Message::Activity => {}
            Message::Tick => {
                if self.last_activity.elapsed() > IDLE_CLOSE {
                    return cosmic::iced::exit();
                }
            }
        }
        Task::none()
    }

    fn view_window(&self) -> Element<'_, Message> {
        // A dialog replaces the page, so the focus cannot leave it.
        let content = match (&self.dialog, &self.diag) {
            (Some(Dialog::Prompt(prompt)), _) => self.view_prompt(prompt),
            (Some(Dialog::Code(code)), _) => self.view_code(*code),
            (None, diag) => self.view_page(diag.as_ref()),
        };
        // iced loses track of named controls that move among their neighbours, and panics. Another
        // type of widget around them makes it build the page anew. Focus is kept by name.
        let content = if self.flipped {
            mouse_area(content).into()
        } else {
            content
        };
        let centered = container(content).center_x(Length::Fill).padding(20);
        container(
            scrollable(centered)
                .id(Id::new(PAGE))
                .width(Length::Fill)
                .height(Length::Fill),
        )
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

fn kv_line<'a>(label: &'a str, value: String) -> Element<'a, Message> {
    row::with_capacity(2)
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(container(text::caption(label)).width(Length::Fixed(132.0)))
        .push(container(text::heading(value).wrapping(Wrapping::WordOrGlyph)).width(Length::Fill))
        .into()
}

fn console_card<'a>(title: &'a str, body: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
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

fn warning_title<'a>(title: String) -> Element<'a, Message> {
    row::with_capacity(2)
        .spacing(8)
        .align_y(Alignment::Center)
        .push(icon::from_name("dialog-warning-symbolic").size(20))
        .push(text::heading(title).wrapping(Wrapping::WordOrGlyph))
        .into()
}

fn with_shortcut(label: &str, key: &str) -> String {
    format!("{label} ({key})")
}

fn short_cid(cid: &str) -> String {
    if cid.len() > 20 && cid.is_ascii() {
        format!("{}…{}", &cid[..10], &cid[cid.len() - 8..])
    } else {
        cid.to_string()
    }
}

impl FleetConsole {
    /// Which controls are on screen, and where.
    fn layout(&self) -> String {
        let dialog = match &self.dialog {
            None => "page".to_string(),
            Some(Dialog::Code(code)) => format!("{code:?}"),
            Some(Dialog::Prompt(p)) => format!("{:?} {} {}", p.step, p.keyboard, p.key_page),
        };
        let diag = self.diag.as_ref();
        format!(
            "{dialog} {:?}",
            (
                self.narrow(),
                self.recovery_key.is_some(),
                diag.map(|d| (d.limited, d.owner.is_some(), d.can_reveal_recovery_key)),
                (self.codes.device.is_some(), self.codes.owner.is_some()),
            )
        )
    }

    fn narrow(&self) -> bool {
        self.width < NARROW
    }

    /// Finger-sized when there is a touchscreen.
    fn button<'a>(
        &self,
        label: String,
        class: theme::Button,
        width: Length,
        press: Option<Control>,
        id: Id,
    ) -> Element<'a, Message> {
        let (height, font, line, side) = if self.touch {
            (52.0, 17.0, 24.0, 22)
        } else {
            (36.0, 14.0, 20.0, 16)
        };
        // The ready-made text buttons do not grow beyond their label.
        button::custom(
            container(text(label).size(font).line_height(LineHeight::Absolute(line.into())))
                .center_x(if width == Length::Shrink { width } else { Length::Fill })
                .center_y(Length::Fill),
        )
        .class(class)
        .id(id)
        .width(width)
        .height(Length::Fixed(height))
        .padding([0, side])
        .on_press_maybe(press.map(Message::Press))
        .into()
    }

    fn side_by_side<'a>(
        &self,
        spacing: u16,
        left: impl Into<Element<'a, Message>>,
        right: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        if self.narrow() {
            column::with_capacity(2)
                .spacing(spacing)
                .width(Length::Fill)
                .push(left)
                .push(right)
                .into()
        } else {
            row::with_capacity(2)
                .spacing(spacing)
                .width(Length::Fill)
                .push(container(left).width(Length::FillPortion(1)))
                .push(container(right).width(Length::FillPortion(1)))
                .into()
        }
    }

    fn view_page<'a>(&'a self, diag: Option<&'a FleetDiagnostics>) -> Element<'a, Message> {
        let subtitle = match diag {
            Some(d) => format!(
                "{} · {} ({}) · Kernel {} · Uptime {} · {}",
                d.owner
                    .as_ref()
                    .map_or("Personal".into(), |o| o.managed_by()),
                d.hostname,
                d.arch,
                d.kernel,
                d.uptime,
                match (d.limited, d.session_locked) {
                    (true, true) => "Session locked".to_string(),
                    _ if d.limited || d.active_uid.is_none() => "Nobody logged in".to_string(),
                    (_, locked) => format!(
                        "Active session: {} ({}{})",
                        d.active_user,
                        d.session_desktop,
                        if locked { ", locked" } else { "" },
                    ),
                },
            ),
            None => "Collecting live machine, deployment, and UXP fabric telemetry…".into(),
        };
        let refresh = if self.loading {
            "Refreshing…".into()
        } else {
            with_shortcut("Refresh", "R")
        };
        let mut header_actions = row::with_capacity(3)
            .spacing(10)
            .align_y(Alignment::Center);
        if diag.is_some_and(|d| d.limited) {
            let control = Control::Ask(Step::Unlock);
            header_actions = header_actions.push(self.button(
                with_shortcut(Step::Unlock.label(), "U"),
                theme::Button::Standard,
                Length::Shrink,
                self.busy.is_none().then_some(control),
                control.id(),
            ));
        }
        let header_actions = header_actions
            .push(self.button(
                refresh,
                theme::Button::Standard,
                Length::Shrink,
                Some(Control::Refresh),
                Control::Refresh.id(),
            ))
            .push(self.button(
                with_shortcut("Return to Session", "Esc"),
                theme::Button::Suggested,
                Length::Shrink,
                Some(Control::Close),
                Control::Close.id(),
            ));
        let title = column::with_capacity(2)
            .spacing(4)
            .width(Length::Fill)
            .push(text::title3("MinOS Fleet Diagnostic & Recovery Console"))
            .push(text::caption(subtitle).wrapping(Wrapping::WordOrGlyph));
        let header: Element<'_, Message> = if self.narrow() {
            column::with_capacity(2)
                .spacing(12)
                .push(title)
                .push(header_actions)
                .into()
        } else {
            row::with_capacity(2)
                .spacing(16)
                .align_y(Alignment::Center)
                .width(Length::Fill)
                .push(title)
                .push(header_actions)
                .into()
        };

        let mut page = column::with_capacity(6)
            .spacing(14)
            .max_width(1060)
            .width(Length::Fill)
            .push(header);

        if let Some((ok, msg)) = &self.banner {
            page = page.push(if *ok {
                container(text::heading(format!("Status: {msg}")).wrapping(Wrapping::WordOrGlyph))
                    .padding([10, 14])
                    .width(Length::Fill)
                    .class(theme::Container::Card)
                    .into()
            } else {
                warning_title(msg.clone())
            });
        }

        let Some(d) = diag else {
            return page
                .push(
                    container(text::body("Loading telemetry…"))
                        .padding(24)
                        .width(Length::Fill)
                        .class(theme::Container::Card),
                )
                .into();
        };
        let left = column::with_capacity(2)
            .spacing(14)
            .push(self.view_deployment_card(d))
            .push(self.view_machine_card(d));
        let right = column::with_capacity(2)
            .spacing(14)
            .push(self.view_uxp_card(d))
            .push(self.view_recovery_card(d));
        page = page
            .push(match &d.owner {
                Some(o) if *o != AssignedOwner::default() => {
                    self.side_by_side(14, self.view_device_code(d), self.view_owner(o))
                }
                _ => self.view_device_code(d),
            })
            .push(self.side_by_side(14, left, right));
        if !self.touch {
            page = page.push(text::caption(
                "Tab or arrow keys: move  ·  Enter or Space: press  ·  Page Up/Down: scroll  ·  D: device code  ·  O: owner code  ·  1–6: recovery actions",
            ));
        }
        page.into()
    }

    /// A QR code that opens enlarged, next to what it is.
    fn view_code_card<'a>(
        &self,
        title: &'a str,
        code: Code,
        data: &'a qr_code::Data,
        about: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let control = Control::Code(code);
        let picture = button::custom(white_code(data, 180.0))
            .padding(4)
            .class(theme::Button::Image)
            .id(control.id())
            .on_press(Message::Press(control));
        console_card(
            title,
            row::with_capacity(2)
                .spacing(16)
                .align_y(Alignment::Center)
                .push(picture)
                .push(about),
        )
    }

    fn view_device_code<'a>(&'a self, d: &'a FleetDiagnostics) -> Element<'a, Message> {
        let about = column::with_capacity(3)
            .spacing(6)
            .width(Length::Fill)
            .push(text::heading(d.hostname.clone()))
            .push_maybe((!d.limited).then(|| text::caption(short_cid(&d.uxp_device_id))));
        match &self.codes.device {
            Some(data) => self.view_code_card("This Device", Code::Device, data, about),
            None => console_card("This Device", about),
        }
    }

    fn view_owner<'a>(&'a self, o: &AssignedOwner) -> Element<'a, Message> {
        let mut about = column::with_capacity(6).spacing(6).width(Length::Fill);
        let organization = [&o.organization, &o.department]
            .into_iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ");
        let tag = if o.asset_tag.is_empty() {
            String::new()
        } else {
            format!("Asset tag {}", o.asset_tag)
        };
        if !o.name.is_empty() {
            about = about.push(text::heading(o.name.clone()).wrapping(Wrapping::WordOrGlyph));
        }
        for line in [organization, o.email.clone(), o.phone.clone(), tag] {
            if !line.is_empty() {
                about = about.push(text::caption(line).wrapping(Wrapping::WordOrGlyph));
            }
        }
        match &self.codes.owner {
            Some(data) => self.view_code_card("Assigned Owner", Code::Owner, data, about),
            None => console_card("Assigned Owner", about),
        }
    }

    fn view_code(&self, code: Code) -> Element<'_, Message> {
        let (title, about) = match code {
            Code::Device => (
                "This Device",
                "Scan with a phone camera. The code holds plain text and no secrets.",
            ),
            Code::Owner => (
                "Assigned Owner",
                "Scan with a phone camera to get the owner's contact card.",
            ),
        };
        let mut body = column::with_capacity(4)
            .spacing(16)
            .align_x(Alignment::Center)
            .width(Length::Fill)
            .push(text::body(about).wrapping(Wrapping::WordOrGlyph));
        if let Some(data) = self.code(code) {
            body = body.push(white_code(data, (self.width - 120.0).clamp(240.0, 460.0)));
        }
        body = body.push(self.button(
            with_shortcut("Close", "Esc"),
            theme::Button::Suggested,
            Length::Shrink,
            Some(Control::Cancel),
            Control::Cancel.id(),
        ));
        container(console_card(title, body)).max_width(620).into()
    }

    fn view_prompt<'a>(&'a self, p: &'a Prompt) -> Element<'a, Message> {
        let destructive = p.step.risk() == Risk::Destructive;
        let mut body = column::with_capacity(8)
            .spacing(14)
            .width(Length::Fill)
            .push(text::body(p.step.consequence()).wrapping(Wrapping::WordOrGlyph));

        if let Some(user) = &p.user {
            let typed = p.form.typed();
            let shown = if p.show_password {
                typed.to_string()
            } else {
                "•".repeat(typed.chars().count())
            };
            body = body
                .push(
                    text::body(if user.is_empty() {
                        "Enter the account password to continue.".to_string()
                    } else {
                        format!("Enter the password of {user} to continue.")
                    })
                        .wrapping(Wrapping::WordOrGlyph),
                )
                .push(
                    container(
                        text::title4(format!("{shown}▏")).wrapping(Wrapping::WordOrGlyph),
                    )
                    .padding([12, 14])
                    .width(Length::Fill)
                    .class(theme::Container::List),
                )
                .push(
                    row::with_capacity(2)
                        .spacing(10)
                        .push(self.button(
                            if p.show_password { "Hide password" } else { "Show password" }.into(),
                            theme::Button::Text,
                            Length::Shrink,
                            Some(Control::ShowPassword),
                            Control::ShowPassword.id(),
                        ))
                        .push(self.button(
                            if p.keyboard { "Hide keyboard" } else { "On-screen keyboard" }.into(),
                            theme::Button::Text,
                            Length::Shrink,
                            Some(Control::Keyboard),
                            Control::Keyboard.id(),
                        )),
                );
        }
        if let Some(error) = &p.error {
            body = body.push(warning_title(error.clone()));
        }

        let confirm = if p.checking {
            "Working…"
        } else {
            p.step.label()
        };
        let class = if destructive {
            theme::Button::Destructive
        } else {
            theme::Button::Suggested
        };
        body = body.push(
            row::with_capacity(2)
                .spacing(12)
                .width(Length::Fill)
                .push(self.button(
                    with_shortcut("Cancel", "Esc"),
                    theme::Button::Standard,
                    Length::FillPortion(1),
                    (!p.checking).then_some(Control::Cancel),
                    Control::Cancel.id(),
                ))
                .push(self.button(
                    confirm.into(),
                    class,
                    Length::FillPortion(1),
                    (!p.checking).then_some(Control::Confirm),
                    Control::Confirm.id(),
                )),
        );
        if p.user.is_some() && p.keyboard {
            body = body.push(self.view_keyboard(p.key_page));
        }
        let width = if p.keyboard { 760 } else { 560 };
        container(console_card(p.step.label(), body))
            .max_width(width)
            .into()
    }

    fn view_keyboard(&self, page: usize) -> Element<'_, Message> {
        let key = |label: String, width: u16, control: Control| -> Element<'_, Message> {
            button::custom(
                container(text::title4(label).wrapping(Wrapping::None))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
            )
            .padding(0)
            .width(Length::FillPortion(width))
            .height(Length::Fixed(52.0))
            .class(theme::Button::Standard)
            .id(control.id())
            .on_press(Message::Press(control))
            .into()
        };
        let mut keys = column::with_capacity(5).spacing(6).width(Length::Fill);
        for (i, letters) in KEY_PAGES[page].iter().enumerate() {
            let mut line = row::with_capacity(12).spacing(6).width(Length::Fill);
            let last = i == 3;
            if last && page < 2 {
                line = line.push(key("Shift".into(), 3, Control::KeyPage(1 - page)));
            }
            for c in letters.chars() {
                line = line.push(key(c.to_string(), 2, Control::Letter(c)));
            }
            if last {
                line = line.push(key("Delete".into(), 3, Control::Erase));
            }
            keys = keys.push(line);
        }
        let (label, other) = if page == 2 { ("ABC", 0) } else { ("#+=", 2) };
        keys.push(
            row::with_capacity(2)
                .spacing(6)
                .width(Length::Fill)
                .push(key(label.into(), 1, Control::KeyPage(other)))
                .push(key("Space".into(), 4, Control::Letter(' '))),
        )
        .into()
    }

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
            .push(kv_line("Root EROFS CID", short_cid(&d.root_cid)))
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
            .push_maybe((!d.limited).then(|| kv_line("Machine ID", d.machine_id.clone())))
            .push(kv_line("Secure Boot", d.secure_boot.clone()))
            .push(kv_line("TPM 2.0", d.tpm2_posture.clone()))
            .push(kv_line("Vault Escrow", d.vault_escrow.clone()))
            .push(kv_line("CPU & Load", d.cpu_summary.clone()))
            .push(kv_line("Memory", d.memory_summary.clone()))
            .push(kv_line("State Volume", d.storage_summary.clone()))
            .push_maybe((!d.limited).then(|| kv_line("Network", nets)));
        console_card("Machine, Hardware Security & Network", body)
    }

    fn view_uxp_card<'a>(&self, d: &'a FleetDiagnostics) -> Element<'a, Message> {
        let mut body = column::with_capacity(16).spacing(8).width(Length::Fill);
        if !d.limited {
            body = body
                .push(kv_line(
                    "Node Identity",
                    format!("{} ({})", d.uxp_device_name, d.uxp_device_id),
                ))
                .push(kv_line("Fabric ID", d.uxp_fabric_id.clone()))
                .push(kv_line("QUIC Endpoint", d.uxp_listen_addr.clone()));
        }
        body = body.push(kv_line("Key Service", d.keyd_posture.clone()));
        if !d.limited {
            body = body.push(kv_line(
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

        }

        body = body.push(divider::horizontal::light());
        for u in &d.units {
            body = body.push(kv_line(
                u.unit.trim_end_matches(".service"),
                u.state.to_string(),
            ));
        }

        console_card("UXP Fabric & Core Services", body)
    }

    fn view_step(&self, step: Step) -> Element<'_, Message> {
        let class = if step.risk() == Risk::Destructive {
            theme::Button::Destructive
        } else {
            theme::Button::Standard
        };
        let number = RecoveryAction::ALL
            .iter()
            .position(|a| step == Step::Run(*a))
            .map(|i| (i + 1).to_string());
        let label = match number {
            Some(n) => with_shortcut(step.label(), &n),
            None => step.label().to_string(),
        };
        let control = Control::Ask(step);
        self.button(
            label,
            class,
            Length::Fill,
            self.busy.is_none().then_some(control),
            control.id(),
        )
    }

    fn view_recovery_card<'a>(&'a self, d: &'a FleetDiagnostics) -> Element<'a, Message> {
        let mut body = column::with_capacity(9).spacing(12).width(Length::Fill);
        for action in RecoveryAction::ALL
            .into_iter()
            .filter(|a| a.risk() != Risk::Destructive)
        {
            body = body.push(self.view_step(Step::Run(action)));
        }
        body = body.push(divider::horizontal::default());
        for action in RecoveryAction::ALL
            .into_iter()
            .filter(|a| a.risk() == Risk::Destructive)
        {
            body = body.push(self.view_step(Step::Run(action)));
        }

        if let Some(secret) = &self.recovery_key {
            body = body
                .push(
                    container(
                        text::monotext(secret.expose().to_owned()).wrapping(Wrapping::WordOrGlyph),
                    )
                    .padding([10, 12])
                    .width(Length::Fill)
                    .class(theme::Container::List),
                )
                .push(self.button(
                    "Hide LUKS2 Recovery Key".into(),
                    theme::Button::Standard,
                    Length::Fill,
                    Some(Control::HideKey),
                    Control::HideKey.id(),
                ));
        } else if d.can_reveal_recovery_key {
            body = body.push(self.view_step(Step::RevealKey));
        }
        console_card("Recovery & Fleet Maintenance", body)
    }
}

/// Black on white whatever the theme: many scanners cannot read inverted codes.
fn white_code(data: &qr_code::Data, size: f32) -> Element<'_, Message> {
    container(qr_code(data).total_size(size).style(|_| qr_code::Style {
        cell: Color::BLACK,
        background: Color::WHITE,
    }))
    .padding(8)
    .class(theme::Container::custom(|_| {
        cosmic::iced::widget::container::Style {
            background: Some(Background::Color(Color::WHITE)),
            border: Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }))
    .into()
}

fn main() -> cosmic::iced::Result {
    let settings = Settings::default()
        .theme(cosmic::Theme::dark())
        .transparent(false)
        .client_decorations(true)
        .resizable(None);
    cosmic::app::run::<FleetConsole>(settings, ())
}

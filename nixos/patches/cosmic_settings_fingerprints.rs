// SPDX-License-Identifier: MPL-2.0
//
//! Fingerprints of the signed-in user, shown under the password on the Users page.
//!
//! The D-Bus interface, finger list and status texts come from Enroll
//! (<https://github.com/cosmic-utils/enroll>, MPL-2.0).
//!
//! fprintd asks for the account password through polkit before it adds or removes a finger, so
//! this page never sees it. Each operation uses its own D-Bus connection: dropping the task closes
//! it, and fprintd then frees the reader.

use cosmic::iced::futures::channel::mpsc::Sender;
use cosmic::iced::futures::{SinkExt, StreamExt};
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, ListColumn, settings, text};
use cosmic::{Element, Task};

/// fprintd's names, index fingers and thumbs first.
const FINGERS: [&str; 10] = [
    "right-index-finger",
    "right-thumb",
    "left-index-finger",
    "left-thumb",
    "right-middle-finger",
    "right-ring-finger",
    "right-little-finger",
    "left-middle-finger",
    "left-ring-finger",
    "left-little-finger",
];

#[zbus::proxy(
    interface = "net.reactivated.Fprint.Manager",
    default_service = "net.reactivated.Fprint",
    default_path = "/net/reactivated/Fprint/Manager",
    gen_blocking = false
)]
trait Manager {
    #[zbus(object = "Device")]
    fn get_default_device(&self);
}

// An empty user name means the caller.
#[zbus::proxy(
    interface = "net.reactivated.Fprint.Device",
    default_service = "net.reactivated.Fprint",
    gen_blocking = false
)]
trait Device {
    fn claim(&self, username: &str) -> zbus::Result<()>;
    fn release(&self) -> zbus::Result<()>;
    fn list_enrolled_fingers(&self, username: &str) -> zbus::Result<Vec<String>>;
    fn delete_enrolled_finger(&self, finger_name: &str) -> zbus::Result<()>;
    fn enroll_start(&self, finger_name: &str) -> zbus::Result<()>;
    fn enroll_stop(&self) -> zbus::Result<()>;

    #[zbus(signal)]
    fn enroll_status(&self, result: String, done: bool) -> zbus::Result<()>;

    #[zbus(property, name = "num-enroll-stages")]
    fn num_enroll_stages(&self) -> zbus::Result<i32>;
}

#[derive(Clone, Debug)]
pub enum Message {
    /// Enrolled fingers, or `None` without a reader.
    Loaded(Option<Vec<String>>),
    Add,
    Select(usize),
    Start,
    /// The password was accepted; the reader wants this many scans.
    Ready(u32),
    Status(String, bool),
    Failed(String),
    Close,
    Remove(String),
    Removed(Result<(), String>),
}

#[derive(Clone, Debug)]
enum Step {
    Choose,
    Password,
    Scan { status: String },
    Done,
    Failed(String),
}

#[derive(Clone, Debug)]
struct Enrolment {
    fingers: Vec<&'static str>,
    names: Vec<String>,
    selected: usize,
    step: Step,
    scans: u32,
    stages: u32,
    task: Option<cosmic::iced::task::Handle>,
}

impl Enrolment {
    fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct State {
    enrolled: Option<Vec<String>>,
    enrolment: Option<Enrolment>,
    removing: bool,
    error: Option<String>,
}

impl State {
    pub fn load() -> Task<Message> {
        cosmic::task::future(async {
            Message::Loaded(match enrolled_fingers().await {
                Ok(fingers) => Some(fingers),
                Err(why) => {
                    tracing::info!(?why, "no usable fingerprint reader");
                    None
                }
            })
        })
    }

    /// Stops a running enrolment and frees the reader.
    pub fn leave(&mut self) {
        if let Some(mut enrolment) = self.enrolment.take() {
            enrolment.stop();
        }
        self.error = None;
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Loaded(enrolled) => self.enrolled = enrolled,

            Message::Add => {
                let enrolled = self.enrolled.as_deref().unwrap_or_default();
                let fingers: Vec<_> = FINGERS
                    .into_iter()
                    .filter(|finger| !enrolled.iter().any(|e| e == finger))
                    .collect();
                self.error = None;
                self.enrolment = Some(Enrolment {
                    names: fingers.iter().map(|finger| finger_name(finger)).collect(),
                    fingers,
                    selected: 0,
                    step: Step::Choose,
                    scans: 0,
                    stages: 0,
                    task: None,
                });
            }

            Message::Select(index) => {
                if let Some(enrolment) = &mut self.enrolment {
                    enrolment.selected = index;
                }
            }

            Message::Start => {
                if let Some(enrolment) = &mut self.enrolment
                    && let Some(finger) = enrolment.fingers.get(enrolment.selected).copied()
                {
                    enrolment.stop();
                    enrolment.scans = 0;
                    enrolment.step = Step::Password;
                    let (task, handle) = Task::stream(cosmic::iced::stream::channel(
                        4,
                        move |mut sender: Sender<Message>| async move {
                            if let Err(why) = enroll(finger, &mut sender).await {
                                tracing::error!(?why, "failed to enroll a finger");
                                _ = sender.send(Message::Failed(error_text(&why))).await;
                            }
                        },
                    ))
                    .abortable();
                    enrolment.task = Some(handle);
                    return task;
                }
            }

            Message::Ready(stages) => {
                if let Some(enrolment) = &mut self.enrolment {
                    enrolment.stages = stages;
                    enrolment.step = Step::Scan {
                        status: fl!("fingerprint-scan"),
                    };
                }
            }

            Message::Status(result, done) => {
                if let Some(enrolment) = &mut self.enrolment {
                    if result == "enroll-completed" {
                        enrolment.step = Step::Done;
                        return Self::load();
                    }
                    if result == "enroll-stage-passed" {
                        enrolment.scans += 1;
                    }
                    let status = status_text(&result);
                    enrolment.step = if done {
                        Step::Failed(status)
                    } else {
                        Step::Scan { status }
                    };
                }
            }

            Message::Failed(why) => {
                if let Some(enrolment) = &mut self.enrolment {
                    enrolment.step = Step::Failed(why);
                }
            }

            Message::Close => self.leave(),

            Message::Remove(finger) => {
                self.removing = true;
                self.error = None;
                return cosmic::task::future(async move {
                    Message::Removed(remove(&finger).await.map_err(|why| {
                        tracing::error!(?why, "failed to remove a finger");
                        error_text(&why)
                    }))
                });
            }

            Message::Removed(result) => {
                self.removing = false;
                self.error = result.err();
                return Self::load();
            }
        }

        Task::none()
    }

    /// Adds the fingerprint rows to the user's list. Nothing without a reader.
    pub fn rows<'a, M: Clone + 'static>(
        &'a self,
        mut list: ListColumn<'a, M>,
        map: fn(Message) -> M,
    ) -> ListColumn<'a, M> {
        let Some(enrolled) = &self.enrolled else {
            return list;
        };

        let add = widget::button::standard(fl!("fingerprint-add")).on_press_maybe(
            (enrolled.len() < FINGERS.len() && !self.removing).then(|| map(Message::Add)),
        );
        list = list.add(
            settings::item::builder(fl!("fingerprints"))
                .description(
                    self.error
                        .clone()
                        .unwrap_or_else(|| fl!("fingerprints", "desc")),
                )
                .control(add),
        );

        for finger in enrolled {
            let remove = widget::button::destructive(fl!("remove")).on_press_maybe(
                (!self.removing).then(|| map(Message::Remove(finger.clone()))),
            );
            list = list.add(settings::item(finger_name(finger), remove));
        }

        list
    }

    pub fn dialog(&self) -> Option<Element<'_, Message>> {
        let enrolment = self.enrolment.as_ref()?;
        let dialog = widget::dialog().title(fl!("fingerprint-add"));
        let cancel = widget::button::standard(fl!("cancel")).on_press(Message::Close);

        Some(match &enrolment.step {
            Step::Choose => dialog
                .body(fl!("fingerprint-choose"))
                .control(settings::item(
                    fl!("fingerprint-finger"),
                    widget::dropdown(&enrolment.names, Some(enrolment.selected), Message::Select),
                ))
                .primary_action(
                    widget::button::suggested(fl!("fingerprint-continue"))
                        .on_press(Message::Start),
                )
                .secondary_action(cancel)
                .into(),

            Step::Password => dialog
                .body(fl!("fingerprint-password"))
                .secondary_action(cancel)
                .into(),

            Step::Scan { status } => {
                let progress = enrolment.scans.min(enrolment.stages) as f32
                    / enrolment.stages.max(1) as f32;
                dialog
                    .body(enrolment.names[enrolment.selected].as_str())
                    .control(
                        widget::column::with_capacity(2)
                            .push(text::body(status.as_str()))
                            .push(
                                widget::progress_bar::determinate_linear(progress)
                                    .width(Length::Fill),
                            )
                            .spacing(cosmic::theme::spacing().space_s)
                            .align_x(Alignment::Start),
                    )
                    .secondary_action(cancel)
                    .into()
            }

            Step::Done => dialog
                .body(fl!("fingerprint-added"))
                .primary_action(
                    widget::button::suggested(fl!("fingerprint-done")).on_press(Message::Close),
                )
                .into(),

            Step::Failed(why) => dialog
                .body(why.as_str())
                .primary_action(
                    widget::button::suggested(fl!("fingerprint-retry")).on_press(Message::Start),
                )
                .secondary_action(cancel)
                .into(),
        })
    }
}

async fn default_device(conn: &zbus::Connection) -> zbus::Result<DeviceProxy<'static>> {
    ManagerProxy::new(conn).await?.get_default_device().await
}

async fn enrolled_fingers() -> zbus::Result<Vec<String>> {
    let conn = zbus::Connection::system().await?;
    let device = default_device(&conn).await?;
    match device.list_enrolled_fingers("").await {
        Err(why) if error_name(&why) == Some("NoEnrolledPrints") => Ok(Vec::new()),
        result => result,
    }
}

async fn enroll(finger: &str, sender: &mut Sender<Message>) -> zbus::Result<()> {
    let conn = zbus::Connection::system().await?;
    let device = default_device(&conn).await?;
    device.claim("").await?;
    // Before the start, so that no scan is missed.
    let mut scans = device.receive_enroll_status().await?;
    let stages = device.num_enroll_stages().await?;
    device.enroll_start(finger).await?;
    _ = sender
        .send(Message::Ready(u32::try_from(stages).unwrap_or_default()))
        .await;

    while let Some(scan) = scans.next().await {
        let args = scan.args()?;
        let done = args.done;
        if done {
            _ = device.enroll_stop().await;
            _ = device.release().await;
        }
        _ = sender.send(Message::Status(args.result, done)).await;
        if done {
            return Ok(());
        }
    }

    Err(zbus::Error::Failure("fprintd stopped".into()))
}

async fn remove(finger: &str) -> zbus::Result<()> {
    let conn = zbus::Connection::system().await?;
    let device = default_device(&conn).await?;
    device.claim("").await?;
    let result = device.delete_enrolled_finger(finger).await;
    _ = device.release().await;
    result
}

fn error_name(why: &zbus::Error) -> Option<&str> {
    match why {
        zbus::Error::MethodError(name, ..) => {
            name.as_str().strip_prefix("net.reactivated.Fprint.Error.")
        }
        _ => None,
    }
}

fn error_text(why: &zbus::Error) -> String {
    match error_name(why) {
        Some("PermissionDenied") => fl!("fingerprint-error", "denied"),
        Some("AlreadyInUse") => fl!("fingerprint-error", "busy"),
        _ => fl!("fingerprint-error"),
    }
}

fn status_text(result: &str) -> String {
    match result {
        "enroll-stage-passed" => fl!("fingerprint-scan", "next"),
        "enroll-finger-not-centered" => fl!("fingerprint-scan", "center"),
        "enroll-remove-and-retry" => fl!("fingerprint-scan", "lift"),
        "enroll-swipe-too-short" | "enroll-too-fast" => fl!("fingerprint-scan", "longer"),
        "enroll-retry-scan" => fl!("fingerprint-scan", "retry"),
        "enroll-duplicate" => fl!("fingerprint-error", "duplicate"),
        "enroll-data-full" => fl!("fingerprint-error", "full"),
        "enroll-disconnected" => fl!("fingerprint-error", "disconnected"),
        _ => fl!("fingerprint-error"),
    }
}

fn finger_name(finger: &str) -> String {
    match finger {
        "right-thumb" => fl!("finger-right-thumb"),
        "right-index-finger" => fl!("finger-right-index"),
        "right-middle-finger" => fl!("finger-right-middle"),
        "right-ring-finger" => fl!("finger-right-ring"),
        "right-little-finger" => fl!("finger-right-little"),
        "left-thumb" => fl!("finger-left-thumb"),
        "left-index-finger" => fl!("finger-left-index"),
        "left-middle-finger" => fl!("finger-left-middle"),
        "left-ring-finger" => fl!("finger-left-ring"),
        "left-little-finger" => fl!("finger-left-little"),
        other => other.to_owned(),
    }
}

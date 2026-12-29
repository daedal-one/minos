// SPDX-License-Identifier: GPL-3.0-only
//! System > Updates (`cosmic-settings updates`): versions of MinOS and how this computer is
//! protected. `minos-updater` does the work and writes the files shown here.

use cosmic::iced::Subscription;
use cosmic::widget::{button, settings, text};
use cosmic::{Element, Task};
use cosmic_settings_page::{self as page, Section, section};
use serde::Deserialize;
use slotmap::SlotMap;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CHECK_UNIT: &str = "minos-updater.service";
const INSTALL_UNIT: &str = "minos-update-install.service";

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct UpdateStatus {
    staged_generation: Option<u64>,
    available_generation: Option<u64>,
    last_checked_unix: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct HardwareTrust {
    secure_boot_posture: String,
    tpm2_sealed: bool,
    has_recovery_key: bool,
    recovery_key_escrowed: bool,
}

#[derive(Clone, Debug)]
pub enum Message {
    Tick,
    Run(&'static str),
    Finished(bool),
    Restart,
}

impl From<Message> for crate::pages::Message {
    fn from(message: Message) -> Self {
        crate::pages::Message::Updates(message)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    entity: page::Entity,
    running: Option<u64>,
    status: Option<UpdateStatus>,
    trust: Option<HardwareTrust>,
    /// The unit started from this page.
    busy: Option<&'static str>,
    failed: bool,
}

impl page::AutoBind<crate::pages::Message> for Page {}

impl page::Page<crate::pages::Message> for Page {
    fn set_id(&mut self, entity: page::Entity) {
        self.entity = entity;
    }

    fn info(&self) -> page::Info {
        page::Info::new("updates", "software-update-available-symbolic")
            .title("Updates")
            .description("MinOS version and protection of this computer")
    }

    fn content(
        &self,
        sections: &mut SlotMap<section::Entity, Section<crate::pages::Message>>,
    ) -> Option<page::Content> {
        Some(vec![
            sections.insert(version_section()),
            sections.insert(protection_section()),
        ])
    }

    fn on_enter(&mut self) -> Task<crate::pages::Message> {
        self.failed = false;
        self.read();
        Task::none()
    }

    fn subscription(&self, _core: &cosmic::Core) -> Subscription<crate::pages::Message> {
        cosmic::iced::time::every(Duration::from_secs(2)).map(|_| Message::Tick.into())
    }
}

impl Page {
    pub fn update(&mut self, message: Message) -> Task<crate::app::Message> {
        match message {
            Message::Tick => self.read(),
            Message::Run(unit) => {
                if self.busy.is_some() {
                    return Task::none();
                }
                self.busy = Some(unit);
                self.failed = false;
                return Task::future(async move {
                    let done = tokio::task::spawn_blocking(move || {
                        Command::new("systemctl")
                            .args(["start", unit])
                            .stdin(Stdio::null())
                            .status()
                            .is_ok_and(|s| s.success())
                    })
                    .await
                    .unwrap_or(false);
                    crate::pages::Message::from(Message::Finished(done)).into()
                });
            }
            Message::Finished(done) => {
                self.busy = None;
                self.failed = !done;
                self.read();
            }
            // Asks, and counts down, like the power menu.
            Message::Restart => {
                if let Ok(mut child) = Command::new("cosmic-osd").arg("restart").spawn() {
                    std::thread::spawn(move || child.wait());
                }
            }
        }
        Task::none()
    }

    fn read(&mut self) {
        self.running = std::fs::read_to_string("/proc/cmdline").ok().and_then(|line| {
            line.split_whitespace()
                .find_map(|word| word.strip_prefix("minos.gen=")?.parse().ok())
        });
        self.status = read_json("/run/minos/update-status.json");
        self.trust = read_json("/run/minos/hardware-trust.json");
    }

    /// What to say, and the button that goes with it.
    fn state(&self) -> (String, Option<(&'static str, Message)>) {
        let check = Some(("Check now", Message::Run(CHECK_UNIT)));
        match self.busy {
            Some(INSTALL_UNIT) => return ("Downloading the new version…".into(), None),
            Some(_) => return ("Checking for a new version…".into(), None),
            None => {}
        }
        let status = self.status.clone().unwrap_or_default();
        let newer = |generation: Option<u64>| generation.filter(|g| Some(*g) > self.running);
        if let Some(generation) = newer(status.staged_generation) {
            (
                format!("Version {generation} is ready. It starts at the next restart."),
                Some(("Restart", Message::Restart)),
            )
        } else if self.failed {
            ("The update did not work. Check the network connection.".into(), check)
        } else if let Some(generation) = newer(status.available_generation) {
            (
                format!("Version {generation} is available"),
                Some(("Download", Message::Run(INSTALL_UNIT))),
            )
        } else if status.last_checked_unix == 0 {
            ("Not checked yet".into(), check)
        } else {
            (
                format!("Up to date. Checked {}.", ago(status.last_checked_unix)),
                check,
            )
        }
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &str) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn ago(unix: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let minutes = now.saturating_sub(unix) / 60;
    let (count, unit) = match minutes {
        0 => return "just now".into(),
        1..60 => (minutes, "minute"),
        60..1440 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

fn version_section() -> Section<crate::pages::Message> {
    Section::default()
        .title("MinOS")
        .view::<Page>(move |_binder, page, section| {
            let list = settings::section().title(&section.title);
            // Only an installed MinOS has generations.
            let Some(running) = page.running else {
                let list = list.add(settings::item(
                    "This computer",
                    text::body("Does not update by itself"),
                ));
                return Element::from(list).map(crate::pages::Message::from);
            };
            let (state, action) = page.state();
            let row = settings::item::builder("Updates").description(state);
            let row = match action {
                Some((label, message)) => row.control(button::standard(label).on_press(message)),
                None => row.control(button::standard("Please wait")),
            };
            let list = list
                .add(settings::item("Version", text::body(running.to_string())))
                .add(row);
            Element::from(list).map(crate::pages::Message::from)
        })
}

fn protection_section() -> Section<crate::pages::Message> {
    Section::default()
        .title("Protection")
        .show_while::<Page>(|page| page.trust.is_some())
        .view::<Page>(move |_binder, page, section| {
            let trust = page.trust.clone().unwrap_or_default();
            let secure_boot = match trust.secure_boot_posture.as_str() {
                "enrolled_custom" => "On, with this computer's own keys",
                "staged_for_setup_mode" => "Waiting for the firmware to accept the keys",
                "generated_local_only" => "Off; the keys are ready",
                _ => "Off",
            };
            let unlock = if trust.tpm2_sealed {
                "Automatic, by the security chip"
            } else {
                "With the recovery key"
            };
            let recovery = if trust.recovery_key_escrowed {
                "Saved on your own devices"
            } else if trust.has_recovery_key {
                "Only on this computer"
            } else {
                "None"
            };
            settings::section()
                .title(&section.title)
                .add(settings::item("Secure Boot", text::body(secure_boot)))
                .add(settings::item("Unlocking the disk", text::body(unlock)))
                .add(settings::item("Recovery key", text::body(recovery)))
                .into()
        })
}

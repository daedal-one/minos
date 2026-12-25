// SPDX-License-Identifier: GPL-3.0-only
//! Native MinOS & UXP Settings page embedded inside `cosmic-settings` (`cosmic-settings minos`).
//!
//! Unifies UXP fabric pairing, Continuity permissions, auto-sync toggles, hardware trust posture,
//! and MinOS AI assistant configuration (`~/.config/minos/agent.json`, `0600`) inside COSMIC's
//! single system Settings application so there is no separate duplicate MinOS Settings app.

use cosmic::iced::{Alignment, Length, Subscription};
use cosmic::widget::{button, column, container, list_column, row, settings, text, text_input};
use cosmic::{Apply, Element, Task, theme};
use cosmic_settings_page::{self as page, Section, section};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slotmap::SlotMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[default]
    Gemini,
    Claude,
    OpenAiCompatible,
}

impl ProviderKind {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Gemini => "Google Gemini",
            Self::Claude => "Anthropic Claude",
            Self::OpenAiCompatible => "OpenAI / Compatible",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Gemini => "gemini-2.5-flash",
            Self::Claude => "claude-sonnet-4-20250514",
            Self::OpenAiCompatible => "gpt-4o-mini",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::Gemini => "https://generativelanguage.googleapis.com",
            Self::Claude => "https://api.anthropic.com",
            Self::OpenAiCompatible => "https://api.openai.com/v1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IntentMode {
    #[default]
    Automatic,
    ExplicitOnly,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentConfig {
    #[serde(default = "default_true")]
    pub ai_enabled: bool,
    pub provider: ProviderKind,
    pub api_key: String,
    pub model: String,
    pub base_url: String,
    pub intent_mode: IntentMode,
    pub always_confirm_comms: bool,
    pub voice_auto_offload: bool,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            ai_enabled: true,
            provider: ProviderKind::Gemini,
            api_key: String::new(),
            model: ProviderKind::Gemini.default_model().into(),
            base_url: ProviderKind::Gemini.default_base_url().into(),
            intent_mode: IntentMode::Automatic,
            always_confirm_comms: true,
            voice_auto_offload: true,
        }
    }
}

impl AgentConfig {
    pub fn default_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        PathBuf::from(home).join(".config/minos/agent.json")
    }

    pub fn load() -> Self {
        let path = Self::default_path();
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::default_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        let tmp = path.with_extension("json.tmp");
        let data = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&tmp, data).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("chmod 0600 {}: {e}", tmp.display()))?;
        fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerRow {
    pub device_id: String,
    pub alias: String,
    pub online: bool,
    pub rtt_ms: Option<u64>,
    pub endpoint: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CandidateRow {
    pub device_id: String,
    pub device_name: String,
    pub medium: String,
    pub can_invite: bool,
    pub role: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingEnrolRow {
    pub id: String,
    pub device_name: String,
    pub sas: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingConsentRow {
    pub id: String,
    pub peer_label: String,
    pub service: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrantedConsentRow {
    pub id: String,
    pub peer_label: String,
    pub service: String,
}

#[derive(Debug, Clone, Default)]
pub struct UxpSnapshot {
    pub connected: bool,
    pub device_name: String,
    pub device_id: String,
    pub fabric_id: String,
    pub auto_clip: bool,
    pub auto_notif: bool,
    pub pairing_active: bool,
    pub active_join_sas: Option<String>,
    /// The user still has to say here that both devices show the same code.
    pub active_join_needs_confirmation: bool,
    pub peers: Vec<PeerRow>,
    pub candidates: Vec<CandidateRow>,
    pub pending_enrols: Vec<PendingEnrolRow>,
    pub pending_consents: Vec<PendingConsentRow>,
    pub consents: Vec<GrantedConsentRow>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Tick,
    Refreshed(Box<UxpSnapshot>, Option<HardwareTrust>),
    UxpNote(String),
    ToggleAutoClip(bool),
    ToggleAutoNotif(bool),
    TogglePairingMode,
    PairCandidate(String),
    GenerateInvite,
    InviteGenerated(Result<String, String>),
    JoinInputChanged(String),
    SubmitJoinLink,
    ConfirmJoinCode(String, bool),
    DecideEnrol(String, bool),
    RevokePeer(String),
    DecideConsent(String, bool),
    RevokeConsent(String),
    OpenPath(String),
    // MinOS AI settings
    ToggleAiEnabled(bool),
    SelectProvider(ProviderKind),
    ApiKeyChanged(String),
    ModelChanged(String),
    BaseUrlChanged(String),
    ToggleAutoIntent(bool),
    ToggleConfirmComms(bool),
    ToggleVoiceOffload(bool),
    SaveAi,
    TestAiConnection,
    TestAiResult(String),
}

impl From<Message> for crate::pages::Message {
    fn from(message: Message) -> Self {
        crate::pages::Message::Minos(message)
    }
}

impl From<Message> for crate::app::Message {
    fn from(message: Message) -> Self {
        crate::pages::Message::Minos(message).into()
    }
}

#[derive(Clone, Debug)]
pub struct Page {
    entity: page::Entity,
    pub uxp: UxpSnapshot,
    pub hardware_trust: Option<HardwareTrust>,
    pub join_uri_input: String,
    pub generated_invite: Option<String>,
    pub uxp_note: String,
    pub ai: AgentConfig,
    pub ai_status: String,
    pub testing_ai: bool,
}

impl Default for Page {
    fn default() -> Self {
        Self {
            entity: page::Entity::default(),
            uxp: UxpSnapshot::default(),
            hardware_trust: read_hardware_trust_summary(),
            join_uri_input: String::new(),
            generated_invite: None,
            uxp_note: String::new(),
            ai: AgentConfig::load(),
            ai_status: String::new(),
            testing_ai: false,
        }
    }
}

impl page::AutoBind<crate::pages::Message> for Page {}

impl page::Page<crate::pages::Message> for Page {
    fn set_id(&mut self, entity: page::Entity) {
        self.entity = entity;
    }

    fn info(&self) -> page::Info {
        page::Info::new("minos", "network-workgroup-symbolic")
            .title("MinOS & UXP")
            .description("UXP paired devices, Continuity permissions, and MinOS AI assistant")
    }

    fn content(
        &self,
        sections: &mut SlotMap<section::Entity, Section<crate::pages::Message>>,
    ) -> Option<page::Content> {
        Some(vec![
            sections.insert(uxp_fabric_section()),
            sections.insert(uxp_permissions_section()),
            sections.insert(minos_ai_section()),
        ])
    }

    fn on_enter(&mut self) -> Task<crate::pages::Message> {
        self.ai = AgentConfig::load();
        self.hardware_trust = read_hardware_trust_summary();
        refresh_uxp_task()
    }

    fn subscription(&self, _core: &cosmic::Core) -> Subscription<crate::pages::Message> {
        cosmic::iced::time::every(Duration::from_millis(1500))
            .map(|_| crate::pages::Message::Minos(Message::Tick))
    }
}

impl Page {
    pub fn update(&mut self, message: Message) -> Task<crate::app::Message> {
        match message {
            Message::Tick => {
                return refresh_uxp_task().map(crate::app::Message::from);
            }
            Message::Refreshed(snap, hw) => {
                self.uxp = *snap;
                self.hardware_trust = hw;
            }
            Message::UxpNote(note) => {
                self.uxp_note = note;
                return refresh_uxp_task().map(crate::app::Message::from);
            }
            Message::ToggleAutoClip(enabled) => {
                self.uxp.auto_clip = enabled;
                let notif = self.uxp.auto_notif;
                return run_uxp_cmd_task(
                    json!({
                        "cmd": "set_auto_sync",
                        "clipboard": enabled,
                        "notifications": notif,
                    }),
                    if enabled {
                        "Automatic clipboard sync enabled."
                    } else {
                        "Automatic clipboard sync disabled."
                    },
                );
            }
            Message::ToggleAutoNotif(enabled) => {
                self.uxp.auto_notif = enabled;
                let clip = self.uxp.auto_clip;
                return run_uxp_cmd_task(
                    json!({
                        "cmd": "set_auto_sync",
                        "clipboard": clip,
                        "notifications": enabled,
                    }),
                    if enabled {
                        "Cross-device notifications enabled."
                    } else {
                        "Cross-device notifications disabled."
                    },
                );
            }
            Message::TogglePairingMode => {
                if self.uxp.pairing_active {
                    return run_uxp_cmd_task(
                        json!({ "cmd": "stop_pairing" }),
                        "Pairing Mode closed.",
                    );
                }
                let name = self.uxp.device_name.clone();
                return run_uxp_cmd_task(
                    json!({
                        "cmd": "start_pairing",
                        "role": "invite",
                        "ttl_secs": 120,
                        "device_name": if name.is_empty() { Value::Null } else { Value::String(name) },
                    }),
                    "Pairing Mode open for 2 minutes — open UXP on your other device.",
                );
            }
            Message::PairCandidate(device_id) => {
                self.uxp_note = "Connecting to device — confirm the 6-digit code on both screens…".into();
                return run_uxp_cmd_task_with_timeout(
                    json!({ "cmd": "pair_peer", "device_id": device_id }),
                    APPROVAL_TIMEOUT,
                    "Connected to device.",
                );
            }
            Message::GenerateInvite => {
                return Task::future(async move {
                    let res = tokio::task::spawn_blocking(|| {
                        send_agent_ctl(&json!({ "cmd": "invite", "ttl_secs": 600 })).and_then(|v| {
                            v.get("uri")
                                .or_else(|| v.get("invite_uri"))
                                .and_then(Value::as_str)
                                .map(ToString::to_string)
                                .ok_or_else(|| "uxp-agent returned no invite URI".to_string())
                        })
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                    crate::app::Message::from(Message::InviteGenerated(res))
                });
            }
            Message::InviteGenerated(Ok(uri)) => {
                copy_to_wayland_clipboard(&uri);
                self.generated_invite = Some(uri);
                self.uxp_note = "Invite link copied to clipboard (valid for 10 minutes).".into();
            }
            Message::InviteGenerated(Err(err)) => {
                self.uxp_note = format!("Could not create invite: {err}");
            }
            Message::JoinInputChanged(val) => {
                self.join_uri_input = val;
            }
            Message::SubmitJoinLink => {
                let uri = self.join_uri_input.trim().to_string();
                if uri.is_empty() {
                    self.uxp_note = "Paste a uxp-enrol: invite link first.".into();
                    return Task::none();
                }
                self.join_uri_input.clear();
                self.uxp_note = "Joining fabric — confirm the 6-digit code on the other device…".into();
                return run_uxp_cmd_task_with_timeout(
                    json!({ "cmd": "join", "uri": uri }),
                    APPROVAL_TIMEOUT,
                    "Joined UXP fabric.",
                );
            }
            Message::ConfirmJoinCode(sas, same) => {
                if same {
                    return run_uxp_cmd_task(
                        json!({ "cmd": "quick_start_confirm", "sas": sas }),
                        "Code confirmed — waiting for the other device…",
                    );
                }
                return run_uxp_cmd_task(
                    json!({ "cmd": "quick_start_cancel" }),
                    "Pairing cancelled.",
                );
            }
            Message::DecideEnrol(id, approve) => {
                if !approve {
                    return run_uxp_cmd_task(
                        json!({ "cmd": "reject_enrol", "id": id }),
                        "Declined enrolment request.",
                    );
                }
                self.uxp_note = "Approving device — if prompted, press Ctrl+Alt+Shift+Esc to confirm with your PIN…".into();
                return run_uxp_cmd_task_with_timeout(
                    json!({
                        "cmd": "approve_enrol",
                        "id": id,
                        "consent": ["ipc/clip", "ipc/notif"],
                    }),
                    APPROVAL_TIMEOUT,
                    "Device paired.",
                );
            }
            Message::RevokePeer(peer) => {
                return run_uxp_cmd_task_with_timeout(
                    json!({ "cmd": "revoke_peer", "peer": peer }),
                    APPROVAL_TIMEOUT,
                    "Removed device from your UXP fabric.",
                );
            }
            Message::DecideConsent(id, approve) => {
                let cmd = if approve { "consent_approve" } else { "consent_deny" };
                self.uxp_note = if approve {
                    "Approving access — if prompted, press Ctrl+Alt+Shift+Esc to confirm with your PIN…".into()
                } else {
                    "Declining access request…".into()
                };
                return run_uxp_cmd_task_with_timeout(
                    json!({ "cmd": cmd, "id": id }),
                    APPROVAL_TIMEOUT,
                    if approve {
                        "Access allowed for 30 days."
                    } else {
                        "Access request declined."
                    },
                );
            }
            Message::RevokeConsent(id) => {
                return run_uxp_cmd_task(
                    json!({ "cmd": "consent_revoke", "id": id }),
                    "Revoked device access.",
                );
            }
            Message::OpenPath(path) => {
                let _ = fs::create_dir_all(&path);
                let _ = Command::new("cosmic-files")
                    .arg(&path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
            Message::ToggleAiEnabled(v) => {
                self.ai.ai_enabled = v;
                self.save_ai_and_sync();
            }
            Message::SelectProvider(p) => {
                self.ai.provider = p;
                self.ai.model = p.default_model().into();
                self.ai.base_url = p.default_base_url().into();
                self.ai_status.clear();
            }
            Message::ApiKeyChanged(v) => {
                self.ai.api_key = v;
            }
            Message::ModelChanged(v) => {
                self.ai.model = v;
            }
            Message::BaseUrlChanged(v) => {
                self.ai.base_url = v;
            }
            Message::ToggleAutoIntent(v) => {
                self.ai.intent_mode = if v {
                    IntentMode::Automatic
                } else {
                    IntentMode::ExplicitOnly
                };
            }
            Message::ToggleConfirmComms(v) => {
                self.ai.always_confirm_comms = v;
            }
            Message::ToggleVoiceOffload(v) => {
                self.ai.voice_auto_offload = v;
            }
            Message::SaveAi => {
                self.save_ai_and_sync();
            }
            Message::TestAiConnection => {
                if let Err(e) = self.ai.save() {
                    self.ai_status = format!("Failed to save config: {e}");
                    return Task::none();
                }
                self.testing_ai = true;
                self.ai_status = format!("Testing {}…", self.ai.provider.display_name());
                return Task::future(async move {
                    let res = tokio::task::spawn_blocking(|| {
                        match Command::new("minos-launcher")
                            .arg("--test-connection")
                            .output()
                        {
                            Ok(out) => {
                                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                                if out.status.success() && !stdout.is_empty() {
                                    stdout
                                } else if !stderr.is_empty() {
                                    stderr
                                } else {
                                    format!("Connection test exited with {}", out.status)
                                }
                            }
                            Err(e) => format!("Could not run minos-launcher --test-connection: {e}"),
                        }
                    })
                    .await
                    .unwrap_or_else(|e| e.to_string());
                    crate::app::Message::from(Message::TestAiResult(res))
                });
            }
            Message::TestAiResult(msg) => {
                self.testing_ai = false;
                self.ai_status = msg;
            }
        }
        Task::none()
    }

    fn save_ai_and_sync(&mut self) {
        match self.ai.save() {
            Ok(()) => {
                self.ai_status = "✓ Saved to ~/.config/minos/agent.json (live in MinOS Launcher).".into();
                std::thread::spawn(|| {
                    let _ = Command::new("minos-launcher")
                        .arg("--sync-profile")
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                });
            }
            Err(e) => {
                self.ai_status = format!("✗ {e}");
            }
        }
    }
}

fn uxp_fabric_section() -> Section<crate::pages::Message> {
    let mut descriptions = slab::Slab::new();
    let _ = descriptions.insert("UXP Devices, Pairing Mode, Continuity clipboard, notifications, shared folder, and hardware vault escrow".to_string());

    Section::default()
        .title("UXP Devices & Continuity")
        .descriptions(descriptions)
        .view::<Page>(move |_binder, page, section| {
            let mut sec = settings::section().title(&section.title);

            if let Some(ref hw) = page.hardware_trust {
                sec = sec.add(
                    settings::item::builder("Hardware Trust")
                        .description(hw.summary.as_str())
                        .control(text::caption(if hw.protected {
                            "Protected"
                        } else {
                            "Not protected"
                        })),
                );
            }

            let status_desc = if page.uxp.connected {
                let short_dev: String = page.uxp.device_id.chars().take(14).collect();
                let short_fab: String = page.uxp.fabric_id.chars().take(14).collect();
                format!("{short_dev} · Fabric {short_fab} · ML-DSA-65")
            } else {
                "Waiting for uxp-agent session socket…".to_string()
            };
            let dev_title = if page.uxp.device_name.is_empty() {
                "This Device".to_string()
            } else {
                format!("This Device ({})", page.uxp.device_name)
            };
            let pair_btn = if page.uxp.pairing_active {
                button::destructive("Stop Pairing Mode").on_press(Message::TogglePairingMode)
            } else {
                button::suggested("Pair New Device").on_press(Message::TogglePairingMode)
            };
            sec = sec.add(
                settings::item::builder(dev_title)
                    .description(status_desc)
                    .control(pair_btn),
            );

            sec = sec
                .add(
                    settings::item::builder("Automatic Clipboard Sync")
                        .description("Share copied text and rich content across your paired devices")
                        .toggler(page.uxp.auto_clip, Message::ToggleAutoClip),
                )
                .add(
                    settings::item::builder("Cross-Device Notifications")
                        .description("Mirror incoming device notifications across your UXP fabric")
                        .toggler(page.uxp.auto_notif, Message::ToggleAutoNotif),
                );

            // Not the agent's `share_dir`: it runs as its own user, and the session helper serves this.
            let home = std::env::var("HOME").unwrap_or_else(|_| "/home".into());
            let home_share = format!("{home}/UXP-Shared");
            sec = sec.add(
                settings::item::builder("Quick Folders")
                    .description("Open ~/UXP-Shared or replicated /uxp/home in COSMIC Files")
                    .control(
                        row::with_capacity(3)
                            .spacing(8)
                            .push(
                                button::standard("Shared Folder")
                                    .on_press(Message::OpenPath(home_share)),
                            )
                            .push(
                                button::standard("Synced Home")
                                    .on_press(Message::OpenPath("/uxp/home".into())),
                            )
                            .push(
                                button::standard("Copy Invite Link")
                                    .on_press(Message::GenerateInvite),
                            ),
                    ),
            );

            let mut extras = column::with_capacity(8).spacing(10);

            if let Some(ref sas) = page.uxp.active_join_sas {
                let mut code = column::with_capacity(3)
                    .spacing(8)
                    .push(text::title4(format!("Confirmation code: {sas}")))
                    .push(text::caption(
                        "Verify this 6-digit code matches the approval prompt on your other device.",
                    ));
                if page.uxp.active_join_needs_confirmation {
                    code = code.push(
                        row::with_capacity(2)
                            .spacing(8)
                            .push(
                                button::suggested("Same code")
                                    .on_press(Message::ConfirmJoinCode(sas.clone(), true)),
                            )
                            .push(
                                button::destructive("Different — Cancel")
                                    .on_press(Message::ConfirmJoinCode(sas.clone(), false)),
                            ),
                    );
                }
                extras = extras.push(
                    container(code)
                    .padding(12)
                    .width(Length::Fill)
                    .class(theme::Container::Card),
                );
            }

            for enrol in &page.uxp.pending_enrols {
                extras = extras.push(
                    container(
                        column::with_capacity(3)
                            .spacing(8)
                            .push(text::title4(format!(
                                "Pair \"{}\" · Code: {}",
                                enrol.device_name, enrol.sas
                            )))
                            .push(text::caption(
                                "Approve only if the other screen displays this exact 6-digit code.",
                            ))
                            .push(
                                row::with_capacity(2)
                                    .spacing(8)
                                    .push(
                                        button::suggested("Same code — Approve")
                                            .on_press(Message::DecideEnrol(enrol.id.clone(), true)),
                                    )
                                    .push(
                                        button::destructive("Different — Decline").on_press(
                                            Message::DecideEnrol(enrol.id.clone(), false),
                                        ),
                                    ),
                            ),
                    )
                    .padding(12)
                    .width(Length::Fill)
                    .class(theme::Container::Card),
                );
            }

            if page.uxp.pairing_active {
                if page.uxp.candidates.is_empty() {
                    extras = extras.push(text::caption(
                        "Pairing Mode active — searching nearby Bluetooth and local Wi-Fi devices…",
                    ));
                } else {
                    for cand in &page.uxp.candidates {
                        extras = extras.push(
                            container(
                                row::with_capacity(2)
                                    .spacing(12)
                                    .align_y(Alignment::Center)
                                    .push(
                                        column::with_capacity(2)
                                            .spacing(2)
                                            .width(Length::Fill)
                                            .push(text::body(&cand.device_name))
                                            .push(text::caption(format!(
                                                "{} · {}",
                                                cand.device_id.chars().take(12).collect::<String>(),
                                                cand.medium
                                            ))),
                                    )
                                    .push(
                                        button::suggested("Pair").on_press(Message::PairCandidate(
                                            cand.device_id.clone(),
                                        )),
                                    ),
                            )
                            .padding(10)
                            .width(Length::Fill)
                            .class(theme::Container::Card),
                        );
                    }
                }
            }

            let join_row = row::with_capacity(2)
                .spacing(8)
                .align_y(Alignment::Center)
                .push(
                    text_input::text_input(
                        "Or paste a uxp-enrol: invite link to join…",
                        &page.join_uri_input,
                    )
                    .on_input(Message::JoinInputChanged)
                    .on_submit(|_| Message::SubmitJoinLink),
                )
                .push(button::standard("Join Link").on_press(Message::SubmitJoinLink));
            extras = extras.push(join_row);

            if page.uxp.peers.is_empty() {
                extras = extras.push(text::caption("No paired devices yet."));
            } else {
                let mut peers_list = list_column();
                for peer in &page.uxp.peers {
                    let sub = match (peer.online, peer.rtt_ms, peer.endpoint.as_deref()) {
                        (true, Some(ms), Some(ep)) => format!("Online · {ms} ms · {ep}"),
                        (true, _, _) => "Online".to_string(),
                        (false, _, _) => "Offline".to_string(),
                    };
                    peers_list = peers_list.add(
                        settings::item::builder(peer.alias.clone())
                            .description(sub)
                            .control(
                                button::destructive("Remove")
                                    .on_press(Message::RevokePeer(peer.device_id.clone())),
                            ),
                    );
                }
                extras = extras.push(peers_list);
            }

            if !page.uxp_note.is_empty() {
                extras = extras.push(text::caption(&page.uxp_note));
            }

            column::with_capacity(2)
                .spacing(12)
                .push(sec)
                .push(extras)
                .apply(Element::from)
                .map(crate::pages::Message::Minos)
        })
}

fn uxp_permissions_section() -> Section<crate::pages::Message> {
    let mut descriptions = slab::Slab::new();
    let _ = descriptions.insert(
        "Pending UXP access requests and granted device permissions (Screen, Camera, Commands, Files, Clipboard)".to_string(),
    );

    Section::default()
        .title("Device Access & Approvals")
        .descriptions(descriptions)
        .view::<Page>(move |_binder, page, section| {
            let mut sec = settings::section().title(&section.title);

            if page.uxp.pending_consents.is_empty() && page.uxp.consents.is_empty() {
                sec = sec.add(
                    settings::item::builder("No active remote permissions")
                        .description(
                            "Requests from paired devices to view your screen, run commands, or access services appear here and in the UXP panel applet.",
                        )
                        .control(text::caption("Protected")),
                );
            } else {
                for req in &page.uxp.pending_consents {
                    let desc = match &req.reason {
                        Some(r) if !r.is_empty() => {
                            format!("{} · \"{}\"", friendly_service(&req.service), r)
                        }
                        _ => friendly_service(&req.service).to_string(),
                    };
                    sec = sec.add(
                        settings::item::builder(format!("Request from {}", req.peer_label))
                            .description(desc)
                            .control(
                                row::with_capacity(2)
                                    .spacing(8)
                                    .push(
                                        button::suggested("Allow").on_press(
                                            Message::DecideConsent(req.id.clone(), true),
                                        ),
                                    )
                                    .push(
                                        button::destructive("Deny").on_press(
                                            Message::DecideConsent(req.id.clone(), false),
                                        ),
                                    ),
                            ),
                    );
                }

                for grant in &page.uxp.consents {
                    sec = sec.add(
                        settings::item::builder(grant.peer_label.clone())
                            .description(format!(
                                "Allowed: {}",
                                friendly_service(&grant.service)
                            ))
                            .control(
                                button::standard("Revoke")
                                    .on_press(Message::RevokeConsent(grant.id.clone())),
                            ),
                    );
                }
            }

            Element::from(sec).map(crate::pages::Message::Minos)
        })
}

fn minos_ai_section() -> Section<crate::pages::Message> {
    let mut descriptions = slab::Slab::new();
    let _ = descriptions.insert(
        "MinOS AI assistant, Gemini, Claude, OpenAI API key, launcher smart intents, and voice offload".to_string(),
    );

    Section::default()
        .title("MinOS AI Assistant")
        .descriptions(descriptions)
        .view::<Page>(move |_binder, page, section| {
            let mut sec = settings::section().title(&section.title).add(
                settings::item::builder("Enable MinOS AI")
                    .description(
                        "Enable smart intents in the Super launcher and the right-edge AI assistant drawer",
                    )
                    .toggler(page.ai.ai_enabled, Message::ToggleAiEnabled),
            );

            if !page.ai.ai_enabled {
                return Element::from(sec).map(crate::pages::Message::Minos);
            }

            let provider_btn = |p: ProviderKind| -> Element<'static, Message> {
                if page.ai.provider == p {
                    button::suggested(p.display_name())
                        .on_press(Message::SelectProvider(p))
                        .into()
                } else {
                    button::standard(p.display_name())
                        .on_press(Message::SelectProvider(p))
                        .into()
                }
            };

            sec = sec
                .add(
                    settings::item::builder("AI Provider")
                        .description("Credentials stay user-private (0600) in ~/.config/minos/agent.json")
                        .control(
                            row::with_capacity(3)
                                .spacing(6)
                                .push(provider_btn(ProviderKind::Gemini))
                                .push(provider_btn(ProviderKind::Claude))
                                .push(provider_btn(ProviderKind::OpenAiCompatible)),
                        ),
                )
                .add(
                    settings::item::builder("API Key")
                        .description("Paste from another paired device via UXP clipboard sync")
                        .flex_control(
                            text_input::secure_input("Paste API key…", &page.ai.api_key, None, true)
                                .on_input(Message::ApiKeyChanged),
                        ),
                )
                .add(
                    settings::item::builder("Model")
                        .description("Default model identifier for launcher and drawer queries")
                        .flex_control(
                            text_input::text_input("Model name", &page.ai.model)
                                .on_input(Message::ModelChanged),
                        ),
                )
                .add(
                    settings::item::builder("Endpoint URL")
                        .description("HTTPS API base URL (customize for self-hosted OpenAI-compatible servers)")
                        .flex_control(
                            text_input::text_input("https://…", &page.ai.base_url)
                                .on_input(Message::BaseUrlChanged),
                        ),
                )
                .add(
                    settings::item::builder("Automatic Intent Detection")
                        .description("Preview what pressing Enter will run directly inside the launcher")
                        .toggler(
                            page.ai.intent_mode == IntentMode::Automatic,
                            Message::ToggleAutoIntent,
                        ),
                )
                .add(
                    settings::item::builder("Confirm Outbound Communications")
                        .description("Always require explicit confirmation before placing calls or sending messages")
                        .toggler(page.ai.always_confirm_comms, Message::ToggleConfirmComms),
                )
                .add(
                    settings::item::builder("Voice Local-First & UXP Offload")
                        .description("Transcribe locally with automatic fallback to paired UXP compute peers")
                        .toggler(page.ai.voice_auto_offload, Message::ToggleVoiceOffload),
                );

            let test_btn = if page.testing_ai {
                button::standard("Testing…")
            } else {
                button::standard("Test Connection").on_press(Message::TestAiConnection)
            };
            let actions = row::with_capacity(2)
                .spacing(8)
                .push(test_btn)
                .push(button::suggested("Save AI Settings").on_press(Message::SaveAi));

            let mut col = column::with_capacity(3).spacing(10).push(sec).push(actions);
            if !page.ai_status.is_empty() {
                col = col.push(text::caption(&page.ai_status));
            }
            col.apply(Element::from).map(crate::pages::Message::Minos)
        })
}

fn friendly_service(service: &str) -> &'static str {
    match service {
        "ipc/clip" => "Clipboard",
        "ipc/notif" => "Notifications",
        "ipc/plumb" => "Open Links (Handoff)",
        "ipc/way" => "View Live Screen",
        "ipc/camera" => "Camera",
        "ipc/audio/source" => "Microphone",
        "ipc/input" => "Keyboard & Pointer",
        "ipc/exec" => "Run Commands",
        "ipc/proc" => "Inspect Command Output",
        "ipc/voice" => "Voice Assistant",
        _ => "Device Service",
    }
}

fn default_agent_socket() -> PathBuf {
    if let Ok(p) = std::env::var("UXP_AGENT_SOCKET")
        && !p.trim().is_empty()
    {
        return PathBuf::from(p);
    }
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir).join("uxp-agent.sock");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".config/uxp/uxp-agent.sock")
}

fn send_agent_ctl_timeout(payload: &Value, timeout: Duration) -> Result<Value, String> {
    let sock = default_agent_socket();
    let mut stream = UnixStream::connect(&sock)
        .map_err(|e| format!("uxp-agent socket {}: {e}", sock.display()))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut line = serde_json::to_string(payload).map_err(|e| e.to_string())?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|e| e.to_string())?;

    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(|e| e.to_string())?;
    let parsed: Value = serde_json::from_str(reply.trim()).map_err(|e| e.to_string())?;
    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(parsed
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("uxp-agent request failed")
            .to_string());
    }
    Ok(parsed.get("result").cloned().unwrap_or(Value::Null))
}

fn send_agent_ctl(payload: &Value) -> Result<Value, String> {
    send_agent_ctl_timeout(payload, Duration::from_secs(10))
}

fn query_uxp_snapshot() -> UxpSnapshot {
    let Ok(v) = send_agent_ctl(&json!({ "cmd": "status" })) else {
        return UxpSnapshot::default();
    };
    let str_field = |obj: &Value, k: &str| {
        obj.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };

    let peers = v
        .get("peers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|p| {
                    let device_id = str_field(p, "device_id");
                    let mut alias = str_field(p, "alias");
                    if alias.is_empty() {
                        alias = device_id.chars().take(12).collect();
                    }
                    PeerRow {
                        device_id,
                        alias,
                        online: p.get("online").and_then(Value::as_bool).unwrap_or(false),
                        rtt_ms: p.get("rtt_ms").and_then(Value::as_u64),
                        endpoint: p
                            .get("endpoints")
                            .and_then(Value::as_array)
                            .and_then(|e| e.first())
                            .and_then(Value::as_str)
                            .map(ToString::to_string),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let pairing = v.get("pairing").unwrap_or(&Value::Null);
    let pairing_active = pairing
        .get("active")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let candidates = pairing
        .get("candidates")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|c| CandidateRow {
                    device_id: str_field(c, "device_id"),
                    device_name: {
                        let n = str_field(c, "device_name");
                        if n.is_empty() {
                            str_field(c, "label")
                        } else {
                            n
                        }
                    },
                    medium: str_field(c, "medium"),
                    can_invite: c.get("can_invite").and_then(Value::as_bool).unwrap_or(false),
                    role: str_field(c, "role"),
                })
                .collect()
        })
        .unwrap_or_default();

    let pending_enrols = v
        .get("pending_enrols")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|e| PendingEnrolRow {
                    id: str_field(e, "id"),
                    device_name: {
                        let n = str_field(e, "device_name");
                        if n.is_empty() {
                            str_field(e, "alias")
                        } else {
                            n
                        }
                    },
                    sas: str_field(e, "sas"),
                })
                .collect()
        })
        .unwrap_or_default();

    let pending_consents = v
        .get("pending_consents")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|c| {
                    let alias = str_field(c, "peer_alias");
                    let pid = str_field(c, "peer_device_id");
                    PendingConsentRow {
                        id: str_field(c, "id"),
                        peer_label: if alias.is_empty() {
                            pid.chars().take(12).collect()
                        } else {
                            alias
                        },
                        service: str_field(c, "service"),
                        reason: c
                            .get("reason")
                            .and_then(Value::as_str)
                            .map(ToString::to_string),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let consents = v
        .get("consents")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|c| {
                    let alias = str_field(c, "peer_alias");
                    let pid = str_field(c, "peer_device_id");
                    GrantedConsentRow {
                        id: str_field(c, "id"),
                        peer_label: if alias.is_empty() {
                            pid.chars().take(12).collect()
                        } else {
                            alias
                        },
                        service: str_field(c, "service"),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let auto_sync = v.get("auto_sync").unwrap_or(&Value::Null);
    let active_join_sas = v
        .get("active_join")
        .and_then(|j| j.get("sas"))
        .and_then(Value::as_str)
        .map(ToString::to_string);

    let active_join_needs_confirmation = v
        .get("active_join")
        .and_then(|j| j.get("needs_confirmation"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    UxpSnapshot {
        connected: true,
        device_name: str_field(&v, "device_name"),
        device_id: str_field(&v, "device_id"),
        fabric_id: str_field(&v, "fabric_id"),
        auto_clip: auto_sync
            .get("clipboard")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        auto_notif: auto_sync
            .get("notifications")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        pairing_active,
        active_join_sas,
        active_join_needs_confirmation,
        peers,
        candidates,
        pending_enrols,
        pending_consents,
        consents,
    }
}

fn refresh_uxp_task() -> Task<crate::pages::Message> {
    Task::future(async move {
        let (snap, hw) =
            tokio::task::spawn_blocking(|| (query_uxp_snapshot(), read_hardware_trust_summary()))
                .await
                .unwrap_or_default();
        crate::pages::Message::Minos(Message::Refreshed(Box::new(snap), hw))
    })
}

/// `uxp-keyd` gives the user up to 180 s to enter the PIN, the other device's owner less.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(190);

fn run_uxp_cmd_task(
    payload: Value,
    ok_note: &'static str,
) -> Task<crate::app::Message> {
    run_uxp_cmd_task_with_timeout(payload, Duration::from_secs(20), ok_note)
}

fn run_uxp_cmd_task_with_timeout(
    payload: Value,
    timeout: Duration,
    ok_note: &'static str,
) -> Task<crate::app::Message> {
    Task::future(async move {
        let msg = tokio::task::spawn_blocking(move || match send_agent_ctl_timeout(&payload, timeout) {
            Ok(_) => ok_note.to_string(),
            Err(e) => format!("✗ {e}"),
        })
        .await
        .unwrap_or_else(|e| format!("✗ {e}"));
        crate::app::Message::from(Message::UxpNote(msg))
    })
}

fn copy_to_wayland_clipboard(text: &str) {
    if let Ok(mut child) = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardwareTrust {
    pub summary: String,
    /// Secure Boot runs on this device's own keys and the disk key is sealed to the TPM.
    pub protected: bool,
}

fn read_hardware_trust_summary() -> Option<HardwareTrust> {
    for p in [
        "/run/minos/hardware-trust.json",
        "/mnt/state/persist/current/var/lib/uxp/hardware-trust.json",
    ] {
        if let Ok(raw) = fs::read_to_string(Path::new(p))
            && let Ok(v) = serde_json::from_str::<Value>(&raw)
        {
            let sb = match v
                .get("secure_boot_posture")
                .and_then(Value::as_str)
                .unwrap_or("uninitialized")
            {
                "enrolled_custom" => "Secure Boot Enrolled",
                "staged_for_setup_mode" => "Secure Boot Staged",
                "generated_local_only" => "Device Keys Ready",
                _ => "Secure Boot Uninitialized",
            };
            let tpm = if v
                .get("tpm2_sealed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "TPM 2.0 Sealed"
            } else {
                "TPM 2.0 Unsealed"
            };
            let vault = if v
                .get("recovery_key_escrowed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "Recovery Vault Escrowed to UXP"
            } else if v
                .get("has_recovery_key")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "Recovery Vault Ready"
            } else {
                "Local Keyring"
            };
            return Some(HardwareTrust {
                protected: sb == "Secure Boot Enrolled" && tpm == "TPM 2.0 Sealed",
                summary: format!("{sb} · {tpm} · {vault}"),
            });
        }
    }
    None
}

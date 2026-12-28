//! MinOS graphical consent dialog (`uxp-consent-dialog` + `uxp-approve consent-agent`) and
//! `Ctrl+Alt+Shift+Esc` out-of-band Fleet Diagnostic & Recovery Console (`uxp-approve-screen`).

pub mod auth;
pub mod broker;
pub mod consent_agent;
pub mod diagnostics;
pub mod form;
pub mod owner;
pub mod protocol;
pub mod queue;
pub mod report;
#[cfg(target_os = "linux")]
pub mod vt;

//! MinOS graphical consent dialog (`uxp-consent-dialog` + `uxp-approve consent-agent`) and
//! `Ctrl+Alt+Shift+Esc` out-of-band Fleet Diagnostic & Recovery Console (`uxp-approve-screen`).

pub mod broker;
pub mod consent_agent;
pub mod diagnostics;
pub mod form;
pub mod protocol;
pub mod queue;
#[cfg(target_os = "linux")]
pub mod vt;

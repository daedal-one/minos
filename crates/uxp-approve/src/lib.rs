//! The approval screen of `docs/key-protection.md`, section 4.
//!
//! - The **key service** sends a request to `request.sock` and gets back what the user typed.
//!   It checks a PIN itself: nothing here stores one or knows whether it is right.
//! - The **broker** (`uxp-approve broker`) holds the requests and opens the screen when the user
//!   presses Ctrl+Alt+Shift+Esc.
//! - The **screen** (`uxp-approve-screen`) runs in its own session on its own terminal.
//! - `uxp-approve notify` runs in the user's session, and learns only how many requests wait.

pub mod broker;
pub mod form;
pub mod protocol;
pub mod queue;
#[cfg(target_os = "linux")]
pub mod vt;

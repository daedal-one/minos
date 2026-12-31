//! Zero-patch IPC client for System76's `pop-launcher` (newline-delimited JSON over stdio).
//!
//! `minos-launcher` delegates instant app, open-window, file, calculator, and system-action
//! lookup to the stock `pop-launcher` daemon so zero COSMIC launcher features are lost.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum PopRequest {
    Search(String),
    Activate(u32),
    Interrupt,
    Exit,
}

/// `pop-launcher` encodes icons as `{"Name": "..."}` or `{"Mime": "..."}` (and tests may pass a plain string).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum IconSource {
    Named {
        #[serde(rename = "Name")]
        name: String,
    },
    Mime {
        #[serde(rename = "Mime")]
        mime: String,
    },
    Plain(String),
}

impl IconSource {
    pub fn as_name(&self) -> &str {
        match self {
            Self::Named { name } => name,
            Self::Mime { mime } => mime,
            Self::Plain(s) => s,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchResult {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: Option<IconSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum PopResponse {
    Update(Vec<SearchResult>),
    Fill(String),
    Close,
    DesktopEntry {
        path: String,
        #[serde(default)]
        gpu_preference: String,
    },
    Context {
        id: u32,
        #[serde(default)]
        options: Vec<Value>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopActionOutcome {
    Closed,
    Filled(String),
    Launched(String),
}

/// The desktop that `pop-launcher`'s session scripts (Restart, Power off, Log Out) should see.
///
/// They run with `set -u` and read `XDG_SESSION_DESKTOP`. systemd starts the launcher at login, and
/// `start-cosmic` does not pass that variable on to systemd, so without this they stop silently.
fn session_desktop(current: Option<OsString>) -> OsString {
    current
        .filter(|desktop| !desktop.is_empty())
        .unwrap_or_else(|| "COSMIC".into())
}

fn pop_launcher_command() -> Command {
    let mut command = Command::new("pop-launcher");
    command.env(
        "XDG_SESSION_DESKTOP",
        session_desktop(std::env::var_os("XDG_SESSION_DESKTOP")),
    );
    command
}

pub struct PopLauncherClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl PopLauncherClient {
    pub fn spawn() -> std::io::Result<Self> {
        let mut child = pop_launcher_command()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("pop-launcher stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("pop-launcher stdout unavailable"))?;

        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    pub fn send(&mut self, req: &PopRequest) -> std::io::Result<()> {
        let line = serde_json::to_string(req).map_err(std::io::Error::other)?;
        writeln!(self.stdin, "{line}")?;
        self.stdin.flush()
    }

    pub fn read_response(&mut self) -> std::io::Result<Option<PopResponse>> {
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let resp = serde_json::from_str(line.trim()).map_err(std::io::Error::other)?;
        Ok(Some(resp))
    }
}

impl Drop for PopLauncherClient {
    fn drop(&mut self) {
        let _ = self.send(&PopRequest::Exit);
        let _ = self.child.kill();
    }
}

/// Non-blocking handle to a background `pop-launcher` child process.
///
/// A dedicated reader thread consumes `pop-launcher` stdout and publishes live search
/// updates to a `watch` channel so the `libcosmic` UI thread never blocks on IPC.
#[derive(Clone)]
pub struct PopLauncherBridge {
    stdin: Arc<Mutex<ChildStdin>>,
    results_rx: watch::Receiver<Vec<SearchResult>>,
    action_rx: watch::Receiver<Option<PopActionOutcome>>,
    _child: Arc<Mutex<Child>>,
}

impl PopLauncherBridge {
    pub fn spawn() -> std::io::Result<Self> {
        let mut child = pop_launcher_command()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("pop-launcher stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("pop-launcher stdout unavailable"))?;

        let (results_tx, results_rx) = watch::channel(Vec::new());
        let (action_tx, action_rx) = watch::channel(None);

        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                let Ok(n) = reader.read_line(&mut line) else {
                    break;
                };
                if n == 0 {
                    break;
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(resp) = serde_json::from_str::<PopResponse>(trimmed) else {
                    continue;
                };
                match resp {
                    PopResponse::Update(items) => {
                        let _ = results_tx.send(items);
                    }
                    PopResponse::Fill(text) => {
                        let _ = action_tx.send(Some(PopActionOutcome::Filled(text)));
                    }
                    PopResponse::Close => {
                        let _ = action_tx.send(Some(PopActionOutcome::Closed));
                    }
                    PopResponse::DesktopEntry { path, .. } => {
                        let launched = uxp_mcp_bridge::providers::sys::launch_desktop_file(
                            Path::new(&path),
                        )
                        .unwrap_or_else(|_| path.clone());
                        let _ = action_tx.send(Some(PopActionOutcome::Launched(launched)));
                    }
                    PopResponse::Context { .. } => {}
                }
            }
        });

        Ok(Self {
            stdin: Arc::new(Mutex::new(stdin)),
            results_rx,
            action_rx,
            _child: Arc::new(Mutex::new(child)),
        })
    }

    pub fn search(&self, query: &str) -> std::io::Result<()> {
        let mut stdin = self.stdin.lock().expect("pop-launcher stdin lock");
        writeln!(stdin, "{}", serde_json::to_string(&PopRequest::Interrupt).unwrap())?;
        writeln!(
            stdin,
            "{}",
            serde_json::to_string(&PopRequest::Search(query.to_string())).unwrap()
        )?;
        stdin.flush()
    }

    pub fn activate(&self, id: u32) -> std::io::Result<()> {
        let mut stdin = self.stdin.lock().expect("pop-launcher stdin lock");
        writeln!(
            stdin,
            "{}",
            serde_json::to_string(&PopRequest::Activate(id)).unwrap()
        )?;
        stdin.flush()
    }

    pub fn subscribe_results(&self) -> watch::Receiver<Vec<SearchResult>> {
        self.results_rx.clone()
    }

    pub fn subscribe_actions(&self) -> watch::Receiver<Option<PopActionOutcome>> {
        self.action_rx.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_scripts_always_get_a_desktop() {
        assert_eq!(session_desktop(None), "COSMIC");
        assert_eq!(session_desktop(Some("".into())), "COSMIC");
        assert_eq!(
            session_desktop(Some("minos-agentshell".into())),
            "minos-agentshell"
        );
    }

    #[test]
    fn parses_real_pop_launcher_update_and_desktop_entry_json() {
        let update_json = r#"{"Update":[{"id":0,"name":"COSMIC Terminal","description":"Terminal emulator","icon":{"Name":"com.system76.CosmicTerm"},"category_icon":{"Name":"application-x-executable"},"window":null},{"id":1,"name":"= 42","description":"Calculator","icon":{"Mime":"accessories-calculator"}}]}"#;
        let parsed: PopResponse = serde_json::from_str(update_json).unwrap();
        match parsed {
            PopResponse::Update(items) => {
                assert_eq!(items.len(), 2);
                assert_eq!(items[0].name, "COSMIC Terminal");
                assert_eq!(
                    items[0].icon.as_ref().map(IconSource::as_name),
                    Some("com.system76.CosmicTerm")
                );
                assert_eq!(items[1].name, "= 42");
            }
            other => panic!("expected Update, got {other:?}"),
        }

        let entry_json =
            r#"{"DesktopEntry":{"path":"/run/current-system/sw/share/applications/com.system76.CosmicTerm.desktop","gpu_preference":"Default"}}"#;
        let entry: PopResponse = serde_json::from_str(entry_json).unwrap();
        assert!(matches!(entry, PopResponse::DesktopEntry { .. }));

        let close: PopResponse = serde_json::from_str(r#""Close""#).unwrap();
        assert_eq!(close, PopResponse::Close);

        let fill: PopResponse = serde_json::from_str(r#"{"Fill":"42"}"#).unwrap();
        assert_eq!(fill, PopResponse::Fill("42".into()));
    }
}

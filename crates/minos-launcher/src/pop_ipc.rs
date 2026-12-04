//! Zero-patch IPC client for System76's `pop-launcher` (newline-delimited JSON over stdio).
//!
//! `minos-launcher` delegates instant app, file, window, and calculator lookup to
//! the stock `pop-launcher` daemon so zero COSMIC launcher features are lost.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum PopRequest {
    Search(String),
    Activate(u32),
    Interrupt,
    Exit,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchResult {
    pub id: u32,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum PopResponse {
    Update(Vec<SearchResult>),
    Fill(String),
    Close,
    DesktopEntry {
        path: String,
        gpu_preference: String,
    },
}

pub struct PopLauncherClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl PopLauncherClient {
    pub fn spawn() -> std::io::Result<Self> {
        let mut child = Command::new("pop-launcher")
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

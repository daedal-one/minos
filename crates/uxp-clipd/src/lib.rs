//! `uxp-clipd` — UXP clipboard service (`dev/<d>/ipc/clip/current`) bridge.
//!
//! QEMU's `-display cocoa` has no SPICE clipboard channel, so the macOS host and the
//! MinOS guest exchange clipboard text over a tiny authenticated line protocol:
//!
//! ```text
//! guest -> host   {"hello":"uxp-clipd/1","token":"<hex>","peer":"<guest name>"}
//! host  -> guest  {"welcome":"uxp-clipd/1","peer":"<host name>"}
//! either way      {"clip":{"text":"…","seq":N}}
//! ```
//!
//! The host listens on loopback only (QEMU user networking maps the guest's
//! `10.0.2.2` to the host's `127.0.0.1`); every connection must present the shared
//! session token first. Clipboard values are mirrored into the local UXP tree as
//! `/uxp/dev/<peer>/ipc/clip/current.txt` so other UXP tools see them under the spec RID.

use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const PROTO: &str = "uxp-clipd/1";
/// Largest clipboard payload (bytes of text) accepted or sent.
pub const MAX_CLIP_BYTES: usize = 1 << 20;
/// Largest protocol line (JSON-escaped text can grow up to 6x for control chars).
pub const MAX_LINE_BYTES: usize = MAX_CLIP_BYTES * 6 + 1024;
pub const DEFAULT_PORT: u16 = 7390;
/// fw_cfg blob the VM runner passes the token through (`-fw_cfg name=…,file=…`).
pub const FW_CFG_TOKEN: &str = "/sys/firmware/qemu_fw_cfg/by_name/opt/minos/uxp-clip-token/raw";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Frame {
    Hello {
        hello: String,
        token: String,
        peer: String,
    },
    Welcome {
        welcome: String,
        peer: String,
    },
    Clip {
        clip: ClipValue,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipValue {
    pub text: String,
    pub seq: u64,
}

pub fn write_frame(w: &mut impl Write, f: &Frame) -> io::Result<()> {
    let mut line = serde_json::to_vec(f).map_err(io::Error::other)?;
    line.push(b'\n');
    w.write_all(&line)?;
    w.flush()
}

/// Read one newline-terminated frame; `Ok(None)` on clean EOF.
pub fn read_frame(r: &mut impl BufRead) -> io::Result<Option<Frame>> {
    let mut buf = Vec::new();
    let n = r
        .take(MAX_LINE_BYTES as u64 + 1)
        .read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too long or truncated",
        ));
    }
    serde_json::from_slice(&buf)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn random_token() -> io::Result<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(hex(&b))
}

pub fn write_private(path: &Path, data: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(data.as_bytes())?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    std::fs::write(path, data)
}

/// Load the token from the first readable candidate; optionally create it at `create_at`.
pub fn load_token(candidates: &[PathBuf], create_at: Option<&Path>) -> io::Result<String> {
    for p in candidates {
        if let Ok(s) = std::fs::read_to_string(p) {
            let t = s.trim().to_string();
            if t.len() >= 32 {
                return Ok(t);
            }
        }
    }
    match create_at {
        Some(p) => {
            let t = random_token()?;
            write_private(p, &t)?;
            Ok(t)
        }
        None => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no clipboard session token found in {candidates:?}"),
        )),
    }
}

pub fn hostname() -> String {
    std::env::var("UXP_PEER_NAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .or_else(|| {
            Command::new("hostname")
                .arg("-s")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
        })
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "host".into())
}

/// UXP peer names are path components: keep `[a-z0-9-]` only.
pub fn sanitize_peer(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() || s == "local" {
        "peer".into()
    } else {
        s
    }
}

/// Mirror a clipboard value into `<uxp_root>/dev/<peer>/ipc/clip/current.txt`.
pub fn mirror_to_uxp(uxp_root: &Path, peer: &str, text: &str) {
    let dir = uxp_root.join("dev").join(peer).join("ipc/clip");
    if std::fs::create_dir_all(&dir).is_ok() {
        let tmp = dir.join(".current.tmp");
        if write_private(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join("current.txt"));
        }
    }
}

/// Platform clipboard access.
pub trait Clipboard: Send + Sync {
    fn read(&self) -> Option<String>;
    fn write(&self, text: &str) -> io::Result<()>;
}

fn run_capture(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.len() > MAX_CLIP_BYTES {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn run_feed(cmd: &str, args: &[&str], text: &str) -> io::Result<()> {
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("no stdin"))?
        .write_all(text.as_bytes())?;
    let st = child.wait()?;
    if st.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("{cmd} exited with {st}")))
    }
}

/// macOS pasteboard via `pbpaste` / `pbcopy` (UTF-8 forced through `LANG`).
pub struct PasteboardClipboard;

impl Clipboard for PasteboardClipboard {
    fn read(&self) -> Option<String> {
        // SAFETY of env: only affects children we spawn.
        let out = Command::new("pbpaste")
            .env("LANG", "en_US.UTF-8")
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if out.stdout.len() > MAX_CLIP_BYTES {
            return None;
        }
        String::from_utf8(out.stdout).ok()
    }

    fn write(&self, text: &str) -> io::Result<()> {
        let mut child = Command::new("pbcopy")
            .env("LANG", "en_US.UTF-8")
            .stdin(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("no stdin"))?
            .write_all(text.as_bytes())?;
        child.wait()?;
        Ok(())
    }
}

/// Wayland clipboard via `wl-clipboard` (requires a data-control protocol in COSMIC:
/// `COSMIC_DATA_CONTROL_ENABLED=1`).
pub struct WaylandClipboard;

impl Clipboard for WaylandClipboard {
    fn read(&self) -> Option<String> {
        run_capture(
            "wl-paste",
            &["--no-newline", "--type", "text/plain;charset=utf-8"],
        )
        .or_else(|| run_capture("wl-paste", &["--no-newline", "--type", "text"]))
    }

    fn write(&self, text: &str) -> io::Result<()> {
        // wl-copy forks a server that keeps the selection alive after we return.
        run_feed("wl-copy", &["--type", "text/plain;charset=utf-8"], text)
    }
}

/// Encode/decode records produced by `uxp-clipd emit` under `wl-paste --watch`.
pub mod watch_record {
    /// One record per line: lowercase hex of the UTF-8 text (no escaping issues).
    pub fn encode(text: &str) -> String {
        super::hex(text.as_bytes())
    }

    pub fn decode(line: &str) -> Option<String> {
        let line = line.trim();
        if !line.len().is_multiple_of(2) {
            return None;
        }
        let bytes: Option<Vec<u8>> = (0..line.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&line[i..i + 2], 16).ok())
            .collect();
        String::from_utf8(bytes?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frames_roundtrip() {
        let frames = [
            Frame::Hello {
                hello: PROTO.into(),
                token: "ab".repeat(32),
                peer: "minos".into(),
            },
            Frame::Welcome {
                welcome: PROTO.into(),
                peer: "mac".into(),
            },
            Frame::Clip {
                clip: ClipValue {
                    text: "sk-ant-…\nline2 \"q\"".into(),
                    seq: 7,
                },
            },
        ];
        let mut buf = Vec::new();
        for f in &frames {
            write_frame(&mut buf, f).unwrap();
        }
        let mut r = Cursor::new(buf);
        for f in &frames {
            assert_eq!(read_frame(&mut r).unwrap().as_ref(), Some(f));
        }
        assert_eq!(read_frame(&mut r).unwrap(), None);
    }

    #[test]
    fn rejects_garbage_and_oversize() {
        assert!(read_frame(&mut Cursor::new(b"not json\n".to_vec())).is_err());
        let big = vec![b'a'; MAX_LINE_BYTES + 10];
        assert!(read_frame(&mut Cursor::new(big)).is_err());
    }

    #[test]
    fn constant_time_eq_and_peer_names() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
        assert_eq!(
            sanitize_peer("Carlo's MacBook.local"),
            "carlo-s-macbook-local"
        );
        assert_eq!(sanitize_peer("local"), "peer");
        assert_eq!(sanitize_peer("../.."), "peer");
    }

    #[test]
    fn watch_records_roundtrip_unicode() {
        let s = "ключ 🔑\nsk-proj-123";
        assert_eq!(
            watch_record::decode(&watch_record::encode(s)).as_deref(),
            Some(s)
        );
        assert_eq!(watch_record::decode("zz"), None);
    }

    #[test]
    fn token_created_private_then_reused() {
        let dir = std::env::temp_dir().join(format!("uxp-clipd-tok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("tok");
        let t1 = load_token(std::slice::from_ref(&p), Some(&p)).unwrap();
        let t2 = load_token(std::slice::from_ref(&p), Some(&p)).unwrap();
        assert_eq!(t1, t2);
        assert_eq!(t1.len(), 64);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

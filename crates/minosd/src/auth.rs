//! Connection authentication for `minosd`.
//!
//! Every connection, on every transport, starts as [`PeerRole::Anonymous`](crate::PeerRole).
//! Three kinds of bearer token can change that:
//!
//! - the **UI secret**: 256 random bits stored in `minosd.ui-token` (`0600`) next to
//!   `minosd.sock`, inside a directory that must be `0700` and owned by the daemon user;
//! - a **UI session token**, derived from the UI secret, which the browser obtains by
//!   redeeming a single-use, short-lived bootstrap code;
//! - a per-bubble **agent token**, derived from a key that never leaves daemon memory. It
//!   can only ever yield the agent role of that one bubble.
//!
//! None of this separates the UI from a hostile process running under the same UID, which can
//! read the UI secret file. See `docs/agentshell-architecture.md`.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

/// File name of the UI secret, always a sibling of `minosd.sock`.
pub const UI_TOKEN_FILE_NAME: &str = "minosd.ui-token";
/// How long a bootstrap code stays redeemable.
pub const BOOTSTRAP_TTL: Duration = Duration::from_secs(120);
const MAX_PENDING_BOOTSTRAPS: usize = 8;

const AGENT_PREFIX: &str = "mat.";
const SESSION_PREFIX: &str = "mus.";
const SESSION_CONTEXT: &str = "minosd 2026 ui session token v1";

/// Who a valid bearer token speaks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenClaim {
    Ui,
    Agent { bubble_id: String },
}

/// Path of the UI secret belonging to the daemon listening on `socket_path`.
pub fn ui_token_path(socket_path: &Path) -> PathBuf {
    socket_path.with_file_name(UI_TOKEN_FILE_NAME)
}

fn random_32() -> [u8; 32] {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("OS CSPRNG available");
    bytes
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Constant-time string equality (compares fixed-size digests with `blake3::Hash`'s
/// constant-time `PartialEq`).
fn secret_eq(a: &str, b: &str) -> bool {
    blake3::hash(a.as_bytes()) == blake3::hash(b.as_bytes())
}

pub struct Authority {
    agent_key: [u8; 32],
    ui_secret: RwLock<Option<String>>,
    /// Digest of each outstanding bootstrap code -> expiry.
    bootstraps: Mutex<HashMap<[u8; 32], Instant>>,
    bootstrap_ttl: RwLock<Duration>,
}

impl Default for Authority {
    fn default() -> Self {
        Self::new()
    }
}

impl Authority {
    pub fn new() -> Self {
        Self {
            agent_key: random_32(),
            ui_secret: RwLock::new(None),
            bootstraps: Mutex::new(HashMap::new()),
            bootstrap_ttl: RwLock::new(BOOTSTRAP_TTL),
        }
    }

    /// Load the UI secret next to `socket_path`, creating it if missing or unusable. The
    /// secret survives daemon restarts for as long as the runtime directory does, so a
    /// running browser session stays valid.
    pub fn install_ui_secret(&self, socket_path: &Path) -> io::Result<()> {
        let secret = load_or_create_ui_secret(&ui_token_path(socket_path))?;
        *self.ui_secret.write().expect("ui secret lock") = Some(secret);
        Ok(())
    }

    fn ui_secret(&self) -> Option<String> {
        self.ui_secret.read().expect("ui secret lock").clone()
    }

    pub fn agent_token(&self, bubble_id: &str) -> String {
        let mac = blake3::keyed_hash(&self.agent_key, bubble_id.as_bytes());
        format!("{AGENT_PREFIX}{bubble_id}.{}", mac.to_hex())
    }

    fn session_mac(secret: &str, nonce: &str) -> String {
        let key = blake3::derive_key(SESSION_CONTEXT, secret.as_bytes());
        blake3::keyed_hash(&key, nonce.as_bytes())
            .to_hex()
            .to_string()
    }

    pub fn authenticate(&self, token: &str) -> Option<TokenClaim> {
        if let Some(rest) = token.strip_prefix(AGENT_PREFIX) {
            let (bubble_id, _) = rest.rsplit_once('.')?;
            return secret_eq(token, &self.agent_token(bubble_id)).then(|| TokenClaim::Agent {
                bubble_id: bubble_id.to_string(),
            });
        }
        let secret = self.ui_secret()?;
        if let Some(rest) = token.strip_prefix(SESSION_PREFIX) {
            let (nonce, mac) = rest.split_once('.')?;
            return secret_eq(mac, &Self::session_mac(&secret, nonce)).then_some(TokenClaim::Ui);
        }
        secret_eq(token, &secret).then_some(TokenClaim::Ui)
    }

    pub fn bootstrap_ttl(&self) -> Duration {
        *self.bootstrap_ttl.read().expect("ttl lock")
    }

    /// Override the bootstrap code lifetime (tests).
    pub fn set_bootstrap_ttl(&self, ttl: Duration) {
        *self.bootstrap_ttl.write().expect("ttl lock") = ttl;
    }

    /// Mint a single-use bootstrap code. The caller must already be trusted.
    pub fn mint_bootstrap_code(&self) -> String {
        let code = hex(&random_32());
        let now = Instant::now();
        let mut pending = self.bootstraps.lock().expect("bootstrap lock");
        pending.retain(|_, expiry| *expiry > now);
        while pending.len() >= MAX_PENDING_BOOTSTRAPS {
            let Some(oldest) = pending.iter().min_by_key(|(_, e)| **e).map(|(k, _)| *k) else {
                break;
            };
            pending.remove(&oldest);
        }
        pending.insert(
            *blake3::hash(code.as_bytes()).as_bytes(),
            now + self.bootstrap_ttl(),
        );
        code
    }

    /// Exchange a bootstrap code for a UI session token. The code is consumed.
    pub fn redeem_bootstrap_code(&self, code: &str) -> Option<String> {
        // Lookup is by digest, so timing reveals nothing usable about an outstanding code.
        let expiry = self
            .bootstraps
            .lock()
            .expect("bootstrap lock")
            .remove(blake3::hash(code.as_bytes()).as_bytes())?;
        if expiry <= Instant::now() {
            return None;
        }
        let secret = self.ui_secret()?;
        let nonce = hex(&random_32());
        let mac = Self::session_mac(&secret, &nonce);
        Some(format!("{SESSION_PREFIX}{nonce}.{mac}"))
    }
}

/// Read a UI secret, refusing anything but a regular `0600`-or-stricter file owned by us.
pub fn read_ui_secret(path: &Path) -> io::Result<String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    let meta = file.metadata()?;
    let denied = |why: &str| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("refusing '{}': {why}", path.display()),
        )
    };
    if !meta.is_file() {
        return Err(denied("not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != unsafe { libc::geteuid() } || (meta.mode() & 0o077) != 0 {
            return Err(denied("insecure ownership or permissions"));
        }
    }
    let mut raw = String::new();
    file.read_to_string(&mut raw)?;
    let secret = raw.trim();
    if secret.len() != 64 || !secret.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(denied("malformed secret"));
    }
    Ok(secret.to_string())
}

fn load_or_create_ui_secret(path: &Path) -> io::Result<String> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "UI token path has no parent")
    })?;
    uxp_mcp_bridge::control::verify_secure_dir(parent)?;

    if let Ok(existing) = read_ui_secret(path) {
        return Ok(existing);
    }
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    let secret = hex(&random_32());
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(secret.as_bytes())?;
    file.sync_all()?;
    Ok(secret)
}

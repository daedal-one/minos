//! Pure-Rust Wayland session supervisor and hardware status bridge for MinOS `AgentShell`.
//!
//! Responsibilities:
//! 1. Provision and verify the `0700` per-user runtime directory (`$XDG_RUNTIME_DIR/minos-mcp`,
//!    falling back to `$HOME/.local/state/minos-mcp` and refusing `/tmp`).
//! 2. Export deterministic Wayland session variables (`XDG_CURRENT_DESKTOP=MinOS-AgentShell`,
//!    `XDG_SESSION_TYPE=wayland`, `MOZ_ENABLE_WAYLAND=1`, `NIXOS_OZONE_WL=1`).
//! 3. Attach to an already-running `minosd` (e.g. `systemd --user` `minosd.service`) or spawn
//!    `minosd --http-listen 127.0.0.1:<port> --static-dir <web_dir>`, polling `GET /api/health`
//!    until ready before launching the Wayland compositor so the user never sees a blank
//!    connection-refused screen.
//! 4. Launch `cosmic-comp` (reusing the native COSMIC Wayland compositor for dual-Kawase frosted
//!    blur, `xdg-desktop-portal-cosmic`, fractional scaling, and output management), discover its
//!    newly bound `WAYLAND_DISPLAY` socket, propagate it to `systemd --user` / D-Bus, and supervise
//!    the Ozone-Wayland `AgentShell` surface (`http://127.0.0.1:<port>`).
//! 5. Expose `hw-status` probes for Linux `/sys/class/power_supply`, `/sys/class/backlight`,
//!    PipeWire (`wpctl`), and NetworkManager (`nmcli`) with graceful fallbacks when absent.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use uxp_mcp_bridge::control::{ensure_secure_runtime_dir_from, non_empty_env};

pub const DEFAULT_HTTP_HOST: &str = "127.0.0.1";
pub const DEFAULT_HTTP_PORT: u16 = 4319;
pub const DEFAULT_READY_TIMEOUT_MS: u64 = 15_000;
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 75;

pub const COMMON_OZONE_BROWSER_FLAGS: &[&str] = &[
    "--ozone-platform=wayland",
    "--class=minos-agentshell",
    "--password-store=basic",
    "--no-first-run",
    "--no-default-browser-check",
    "--noerrdialogs",
    "--disable-infobars",
    "--disable-session-crashed-bubble",
    "--disable-features=Translate,TranslateUI",
    "--check-for-update-interval=31536000",
    "--autoplay-policy=no-user-gesture-required",
];

// ============================================================================
// Errors
// ============================================================================

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("failed to prepare secure MinOS runtime directory: {0}")]
    RuntimeDir(#[source] io::Error),

    #[error("invalid HTTP listen address '{0}': {1}")]
    InvalidListenAddr(String, #[source] std::net::AddrParseError),

    #[error("failed to spawn '{program}': {source}")]
    Spawn {
        program: String,
        #[source]
        source: io::Error,
    },

    #[error("minosd exited prematurely before becoming healthy (exit code: {0:?})")]
    MinosdExitedEarly(Option<i32>),

    #[error("cosmic-comp exited prematurely before creating a Wayland socket (exit code: {0:?})")]
    CompositorExitedEarly(Option<i32>),

    #[error("timed out after {timeout_ms}ms waiting for cosmic-comp Wayland socket in {dir}")]
    WaylandSocketTimeout { dir: PathBuf, timeout_ms: u64 },

    #[error("timed out after {timeout_ms}ms waiting for minosd health at {url} (last error: {last_error})")]
    ReadinessTimeout {
        url: String,
        timeout_ms: u64,
        last_error: String,
    },

    #[error("failed to authenticate the AgentShell browser with minosd: {0}")]
    Bootstrap(String),

    #[error("health probe failed: {0}")]
    HealthProbe(String),

    #[error("compositor process I/O error: {0}")]
    CompositorIo(#[source] io::Error),
}

// ============================================================================
// Command Specs
// ============================================================================

/// An executable program and argument vector ready to spawn or serialize in `--dry-run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
}

impl CommandSpec {
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
        }
    }

    /// Render the command as a POSIX `/bin/sh`-safe single command string (used by `labwc -s`).
    /// Arguments containing only safe path/flag characters stay unquoted for readability.
    pub fn to_shell_command(&self) -> String {
        let mut parts = Vec::with_capacity(1 + self.args.len());
        parts.push(shell_quote_if_needed(&self.program));
        for arg in &self.args {
            parts.push(shell_quote_if_needed(arg));
        }
        parts.join(" ")
    }
}

fn is_shell_safe_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '/' | ':' | '=' | '@' | ',' | '+')
}

pub fn shell_quote_if_needed(token: &str) -> String {
    if !token.is_empty() && token.chars().all(is_shell_safe_char) {
        return token.to_string();
    }
    format!("'{}'", token.replace('\'', "'\\''"))
}

// ============================================================================
// Session Configuration & Launch Plan
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionConfig {
    pub cosmic_comp_bin: String,
    pub browser_bin: String,
    pub minosd_bin: String,
    pub http_host: String,
    pub http_port: u16,
    pub web_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub default_harness: Option<String>,
    pub extra_browser_args: Vec<String>,
    pub ready_timeout_ms: u64,
    pub poll_interval_ms: u64,
    pub spawn_minosd: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            cosmic_comp_bin: "cosmic-comp".to_string(),
            browser_bin: "chromium".to_string(),
            minosd_bin: "minosd".to_string(),
            http_host: DEFAULT_HTTP_HOST.to_string(),
            http_port: DEFAULT_HTTP_PORT,
            web_dir: None,
            data_dir: None,
            default_harness: None,
            extra_browser_args: Vec::new(),
            ready_timeout_ms: DEFAULT_READY_TIMEOUT_MS,
            poll_interval_ms: DEFAULT_POLL_INTERVAL_MS,
            spawn_minosd: true,
        }
    }
}

impl SessionConfig {
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Some(comp) = non_empty_env("MINOS_AGENTSHELL_COSMIC_COMP_BIN") {
            cfg.cosmic_comp_bin = comp;
        }
        if let Some(browser) = non_empty_env("MINOS_AGENTSHELL_BROWSER") {
            cfg.browser_bin = browser;
        }
        if let Some(minosd) = non_empty_env("MINOSD_BIN") {
            cfg.minosd_bin = minosd;
        }
        if let Some(port_str) = non_empty_env("MINOS_AGENTSHELL_PORT")
            && let Ok(port) = port_str.parse::<u16>()
        {
            cfg.http_port = port;
        }
        if let Some(web_dir) = non_empty_env("MINOS_AGENTSHELL_WEB_DIR")
            .or_else(|| non_empty_env("MINOSD_STATIC_DIR"))
        {
            cfg.web_dir = Some(PathBuf::from(web_dir));
        }
        if let Some(data_dir) = non_empty_env("MINOSD_DATA_DIR") {
            cfg.data_dir = Some(PathBuf::from(data_dir));
        }
        if let Some(harness) = non_empty_env("MINOSD_DEFAULT_HARNESS") {
            cfg.default_harness = Some(harness);
        }
        cfg
    }

    pub fn http_listen_string(&self) -> String {
        format!("{}:{}", self.http_host, self.http_port)
    }

    pub fn http_socket_addr(&self) -> Result<SocketAddr, SessionError> {
        let raw = self.http_listen_string();
        raw.parse::<SocketAddr>()
            .map_err(|e| SessionError::InvalidListenAddr(raw, e))
    }

    pub fn app_url(&self) -> String {
        format!("http://{}:{}", self.http_host, self.http_port)
    }

    pub fn health_url(&self) -> String {
        format!("{}/api/health", self.app_url())
    }
}

/// Complete resolved launch plan produced before any processes are spawned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionLaunchPlan {
    pub compositor: String,
    pub runtime_dir: PathBuf,
    pub http_listen: String,
    pub app_url: String,
    pub health_url: String,
    pub env: BTreeMap<String, String>,
    pub minosd_command: CommandSpec,
    pub browser_command: CommandSpec,
    pub compositor_command: CommandSpec,
}

/// Compute the target runtime directory path (`$XDG_RUNTIME_DIR/minos-mcp` or
/// `$HOME/.local/state/minos-mcp`, refusing `/tmp`) without mutating the filesystem (used by `--dry-run`).
pub fn resolve_session_runtime_dir_path() -> Result<PathBuf, SessionError> {
    resolve_session_runtime_dir_path_from(
        non_empty_env("XDG_RUNTIME_DIR").as_deref(),
        non_empty_env("HOME").as_deref(),
    )
}

pub fn resolve_session_runtime_dir_path_from(
    xdg_runtime_dir: Option<&str>,
    home: Option<&str>,
) -> Result<PathBuf, SessionError> {
    if let Some(xdg) = xdg_runtime_dir.filter(|s| !s.is_empty()) {
        Ok(PathBuf::from(xdg).join("minos-mcp"))
    } else if let Some(home) = home.filter(|s| !s.is_empty()) {
        Ok(PathBuf::from(home).join(".local/state/minos-mcp"))
    } else {
        Err(SessionError::RuntimeDir(io::Error::new(
            io::ErrorKind::NotFound,
            "neither XDG_RUNTIME_DIR nor HOME is set; refusing insecure /tmp fallback",
        )))
    }
}

/// Ensure `$XDG_RUNTIME_DIR/minos-mcp` (or `$HOME/.local/state/minos-mcp`) exists with mode `0700`
/// and is owned by the current effective UID, refusing `/tmp`.
pub fn ensure_session_runtime_dir() -> Result<PathBuf, SessionError> {
    ensure_session_runtime_dir_from(
        non_empty_env("XDG_RUNTIME_DIR").as_deref(),
        non_empty_env("HOME").as_deref(),
    )
}

pub fn ensure_session_runtime_dir_from(
    xdg_runtime_dir: Option<&str>,
    home: Option<&str>,
) -> Result<PathBuf, SessionError> {
    ensure_secure_runtime_dir_from(xdg_runtime_dir, home).map_err(SessionError::RuntimeDir)
}

/// Construct the canonical Wayland session environment map for `MinOS-AgentShell` on `cosmic-comp`.
pub fn build_session_env(config: &SessionConfig, runtime_dir: &Path) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    // Advertise COSMIC compatibility so `xdg-desktop-portal-cosmic` and `libcosmic` apps integrate natively.
    env.insert("XDG_CURRENT_DESKTOP".to_string(), "COSMIC".to_string());
    env.insert(
        "XDG_SESSION_DESKTOP".to_string(),
        "minos-agentshell".to_string(),
    );
    env.insert("XDG_SESSION_TYPE".to_string(), "wayland".to_string());
    env.insert(
        "COSMIC_DATA_CONTROL_ENABLED".to_string(),
        "1".to_string(),
    );
    env.insert("MOZ_ENABLE_WAYLAND".to_string(), "1".to_string());
    env.insert("NIXOS_OZONE_WL".to_string(), "1".to_string());
    env.insert(
        "MINOSD_HTTP_LISTEN".to_string(),
        config.http_listen_string(),
    );
    env.insert(
        "MINOSD_SOCKET".to_string(),
        runtime_dir.join("minosd.sock").display().to_string(),
    );
    // Puts cosmic-comp in AgentShell mode; minosd sends the window layout here (`minosd::stage`).
    env.insert(
        "MINOS_STAGE_SOCKET".to_string(),
        runtime_dir.join("stage.sock").display().to_string(),
    );
    if let Some(web_dir) = &config.web_dir {
        env.insert(
            "MINOSD_STATIC_DIR".to_string(),
            web_dir.display().to_string(),
        );
    }
    env
}

/// Build the `minosd` daemon command line (`minosd --http-listen 127.0.0.1:<port> --static-dir <web_dir>`).
pub fn build_minosd_command(config: &SessionConfig) -> CommandSpec {
    let mut args = vec![
        "--http-listen".to_string(),
        config.http_listen_string(),
    ];
    if let Some(web_dir) = &config.web_dir {
        args.push("--static-dir".to_string());
        args.push(web_dir.display().to_string());
    }
    if let Some(data_dir) = &config.data_dir {
        args.push("--data-dir".to_string());
        args.push(data_dir.display().to_string());
    }
    if let Some(harness) = &config.default_harness {
        args.push("--default-harness".to_string());
        args.push(harness.clone());
    }
    CommandSpec::new(config.minosd_bin.clone(), args)
}

/// Build the Wayland Ozone frameless kiosk shell command line hosted inside `cosmic-comp`:
/// `<browser> --kiosk --ozone-platform=wayland --class=minos-agentshell ... http://127.0.0.1:<port>`
pub fn build_browser_command(config: &SessionConfig) -> CommandSpec {
    let mut args =
        Vec::with_capacity(2 + COMMON_OZONE_BROWSER_FLAGS.len() + config.extra_browser_args.len());
    args.push("--kiosk".to_string());
    for flag in COMMON_OZONE_BROWSER_FLAGS {
        args.push((*flag).to_string());
    }
    args.extend(config.extra_browser_args.iter().cloned());
    args.push(config.app_url());

    CommandSpec::new(config.browser_bin.clone(), args)
}

/// File name of the one-shot bootstrap page inside the `0700` session runtime directory.
pub const BOOTSTRAP_PAGE_NAME: &str = "agentshell-boot.html";

/// Point the browser at a `0600` page that forwards to `app_url#bootstrap=<code>`. The
/// single-use code thereby stays out of argv, which other users can read through `/proc`.
pub fn write_bootstrap_page(
    runtime_dir: &Path,
    app_url: &str,
    code: &str,
    browser: &mut CommandSpec,
) -> io::Result<PathBuf> {
    if !code.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "malformed bootstrap code",
        ));
    }
    let path = runtime_dir.join(BOOTSTRAP_PAGE_NAME);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let page = format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\">\
         <meta http-equiv=\"refresh\" content=\"0;url={app_url}/#bootstrap={code}\">\n"
    );
    io::Write::write_all(&mut options.open(&path)?, page.as_bytes())?;

    let encoded = path
        .display()
        .to_string()
        .replace('%', "%25")
        .replace(' ', "%20")
        .replace('#', "%23")
        .replace('?', "%3F");
    let app_arg = format!("--app={app_url}");
    let file_url = format!("file://{encoded}");
    for arg in &mut browser.args {
        if *arg == app_arg {
            *arg = format!("--app={file_url}");
        } else if *arg == app_url || arg.starts_with("file://") {
            *arg = file_url.clone();
        }
    }
    Ok(path)
}

/// Ask the daemon, over its socket and with the UI secret, for a bootstrap code.
/// Retries briefly if `minosd` bound its TCP health port moments before finishing
/// `minosd.sock` / `minosd.ui-token` creation.
async fn mint_bootstrap_code(
    socket_path: &Path,
    ready_timeout: Duration,
) -> Result<String, SessionError> {
    let deadline = Instant::now() + ready_timeout.min(Duration::from_secs(5));
    loop {
        match minosd::MinosdClient::new(socket_path)
            .call("minosd.ui.bootstrap", serde_json::json!({}))
            .await
        {
            Ok(reply) => {
                return reply
                    .get("code")
                    .and_then(serde_json::Value::as_str)
                    .map(ToString::to_string)
                    .ok_or_else(|| SessionError::Bootstrap("daemon returned no code".to_string()));
            }
            Err(e) if Instant::now() < deadline => {
                tracing::debug!(
                    socket = %socket_path.display(),
                    error = %e,
                    "waiting for minosd socket / UI token before minting bootstrap code"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => return Err(SessionError::Bootstrap(e.to_string())),
        }
    }
}

/// Resolve an isolated Chromium `--user-data-dir` for the AgentShell kiosk surface so an
/// existing desktop browser profile or stale `SingletonLock` in `~/.config/chromium` never
/// causes Chromium to delegate and exit immediately (which would tear down `cosmic-comp`).
pub fn prepare_isolated_browser_profile_dir(
    data_dir: Option<&Path>,
    xdg_data_home: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    let base = if let Some(d) = data_dir {
        d.to_path_buf()
    } else if let Some(xdg) = xdg_data_home.filter(|s| !s.is_empty()) {
        PathBuf::from(xdg).join("minos")
    } else if let Some(h) = home.filter(|s| !s.is_empty()) {
        PathBuf::from(h).join(".local/share/minos")
    } else {
        return None;
    };
    let profile_dir = base.join("agentshell-browser");
    if std::fs::create_dir_all(&profile_dir).is_err() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&profile_dir, std::fs::Permissions::from_mode(0o700));
        // If a previous crash left a SingletonSocket that nobody is listening on, remove the
        // stale Singleton* links so Chromium starts cleanly instead of bailing out.
        let singleton_sock = profile_dir.join("SingletonSocket");
        let is_dead = match std::os::unix::net::UnixStream::connect(&singleton_sock) {
            Ok(_) => false,
            Err(e) => e.kind() == io::ErrorKind::ConnectionRefused || !singleton_sock.exists(),
        };
        if is_dead {
            for name in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
                let _ = std::fs::remove_file(profile_dir.join(name));
            }
        }
    }
    Some(profile_dir)
}

/// Build the `cosmic-comp` Wayland compositor command line.
pub fn build_compositor_command(config: &SessionConfig) -> CommandSpec {
    CommandSpec::new(config.cosmic_comp_bin.clone(), Vec::new())
}

/// Build the complete `SessionLaunchPlan` using `runtime_dir` (validating `http_host:http_port`).
pub fn build_launch_plan(
    config: &SessionConfig,
    runtime_dir: PathBuf,
) -> Result<SessionLaunchPlan, SessionError> {
    let _ = config.http_socket_addr()?;
    let env = build_session_env(config, &runtime_dir);
    let minosd_command = build_minosd_command(config);
    let browser_command = build_browser_command(config);
    let compositor_command = build_compositor_command(config);

    Ok(SessionLaunchPlan {
        compositor: "cosmic-comp".to_string(),
        runtime_dir,
        http_listen: config.http_listen_string(),
        app_url: config.app_url(),
        health_url: config.health_url(),
        env,
        minosd_command,
        browser_command,
        compositor_command,
    })
}

// ============================================================================
// `minosd` `/api/health` Readiness Probe & Session Supervisor
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthReport {
    pub ok: bool,
    pub service: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub revision: Option<u64>,
}

/// Perform a single pure-Rust HTTP/1.1 `GET /api/health` check against `addr`.
pub async fn probe_minosd_health_once(
    addr: SocketAddr,
    attempt_timeout: Duration,
) -> Result<HealthReport, SessionError> {
    let mut stream = tokio::time::timeout(attempt_timeout, TcpStream::connect(addr))
        .await
        .map_err(|_| SessionError::HealthProbe(format!("connect timeout to {addr}")))?
        .map_err(|e| SessionError::HealthProbe(format!("connect error to {addr}: {e}")))?;

    probe_minosd_health_on_stream(&mut stream, &addr.to_string(), attempt_timeout).await
}

/// Exchange an HTTP/1.1 `GET /api/health` request/response over any async byte stream.
pub async fn probe_minosd_health_on_stream<S>(
    stream: &mut S,
    host_header: &str,
    attempt_timeout: Duration,
) -> Result<HealthReport, SessionError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let req = format!(
        "GET /api/health HTTP/1.1\r\nHost: {host_header}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    tokio::time::timeout(attempt_timeout, stream.write_all(req.as_bytes()))
        .await
        .map_err(|_| SessionError::HealthProbe("write timeout".to_string()))?
        .map_err(|e| SessionError::HealthProbe(format!("write failed: {e}")))?;

    let mut raw = Vec::with_capacity(1024);
    let mut buf = [0u8; 2048];
    loop {
        if raw.len() >= 65_536 {
            break;
        }
        let n = tokio::time::timeout(attempt_timeout, stream.read(&mut buf))
            .await
            .map_err(|_| SessionError::HealthProbe("read timeout".to_string()))?
            .map_err(|e| SessionError::HealthProbe(format!("read failed: {e}")))?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
    }

    parse_health_http_response(&raw)
}

pub fn parse_health_http_response(raw: &[u8]) -> Result<HealthReport, SessionError> {
    let text = std::str::from_utf8(raw)
        .map_err(|e| SessionError::HealthProbe(format!("non-UTF-8 HTTP response: {e}")))?;
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| SessionError::HealthProbe("incomplete HTTP response headers".to_string()))?;

    let status_line = head.lines().next().unwrap_or_default();
    let status_ok = status_line.starts_with("HTTP/1.1 200") || status_line.starts_with("HTTP/1.0 200");
    if !status_ok {
        return Err(SessionError::HealthProbe(format!(
            "unexpected HTTP status '{status_line}'"
        )));
    }

    let report: HealthReport = serde_json::from_str(body.trim())
        .map_err(|e| SessionError::HealthProbe(format!("invalid health JSON: {e}")))?;
    if !report.ok || report.service != "minosd" {
        return Err(SessionError::HealthProbe(format!(
            "unhealthy payload: ok={}, service='{}'",
            report.ok, report.service
        )));
    }
    Ok(report)
}

/// Poll `GET /api/health` on `addr` until `minosd` reports healthy, aborting early if a spawned
/// `minosd` child exits prematurely.
pub async fn wait_for_minosd_health(
    addr: SocketAddr,
    ready_timeout: Duration,
    poll_interval: Duration,
    spawned_child: Option<&mut Child>,
) -> Result<HealthReport, SessionError> {
    let per_attempt = poll_interval.max(Duration::from_millis(250)).min(Duration::from_secs(2));
    let url = format!("http://{addr}/api/health");
    wait_for_minosd_health_with(
        &url,
        ready_timeout,
        poll_interval,
        spawned_child,
        move || probe_minosd_health_once(addr, per_attempt),
    )
    .await
}

/// Generic readiness loop used by `wait_for_minosd_health` and deterministic unit tests.
pub async fn wait_for_minosd_health_with<F, Fut>(
    health_url: &str,
    ready_timeout: Duration,
    poll_interval: Duration,
    mut spawned_child: Option<&mut Child>,
    mut probe_fn: F,
) -> Result<HealthReport, SessionError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<HealthReport, SessionError>>,
{
    let deadline = Instant::now() + ready_timeout;

    loop {
        let last_error = match probe_fn().await {
            Ok(report) => return Ok(report),
            Err(err) => err.to_string(),
        };

        if let Some(child) = spawned_child.as_deref_mut()
            && let Some(status) = child.try_wait().map_err(SessionError::CompositorIo)?
        {
            return Err(SessionError::MinosdExitedEarly(status.code()));
        }

        if Instant::now() >= deadline {
            return Err(SessionError::ReadinessTimeout {
                url: health_url.to_string(),
                timeout_ms: ready_timeout.as_millis() as u64,
                last_error,
            });
        }

        tokio::time::sleep(poll_interval).await;
    }
}

async fn propagate_systemd_session_env(env: &BTreeMap<String, String>) {
    let exported_keys = [
        "WAYLAND_DISPLAY",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "XDG_SESSION_TYPE",
        "COSMIC_DATA_CONTROL_ENABLED",
        "MOZ_ENABLE_WAYLAND",
        "NIXOS_OZONE_WL",
    ];
    let assignments: Vec<String> = exported_keys
        .iter()
        .filter_map(|k| env.get(*k).map(|v| format!("{k}={v}")))
        .collect();
    let present_keys: Vec<&str> = exported_keys
        .iter()
        .copied()
        .filter(|k| env.contains_key(*k))
        .collect();

    let _ = Command::new("systemctl")
        .arg("--user")
        .arg("set-environment")
        .args(&assignments)
        .envs(env)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await;

    let _ = Command::new("dbus-update-activation-environment")
        .arg("--systemd")
        .args(&present_keys)
        .envs(env)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await;
}

/// Check whether a `wayland-*` entry in `xdg_runtime_dir` is a live listening Unix socket
/// (or a regular test placeholder file), ignoring dead Unix sockets left behind when a
/// previous Wayland compositor exited without unlinking `wayland-1`.
pub fn is_active_wayland_entry(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        if meta.file_type().is_socket() {
            return match std::os::unix::net::UnixStream::connect(path) {
                Ok(_) => true,
                Err(e) => !matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                ),
            };
        }
    }
    meta.is_file()
}

/// Enumerate active `wayland-*` socket names inside `xdg_runtime_dir` (excluding `.lock` files
/// and stale unreferenced sockets from a previous session).
pub fn list_wayland_sockets(xdg_runtime_dir: &Path) -> BTreeSet<String> {
    let Ok(rd) = std::fs::read_dir(xdg_runtime_dir) else {
        return BTreeSet::new();
    };
    rd.flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("wayland-")
                && !name.ends_with(".lock")
                && is_active_wayland_entry(&entry.path())
            {
                Some(name)
            } else {
                None
            }
        })
        .collect()
}

/// Wait until `cosmic-comp` creates a new `wayland-*` socket in `xdg_runtime_dir`, failing fast if
/// `compositor_child` exits prematurely.
pub async fn wait_for_new_wayland_socket_in(
    xdg_runtime_dir: &Path,
    preexisting: &BTreeSet<String>,
    ready_timeout: Duration,
    poll_interval: Duration,
    mut compositor_child: Option<&mut Child>,
) -> Result<String, SessionError> {
    let deadline = Instant::now() + ready_timeout;
    loop {
        let current = list_wayland_sockets(xdg_runtime_dir);
        if let Some(found) = current.difference(preexisting).next() {
            return Ok(found.clone());
        }

        if let Some(child) = compositor_child.as_deref_mut()
            && let Some(status) = child.try_wait().map_err(SessionError::CompositorIo)?
        {
            return Err(SessionError::CompositorExitedEarly(status.code()));
        }

        if Instant::now() >= deadline {
            return Err(SessionError::WaylandSocketTimeout {
                dir: xdg_runtime_dir.to_path_buf(),
                timeout_ms: ready_timeout.as_millis() as u64,
            });
        }

        tokio::time::sleep(poll_interval).await;
    }
}

async fn terminate_child_gracefully(mut child: Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        unsafe {
            let _ = libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
    if tokio::time::timeout(Duration::from_secs(3), child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}

/// Wait until `minosd` asks for the end of the session by creating `sentinel`, and take it away.
async fn logout_requested(sentinel: &Path) {
    while !sentinel.exists() {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let _ = std::fs::remove_file(sentinel);
}

/// Supervise a live `MinOS-AgentShell` Wayland session on `cosmic-comp`:
/// 1. Ensures `$XDG_RUNTIME_DIR/minos-mcp` (`0700`) and seeds non-destructive COSMIC PiP floating rules.
/// 2. Attaches to or spawns `minosd` and waits for `/api/health`.
/// 3. Spawns `cosmic-comp`, discovers its `WAYLAND_DISPLAY` socket, exports it to `systemd --user`
///    and D-Bus, launches the fullscreen Ozone-Wayland `AgentShell` surface, and supervises both.
pub async fn run_session(config: SessionConfig) -> Result<i32, SessionError> {
    let runtime_dir = ensure_session_runtime_dir()?;
    if let Some(xdg_cfg) = non_empty_env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| non_empty_env("HOME").map(|h| PathBuf::from(h).join(".config")))
    {
        let _ = provision_cosmic_window_rules(&xdg_cfg);
    }
    let xdg_runtime_root = runtime_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| runtime_dir.clone());
    let preexisting_wayland = list_wayland_sockets(&xdg_runtime_root);

    let addr = config.http_socket_addr()?;
    let mut plan = build_launch_plan(&config, runtime_dir)?;

    propagate_systemd_session_env(&plan.env).await;

    let ready_timeout = Duration::from_millis(config.ready_timeout_ms);
    let poll_interval = Duration::from_millis(config.poll_interval_ms.max(10));

    let mut owned_minosd: Option<Child> = None;
    match probe_minosd_health_once(addr, Duration::from_millis(400)).await {
        Ok(report) => {
            tracing::info!(
                addr = %addr,
                protocol = ?report.protocol,
                revision = ?report.revision,
                "attached to existing healthy minosd daemon"
            );
        }
        Err(_) if config.spawn_minosd => {
            tracing::info!(
                program = %plan.minosd_command.program,
                args = ?plan.minosd_command.args,
                "spawning minosd daemon for AgentShell session"
            );
            let mut child = Command::new(&plan.minosd_command.program)
                .args(&plan.minosd_command.args)
                .envs(&plan.env)
                .kill_on_drop(true)
                .spawn()
                .map_err(|source| SessionError::Spawn {
                    program: plan.minosd_command.program.clone(),
                    source,
                })?;

            match wait_for_minosd_health(addr, ready_timeout, poll_interval, Some(&mut child)).await
            {
                Ok(report) => {
                    tracing::info!(
                        addr = %addr,
                        protocol = ?report.protocol,
                        revision = ?report.revision,
                        "minosd healthy; launching cosmic-comp"
                    );
                    owned_minosd = Some(child);
                }
                Err(SessionError::MinosdExitedEarly(code)) => {
                    // An external `systemd --user` `minosd.service` may have won the bind race.
                    if let Ok(report) =
                        probe_minosd_health_once(addr, Duration::from_millis(800)).await
                    {
                        tracing::info!(
                            addr = %addr,
                            protocol = ?report.protocol,
                            "spawned minosd exited ({code:?}), attached to concurrent systemd minosd"
                        );
                    } else {
                        return Err(SessionError::MinosdExitedEarly(code));
                    }
                }
                Err(err) => return Err(err),
            }
        }
        Err(_) => {
            tracing::info!(addr = %addr, "waiting for external minosd daemon to become healthy");
            let report = wait_for_minosd_health(addr, ready_timeout, poll_interval, None).await?;
            tracing::info!(
                addr = %addr,
                protocol = ?report.protocol,
                "external minosd healthy; launching cosmic-comp"
            );
        }
    }

    tracing::info!(
        program = %plan.compositor_command.program,
        "starting cosmic-comp Wayland compositor for AgentShell"
    );

    let mut compositor_child = Command::new(&plan.compositor_command.program)
        .args(&plan.compositor_command.args)
        .envs(&plan.env)
        .kill_on_drop(true)
        .spawn()
        .map_err(|source| SessionError::Spawn {
            program: plan.compositor_command.program.clone(),
            source,
        })?;

    let wayland_display = wait_for_new_wayland_socket_in(
        &xdg_runtime_root,
        &preexisting_wayland,
        ready_timeout,
        Duration::from_millis(25),
        Some(&mut compositor_child),
    )
    .await?;

    tracing::info!(wayland_display = %wayland_display, "cosmic-comp Wayland socket ready");
    plan.env
        .insert("WAYLAND_DISPLAY".to_string(), wayland_display);
    propagate_systemd_session_env(&plan.env).await;

    let socket_path = plan
        .env
        .get("MINOSD_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| plan.runtime_dir.join("minosd.sock"));

    // Push the live Wayland session environment into `minosd` so `minosd.app.launch`
    // can spawn native Wayland apps even when `minosd` started before `cosmic-comp`.
    let _ = minosd::MinosdClient::new(&socket_path)
        .call("minosd.session.set_env", serde_json::json!({ "env": plan.env }))
        .await;

    if !plan
        .browser_command
        .args
        .iter()
        .any(|a| a.starts_with("--user-data-dir="))
        && let Some(profile_dir) = prepare_isolated_browser_profile_dir(
            config.data_dir.as_deref(),
            non_empty_env("XDG_DATA_HOME").as_deref(),
            non_empty_env("HOME").as_deref(),
        )
    {
        // Insert before the trailing URL argument so Chromium parses it as a flag.
        let insert_idx = plan.browser_command.args.len().saturating_sub(1);
        plan.browser_command
            .args
            .insert(insert_idx, format!("--user-data-dir={}", profile_dir.display()));
    }

    let logout_sentinel = plan.runtime_dir.join("logout");
    let _ = std::fs::remove_file(&logout_sentinel);
    let mut last_boot_page: Option<PathBuf>;

    // Supervise the AgentShell kiosk surface: if it ever exits unexpectedly (e.g. crash or
    // accidental close) while `cosmic-comp` is still running and no explicit logout was
    // requested, respawn it cleanly instead of tearing down the Wayland desktop session.
    let exit_code = loop {
        let code = mint_bootstrap_code(&socket_path, ready_timeout).await?;
        let boot_page = write_bootstrap_page(
            &plan.runtime_dir,
            &plan.app_url,
            &code,
            &mut plan.browser_command,
        )
        .map_err(|e| SessionError::Bootstrap(e.to_string()))?;
        last_boot_page = Some(boot_page);

        let mut browser_child = Command::new(&plan.browser_command.program)
            .args(&plan.browser_command.args)
            .envs(&plan.env)
            .kill_on_drop(true)
            .spawn()
            .map_err(|source| SessionError::Spawn {
                program: plan.browser_command.program.clone(),
                source,
            })?;

        let should_respawn = tokio::select! {
            status_res = compositor_child.wait() => {
                let status = status_res.map_err(SessionError::CompositorIo)?;
                terminate_child_gracefully(browser_child).await;
                break status.code().unwrap_or(1);
            }
            _ = logout_requested(&logout_sentinel) => {
                tracing::info!("logout requested; ending AgentShell session");
                terminate_child_gracefully(browser_child).await;
                terminate_child_gracefully(compositor_child).await;
                break 0;
            }
            status_res = browser_child.wait() => {
                let status = status_res.map_err(SessionError::CompositorIo)?;
                if logout_sentinel.exists() {
                    let _ = std::fs::remove_file(&logout_sentinel);
                    terminate_child_gracefully(compositor_child).await;
                    break 0;
                }
                tracing::warn!(
                    exit_code = ?status.code(),
                    "AgentShell surface exited unexpectedly while compositor is active; respawning"
                );
                true
            }
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("received SIGINT; shutting down AgentShell session");
                terminate_child_gracefully(browser_child).await;
                terminate_child_gracefully(compositor_child).await;
                break 130;
            }
        };

        if should_respawn {
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    };

    if let Some(boot_page) = last_boot_page {
        let _ = std::fs::remove_file(boot_page);
    }

    if let Some(minosd_child) = owned_minosd {
        tracing::info!("stopping session-owned minosd child");
        terminate_child_gracefully(minosd_child).await;
    }

    Ok(exit_code)
}

// ============================================================================
// Hardware Status Bridge (`hw-status`)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatteryStatus {
    pub present: bool,
    pub device: Option<String>,
    pub percent: Option<u8>,
    pub charging: bool,
    pub ac_online: Option<bool>,
    pub state: String,
}

impl BatteryStatus {
    pub fn unavailable() -> Self {
        Self {
            present: false,
            device: None,
            percent: None,
            charging: false,
            ac_online: None,
            state: "unavailable".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacklightStatus {
    pub available: bool,
    pub device: Option<String>,
    pub percent: Option<u8>,
    pub raw: Option<u64>,
    pub max: Option<u64>,
}

impl BacklightStatus {
    pub fn unavailable() -> Self {
        Self {
            available: false,
            device: None,
            percent: None,
            raw: None,
            max: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStatus {
    pub available: bool,
    pub volume_pct: Option<u8>,
    pub muted: Option<bool>,
}

impl AudioStatus {
    pub fn unavailable() -> Self {
        Self {
            available: false,
            volume_pct: None,
            muted: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkStatus {
    pub available: bool,
    pub connected: bool,
    pub state: String,
    pub connection: Option<String>,
}

impl NetworkStatus {
    pub fn unavailable() -> Self {
        Self {
            available: false,
            connected: false,
            state: "unavailable".to_string(),
            connection: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareStatus {
    pub timestamp_ms: u64,
    pub battery: BatteryStatus,
    pub backlight: BacklightStatus,
    pub audio: AudioStatus,
    pub network: NetworkStatus,
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trimmed(path)?.parse::<u64>().ok()
}

fn sorted_dir_entries(root: &Path) -> Option<Vec<(String, PathBuf)>> {
    let rd = std::fs::read_dir(root).ok()?;
    let mut entries: Vec<(String, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (name, e.path())
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Some(entries)
}

/// Probe Linux `/sys/class/power_supply` for primary system battery % & charging state plus AC status.
pub fn probe_battery_sysfs(power_supply_root: &Path) -> BatteryStatus {
    let Some(entries) = sorted_dir_entries(power_supply_root) else {
        return BatteryStatus::unavailable();
    };

    let mut ac_online: Option<bool> = None;
    let mut chosen_battery: Option<(bool, String, PathBuf)> = None;

    for (name, path) in entries {
        let Some(supply_type) = read_trimmed(&path.join("type")) else {
            continue;
        };
        if supply_type.eq_ignore_ascii_case("mains")
            || supply_type.eq_ignore_ascii_case("usb")
            || supply_type.eq_ignore_ascii_case("usb_pd")
        {
            if let Some(online_raw) = read_trimmed(&path.join("online")) {
                let is_on = online_raw == "1";
                ac_online = Some(ac_online.unwrap_or(false) || is_on);
            }
        } else if supply_type.eq_ignore_ascii_case("battery") {
            // Prefer system batteries over peripheral ("Device") batteries when multiple exist.
            let is_peripheral = read_trimmed(&path.join("scope"))
                .is_some_and(|scope| scope.eq_ignore_ascii_case("device"));
            let replace = match &chosen_battery {
                None => true,
                Some((prev_peripheral, _, _)) => *prev_peripheral && !is_peripheral,
            };
            if replace {
                chosen_battery = Some((is_peripheral, name, path));
            }
        }
    }

    let Some((_, dev_name, dev_path)) = chosen_battery else {
        return BatteryStatus {
            present: false,
            device: None,
            percent: None,
            charging: false,
            ac_online,
            state: if ac_online == Some(true) {
                "ac-only".to_string()
            } else {
                "absent".to_string()
            },
        };
    };

    let present = read_trimmed(&dev_path.join("present"))
        .map(|v| v != "0")
        .unwrap_or(true);
    if !present {
        return BatteryStatus {
            present: false,
            device: Some(dev_name),
            percent: None,
            charging: false,
            ac_online,
            state: "absent".to_string(),
        };
    }

    let raw_status =
        read_trimmed(&dev_path.join("status")).unwrap_or_else(|| "Unknown".to_string());
    let charging = raw_status.eq_ignore_ascii_case("charging");
    let percent = read_u64(&dev_path.join("capacity"))
        .map(|c| c.min(100) as u8)
        .or_else(|| {
            let (now, full) = read_u64(&dev_path.join("energy_now"))
                .zip(read_u64(&dev_path.join("energy_full")))
                .or_else(|| {
                    read_u64(&dev_path.join("charge_now"))
                        .zip(read_u64(&dev_path.join("charge_full")))
                })?;
            if full == 0 {
                return None;
            }
            Some(((now.saturating_mul(100) + full / 2) / full).min(100) as u8)
        });

    BatteryStatus {
        present: true,
        device: Some(dev_name),
        percent,
        charging,
        ac_online,
        state: raw_status.to_ascii_lowercase(),
    }
}

/// Probe Linux `/sys/class/backlight` for display brightness percentage.
pub fn probe_backlight_sysfs(backlight_root: &Path) -> BacklightStatus {
    let Some(entries) = sorted_dir_entries(backlight_root) else {
        return BacklightStatus::unavailable();
    };

    let mut best: Option<(String, u64, u64)> = None;
    for (name, path) in entries {
        let (Some(raw), Some(max)) =
            (read_u64(&path.join("brightness")), read_u64(&path.join("max_brightness")))
        else {
            continue;
        };
        if max == 0 {
            continue;
        }
        let take = match &best {
            None => true,
            Some((_, _, prev_max)) => max > *prev_max,
        };
        if take {
            best = Some((name, raw, max));
        }
    }

    let Some((device, raw, max)) = best else {
        return BacklightStatus::unavailable();
    };

    let clamped = raw.min(max);
    let percent = ((clamped.saturating_mul(100) + max / 2) / max).min(100) as u8;
    BacklightStatus {
        available: true,
        device: Some(device),
        percent: Some(percent),
        raw: Some(raw),
        max: Some(max),
    }
}

/// Parse `wpctl get-volume @DEFAULT_AUDIO_SINK@` output (e.g. `"Volume: 0.65"` or `"Volume: 0.40 [MUTED]"`).
pub fn parse_wpctl_volume(output: &str) -> AudioStatus {
    let line = output
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    let Some(rest) = line.strip_prefix("Volume:") else {
        return AudioStatus::unavailable();
    };
    let rest = rest.trim();
    let muted = rest.contains("[MUTED]");
    let num_token = rest
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .replace(',', ".");
    let Ok(ratio) = num_token.parse::<f64>() else {
        return AudioStatus::unavailable();
    };
    if !ratio.is_finite() || ratio < 0.0 {
        return AudioStatus::unavailable();
    }
    let pct = (ratio * 100.0).round().clamp(0.0, 200.0) as u8;
    AudioStatus {
        available: true,
        volume_pct: Some(pct),
        muted: Some(muted),
    }
}

/// Split a single `nmcli -t` line on the first unescaped `:`, unescaping `\:` and `\\`.
fn split_nmcli_terse_two(line: &str) -> (String, Option<String>) {
    let mut first = String::new();
    let mut chars = line.chars().peekable();
    let mut saw_sep = false;

    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                first.push(next);
            }
        } else if ch == ':' {
            saw_sep = true;
            break;
        } else {
            first.push(ch);
        }
    }

    if !saw_sep {
        return (first.trim().to_string(), None);
    }

    let mut second = String::new();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                second.push(next);
            }
        } else {
            second.push(ch);
        }
    }
    (first.trim().to_string(), Some(second.trim().to_string()))
}

/// Parse `nmcli -t -f STATE,CONNECTION general` terse output (e.g. `"connected:MinOS-WiFi"`).
pub fn parse_nmcli_general(output: &str) -> NetworkStatus {
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let (state, conn_opt) = split_nmcli_terse_two(line);
        if state.is_empty() {
            continue;
        }
        let lower = state.to_ascii_lowercase();
        let connected = lower.starts_with("connected") && !lower.contains("disconnected");
        let connection = conn_opt.filter(|c| !c.is_empty() && c != "--");
        if connected || connection.is_some() {
            return NetworkStatus {
                available: true,
                connected,
                state,
                connection,
            };
        }
        // Keep scanning if multi-line device table was supplied, otherwise return first state.
        if output.lines().filter(|l| !l.trim().is_empty()).count() == 1 {
            return NetworkStatus {
                available: true,
                connected: false,
                state,
                connection: None,
            };
        }
    }

    // Multi-line fallback when all devices are disconnected: use first non-empty line's state.
    if let Some(first_line) = output.lines().map(str::trim).find(|l| !l.is_empty()) {
        let (state, _) = split_nmcli_terse_two(first_line);
        if !state.is_empty() {
            return NetworkStatus {
                available: true,
                connected: false,
                state,
                connection: None,
            };
        }
    }

    NetworkStatus::unavailable()
}

pub fn probe_pipewire_audio() -> AudioStatus {
    let Ok(out) = std::process::Command::new("wpctl")
        .args(["get-volume", "@DEFAULT_AUDIO_SINK@"])
        .env("LC_ALL", "C")
        .output()
    else {
        return AudioStatus::unavailable();
    };
    if !out.status.success() {
        return AudioStatus::unavailable();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_wpctl_volume(&stdout)
}

pub fn probe_network_nmcli() -> NetworkStatus {
    if let Ok(out) = std::process::Command::new("nmcli")
        .args(["-t", "-f", "STATE,CONNECTION", "general"])
        .env("LC_ALL", "C")
        .output()
        && out.status.success()
    {
        let parsed = parse_nmcli_general(&String::from_utf8_lossy(&out.stdout));
        if parsed.available {
            return parsed;
        }
    }

    // Fallback for NetworkManager versions where `CONNECTION` is scoped to `device status`.
    if let Ok(out) = std::process::Command::new("nmcli")
        .args(["-t", "-f", "STATE,CONNECTION", "device", "status"])
        .env("LC_ALL", "C")
        .output()
        && out.status.success()
    {
        let parsed = parse_nmcli_general(&String::from_utf8_lossy(&out.stdout));
        if parsed.available {
            return parsed;
        }
    }

    if let Ok(out) = std::process::Command::new("nmcli")
        .args(["-t", "-f", "STATE", "general"])
        .env("LC_ALL", "C")
        .output()
        && out.status.success()
    {
        return parse_nmcli_general(&String::from_utf8_lossy(&out.stdout));
    }

    NetworkStatus::unavailable()
}

/// Probe battery, backlight, PipeWire volume, and NetworkManager status with graceful fallbacks.
pub fn probe_hardware_status() -> HardwareStatus {
    probe_hardware_status_with_roots(
        Path::new("/sys/class/power_supply"),
        Path::new("/sys/class/backlight"),
    )
}

pub fn probe_hardware_status_with_roots(
    power_supply_root: &Path,
    backlight_root: &Path,
) -> HardwareStatus {
    HardwareStatus {
        timestamp_ms: unix_now_ms(),
        battery: probe_battery_sysfs(power_supply_root),
        backlight: probe_backlight_sysfs(backlight_root),
        audio: probe_pipewire_audio(),
        network: probe_network_nmcli(),
    }
}

// ============================================================================
// Wayland App-Docking Stage Geometry & `cosmic-comp` Window Rules Synthesis
// ============================================================================

/// Where a native `xdg_toplevel` or WebApp window docks on the AgentShell stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageSlotKind {
    /// Docked cleanly inside the right-hand Split Detail stage alongside the hero bubble.
    SplitDetail,
    /// Expanded across the main desktop stage below the top breadcrumb bar, keeping Orizzonte accessible.
    FullStage,
    /// Floating always-on-top corner Picture-in-Picture (`PiP`) window for active video or calls.
    CornerPip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageGeometry {
    pub slot: StageSlotKind,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub always_on_top: bool,
    pub borderless: bool,
}

/// Compute pixel-accurate Wayland window geometry for docked apps, full-stage apps, and corner PiP.
pub fn compute_stage_geometry(
    slot: StageSlotKind,
    screen_w: u32,
    screen_h: u32,
    split_ratio: f32,
) -> StageGeometry {
    let w = screen_w.max(640);
    let h = screen_h.max(480);
    let clamped_ratio = split_ratio.clamp(0.28, 0.60);

    match slot {
        StageSlotKind::SplitDetail => {
            let x = ((w as f32) * clamped_ratio).round() as u32;
            let right_pad = 28u32;
            let y = 60u32;
            let bottom_pad = 92u32;
            StageGeometry {
                slot,
                x: x as i32,
                y: y as i32,
                width: w.saturating_sub(x + right_pad).max(320),
                height: h.saturating_sub(y + bottom_pad).max(240),
                always_on_top: false,
                borderless: true,
            }
        }
        StageSlotKind::FullStage => {
            let margin_x = 18u32;
            let top_y = 54u32;
            let bottom_pad = 84u32;
            StageGeometry {
                slot,
                x: margin_x as i32,
                y: top_y as i32,
                width: w.saturating_sub(margin_x * 2).max(480),
                height: h.saturating_sub(top_y + bottom_pad).max(320),
                always_on_top: false,
                borderless: true,
            }
        }
        StageSlotKind::CornerPip => {
            let pip_w = (w / 4).clamp(320, 420);
            let pip_h = ((pip_w * 9) / 16).max(180);
            let margin_r = 24u32;
            let margin_b = 92u32;
            StageGeometry {
                slot,
                x: w.saturating_sub(pip_w + margin_r) as i32,
                y: h.saturating_sub(pip_h + margin_b) as i32,
                width: pip_w,
                height: pip_h,
                always_on_top: true,
                borderless: true,
            }
        }
    }
}

/// Synthesize `cosmic-comp` RON floating exceptions (`com.system76.CosmicSettings.WindowRules/v1/tiling_exception_custom`)
/// so Picture-in-Picture video (`mpv`, Chromium PiP) and dialog windows float cleanly over `AgentShell`.
pub fn synthesize_cosmic_tiling_exceptions_ron() -> &'static str {
    "[\n    \
     (appid: \".*\", title: \"Picture.in.[Pp]icture.*\", enabled: true),\n    \
     (appid: \"minos-pip.*\", title: \".*\", enabled: true),\n    \
     (appid: \"mpv\", title: \".*\", enabled: true),\n\
     ]\n"
}

/// Non-destructively provision `$xdg_config_home/cosmic/com.system76.CosmicSettings.WindowRules/v1/tiling_exception_custom`
/// when absent so user customizations in COSMIC Settings always take precedence.
pub fn provision_cosmic_window_rules(xdg_config_home: &Path) -> io::Result<PathBuf> {
    let rules_dir = xdg_config_home
        .join("cosmic")
        .join("com.system76.CosmicSettings.WindowRules")
        .join("v1");
    std::fs::create_dir_all(&rules_dir)?;
    let rules_file = rules_dir.join("tiling_exception_custom");
    if !rules_file.exists() {
        std::fs::write(&rules_file, synthesize_cosmic_tiling_exceptions_ron())?;
    }
    Ok(rules_file)
}

// ============================================================================
// Freedesktop `.desktop` Application Catalog Discovery (for Orizzonte Launcher)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppCategory {
    Craft,
    Media,
    Browser,
    Comms,
    Productivity,
    Files,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopAppEntry {
    pub app_id: String,
    pub name: String,
    pub summary: String,
    pub exec_program: String,
    pub exec_args: Vec<String>,
    pub icon: Option<String>,
    pub category: AppCategory,
    pub mime_types: Vec<String>,
    pub supports_mcp: bool,
    pub default_slot: StageSlotKind,
}

fn strip_desktop_field_codes(raw_exec: &str) -> Option<(String, Vec<String>)> {
    let tokens: Vec<&str> = raw_exec
        .split_whitespace()
        .filter(|tok| {
            !matches!(
                *tok,
                "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%i" | "%c" | "%k" | "%v" | "%m"
            )
        })
        .collect();
    let first = tokens.first()?.trim_matches('"');
    if first.is_empty() {
        return None;
    }
    let args = tokens[1..]
        .iter()
        .map(|t| t.trim_matches('"').to_string())
        .collect();
    Some((first.to_string(), args))
}

fn classify_desktop_app(app_id: &str, categories: &str) -> (AppCategory, bool) {
    let id_lower = app_id.to_ascii_lowercase();
    let cat_lower = categories.to_ascii_lowercase();
    if id_lower.contains("wordcraft")
        || id_lower.contains("pdfcraft")
        || id_lower.contains("photocraft")
        || id_lower.contains("vectorcraft")
        || id_lower.contains("filmcraft")
    {
        (AppCategory::Craft, true)
    } else if cat_lower.contains("webbrowser") || id_lower.contains("chromium") || id_lower.contains("firefox") {
        (AppCategory::Browser, false)
    } else if cat_lower.contains("audiovideo")
        || cat_lower.contains("video")
        || cat_lower.contains("player")
        || id_lower.contains("mpv")
        || id_lower.contains("youtube")
    {
        (AppCategory::Media, false)
    } else if cat_lower.contains("instantmessaging")
        || cat_lower.contains("chat")
        || cat_lower.contains("email")
        || cat_lower.contains("telephony")
    {
        (AppCategory::Comms, false)
    } else if cat_lower.contains("filemanager") || id_lower.contains("files") {
        (AppCategory::Files, false)
    } else if cat_lower.contains("office") || cat_lower.contains("calendar") {
        (AppCategory::Productivity, false)
    } else {
        (AppCategory::System, false)
    }
}

/// Parse an XDG `.desktop` file into a `DesktopAppEntry` (returning `None` if `Hidden=true` or `NoDisplay=true`).
pub fn parse_desktop_entry(app_id: &str, content: &str) -> Option<DesktopAppEntry> {
    let mut in_entry = false;
    let mut name = None;
    let mut summary = None;
    let mut exec = None;
    let mut icon = None;
    let mut categories = String::new();
    let mut mime_types = Vec::new();
    let mut hidden = false;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "Name" if name.is_none() => name = Some(val.to_string()),
            "Comment" | "GenericName" if summary.is_none() => summary = Some(val.to_string()),
            "Exec" => exec = Some(val.to_string()),
            "Icon" => icon = Some(val.to_string()),
            "Categories" => categories = val.to_string(),
            "MimeType" => {
                mime_types = val
                    .split(';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect();
            }
            "NoDisplay" | "Hidden" if val.eq_ignore_ascii_case("true") => hidden = true,
            _ => {}
        }
    }

    if hidden {
        return None;
    }
    let name = name?;
    let (exec_program, exec_args) = strip_desktop_field_codes(&exec?)?;
    let (category, supports_mcp) = classify_desktop_app(app_id, &categories);

    Some(DesktopAppEntry {
        app_id: app_id.to_string(),
        name,
        summary: summary.unwrap_or_else(|| "Applicazione desktop".to_string()),
        exec_program,
        exec_args,
        icon,
        category,
        mime_types,
        supports_mcp,
        default_slot: StageSlotKind::SplitDetail,
    })
}

/// First-class MinOS ArtCraft & system surfaces always available in Orizzonte.
pub fn builtin_minos_apps() -> Vec<DesktopAppEntry> {
    vec![
        DesktopAppEntry {
            app_id: "wordcraft".to_string(),
            name: "WordCraft".to_string(),
            summary: "Documenti, scrittura assistita e contratti".to_string(),
            exec_program: "wordcraft".to_string(),
            exec_args: Vec::new(),
            icon: Some("file-text".to_string()),
            category: AppCategory::Craft,
            mime_types: vec![
                "text/markdown".to_string(),
                "text/plain".to_string(),
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document".to_string(),
            ],
            supports_mcp: true,
            default_slot: StageSlotKind::SplitDetail,
        },
        DesktopAppEntry {
            app_id: "pdfcraft".to_string(),
            name: "PdfCraft".to_string(),
            summary: "Lettura, firma, annotazione e compressione PDF".to_string(),
            exec_program: "pdfcraft".to_string(),
            exec_args: Vec::new(),
            icon: Some("file".to_string()),
            category: AppCategory::Craft,
            mime_types: vec!["application/pdf".to_string()],
            supports_mcp: true,
            default_slot: StageSlotKind::SplitDetail,
        },
        DesktopAppEntry {
            app_id: "photocraft".to_string(),
            name: "PhotoCraft".to_string(),
            summary: "Ritocco fotografico, ritaglio ed esportazione rapida".to_string(),
            exec_program: "photocraft".to_string(),
            exec_args: Vec::new(),
            icon: Some("image".to_string()),
            category: AppCategory::Craft,
            mime_types: vec!["image/png".to_string(), "image/jpeg".to_string(), "image/webp".to_string()],
            supports_mcp: true,
            default_slot: StageSlotKind::SplitDetail,
        },
        DesktopAppEntry {
            app_id: "vectorcraft".to_string(),
            name: "VectorCraft".to_string(),
            summary: "Grafica vettoriale, diagrammi e illustrazioni SVG".to_string(),
            exec_program: "vectorcraft".to_string(),
            exec_args: Vec::new(),
            icon: Some("pen-tool".to_string()),
            category: AppCategory::Craft,
            mime_types: vec!["image/svg+xml".to_string()],
            supports_mcp: true,
            default_slot: StageSlotKind::SplitDetail,
        },
    ]
}

/// Discover installed `.desktop` applications across `dirs`, merged with `builtin_minos_apps()`.
pub fn discover_desktop_apps_in_dirs(dirs: &[PathBuf]) -> Vec<DesktopAppEntry> {
    let mut map = BTreeMap::new();
    for entry in builtin_minos_apps() {
        map.insert(entry.app_id.clone(), entry);
    }

    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for item in rd.flatten() {
            let path = item.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(parsed) = parse_desktop_entry(stem, &text) {
                map.insert(parsed.app_id.clone(), parsed);
            }
        }
    }

    map.into_values().collect()
}

pub fn discover_system_desktop_apps() -> Vec<DesktopAppEntry> {
    let mut dirs = vec![
        PathBuf::from("/run/current-system/sw/share/applications"),
        PathBuf::from("/usr/share/applications"),
    ];
    if let Some(home) = non_empty_env("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    discover_desktop_apps_in_dirs(&dirs)
}

// ============================================================================
// Removable USB / SD Volume Hotplug Discovery, Atomic Copy & Safe Eject
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovableVolume {
    pub volume_id: String,
    pub label: String,
    pub device: String,
    pub mount_point: PathBuf,
    pub fs_type: String,
    pub total_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    pub read_only: bool,
}

fn unescape_mount_field(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

fn is_removable_mount_point(mount_point: &str) -> bool {
    mount_point.starts_with("/run/media/")
        || mount_point.starts_with("/media/")
        || (mount_point.starts_with("/Volumes/") && mount_point != "/Volumes/Macintosh HD")
}

fn statvfs_space_bytes(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
        unsafe {
            let mut stat: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(c_path.as_ptr(), &mut stat) == 0 {
                let frsize = if stat.f_frsize > 0 {
                    stat.f_frsize as u64
                } else {
                    stat.f_bsize as u64
                };
                let total = (stat.f_blocks as u64).saturating_mul(frsize);
                let avail = (stat.f_bavail as u64).saturating_mul(frsize);
                return Some((total, avail));
            }
        }
        None
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Parse `/proc/mounts`-formatted lines for mounted removable USB/SD drives.
pub fn parse_removable_volumes_from_mounts(mounts_text: &str) -> Vec<RemovableVolume> {
    let mut volumes = Vec::new();
    for raw_line in mounts_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let device = unescape_mount_field(parts[0]);
        let mount_str = unescape_mount_field(parts[1]);
        let fs_type = parts[2].to_string();
        let opts = parts[3];

        if !is_removable_mount_point(&mount_str) {
            continue;
        }
        let mount_point = PathBuf::from(&mount_str);
        let label = mount_point
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("USB Drive")
            .to_string();
        let slug: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let read_only = opts.split(',').any(|o| o == "ro");
        let (total_bytes, free_bytes) = statvfs_space_bytes(&mount_point)
            .map(|(t, f)| (Some(t), Some(f)))
            .unwrap_or((None, None));

        volumes.push(RemovableVolume {
            volume_id: format!("vol-{}", slug.trim_matches('-')),
            label,
            device,
            mount_point,
            fs_type,
            total_bytes,
            free_bytes,
            read_only,
        });
    }
    volumes
}

pub fn discover_removable_volumes() -> Vec<RemovableVolume> {
    if let Ok(text) = std::fs::read_to_string("/proc/mounts") {
        let found = parse_removable_volumes_from_mounts(&text);
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

/// Copy `src_file` onto `volume_mount` using an atomic temporary sibling + `sync_all()` so
/// yanking a USB stick mid-copy never leaves a corrupted half-written target filename.
pub fn copy_file_to_volume_atomic(src_file: &Path, volume_mount: &Path) -> io::Result<(PathBuf, u64)> {
    let file_name = src_file.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "source path has no filename")
    })?;
    let dest_path = volume_mount.join(file_name);
    let tmp_name = format!(".minos-copy-{}.part", file_name.to_string_lossy());
    let tmp_path = volume_mount.join(tmp_name);

    let mut src = std::fs::File::open(src_file)?;
    let mut dst = std::fs::File::create(&tmp_path)?;
    let copied = io::copy(&mut src, &mut dst)?;
    dst.sync_all()?;
    drop(dst);
    std::fs::rename(&tmp_path, &dest_path)?;
    Ok((dest_path, copied))
}

/// Build the non-root `udisksctl` unmount command for safely ejecting a removable volume.
pub fn build_safe_eject_command(volume: &RemovableVolume) -> CommandSpec {
    if volume.device.starts_with("/dev/") {
        CommandSpec::new(
            "udisksctl",
            vec![
                "unmount".to_string(),
                "--no-user-interaction".to_string(),
                "-b".to_string(),
                volume.device.clone(),
            ],
        )
    } else {
        CommandSpec::new(
            "gio",
            vec![
                "mount".to_string(),
                "-u".to_string(),
                volume.mount_point.display().to_string(),
            ],
        )
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use minosd::{MinosStateStore, ServerConfig, spawn_server};
    use tokio::net::TcpListener;

    #[test]
    fn secure_runtime_dir_sets_0700_and_rejects_missing_env() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let xdg = tmp.path().join("xdg-run");
        std::fs::create_dir_all(&xdg).expect("create xdg");

        let runtime = ensure_session_runtime_dir_from(xdg.to_str(), None)
            .expect("ensure_session_runtime_dir_from");
        assert_eq!(runtime, xdg.join("minos-mcp"));
        assert!(runtime.is_dir());

        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let mode = std::fs::metadata(&runtime).expect("meta").mode() & 0o777;
            assert_eq!(mode, 0o700);
        }

        let err = ensure_session_runtime_dir_from(None, None).unwrap_err();
        assert!(err.to_string().contains("/tmp"));
    }

    #[test]
    fn bootstrap_code_reaches_browser_through_private_file_not_argv() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let cfg = SessionConfig::default();
        let mut browser = build_browser_command(&cfg);
        let code = "ab".repeat(32);
        let page = write_bootstrap_page(tmp.path(), &cfg.app_url(), &code, &mut browser)
            .expect("bootstrap page");

        assert_eq!(
            std::fs::metadata(&page).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(
            std::fs::read_to_string(&page)
                .unwrap()
                .contains(&format!("{}/#bootstrap={code}", cfg.app_url()))
        );
        assert!(browser.args.iter().all(|arg| !arg.contains(&code)));
        assert_eq!(browser.args[0], "--kiosk");
        assert!(browser.args.last().unwrap().starts_with("file://"));
    }

    #[test]
    fn dry_run_launch_plan_populates_wayland_env_and_minosd_cmd() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let runtime_dir = tmp.path().join("minos-mcp");
        let web_dir = tmp.path().join("web");

        let cfg = SessionConfig {
            cosmic_comp_bin: "/nix/store/cosmic-comp/bin/cosmic-comp".to_string(),
            browser_bin: "/nix/store/abc-chromium/bin/chromium".to_string(),
            minosd_bin: "/nix/store/xyz-minosd/bin/minosd".to_string(),
            http_port: 4319,
            web_dir: Some(web_dir.clone()),
            ..SessionConfig::default()
        };

        let plan = build_launch_plan(&cfg, runtime_dir.clone()).expect("build_launch_plan");
        assert_eq!(plan.compositor, "cosmic-comp");
        assert_eq!(plan.app_url, "http://127.0.0.1:4319");
        assert_eq!(plan.health_url, "http://127.0.0.1:4319/api/health");
        assert_eq!(
            plan.env.get("XDG_CURRENT_DESKTOP").map(String::as_str),
            Some("COSMIC")
        );
        assert_eq!(
            plan.env.get("COSMIC_DATA_CONTROL_ENABLED").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            plan.env.get("XDG_SESSION_TYPE").map(String::as_str),
            Some("wayland")
        );
        assert_eq!(
            plan.env.get("MOZ_ENABLE_WAYLAND").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            plan.env.get("NIXOS_OZONE_WL").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            plan.minosd_command,
            CommandSpec::new(
                "/nix/store/xyz-minosd/bin/minosd",
                vec![
                    "--http-listen".to_string(),
                    "127.0.0.1:4319".to_string(),
                    "--static-dir".to_string(),
                    web_dir.display().to_string(),
                ],
            )
        );
    }

    #[tokio::test]
    async fn a_logout_request_is_noticed_and_consumed() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let sentinel = tmp.path().join("logout");
        let wait = logout_requested(&sentinel);
        tokio::pin!(wait);
        let limit = Duration::from_millis(400);
        assert!(tokio::time::timeout(limit, &mut wait).await.is_err());
        std::fs::write(&sentinel, b"1\n").unwrap();
        let limit = Duration::from_secs(5);
        assert!(tokio::time::timeout(limit, &mut wait).await.is_ok());
        assert!(!sentinel.exists());
    }

    #[tokio::test]
    async fn cosmic_comp_command_and_wayland_socket_discovery_work() {
        let cfg = SessionConfig {
            cosmic_comp_bin: "/nix/store/abc-cosmic-comp/bin/cosmic-comp".to_string(),
            browser_bin: "chromium".to_string(),
            http_port: 4319,
            ..SessionConfig::default()
        };
        let comp_cmd = build_compositor_command(&cfg);
        assert_eq!(comp_cmd.program, "/nix/store/abc-cosmic-comp/bin/cosmic-comp");
        assert!(comp_cmd.args.is_empty());

        let browser_cmd = build_browser_command(&cfg);
        assert_eq!(browser_cmd.program, "chromium");
        assert_eq!(
            browser_cmd.args,
            vec![
                "--kiosk",
                "--ozone-platform=wayland",
                "--class=minos-agentshell",
                "--password-store=basic",
                "--no-first-run",
                "--no-default-browser-check",
                "--noerrdialogs",
                "--disable-infobars",
                "--disable-session-crashed-bubble",
                "--disable-features=Translate,TranslateUI",
                "--check-for-update-interval=31536000",
                "--autoplay-policy=no-user-gesture-required",
                "http://127.0.0.1:4319",
            ]
        );

        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("wayland-0"), b"").unwrap();
        std::fs::write(tmp.path().join("wayland-0.lock"), b"").unwrap();
        let pre = list_wayland_sockets(tmp.path());
        assert_eq!(pre, BTreeSet::from(["wayland-0".to_string()]));

        let dir_cl = tmp.path().to_path_buf();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(25)).await;
            std::fs::write(dir_cl.join("wayland-1.lock"), b"").unwrap();
            std::fs::write(dir_cl.join("wayland-1"), b"").unwrap();
        });

        let found = wait_for_new_wayland_socket_in(
            tmp.path(),
            &pre,
            Duration::from_secs(1),
            Duration::from_millis(10),
            None,
        )
        .await
        .expect("discovered new wayland-1 socket");
        assert_eq!(found, "wayland-1");

        #[cfg(unix)]
        {
            // A dead Unix socket left behind by an exited COSMIC session must NOT be treated
            // as a live preexisting socket when cosmic-comp re-binds the same `wayland-1` name.
            let stale_dir = tempfile::Builder::new()
                .prefix("minos-wl-")
                .tempdir_in("/tmp")
                .expect("stale_dir");
            let sock_path = stale_dir.path().join("wayland-1");
            if let Ok(listener) = std::os::unix::net::UnixListener::bind(&sock_path) {
                assert_eq!(
                    list_wayland_sockets(stale_dir.path()),
                    BTreeSet::from(["wayland-1".to_string()])
                );
                drop(listener);
                // File still exists on disk, but nobody is listening anymore (ECONNREFUSED):
                assert!(sock_path.exists());
                if std::os::unix::net::UnixStream::connect(&sock_path)
                    .err()
                    .is_some_and(|e| e.kind() == io::ErrorKind::ConnectionRefused)
                {
                    assert!(list_wayland_sockets(stale_dir.path()).is_empty());
                }
            }

            // Isolated browser profile dir cleans stale Singleton* files while preserving live ones.
            let profile = prepare_isolated_browser_profile_dir(Some(stale_dir.path()), None, None)
                .expect("profile dir");
            let dead_lock = profile.join("SingletonLock");
            std::fs::write(&dead_lock, b"stale").unwrap();
            let _ = prepare_isolated_browser_profile_dir(Some(stale_dir.path()), None, None);
            assert!(!dead_lock.exists());
        }
    }

    #[test]
    fn sysfs_battery_parser_handles_capacity_energy_fallback_and_missing() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let missing = probe_battery_sysfs(&tmp.path().join("nonexistent"));
        assert!(!missing.present);
        assert_eq!(missing.state, "unavailable");

        // Mains + primary BAT0 with direct `capacity`
        let ac = tmp.path().join("AC0");
        std::fs::create_dir_all(&ac).unwrap();
        std::fs::write(ac.join("type"), "Mains\n").unwrap();
        std::fs::write(ac.join("online"), "1\n").unwrap();

        let bat0 = tmp.path().join("BAT0");
        std::fs::create_dir_all(&bat0).unwrap();
        std::fs::write(bat0.join("type"), "Battery\n").unwrap();
        std::fs::write(bat0.join("status"), "Charging\n").unwrap();
        std::fs::write(bat0.join("capacity"), "84\n").unwrap();

        let status = probe_battery_sysfs(tmp.path());
        assert!(status.present);
        assert_eq!(status.device.as_deref(), Some("BAT0"));
        assert_eq!(status.percent, Some(84));
        assert!(status.charging);
        assert_eq!(status.ac_online, Some(true));
        assert_eq!(status.state, "charging");

        // Fallback to energy_now / energy_full when `capacity` is absent
        std::fs::remove_file(bat0.join("capacity")).unwrap();
        std::fs::write(bat0.join("status"), "Discharging\n").unwrap();
        std::fs::write(bat0.join("energy_now"), "37500000\n").unwrap();
        std::fs::write(bat0.join("energy_full"), "50000000\n").unwrap();

        let fallback = probe_battery_sysfs(tmp.path());
        assert_eq!(fallback.percent, Some(75));
        assert!(!fallback.charging);
        assert_eq!(fallback.state, "discharging");
    }

    #[test]
    fn sysfs_backlight_parser_selects_finest_device_and_rounds() {
        let tmp = tempfile::tempdir().expect("tempdir");
        assert!(!probe_backlight_sysfs(&tmp.path().join("missing")).available);

        let acpi = tmp.path().join("acpi_video0");
        std::fs::create_dir_all(&acpi).unwrap();
        std::fs::write(acpi.join("brightness"), "5\n").unwrap();
        std::fs::write(acpi.join("max_brightness"), "10\n").unwrap();

        let intel = tmp.path().join("intel_backlight");
        std::fs::create_dir_all(&intel).unwrap();
        std::fs::write(intel.join("brightness"), "600\n").unwrap();
        std::fs::write(intel.join("max_brightness"), "1200\n").unwrap();

        let bl = probe_backlight_sysfs(tmp.path());
        assert!(bl.available);
        assert_eq!(bl.device.as_deref(), Some("intel_backlight"));
        assert_eq!(bl.percent, Some(50));
        assert_eq!(bl.raw, Some(600));
        assert_eq!(bl.max, Some(1200));
    }

    #[test]
    fn wpctl_and_nmcli_parsers_handle_standard_and_edge_outputs() {
        let unmuted = parse_wpctl_volume("Volume: 0.45\n");
        assert!(unmuted.available);
        assert_eq!(unmuted.volume_pct, Some(45));
        assert_eq!(unmuted.muted, Some(false));

        let muted = parse_wpctl_volume("Volume: 0.80 [MUTED]\n");
        assert!(muted.available);
        assert_eq!(muted.volume_pct, Some(80));
        assert_eq!(muted.muted, Some(true));

        let bad_audio = parse_wpctl_volume("PipeWire socket unavailable");
        assert!(!bad_audio.available);
        assert_eq!(bad_audio.volume_pct, None);

        let wifi = parse_nmcli_general("connected:MinOS\\:Studio\n");
        assert!(wifi.available);
        assert!(wifi.connected);
        assert_eq!(wifi.state, "connected");
        assert_eq!(wifi.connection.as_deref(), Some("MinOS:Studio"));

        let offline = parse_nmcli_general("disconnected:--\n");
        assert!(offline.available);
        assert!(!offline.connected);
        assert_eq!(offline.connection, None);

        let empty_nm = parse_nmcli_general("");
        assert!(!empty_nm.available);
    }

    #[tokio::test]
    async fn readiness_probe_handles_http_stream_delayed_ready_timeout_and_early_exit() {
        // 1. Full HTTP/1.1 wire exchange over an in-memory duplex stream
        let (mut client_end, mut server_end) = tokio::io::duplex(4096);
        let server_fut = tokio::spawn(async move {
            let mut req_buf = [0u8; 512];
            let n = server_end.read(&mut req_buf).await.expect("read req");
            let req_str = std::str::from_utf8(&req_buf[..n]).expect("utf8 req");
            assert!(req_str.starts_with("GET /api/health HTTP/1.1\r\n"));
            assert!(req_str.contains("Host: 127.0.0.1:4319\r\n"));

            let body = r#"{"ok":true,"service":"minosd","version":"0.1.0","protocol":"minosd/v1","revision":7}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-store\r\n\r\n{body}"
            );
            server_end
                .write_all(resp.as_bytes())
                .await
                .expect("write resp");
            server_end.shutdown().await.expect("shutdown");
        });

        let stream_report = probe_minosd_health_on_stream(
            &mut client_end,
            "127.0.0.1:4319",
            Duration::from_secs(1),
        )
        .await
        .expect("probe_minosd_health_on_stream");
        assert!(stream_report.ok);
        assert_eq!(stream_report.service, "minosd");
        assert_eq!(stream_report.protocol.as_deref(), Some("minosd/v1"));
        assert_eq!(stream_report.revision, Some(7));
        server_fut.await.unwrap();

        // 2. Delayed readiness retry loop (connection refused twice, then healthy)
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let attempts_cl = attempts.clone();
        let delayed_report = wait_for_minosd_health_with(
            "http://127.0.0.1:4319/api/health",
            Duration::from_secs(2),
            Duration::from_millis(10),
            None,
            move || {
                let c = attempts_cl.clone();
                async move {
                    let idx = c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if idx < 2 {
                        Err(SessionError::HealthProbe("connection refused".to_string()))
                    } else {
                        Ok(HealthReport {
                            ok: true,
                            service: "minosd".to_string(),
                            version: Some("0.1.0".to_string()),
                            protocol: Some("minosd/v1".to_string()),
                            revision: Some(3),
                        })
                    }
                }
            },
        )
        .await
        .expect("delayed readiness");
        assert!(delayed_report.ok);
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 3);

        // 3. Timeout failure when daemon never becomes healthy
        let timeout_err = wait_for_minosd_health_with(
            "http://127.0.0.1:4319/api/health",
            Duration::from_millis(40),
            Duration::from_millis(10),
            None,
            || async { Err(SessionError::HealthProbe("still starting".to_string())) },
        )
        .await
        .unwrap_err();
        assert!(matches!(timeout_err, SessionError::ReadinessTimeout { .. }));

        // 4. Fast-fail if spawned minosd child exits prematurely
        let mut failing_child = Command::new("false").spawn().expect("spawn false");
        let _ = failing_child.wait().await;
        let early_err = wait_for_minosd_health_with(
            "http://127.0.0.1:4319/api/health",
            Duration::from_secs(5),
            Duration::from_millis(20),
            Some(&mut failing_child),
            || async { Err(SessionError::HealthProbe("connection refused".to_string())) },
        )
        .await
        .unwrap_err();
        assert!(matches!(early_err, SessionError::MinosdExitedEarly(_)));

        // 5. Live loopback TCP check against `minosd::spawn_server` whenever outbound loopback TCP
        //    is allowed by the build sandbox (e.g. Linux `nix build` and local dev).
        if let Ok(probe_listener) = TcpListener::bind("127.0.0.1:0").await {
            let probe_addr = probe_listener.local_addr().unwrap();
            let tcp_permitted = TcpStream::connect(probe_addr).await.is_ok();
            drop(probe_listener);

            if tcp_permitted {
                let tmp = tempfile::tempdir().expect("tempdir");
                let store = MinosStateStore::open_with_options(
                    &tmp.path().join("data"),
                    None,
                    10_000,
                    false,
                )
                .expect("open store");
                let server = spawn_server(
                    store,
                    ServerConfig {
                        unix_socket_path: None,
                        http_listen_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
                        static_dir: None,
                    },
                )
                .await
                .expect("spawn minosd");

                let live_report = wait_for_minosd_health(
                    server.http_addr(),
                    Duration::from_secs(3),
                    Duration::from_millis(20),
                    None,
                )
                .await
                .expect("live minosd health");
                assert!(live_report.ok);
                assert_eq!(live_report.service, "minosd");
                server.shutdown();
                server.wait().await;
            }
        }
    }

    #[test]
    fn stage_geometry_and_cosmic_window_rules_cover_split_full_and_corner_pip() {
        let split = compute_stage_geometry(StageSlotKind::SplitDetail, 1920, 1080, 0.42);
        assert_eq!(split.x, 806);
        assert_eq!(split.y, 60);
        assert!(split.width > 1000);
        assert!(split.borderless);
        assert!(!split.always_on_top);

        let full = compute_stage_geometry(StageSlotKind::FullStage, 1920, 1080, 0.42);
        assert_eq!(full.x, 18);
        assert_eq!(full.width, 1920 - 36);

        let pip = compute_stage_geometry(StageSlotKind::CornerPip, 1920, 1080, 0.42);
        assert!(pip.always_on_top);
        assert_eq!(pip.width, 420);
        assert_eq!(pip.height, 236);

        let tmp = tempfile::tempdir().expect("tempdir");
        let rules_path =
            provision_cosmic_window_rules(tmp.path()).expect("provision cosmic window rules");
        let ron = std::fs::read_to_string(&rules_path).expect("read tiling_exception_custom");
        assert!(ron.contains("Picture.in.[Pp]icture"));
        assert!(ron.contains("mpv"));

        // Non-destructive: existing user customizations are preserved
        std::fs::write(&rules_path, "[\n    (appid: \"custom\", title: \".*\", enabled: true),\n]\n")
            .unwrap();
        let _ = provision_cosmic_window_rules(tmp.path()).unwrap();
        assert!(std::fs::read_to_string(&rules_path).unwrap().contains("custom"));
    }

    #[test]
    fn desktop_app_discovery_parses_entries_strips_field_codes_and_skips_hidden() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            tmp.path().join("mpv.desktop"),
            "[Desktop Entry]\nName=mpv Media Player\nComment=Play movies and songs\nExec=mpv --player-operation-mode=pseudo-gui -- %U\nIcon=mpv\nCategories=AudioVideo;Video;Player;\nMimeType=video/mp4;video/webm;\n",
        )
        .unwrap();
        std::fs::write(
            tmp.path().join("secret.desktop"),
            "[Desktop Entry]\nName=Hidden Helper\nExec=helper %f\nNoDisplay=true\n",
        )
        .unwrap();

        let apps = discover_desktop_apps_in_dirs(&[tmp.path().to_path_buf()]);
        assert!(apps.iter().any(|a| a.app_id == "wordcraft" && a.supports_mcp));
        let mpv = apps.iter().find(|a| a.app_id == "mpv").expect("mpv discovered");
        assert_eq!(mpv.exec_program, "mpv");
        assert_eq!(mpv.exec_args, vec!["--player-operation-mode=pseudo-gui", "--"]);
        assert_eq!(mpv.category, AppCategory::Media);
        assert!(!apps.iter().any(|a| a.app_id == "secret"));
    }

    #[test]
    fn removable_volumes_parser_atomic_copy_and_safe_eject_work() {
        let mounts = "\
/dev/nvme0n1p2 / ext4 rw,relatime 0 0\n\
/dev/sdb1 /run/media/carlo/Kingston\\04032GB exfat rw,nosuid,nodev 0 0\n";
        let vols = parse_removable_volumes_from_mounts(mounts);
        assert_eq!(vols.len(), 1);
        assert_eq!(vols[0].label, "Kingston 32GB");
        assert_eq!(vols[0].device, "/dev/sdb1");
        assert_eq!(vols[0].fs_type, "exfat");
        assert!(!vols[0].read_only);

        let eject = build_safe_eject_command(&vols[0]);
        assert_eq!(eject.program, "udisksctl");
        assert!(eject.args.contains(&"/dev/sdb1".to_string()));

        let tmp = tempfile::tempdir().expect("tempdir");
        let src = tmp.path().join("Budget_Q4_v3.pdf");
        let usb = tmp.path().join("usb-mount");
        std::fs::create_dir_all(&usb).unwrap();
        std::fs::write(&src, b"PDF-SIGNED-PAYLOAD").unwrap();

        let (dst, bytes) = copy_file_to_volume_atomic(&src, &usb).expect("atomic copy");
        assert_eq!(bytes, 18);
        assert_eq!(std::fs::read(&dst).unwrap(), b"PDF-SIGNED-PAYLOAD");
    }
}

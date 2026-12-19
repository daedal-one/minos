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
//! 4. Launch the selected Wayland compositor (`cage` single-surface kiosk or `labwc` multi-window
//!    escape-hatch compositor) running the Ozone-Wayland kiosk/app browser pointed at
//!    `http://127.0.0.1:<port>`.
//! 5. Expose `hw-status` probes for Linux `/sys/class/power_supply`, `/sys/class/backlight`,
//!    PipeWire (`wpctl`), and NetworkManager (`nmcli`) with graceful fallbacks when absent.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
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
    "--enable-features=UseOzonePlatform",
    "--no-first-run",
    "--no-default-browser-check",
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

    #[error("timed out after {timeout_ms}ms waiting for minosd health at {url} (last error: {last_error})")]
    ReadinessTimeout {
        url: String,
        timeout_ms: u64,
        last_error: String,
    },

    #[error("health probe failed: {0}")]
    HealthProbe(String),

    #[error("compositor process I/O error: {0}")]
    CompositorIo(#[source] io::Error),
}

// ============================================================================
// Compositor Mode & Command Specs
// ============================================================================

/// Selectable Wayland compositor hosting `AgentShell`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CompositorKind {
    /// Single-surface zero-overhead kiosk compositor (`cage -s -- <browser> ... --kiosk ...`).
    Cage,
    /// Multi-window stacking/tiling Wayland compositor escape hatch (`labwc -s "<browser> ..."`),
    /// allowing native XDG apps (`cosmic-term`, `photocraft`, `pdfcraft`, `xdg-open`) to float
    /// or tile alongside `AgentShell`.
    #[default]
    Labwc,
}

impl CompositorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cage => "cage",
            Self::Labwc => "labwc",
        }
    }
}

impl fmt::Display for CompositorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CompositorKind {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cage" => Ok(Self::Cage),
            "labwc" => Ok(Self::Labwc),
            other => Err(format!(
                "unsupported compositor '{other}' (expected 'cage' or 'labwc')"
            )),
        }
    }
}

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
    pub compositor: CompositorKind,
    pub browser_bin: String,
    pub cage_bin: String,
    pub labwc_bin: String,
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
            compositor: CompositorKind::Labwc,
            browser_bin: "chromium".to_string(),
            cage_bin: "cage".to_string(),
            labwc_bin: "labwc".to_string(),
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
        if let Some(comp) = non_empty_env("MINOS_AGENTSHELL_COMPOSITOR")
            && let Ok(parsed) = CompositorKind::from_str(&comp)
        {
            cfg.compositor = parsed;
        }
        if let Some(browser) = non_empty_env("MINOS_AGENTSHELL_BROWSER") {
            cfg.browser_bin = browser;
        }
        if let Some(cage) = non_empty_env("MINOS_AGENTSHELL_CAGE_BIN") {
            cfg.cage_bin = cage;
        }
        if let Some(labwc) = non_empty_env("MINOS_AGENTSHELL_LABWC_BIN") {
            cfg.labwc_bin = labwc;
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
    pub compositor: CompositorKind,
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

/// Construct the canonical Wayland session environment map for `MinOS-AgentShell`.
pub fn build_session_env(config: &SessionConfig, runtime_dir: &Path) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert(
        "XDG_CURRENT_DESKTOP".to_string(),
        "MinOS-AgentShell".to_string(),
    );
    env.insert(
        "XDG_SESSION_DESKTOP".to_string(),
        "minos-agentshell".to_string(),
    );
    env.insert("XDG_SESSION_TYPE".to_string(), "wayland".to_string());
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

/// Build the Wayland Ozone browser command line for the selected compositor mode:
/// - `CompositorKind::Cage`: `--app=http://127.0.0.1:<port> --kiosk ...`
/// - `CompositorKind::Labwc`: `--app=http://127.0.0.1:<port> --start-fullscreen ...`
pub fn build_browser_command(config: &SessionConfig) -> CommandSpec {
    let window_mode_flag = match config.compositor {
        CompositorKind::Cage => "--kiosk",
        CompositorKind::Labwc => "--start-fullscreen",
    };

    let mut args = Vec::with_capacity(2 + COMMON_OZONE_BROWSER_FLAGS.len() + config.extra_browser_args.len());
    args.push(format!("--app={}", config.app_url()));
    args.push(window_mode_flag.to_string());
    for flag in COMMON_OZONE_BROWSER_FLAGS {
        args.push((*flag).to_string());
    }
    args.extend(config.extra_browser_args.iter().cloned());

    CommandSpec::new(config.browser_bin.clone(), args)
}

/// Build the Wayland compositor + kiosk browser command line:
/// - `CompositorKind::Cage`:
///   `cage -s -- <browser> --app=http://127.0.0.1:<port> --kiosk --ozone-platform=wayland --enable-features=UseOzonePlatform --no-first-run --no-default-browser-check --autoplay-policy=no-user-gesture-required`
/// - `CompositorKind::Labwc`:
///   `labwc -s "<browser> --app=http://127.0.0.1:<port> --start-fullscreen --ozone-platform=wayland --enable-features=UseOzonePlatform --no-first-run --no-default-browser-check --autoplay-policy=no-user-gesture-required"`
pub fn build_compositor_command(config: &SessionConfig) -> CommandSpec {
    let browser_cmd = build_browser_command(config);
    match config.compositor {
        CompositorKind::Cage => {
            let mut args = Vec::with_capacity(3 + browser_cmd.args.len());
            args.push("-s".to_string());
            args.push("--".to_string());
            args.push(browser_cmd.program);
            args.extend(browser_cmd.args);
            CommandSpec::new(config.cage_bin.clone(), args)
        }
        CompositorKind::Labwc => CommandSpec::new(
            config.labwc_bin.clone(),
            vec!["-s".to_string(), browser_cmd.to_shell_command()],
        ),
    }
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
        compositor: config.compositor,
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
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "XDG_SESSION_TYPE",
        "MOZ_ENABLE_WAYLAND",
        "NIXOS_OZONE_WL",
    ];
    let assignments: Vec<String> = exported_keys
        .iter()
        .filter_map(|k| env.get(*k).map(|v| format!("{k}={v}")))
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
        .args(exported_keys)
        .envs(env)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await;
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

/// Supervise a live `MinOS-AgentShell` Wayland session:
/// 1. Ensures `$XDG_RUNTIME_DIR/minos-mcp` (`0700`).
/// 2. Attaches to or spawns `minosd` and waits for `/api/health`.
/// 3. Launches `cage` or `labwc` with the kiosk/app browser and returns its exit code.
pub async fn run_session(config: SessionConfig) -> Result<i32, SessionError> {
    let runtime_dir = ensure_session_runtime_dir()?;
    let addr = config.http_socket_addr()?;
    let plan = build_launch_plan(&config, runtime_dir)?;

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

            let report =
                wait_for_minosd_health(addr, ready_timeout, poll_interval, Some(&mut child))
                    .await?;
            tracing::info!(
                addr = %addr,
                protocol = ?report.protocol,
                revision = ?report.revision,
                "minosd healthy; launching Wayland compositor"
            );
            owned_minosd = Some(child);
        }
        Err(_) => {
            tracing::info!(addr = %addr, "waiting for external minosd daemon to become healthy");
            let report = wait_for_minosd_health(addr, ready_timeout, poll_interval, None).await?;
            tracing::info!(
                addr = %addr,
                protocol = ?report.protocol,
                "external minosd healthy; launching Wayland compositor"
            );
        }
    }

    tracing::info!(
        compositor = %plan.compositor,
        program = %plan.compositor_command.program,
        args = ?plan.compositor_command.args,
        "starting AgentShell Wayland compositor"
    );

    let mut compositor_child = Command::new(&plan.compositor_command.program)
        .args(&plan.compositor_command.args)
        .envs(&plan.env)
        .spawn()
        .map_err(|source| SessionError::Spawn {
            program: plan.compositor_command.program.clone(),
            source,
        })?;

    let exit_code = tokio::select! {
        status_res = compositor_child.wait() => {
            let status = status_res.map_err(SessionError::CompositorIo)?;
            status.code().unwrap_or(1)
        }
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("received SIGINT; shutting down AgentShell compositor");
            terminate_child_gracefully(compositor_child).await;
            130
        }
    };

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
    fn dry_run_launch_plan_populates_wayland_env_and_minosd_cmd() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let runtime_dir = tmp.path().join("minos-mcp");
        let web_dir = tmp.path().join("web");

        let cfg = SessionConfig {
            compositor: CompositorKind::Labwc,
            browser_bin: "/nix/store/abc-chromium/bin/chromium".to_string(),
            minosd_bin: "/nix/store/xyz-minosd/bin/minosd".to_string(),
            http_port: 4319,
            web_dir: Some(web_dir.clone()),
            ..SessionConfig::default()
        };

        let plan = build_launch_plan(&cfg, runtime_dir.clone()).expect("build_launch_plan");
        assert_eq!(plan.app_url, "http://127.0.0.1:4319");
        assert_eq!(plan.health_url, "http://127.0.0.1:4319/api/health");
        assert_eq!(
            plan.env.get("XDG_CURRENT_DESKTOP").map(String::as_str),
            Some("MinOS-AgentShell")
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

    #[test]
    fn cage_compositor_command_matches_kiosk_contract() {
        let cfg = SessionConfig {
            compositor: CompositorKind::Cage,
            browser_bin: "chromium".to_string(),
            cage_bin: "cage".to_string(),
            http_port: 4319,
            ..SessionConfig::default()
        };
        let cmd = build_compositor_command(&cfg);
        assert_eq!(cmd.program, "cage");
        assert_eq!(
            cmd.args,
            vec![
                "-s",
                "--",
                "chromium",
                "--app=http://127.0.0.1:4319",
                "--kiosk",
                "--ozone-platform=wayland",
                "--enable-features=UseOzonePlatform",
                "--no-first-run",
                "--no-default-browser-check",
                "--autoplay-policy=no-user-gesture-required",
            ]
        );
    }

    #[test]
    fn labwc_compositor_command_matches_multi_window_escape_hatch_contract() {
        let cfg = SessionConfig {
            compositor: CompositorKind::Labwc,
            browser_bin: "chromium".to_string(),
            labwc_bin: "labwc".to_string(),
            http_port: 4319,
            ..SessionConfig::default()
        };
        let cmd = build_compositor_command(&cfg);
        assert_eq!(cmd.program, "labwc");
        assert_eq!(
            cmd.args,
            vec![
                "-s".to_string(),
                "chromium --app=http://127.0.0.1:4319 --start-fullscreen --ozone-platform=wayland --enable-features=UseOzonePlatform --no-first-run --no-default-browser-check --autoplay-policy=no-user-gesture-required".to_string(),
            ]
        );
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
}

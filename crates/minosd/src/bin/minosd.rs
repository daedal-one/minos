//! `minosd` daemon server binary: dual-transport Unix domain socket (`minosd.sock`) and
//! loopback HTTP/1.1 + RFC 6455 WebSocket + SEP-1865 MCP Apps server (`127.0.0.1:4319`).

use minos_harness::HarnessKind;
use minosd::{
    MinosStateStore, POP_UNDO_WINDOW_MS, PeerRole, ServerConfig, default_minosd_socket_path,
    resolve_cosmic_config_root, spawn_server,
};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;

#[derive(Debug)]
struct CliArgs {
    unix_socket: Option<PathBuf>,
    no_unix_socket: bool,
    http_listen: SocketAddr,
    data_dir: Option<PathBuf>,
    static_dir: Option<PathBuf>,
    default_harness: Option<HarnessKind>,
    prefer_external_harnesses: bool,
}

fn print_usage() {
    println!(
        "minosd {ver} — Shared MinOS Session, GenUI/SEP-1865, PTY & Guarded UI Daemon\n\n\
         USAGE:\n  \
           minosd [OPTIONS]\n\n\
         OPTIONS:\n  \
           --unix-socket <PATH>         Unix domain socket path (default: $XDG_RUNTIME_DIR/minos-mcp/minosd.sock)\n  \
           --no-unix-socket             Disable Unix domain socket listener\n  \
           --http-listen <ADDR>         Loopback HTTP/WS bind address (default: 127.0.0.1:4319)\n  \
           --data-dir <PATH>            Persistent state directory (default: $HOME/.local/share/minos)\n  \
           --static-dir <PATH>          Optional static web directory served on /\n  \
           --default-harness <KIND>     Default execution harness (claude-code|codex|gemini|dsh|opencode|mock)\n  \
           --prefer-external-harnesses  Spawn installed CLI harnesses (claude/codex/gemini/dsh/opencode)\n  \
           -h, --help                   Print help\n  \
           -V, --version                Print version",
        ver = env!("CARGO_PKG_VERSION")
    );
}

fn expand_home_specifier(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("%h/")
        && let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(raw)
}

fn parse_args<I: IntoIterator<Item = String>>(iter: I) -> Result<Option<CliArgs>, String> {
    let mut unix_socket: Option<PathBuf> = None;
    let mut no_unix_socket = false;
    let mut http_listen: SocketAddr = std::env::var("MINOSD_HTTP_LISTEN")
        .or_else(|_| std::env::var("MINOSD_HTTP_ADDR"))
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 4319)));
    let mut data_dir: Option<PathBuf> = None;
    let mut static_dir: Option<PathBuf> = std::env::var("MINOSD_STATIC_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let mut default_harness: Option<HarnessKind> = std::env::var("MINOSD_DEFAULT_HARNESS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| HarnessKind::from_str(&s).ok());
    let mut prefer_external_harnesses = std::env::var("MINOS_HARNESS_OFFLINE")
        .ok()
        .is_none_or(|v| v != "1" && !v.eq_ignore_ascii_case("true"));

    let mut args = iter.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("minosd {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--unix-socket" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--unix-socket requires a path".to_string())?;
                unix_socket = Some(expand_home_specifier(&val));
            }
            "--no-unix-socket" => {
                no_unix_socket = true;
            }
            "--http-listen" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--http-listen requires an address (e.g. 127.0.0.1:4319)".to_string())?;
                http_listen = val
                    .parse()
                    .map_err(|e| format!("invalid --http-listen address '{val}': {e}"))?;
            }
            "--data-dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--data-dir requires a directory path".to_string())?;
                data_dir = Some(expand_home_specifier(&val));
            }
            "--static-dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--static-dir requires a directory path".to_string())?;
                static_dir = Some(expand_home_specifier(&val));
            }
            "--default-harness" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--default-harness requires a harness kind".to_string())?;
                default_harness = Some(HarnessKind::from_str(&val)?);
            }
            "--prefer-external-harnesses" => {
                prefer_external_harnesses = true;
            }
            "--offline" => {
                prefer_external_harnesses = false;
            }
            other => {
                return Err(format!("unknown option '{other}' (run with --help)"));
            }
        }
    }

    Ok(Some(CliArgs {
        unix_socket,
        no_unix_socket,
        http_listen,
        data_dir,
        static_dir,
        default_harness,
        prefer_external_harnesses,
    }))
}

/// Make `/proc/<pid>/{mem,environ,fd}` unreadable to other same-UID processes and refuse
/// ptrace attach from them. Best effort: the files on disk stay readable by that UID.
fn harden_process() {
    #[cfg(target_os = "linux")]
    // SAFETY: PR_SET_DUMPABLE takes integer arguments only.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        tracing::warn!("prctl(PR_SET_DUMPABLE, 0) failed");
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = match parse_args(std::env::args().skip(1)) {
        Ok(Some(c)) => c,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };

    harden_process();

    // macOS development only; on Linux agents are always sandboxed.
    #[cfg(not(target_os = "linux"))]
    if std::env::var("MINOS_UNSANDBOXED").as_deref() == Ok("1") {
        tracing::warn!("agents run WITHOUT a sandbox (MINOS_UNSANDBOXED=1)");
        minos_sandbox::allow_unsandboxed_for_dev();
    }

    let has_custom_data_dir = cli.data_dir.is_some();
    let resolved_data_dir = match cli.data_dir {
        Some(d) => d,
        None => match MinosStateStore::default_data_dir() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("error resolving data directory: {e}");
                return ExitCode::FAILURE;
            }
        },
    };

    let resolved_sock = if cli.no_unix_socket {
        None
    } else {
        match cli.unix_socket {
            Some(p) => Some(p),
            None => match default_minosd_socket_path() {
                Ok(p) => Some(p),
                Err(e) => {
                    eprintln!("error resolving secure Unix socket path: {e}");
                    return ExitCode::FAILURE;
                }
            },
        }
    };

    let explicit_cosmic_dir = if !has_custom_data_dir {
        Some(resolve_cosmic_config_root(&resolved_data_dir))
    } else {
        None
    };

    let store = match MinosStateStore::open_with_cosmic_dir(
        &resolved_data_dir,
        resolved_sock.clone(),
        POP_UNDO_WINDOW_MS,
        cli.prefer_external_harnesses,
        explicit_cosmic_dir,
    ) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "error opening MinosStateStore at '{}': {e}",
                resolved_data_dir.display()
            );
            return ExitCode::FAILURE;
        }
    };

    if let Some(default_harness) = cli.default_harness {
        let _ = store.switch_harness(&PeerRole::TrustedUi, None, Some(default_harness), None);
    }

    let server = match spawn_server(
        store,
        ServerConfig {
            unix_socket_path: resolved_sock,
            http_listen_addr: cli.http_listen,
            static_dir: cli.static_dir,
        },
    )
    .await
    {
        Ok(h) => h,
        Err(e) => {
            eprintln!("error starting minosd server: {e}");
            return ExitCode::FAILURE;
        }
    };

    tracing::info!(
        http = %server.http_addr(),
        unix_socket = ?server.unix_socket_path(),
        data_dir = %resolved_data_dir.display(),
        "minosd ready"
    );

    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutting down minosd");
    server.shutdown();
    server.wait().await;
    ExitCode::SUCCESS
}

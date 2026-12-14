use std::env;
use std::fs;
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::sync::Arc;
use uxp_mcp_bridge::control::{
    SOCKET_IO_TIMEOUT, bind_secure_unix_listener, ensure_secure_runtime_dir, non_empty_env,
    spawn_control_server,
};
use uxp_mcp_bridge::mcp::McpServer;
use uxp_mcp_bridge::policy::{CapabilityLease, PolicyEngine, ToolDomain, unix_now};
use uxp_mcp_bridge::providers::{
    ProviderRegistry, cosmic::CosmicProvider, craft::CraftProvider, fabric::FabricProvider,
    pim_comms::PimCommsProvider, sys::SysProvider,
};

#[derive(Default, Debug, PartialEq, Eq)]
struct CliArgs {
    daemon_mode: bool,
    control_socket: Option<PathBuf>,
    mcp_socket: Option<PathBuf>,
}

fn parse_cli_args(args: impl IntoIterator<Item = String>) -> io::Result<CliArgs> {
    let mut parsed = CliArgs::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if arg == "--daemon" {
            parsed.daemon_mode = true;
        } else if let Some(val) = arg.strip_prefix("--control-socket=") {
            if val.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--control-socket requires a non-empty path",
                ));
            }
            parsed.control_socket = Some(PathBuf::from(val));
        } else if arg == "--control-socket" {
            let val = iter.next().filter(|v| !v.is_empty()).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--control-socket requires a path argument",
                )
            })?;
            parsed.control_socket = Some(PathBuf::from(val));
        } else if let Some(val) = arg.strip_prefix("--mcp-socket=") {
            if val.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--mcp-socket requires a non-empty path",
                ));
            }
            parsed.mcp_socket = Some(PathBuf::from(val));
        } else if arg == "--mcp-socket" {
            let val = iter.next().filter(|v| !v.is_empty()).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--mcp-socket requires a path argument",
                )
            })?;
            parsed.mcp_socket = Some(PathBuf::from(val));
        }
    }
    Ok(parsed)
}

fn main() -> io::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let cli = parse_cli_args(env::args().skip(1))?;
    let daemon_mode = cli.daemon_mode;
    let uxp_root = PathBuf::from(env::var("UXP_ROOT").unwrap_or_else(|_| "/uxp".into()));
    let mut default_lease_id = non_empty_env("MINOS_LEASE_ID");

    let policy = Arc::new(PolicyEngine::new());

    // Bind live control socket for cosmic-applet-uxp and minos-launcher when configured.
    // One-shot stdio subprocesses pass MINOS_NO_CONTROL_SOCK=1 so they never clobber the daemon.
    let control_sock: Option<PathBuf> = if let Some(path) = cli.control_socket {
        Some(path)
    } else if env::var("MINOS_NO_CONTROL_SOCK").as_deref() == Ok("1") {
        None
    } else if let Some(path) =
        non_empty_env("MINOS_MCP_CONTROL_SOCKET").or_else(|| non_empty_env("MINOS_CONTROL_SOCK"))
    {
        Some(PathBuf::from(path))
    } else {
        match ensure_secure_runtime_dir() {
            Ok(dir) => Some(dir.join("uxp-mcp-bridge.sock")),
            Err(e) if daemon_mode => return Err(e),
            Err(e) => {
                tracing::warn!(error = %e, "no secure runtime directory for control socket");
                None
            }
        }
    };
    let _control_handle = match control_sock.as_deref() {
        Some(path) => match spawn_control_server(path, Arc::clone(&policy)) {
            Ok(h) => {
                tracing::info!(path = %h.path().display(), "control socket listening");
                Some(h)
            }
            Err(e) if daemon_mode => return Err(e),
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "failed to bind control socket");
                None
            }
        },
        None => None,
    };

    // Dev convenience: if MINOS_DEV_LEASE=1 is set, bootstrap a local read/control lease.
    if env::var("MINOS_DEV_LEASE").as_deref() == Ok("1") {
        let lease_id = default_lease_id
            .clone()
            .unwrap_or_else(|| "dev-session".into());
        default_lease_id = Some(lease_id.clone());
        policy.grant_lease(CapabilityLease {
            lease_id,
            principal: "local-dev".into(),
            allowed_domains: vec![
                ToolDomain::Sys,
                ToolDomain::Fabric,
                ToolDomain::Pim,
                ToolDomain::Comms,
                ToolDomain::Craft,
                ToolDomain::Cosmic,
            ],
            allowed_peers: vec!["*".into()],
            allowed_tools: vec!["*".into()],
            rid_prefixes: vec!["ux://me/home".into()],
            expires_at_unix: unix_now() + 3600,
            remaining_calls: None,
        });
    }

    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(SysProvider::new(&uxp_root)));
    registry.register(Arc::new(FabricProvider::new(&uxp_root)));
    registry.register(Arc::new(PimCommsProvider::new(&uxp_root)));
    registry.register(Arc::new(CraftProvider::default()));
    registry.register(Arc::new(CosmicProvider::new(&uxp_root)));

    let server = Arc::new(McpServer::new(policy, Arc::new(registry), default_lease_id));

    if daemon_mode {
        let mcp_sock = if let Some(path) = cli.mcp_socket {
            path
        } else if let Some(path) = non_empty_env("MINOS_MCP_SOCK") {
            PathBuf::from(path)
        } else if let Some(ctrl) = control_sock.as_ref() {
            ctrl.with_extension("mcp.sock")
        } else {
            ensure_secure_runtime_dir()?.join("uxp-mcp-bridge.mcp.sock")
        };
        let listener = bind_secure_unix_listener(&mcp_sock)?;
        tracing::info!(?uxp_root, path = %mcp_sock.display(), "uxp-mcp-bridge daemon listening for MCP");
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let server = Arc::clone(&server);
            std::thread::spawn(move || {
                if stream.set_read_timeout(Some(SOCKET_IO_TIMEOUT)).is_err()
                    || stream.set_write_timeout(Some(SOCKET_IO_TIMEOUT)).is_err()
                {
                    return;
                }
                if let Ok(writer) = stream.try_clone() {
                    let reader = BufReader::new(stream);
                    let _ = server.serve_stdio(reader, writer);
                }
            });
        }
        let _ = fs::remove_file(&mcp_sock);
        return Ok(());
    }

    tracing::info!(?uxp_root, "uxp-mcp-bridge serving MCP over stdio");

    let stdin = io::stdin();
    let stdout = io::stdout();
    server.serve_stdio(stdin.lock(), stdout.lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_socket_flags() {
        let parsed = parse_cli_args([
            "--daemon".into(),
            "--control-socket".into(),
            "/tmp/c.sock".into(),
            "--mcp-socket=/tmp/m.sock".into(),
        ])
        .unwrap();
        assert_eq!(
            parsed,
            CliArgs {
                daemon_mode: true,
                control_socket: Some(PathBuf::from("/tmp/c.sock")),
                mcp_socket: Some(PathBuf::from("/tmp/m.sock")),
            }
        );
        assert!(parse_cli_args(["--control-socket".into()]).is_err());
        assert!(parse_cli_args(["--mcp-socket=".into()]).is_err());
    }
}

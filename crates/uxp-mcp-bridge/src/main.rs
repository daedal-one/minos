use std::env;
use std::fs;
use std::io::{self, BufReader};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::Arc;
use uxp_mcp_bridge::control::spawn_control_server;
use uxp_mcp_bridge::mcp::McpServer;
use uxp_mcp_bridge::policy::{CapabilityLease, PolicyEngine, ToolDomain, unix_now};
use uxp_mcp_bridge::providers::{
    ProviderRegistry, cosmic::CosmicProvider, craft::CraftProvider, fabric::FabricProvider,
    pim_comms::PimCommsProvider, sys::SysProvider,
};

fn main() -> io::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let daemon_mode = env::args().any(|a| a == "--daemon");
    let uxp_root = PathBuf::from(env::var("UXP_ROOT").unwrap_or_else(|_| "/uxp".into()));
    let mut default_lease_id = env::var("MINOS_LEASE_ID").ok();

    let policy = Arc::new(PolicyEngine::new());

    // Bind live control socket for cosmic-applet-uxp and minos-launcher when configured.
    // One-shot stdio subprocesses pass MINOS_NO_CONTROL_SOCK=1 so they never clobber the daemon.
    let control_sock = if env::var("MINOS_NO_CONTROL_SOCK").as_deref() == Ok("1") {
        None
    } else {
        env::var("MINOS_CONTROL_SOCK").ok().or_else(|| {
            env::var("XDG_RUNTIME_DIR")
                .ok()
                .map(|dir| format!("{dir}/minos/uxp-mcp-bridge.sock"))
        })
    };
    let _control_handle = match control_sock.as_deref() {
        Some(path) => match spawn_control_server(path, Arc::clone(&policy)) {
            Ok(h) => {
                tracing::info!(path = %h.path().display(), "control socket listening");
                Some(h)
            }
            Err(e) if daemon_mode => return Err(e),
            Err(e) => {
                tracing::warn!(%path, error = %e, "failed to bind control socket");
                None
            }
        },
        None if daemon_mode => {
            return Err(io::Error::other(
                "--daemon requires XDG_RUNTIME_DIR or MINOS_CONTROL_SOCK",
            ));
        }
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
        let mcp_sock = env::var("MINOS_MCP_SOCK")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                let ctrl = PathBuf::from(control_sock.as_deref().unwrap_or("/tmp/uxp-mcp-bridge.sock"));
                ctrl.with_extension("mcp.sock")
            });
        if mcp_sock.exists() {
            let _ = fs::remove_file(&mcp_sock);
        }
        if let Some(parent) = mcp_sock.parent() {
            fs::create_dir_all(parent)?;
        }
        let listener = UnixListener::bind(&mcp_sock)?;
        tracing::info!(?uxp_root, path = %mcp_sock.display(), "uxp-mcp-bridge daemon listening for MCP");
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let server = Arc::clone(&server);
            std::thread::spawn(move || {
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

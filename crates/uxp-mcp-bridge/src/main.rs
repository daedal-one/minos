use std::env;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use uxp_mcp_bridge::control::spawn_control_server;
use uxp_mcp_bridge::mcp::McpServer;
use uxp_mcp_bridge::policy::{CapabilityLease, PolicyEngine, ToolDomain, unix_now};
use uxp_mcp_bridge::providers::{
    ProviderRegistry, craft::CraftProvider, fabric::FabricProvider, pim_comms::PimCommsProvider,
    sys::SysProvider,
};

fn main() -> io::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let uxp_root = PathBuf::from(env::var("UXP_ROOT").unwrap_or_else(|_| "/uxp".into()));
    let mut default_lease_id = env::var("MINOS_LEASE_ID").ok();

    let policy = Arc::new(PolicyEngine::new());

    // Bind live control socket for cosmic-applet-uxp and minos-launcher when configured.
    let control_sock = env::var("MINOS_CONTROL_SOCK").ok().or_else(|| {
        env::var("XDG_RUNTIME_DIR")
            .ok()
            .map(|dir| format!("{dir}/minos/uxp-mcp-bridge.sock"))
    });
    let _control_handle = match control_sock {
        Some(path) => match spawn_control_server(&path, Arc::clone(&policy)) {
            Ok(h) => {
                tracing::info!(path = %h.path().display(), "control socket listening");
                Some(h)
            }
            Err(e) => {
                tracing::warn!(%path, error = %e, "failed to bind control socket");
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

    let server = McpServer::new(policy, Arc::new(registry), default_lease_id);
    tracing::info!(?uxp_root, "uxp-mcp-bridge serving MCP over stdio");

    let stdin = io::stdin();
    let stdout = io::stdout();
    server.serve_stdio(stdin.lock(), stdout.lock())
}

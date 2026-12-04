use std::env;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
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
    let default_lease_id = env::var("MINOS_LEASE_ID").ok();

    let policy = Arc::new(PolicyEngine::new());

    // Dev convenience: if MINOS_DEV_LEASE=1 is set, bootstrap a local read/control lease.
    if env::var("MINOS_DEV_LEASE").as_deref() == Ok("1") {
        let lease_id = default_lease_id
            .clone()
            .unwrap_or_else(|| "dev-session".into());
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
            allowed_peers: vec!["local".into()],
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

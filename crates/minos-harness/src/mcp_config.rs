//! Dynamic `mcp_config.json` synthesis (`0700` session dir / `0600` config) and
//! UXP capability lease minting for MinOS agent bubbles.

use crate::adapters::HarnessKind;
use crate::trace::{ensure_private_dir, open_private_truncate, reject_symlink};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use uxp_mcp_bridge::control::{ControlRequest, ControlResponse, ControlTransport};
use uxp_mcp_bridge::policy::{CapabilityLease, ToolDomain, unix_now};

/// Single MCP stdio server definition inside `mcp_config.json` (`mcpServers.<name>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerEntry {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

/// Synthesized `mcp_config.json` descriptor written into a bubble's `0700` session directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SynthesizedMcpConfig {
    /// Absolute path to the `0600` `mcp_config.json` file on disk.
    #[serde(skip)]
    pub config_path: PathBuf,
    /// Standard `"mcpServers"` map consumed by Claude Code, Codex, Gemini, DSH, and OpenCode.
    #[serde(rename = "mcpServers")]
    pub mcp_servers: BTreeMap<String, McpServerEntry>,
}

/// Optional binary/socket overrides when synthesizing `mcp_config.json`.
#[derive(Debug, Clone)]
pub struct McpConfigOptions {
    pub uxp_bridge_bin: String,
    pub minosctl_bin: String,
    pub uxp_control_socket: Option<PathBuf>,
    pub extra_servers: BTreeMap<String, McpServerEntry>,
    /// Per-bubble `minosd` agent token, exported to the MinOS MCP servers as
    /// `MINOS_AGENT_TOKEN` (env in the `0600` file, never argv).
    pub agent_token: Option<String>,
}

impl Default for McpConfigOptions {
    fn default() -> Self {
        Self {
            uxp_bridge_bin: "uxp-mcp-bridge".to_string(),
            minosctl_bin: "minosctl".to_string(),
            uxp_control_socket: None,
            extra_servers: BTreeMap::new(),
            agent_token: None,
        }
    }
}

/// Synthesize a standard `mcp_config.json` file inside a verified `0700` `session_dir`,
/// wiring `uxp-mcp-bridge`, `minos-shell` (`minosctl mcp-shell --socket ... --bubble ...`),
/// and `minos-genui` (`minosctl mcp-genui --socket ... --bubble ...`).
pub fn synthesize_mcp_config(
    session_dir: &Path,
    bubble_id: &str,
    minosd_socket: &Path,
    lease_id: Option<&str>,
) -> io::Result<SynthesizedMcpConfig> {
    synthesize_mcp_config_with_options(
        session_dir,
        bubble_id,
        minosd_socket,
        lease_id,
        &McpConfigOptions::default(),
    )
}

/// Synthesize `mcp_config.json` with custom binary names, control socket path, or extra MCP servers.
pub fn synthesize_mcp_config_with_options(
    session_dir: &Path,
    bubble_id: &str,
    minosd_socket: &Path,
    lease_id: Option<&str>,
    opts: &McpConfigOptions,
) -> io::Result<SynthesizedMcpConfig> {
    let trimmed_bubble = bubble_id.trim();
    if trimmed_bubble.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bubble_id must not be empty",
        ));
    }

    ensure_private_dir(session_dir)?;

    let socket_str = minosd_socket.to_string_lossy().into_owned();
    let mut mcp_servers = opts.extra_servers.clone();

    let mut bridge_env = BTreeMap::new();
    bridge_env.insert("MINOS_BUBBLE_ID".to_string(), trimmed_bubble.to_string());
    bridge_env.insert("MINOS_NO_CONTROL_SOCK".to_string(), "1".to_string());
    if let Some(lid) = lease_id.filter(|s| !s.is_empty()) {
        bridge_env.insert("MINOS_LEASE_ID".to_string(), lid.to_string());
    }
    if let Some(ctrl_sock) = opts.uxp_control_socket.as_ref() {
        bridge_env.insert(
            "MINOS_MCP_CONTROL_SOCKET".to_string(),
            ctrl_sock.to_string_lossy().into_owned(),
        );
    }

    mcp_servers.insert(
        "uxp-mcp-bridge".to_string(),
        McpServerEntry {
            command: opts.uxp_bridge_bin.clone(),
            args: Vec::new(),
            env: bridge_env,
        },
    );

    let mut minos_env = BTreeMap::new();
    minos_env.insert("MINOS_BUBBLE_ID".to_string(), trimmed_bubble.to_string());
    if let Some(lid) = lease_id.filter(|s| !s.is_empty()) {
        minos_env.insert("MINOS_LEASE_ID".to_string(), lid.to_string());
    }

    if let Some(token) = opts.agent_token.as_ref() {
        minos_env.insert("MINOS_AGENT_TOKEN".to_string(), token.clone());
    }

    mcp_servers.insert(
        "minos-shell".to_string(),
        McpServerEntry {
            command: opts.minosctl_bin.clone(),
            args: vec![
                "mcp-shell".to_string(),
                "--socket".to_string(),
                socket_str.clone(),
                "--bubble".to_string(),
                trimmed_bubble.to_string(),
            ],
            env: minos_env.clone(),
        },
    );

    mcp_servers.insert(
        "minos-genui".to_string(),
        McpServerEntry {
            command: opts.minosctl_bin.clone(),
            args: vec![
                "mcp-genui".to_string(),
                "--socket".to_string(),
                socket_str,
                "--bubble".to_string(),
                trimmed_bubble.to_string(),
            ],
            env: minos_env,
        },
    );

    let config_path = session_dir.join("mcp_config.json");
    reject_symlink(&config_path)?;

    let synthesized = SynthesizedMcpConfig {
        config_path: config_path.clone(),
        mcp_servers,
    };

    let encoded = serde_json::to_string_pretty(&synthesized).map_err(io::Error::other)?;
    let mut file = open_private_truncate(&config_path)?;
    file.write_all(encoded.as_bytes())?;
    file.write_all(b"\n")?;
    file.flush()?;

    Ok(synthesized)
}

/// Mint and register a scoped UXP `CapabilityLease` for `(bubble_id, harness)` via `control`
/// (works identically against a live Unix-socket `ControlClient` or sandboxed `InProcessControl`).
pub fn mint_bubble_lease(
    control: &dyn ControlTransport,
    bubble_id: &str,
    harness: HarnessKind,
    domains: Vec<ToolDomain>,
    rids: Vec<String>,
    ttl_secs: u64,
) -> io::Result<CapabilityLease> {
    let trimmed_bubble = bubble_id.trim();
    if trimmed_bubble.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bubble_id must not be empty",
        ));
    }

    let mut entropy = [0u8; 16];
    getrandom::fill(&mut entropy)
        .map_err(|e| io::Error::other(format!("getrandom failed: {e}")))?;

    let mut hasher = blake3::Hasher::new();
    hasher.update(trimmed_bubble.as_bytes());
    hasher.update(b":");
    hasher.update(harness.as_str().as_bytes());
    hasher.update(b":");
    hasher.update(&entropy);
    let digest_hex = hasher.finalize().to_hex();
    let short_token = &digest_hex.as_str()[..24];

    let safe_slug: String = trimmed_bubble
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(24)
        .collect();

    let lease_id = format!("bubble-{safe_slug}-{short_token}");
    let allowed_peers = if domains.contains(&ToolDomain::Fabric) || domains.contains(&ToolDomain::Comms)
    {
        vec!["*".to_string()]
    } else {
        vec!["local".to_string()]
    };

    let lease = CapabilityLease {
        lease_id,
        principal: format!("minos-bubble:{trimmed_bubble}:{}", harness.as_str()),
        allowed_domains: domains,
        allowed_peers,
        allowed_tools: vec!["*".to_string()],
        rid_prefixes: rids,
        expires_at_unix: unix_now().saturating_add(ttl_secs.max(1)),
        remaining_calls: None,
    };

    match control.send(&ControlRequest::GrantLease {
        lease: lease.clone(),
    })? {
        ControlResponse::Ok { .. } => Ok(lease),
        ControlResponse::Error { message } => Err(io::Error::other(message)),
        other => Err(io::Error::other(format!(
            "unexpected uxp-mcp-bridge control response: {other:?}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use uxp_mcp_bridge::control::InProcessControl;
    use uxp_mcp_bridge::policy::{AuthRequest, ConsentTier, PolicyEngine, ScopeDecision};

    #[test]
    fn synthesizes_0700_dir_and_0600_mcp_config_json() {
        let tmp = tempfile::tempdir().unwrap();
        let sess_dir = tmp.path().join("sessions/bubble-42");
        let minosd_sock = tmp.path().join("minos-mcp/minosd.sock");

        let cfg = synthesize_mcp_config(
            &sess_dir,
            "bubble-42",
            &minosd_sock,
            Some("bubble-42-lease-abc"),
        )
        .unwrap();

        assert_eq!(cfg.config_path, sess_dir.join("mcp_config.json"));
        assert!(cfg.mcp_servers.contains_key("uxp-mcp-bridge"));
        assert!(cfg.mcp_servers.contains_key("minos-shell"));
        assert!(cfg.mcp_servers.contains_key("minos-genui"));

        let shell = &cfg.mcp_servers["minos-shell"];
        assert_eq!(shell.command, "minosctl");
        assert_eq!(
            shell.args,
            vec![
                "mcp-shell".to_string(),
                "--socket".to_string(),
                minosd_sock.to_string_lossy().into_owned(),
                "--bubble".to_string(),
                "bubble-42".to_string(),
            ]
        );

        let genui = &cfg.mcp_servers["minos-genui"];
        assert_eq!(genui.args[0], "mcp-genui");
        assert_eq!(
            cfg.mcp_servers["uxp-mcp-bridge"].env.get("MINOS_LEASE_ID"),
            Some(&"bubble-42-lease-abc".to_string())
        );

        // Verify disk JSON matches MCP schema (`{"mcpServers": ...}`) and Unix permissions are 0700 / 0600.
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg.config_path).unwrap()).unwrap();
        assert!(raw.get("mcpServers").unwrap().is_object());
        assert!(raw.get("config_path").is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::symlink_metadata(&sess_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = std::fs::symlink_metadata(&cfg.config_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
    }

    #[test]
    fn mint_bubble_lease_registers_scoped_lease_via_in_process_control() {
        let policy = Arc::new(PolicyEngine::new());
        let control = InProcessControl::new(Arc::clone(&policy));

        let lease = mint_bubble_lease(
            &control,
            "inbox-triage",
            HarnessKind::ClaudeCode,
            vec![ToolDomain::Pim, ToolDomain::Craft],
            vec!["ux://me/home/docs".to_string()],
            600,
        )
        .unwrap();

        assert!(lease.lease_id.starts_with("bubble-inbox-triage-"));
        assert_eq!(lease.principal, "minos-bubble:inbox-triage:claude-code");
        assert_eq!(control.status().unwrap().active_leases.len(), 1);

        // Authorized inside granted domain & RID scope:
        let allowed = policy.authorize(&AuthRequest {
            lease_id: lease.lease_id.clone(),
            domain: ToolDomain::Craft,
            tool_name: "craft.pdfcraft.inspect".into(),
            peer: "local".into(),
            rids: vec!["ux://me/home/docs/q4.pdf".into()],
            consent_tier: ConsentTier::Immediate,
            confirmed: false,
        });
        assert_eq!(allowed, ScopeDecision::Allow);

        // Outside granted domain triggers consent gate:
        let outside_domain = policy.authorize(&AuthRequest {
            lease_id: lease.lease_id.clone(),
            domain: ToolDomain::Sys,
            tool_name: "sys.media.ctl".into(),
            peer: "local".into(),
            rids: vec![],
            consent_tier: ConsentTier::Immediate,
            confirmed: false,
        });
        assert!(matches!(
            outside_domain,
            ScopeDecision::RequireConsent { .. }
        ));

        // Panic revoke immediately invalidates the bubble lease:
        control.send(&ControlRequest::PanicRevokeAll).unwrap();
        assert!(control.status().unwrap().active_leases.is_empty());
        let after_panic = policy.authorize(&AuthRequest {
            lease_id: lease.lease_id,
            domain: ToolDomain::Pim,
            tool_name: "pim.tasks.list".into(),
            peer: "local".into(),
            rids: vec![],
            consent_tier: ConsentTier::Immediate,
            confirmed: false,
        });
        assert!(matches!(after_panic, ScopeDecision::Deny { .. }));
    }
}

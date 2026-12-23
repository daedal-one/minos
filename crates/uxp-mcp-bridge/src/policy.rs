//! Capability-lease policy engine for `uxp-mcp-bridge`.
//!
//! Enforces UXP holder-bound leases, domain/peer/tool/RID scoping, master AI kill
//! switch, panic revocation, and `ConsentTier` gating for outbound/destructive ops.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolDomain {
    /// Local & remote device controls (brightness, volume, media, DND).
    Sys,
    /// Read-only cross-device state & job monitoring across UXP peers.
    Fabric,
    /// Calendar, reminders, timers, contacts.
    Pim,
    /// Telephony & messaging (e.g. routed to `uxp-android` peer).
    Comms,
    /// Native MCP-enabled apps (ArtCraft suite, etc.).
    Craft,
    /// COSMIC desktop apps (Tier A zero-patch seams & Tier B libcosmic HUD sockets).
    Cosmic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsentTier {
    /// Safe read-only or reversible local control; executes without modal prompt.
    Immediate,
    /// Destructive, scope-expanding, or outbound action (e.g. placing a call, sending a message).
    RequireConfirm,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityLease {
    pub lease_id: String,
    pub principal: String,
    pub allowed_domains: Vec<ToolDomain>,
    pub allowed_peers: Vec<String>,
    pub allowed_tools: Vec<String>,
    pub rid_prefixes: Vec<String>,
    pub expires_at_unix: u64,
    pub remaining_calls: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthRequest {
    pub lease_id: String,
    pub domain: ToolDomain,
    pub tool_name: String,
    pub peer: String,
    pub rids: Vec<String>,
    pub consent_tier: ConsentTier,
    pub confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum ScopeDecision {
    Allow,
    RequireConsent { reason: String, requested_scope: String },
    Deny { reason: String },
}

pub struct PolicyEngine {
    ai_master_enabled: RwLock<bool>,
    leases: RwLock<HashMap<String, CapabilityLease>>,
}

impl Default for PolicyEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl PolicyEngine {
    pub fn new() -> Self {
        Self {
            ai_master_enabled: RwLock::new(true),
            leases: RwLock::new(HashMap::new()),
        }
    }

    pub fn set_master_enabled(&self, enabled: bool) {
        *self.ai_master_enabled.write().expect("lock poisoned") = enabled;
    }

    pub fn is_master_enabled(&self) -> bool {
        *self.ai_master_enabled.read().expect("lock poisoned")
    }

    pub fn grant_lease(&self, lease: CapabilityLease) {
        self.leases
            .write()
            .expect("lock poisoned")
            .insert(lease.lease_id.clone(), lease);
    }

    pub fn revoke_lease(&self, lease_id: &str) -> bool {
        self.leases
            .write()
            .expect("lock poisoned")
            .remove(lease_id)
            .is_some()
    }

    /// Panic revoke (triggered e.g. by middle-clicking `cosmic-applet-uxp`).
    pub fn revoke_all_leases(&self) -> usize {
        let mut map = self.leases.write().expect("lock poisoned");
        let count = map.len();
        map.clear();
        count
    }

    pub fn active_leases(&self) -> Vec<CapabilityLease> {
        let now = unix_now();
        self.leases
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|l| l.expires_at_unix > now && l.remaining_calls != Some(0))
            .cloned()
            .collect()
    }

    /// Authorize a tool call against the active lease table and decrement its call budget if allowed.
    pub fn authorize(&self, req: &AuthRequest) -> ScopeDecision {
        self.authorize_at(req, unix_now())
    }

    pub fn authorize_at(&self, req: &AuthRequest, now_unix: u64) -> ScopeDecision {
        if !self.is_master_enabled() {
            return ScopeDecision::Deny {
                reason: "AI agent access is disabled by master switch".into(),
            };
        }

        let mut leases = self.leases.write().expect("lock poisoned");
        let Some(lease) = leases.get_mut(&req.lease_id) else {
            return ScopeDecision::Deny {
                reason: format!("unknown or revoked lease '{}'", req.lease_id),
            };
        };

        if lease.expires_at_unix <= now_unix {
            return ScopeDecision::Deny {
                reason: format!("lease '{}' expired", req.lease_id),
            };
        }

        if let Some(0) = lease.remaining_calls {
            return ScopeDecision::Deny {
                reason: format!("lease '{}' exhausted its call budget", req.lease_id),
            };
        }

        if !lease.allowed_domains.contains(&req.domain) {
            return ScopeDecision::RequireConsent {
                reason: format!("domain {:?} is outside active lease", req.domain),
                requested_scope: format!("domain:{:?}", req.domain),
            };
        }

        if !peer_matches(&lease.allowed_peers, &req.peer) {
            return ScopeDecision::RequireConsent {
                reason: format!("peer '{}' is outside active lease", req.peer),
                requested_scope: format!("peer:{}", req.peer),
            };
        }

        if !tool_matches(&lease.allowed_tools, &req.tool_name) {
            return ScopeDecision::RequireConsent {
                reason: format!("tool '{}' is outside active lease", req.tool_name),
                requested_scope: format!("tool:{}", req.tool_name),
            };
        }

        for rid in &req.rids {
            if has_path_traversal(rid) {
                return ScopeDecision::Deny {
                    reason: format!("invalid RID '{}': path traversal rejected", rid),
                };
            }
            if !rid_matches(&lease.rid_prefixes, rid) {
                return ScopeDecision::RequireConsent {
                    reason: format!("RID '{}' is outside active lease scope", rid),
                    requested_scope: format!("rid:{}", rid),
                };
            }
        }

        if req.consent_tier == ConsentTier::RequireConfirm && !req.confirmed {
            return ScopeDecision::RequireConsent {
                reason: format!("'{}' requires explicit user confirmation", req.tool_name),
                requested_scope: format!("confirm:{}@{}", req.tool_name, req.peer),
            };
        }

        if let Some(ref mut remaining) = lease.remaining_calls {
            *remaining = remaining.saturating_sub(1);
        }

        ScopeDecision::Allow
    }
}

fn peer_matches(allowed: &[String], target: &str) -> bool {
    allowed.iter().any(|p| p == "*" || p == target)
}

fn tool_matches(allowed: &[String], tool: &str) -> bool {
    allowed.iter().any(|pattern| {
        if pattern == "*" || pattern == tool {
            true
        } else if let Some(prefix) = pattern.strip_suffix('*') {
            tool.starts_with(prefix)
        } else {
            false
        }
    })
}

fn has_path_traversal(rid: &str) -> bool {
    let lower = rid.to_ascii_lowercase();
    rid.contains('\\')
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || rid.split('/').any(|seg| seg == "..")
}

fn rid_matches(prefixes: &[String], rid: &str) -> bool {
    prefixes.iter().any(|prefix| {
        if prefix == "*" || rid == prefix {
            return true;
        }
        let normalized = prefix.trim_end_matches('/');
        rid.starts_with(normalized)
            && rid
                .as_bytes()
                .get(normalized.len())
                .is_some_and(|&b| b == b'/')
    })
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_lease() -> CapabilityLease {
        CapabilityLease {
            lease_id: "lease-1".into(),
            principal: "minos-agent".into(),
            allowed_domains: vec![ToolDomain::Craft, ToolDomain::Sys, ToolDomain::Comms],
            allowed_peers: vec!["local".into(), "phone".into()],
            allowed_tools: vec![
                "craft.photocraft.*".into(),
                "sys.media.ctl".into(),
                "comms.telephony.dial".into(),
            ],
            rid_prefixes: vec!["ux://me/home/brand".into()],
            expires_at_unix: 2000,
            remaining_calls: Some(2),
        }
    }

    #[test]
    fn allows_scoped_craft_call_and_decrements_budget() {
        let engine = PolicyEngine::new();
        engine.grant_lease(sample_lease());

        let req = AuthRequest {
            lease_id: "lease-1".into(),
            domain: ToolDomain::Craft,
            tool_name: "craft.photocraft.resize".into(),
            peer: "local".into(),
            rids: vec!["ux://me/home/brand/hero.png".into()],
            consent_tier: ConsentTier::Immediate,
            confirmed: false,
        };

        assert_eq!(engine.authorize_at(&req, 1000), ScopeDecision::Allow);
        assert_eq!(engine.authorize_at(&req, 1000), ScopeDecision::Allow);
        assert!(matches!(
            engine.authorize_at(&req, 1000),
            ScopeDecision::Deny { .. }
        ));
    }

    #[test]
    fn rejects_rid_prefix_confusion_and_traversal() {
        let engine = PolicyEngine::new();
        engine.grant_lease(sample_lease());

        // `brand-secret` must NOT match `ux://me/home/brand`
        let outside = AuthRequest {
            lease_id: "lease-1".into(),
            domain: ToolDomain::Craft,
            tool_name: "craft.photocraft.open".into(),
            peer: "local".into(),
            rids: vec!["ux://me/home/brand-secret/x.png".into()],
            consent_tier: ConsentTier::Immediate,
            confirmed: false,
        };
        assert!(matches!(
            engine.authorize_at(&outside, 1000),
            ScopeDecision::RequireConsent { .. }
        ));

        // Traversal (literal or percent-encoded) must be hard-denied
        for bad_rid in [
            "ux://me/home/brand/../private/key.pem",
            "ux://me/home/brand/%2e%2e/private/key.pem",
            "ux://me/home/brand/%2F..%2Fprivate/key.pem",
            "ux://me/home/brand\\..\\private",
        ] {
            let traversal = AuthRequest {
                rids: vec![bad_rid.into()],
                ..outside.clone()
            };
            assert!(
                matches!(engine.authorize_at(&traversal, 1000), ScopeDecision::Deny { .. }),
                "expected traversal denial for {bad_rid}"
            );
        }
    }

    #[test]
    fn outbound_comms_requires_confirm_then_allows() {
        let engine = PolicyEngine::new();
        engine.grant_lease(sample_lease());

        let mut req = AuthRequest {
            lease_id: "lease-1".into(),
            domain: ToolDomain::Comms,
            tool_name: "comms.telephony.dial".into(),
            peer: "phone".into(),
            rids: vec![],
            consent_tier: ConsentTier::RequireConfirm,
            confirmed: false,
        };

        assert!(matches!(
            engine.authorize_at(&req, 1000),
            ScopeDecision::RequireConsent { .. }
        ));

        req.confirmed = true;
        assert_eq!(engine.authorize_at(&req, 1000), ScopeDecision::Allow);
    }

    #[test]
    fn master_switch_and_panic_revoke_block_immediately() {
        let engine = PolicyEngine::new();
        engine.grant_lease(sample_lease());

        let req = AuthRequest {
            lease_id: "lease-1".into(),
            domain: ToolDomain::Sys,
            tool_name: "sys.media.ctl".into(),
            peer: "local".into(),
            rids: vec![],
            consent_tier: ConsentTier::Immediate,
            confirmed: false,
        };

        engine.set_master_enabled(false);
        assert!(matches!(
            engine.authorize_at(&req, 1000),
            ScopeDecision::Deny { .. }
        ));

        engine.set_master_enabled(true);
        assert_eq!(engine.revoke_all_leases(), 1);
        assert!(matches!(
            engine.authorize_at(&req, 1000),
            ScopeDecision::Deny { .. }
        ));
    }
}

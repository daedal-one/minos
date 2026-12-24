//! Pure post-quantum UXP device identity for MinOS onboarding (ADR-0011).
//!
//! Follows the UXP spec (`uxp-spec/spec/00-introduction.md`, `02-naming.md`,
//! `03-identity.md`, `adr/0011-post-quantum-cryptography.md`):
//!
//! * device & root keys: FIPS 204 **ML-DSA-65** (`PK_LEN = 1952`, `SIG_LEN = 3309`,
//!   32-byte deterministic seed)
//! * `key_hash(k) = BLAKE3(k)` (32 bytes); `KID(k) = trunc_16(key_hash(k))` (16 bytes)
//! * `DeviceID = "d-" ‖ b32(KID(device key))`, `FabricID = "f-" ‖ b32(KID(root key))`
//! * `pop = Sign(device key, "uxp-enrol" ‖ fabric-id ‖ pubkey)` for `op-device-add`
//! * joining uses an `uxp-enrol:` invitation (base64url, unpadded, CBOR `enrol-invite`)
//!   pinning the 32-byte `admin_key_hash = H(admin pubkey)` so QR codes stay compact.
//!
//! The 32-byte device seed is stored in `~/.config/minos/uxp-identity.json` with mode `0600`.
//! A standalone fabric's root key goes to a *separate* `uxp-fabric-root.json` (`0600`)
//! so the user can move it offline, as the spec requires.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use fips204::ml_dsa_65;
use fips204::traits::{KeyGen, SerDes, Signer, Verifier};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const PUBKEY_LEN: usize = ml_dsa_65::PK_LEN;
pub const SIGNATURE_LEN: usize = ml_dsa_65::SIG_LEN;
pub const SEED_LEN: usize = 32;

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid identity file: {0}")]
    Format(String),
    #[error("invalid enrolment invitation: {0}")]
    Invite(String),
    #[error("randomness unavailable: {0}")]
    Rng(String),
    #[error("device signing failed: {0}")]
    Sign(String),
}

pub type Kid = [u8; 16];
pub type KeyHash = [u8; 32];
pub type Seed = [u8; SEED_LEN];

pub fn key_hash(pubkey: &[u8; PUBKEY_LEN]) -> KeyHash {
    *blake3::hash(pubkey).as_bytes()
}

pub fn kid(pubkey: &[u8; PUBKEY_LEN]) -> Kid {
    let h = key_hash(pubkey);
    let mut out = [0u8; 16];
    out.copy_from_slice(&h[..16]);
    out
}

pub fn kid_from_key_hash(kh: &KeyHash) -> Kid {
    let mut out = [0u8; 16];
    out.copy_from_slice(&kh[..16]);
    out
}

/// RFC 4648 §6 base32, lowercase, no padding.
pub fn b32(data: &[u8]) -> String {
    const ALPHA: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::with_capacity(data.len().div_ceil(5) * 8);
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in data {
        buf = (buf << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHA[((buf >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHA[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn device_id(pubkey: &[u8; PUBKEY_LEN]) -> String {
    format!("d-{}", b32(&kid(pubkey)))
}

pub fn device_id_from_key_hash(kh: &KeyHash) -> String {
    format!("d-{}", b32(&kid_from_key_hash(kh)))
}

pub fn fabric_id_string(fabric_kid: &Kid) -> String {
    format!("f-{}", b32(fabric_kid))
}

/// Decode a 26-character lowercase/uppercase RFC 4648 base32 string into a 16-byte `Kid`.
pub fn decode_b32_16(s: &str) -> Option<Kid> {
    if s.len() != 26 {
        return None;
    }
    let mut out = [0u8; 16];
    let mut idx = 0usize;
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in s.bytes() {
        let val = match b {
            b'a'..=b'z' => u32::from(b - b'a'),
            b'A'..=b'Z' => u32::from(b - b'A'),
            b'2'..=b'7' => u32::from(b - b'2') + 26,
            _ => return None,
        };
        buf = (buf << 5) | val;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            if idx >= 16 {
                return None;
            }
            out[idx] = ((buf >> bits) & 0xff) as u8;
            idx += 1;
        }
    }
    if idx != 16 || bits != 2 || (buf & 0b11) != 0 {
        return None;
    }
    Some(out)
}

/// Decode a canonical `f-<26 base32 chars>` FabricID into its 16-byte `Kid`.
pub fn kid_from_fabric_id(fabric_id: &str) -> Option<Kid> {
    fabric_id
        .strip_prefix("f-")
        .or_else(|| fabric_id.strip_prefix("F-"))
        .and_then(decode_b32_16)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random_seed() -> Result<Seed, IdentityError> {
    let mut seed = [0u8; SEED_LEN];
    getrandom::fill(&mut seed).map_err(|e| IdentityError::Rng(e.to_string()))?;
    Ok(seed)
}

fn pubkey_from_seed(seed: &Seed) -> [u8; PUBKEY_LEN] {
    let (pk, _sk) = ml_dsa_65::KG::keygen_from_seed(seed);
    pk.into_bytes()
}

fn sign_with_seed(seed: &Seed, msg: &[u8]) -> Result<[u8; SIGNATURE_LEN], IdentityError> {
    let (_pk, sk) = ml_dsa_65::KG::keygen_from_seed(seed);
    let mut rnd = [0u8; 32];
    getrandom::fill(&mut rnd).map_err(|e| IdentityError::Rng(e.to_string()))?;
    sk.try_sign_with_seed(&rnd, msg, &[])
        .map_err(|e| IdentityError::Sign(e.to_string()))
}

fn enrol_pop(seed: &Seed, fabric_kid: &Kid) -> Result<[u8; SIGNATURE_LEN], IdentityError> {
    let pubkey = pubkey_from_seed(seed);
    let mut msg = Vec::with_capacity(9 + 16 + PUBKEY_LEN);
    msg.extend_from_slice(b"uxp-enrol");
    msg.extend_from_slice(fabric_kid);
    msg.extend_from_slice(&pubkey);
    sign_with_seed(seed, &msg)
}

fn write_private(path: &Path, data: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(data.as_bytes())?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, data)
    }
}

/// A UDP/QUIC endpoint from an invitation (`quic-ep` in `07-discovery.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuicEndpoint {
    pub alpn: Vec<String>,
    pub addr: String,
    pub port: u16,
    #[serde(default)]
    pub priority: u32,
}

/// Decoded `uxp-enrol:` invitation (ADR-0011: pins 32-byte `admin_key_hash = H(admin pubkey)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrolInvite {
    pub fabric_kid: Kid,
    pub admin_key_hash: KeyHash,
    pub endpoints: Vec<QuicEndpoint>,
    pub secret: [u8; 16],
    pub expires_at: u64,
}

impl EnrolInvite {
    pub fn parse(uri: &str) -> Result<Self, IdentityError> {
        use ciborium::Value;
        let bad = |m: &str| IdentityError::Invite(m.into());
        let body = uri
            .trim()
            .strip_prefix("uxp-enrol:")
            .ok_or_else(|| bad("must start with 'uxp-enrol:'"))?;
        let raw = B64
            .decode(body.trim_end_matches('='))
            .map_err(|e| IdentityError::Invite(format!("base64url: {e}")))?;
        let v: Value = ciborium::from_reader(raw.as_slice())
            .map_err(|e| IdentityError::Invite(format!("cbor: {e}")))?;
        let Value::Map(entries) = v else {
            return Err(bad("not a CBOR map"));
        };
        let get = |k: i64| {
            entries.iter().find_map(|(key, val)| match key {
                Value::Integer(i) if i128::from(*i) == i128::from(k) => Some(val),
                _ => None,
            })
        };
        let bytes = |k: i64, len: usize, what: &str| -> Result<Vec<u8>, IdentityError> {
            match get(k) {
                Some(Value::Bytes(b)) if b.len() == len => Ok(b.clone()),
                _ => Err(IdentityError::Invite(format!("missing/invalid {what}"))),
            }
        };
        let uint = |val: Option<&Value>| match val {
            Some(Value::Integer(i)) => u64::try_from(i128::from(*i)).ok(),
            _ => None,
        };

        if uint(get(1)) != Some(1) {
            return Err(bad("unsupported invitation version"));
        }
        let fabric_kid: Kid = bytes(2, 16, "fabric-id")?.try_into().expect("len checked");
        let admin_key_hash: KeyHash = bytes(3, 32, "admin key-hash")?.try_into().expect("len checked");
        let secret: [u8; 16] = bytes(5, 16, "one-time secret")?.try_into().expect("len checked");
        let expires_at = uint(get(6)).ok_or_else(|| bad("missing expiry"))?;

        let mut endpoints = Vec::new();
        if let Some(Value::Array(eps)) = get(4) {
            for ep in eps {
                let Value::Map(m) = ep else { continue };
                let field = |k: i64| {
                    m.iter().find_map(|(key, val)| match key {
                        Value::Integer(i) if i128::from(*i) == i128::from(k) => Some(val),
                        _ => None,
                    })
                };
                let alpn = match field(1) {
                    Some(Value::Array(a)) => a
                        .iter()
                        .filter_map(|x| x.as_text().map(str::to_string))
                        .collect(),
                    _ => vec![],
                };
                let addr = field(2).and_then(|x| x.as_text()).map(str::to_string);
                let port = uint(field(3)).and_then(|p| u16::try_from(p).ok());
                let priority = uint(field(4))
                    .and_then(|p| u32::try_from(p).ok())
                    .unwrap_or(0);
                if let (Some(addr), Some(port)) = (addr, port) {
                    endpoints.push(QuicEndpoint {
                        alpn,
                        addr,
                        port,
                        priority,
                    });
                }
            }
        }
        if endpoints.is_empty() {
            return Err(bad("invitation lists no reachable endpoint"));
        }
        Ok(Self {
            fabric_kid,
            admin_key_hash,
            endpoints,
            secret,
            expires_at,
        })
    }

    pub fn is_expired(&self, now: u64) -> bool {
        now >= self.expires_at
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum FabricMembership {
    /// This device created its own fabric and is its first admin device.
    Standalone {
        fabric_id: String,
        root_public_key: String,
    },
    /// Waiting for the UXP daemon to complete ENROL against the pinned admin device.
    PendingEnrol {
        fabric_id: String,
        /// 32-byte BLAKE3 `key-hash` pin of the admin's ML-DSA-65 public key (base64url).
        admin_key_hash: String,
        admin_device_id: String,
        endpoints: Vec<QuicEndpoint>,
        /// One-time invitation secret (base64url); single use, consumed by ENROL.
        invite_secret: String,
        invite_expires_at: u64,
    },
    /// Joined an existing fabric via the UXP daemon (`uxp-agent`).
    Enrolled {
        fabric_id: String,
        peer_name: String,
        peer_device_id: String,
    },
}

impl FabricMembership {
    pub fn fabric_id(&self) -> &str {
        match self {
            Self::Standalone { fabric_id, .. }
            | Self::PendingEnrol { fabric_id, .. }
            | Self::Enrolled { fabric_id, .. } => fabric_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingCandidate {
    pub device_id: String,
    pub device_name: String,
    #[serde(default)]
    pub fabric_id: String,
    pub role: String,
    pub medium: String,
    #[serde(default)]
    pub invite_uri: Option<String>,
    #[serde(default)]
    pub endpoints: Vec<QuicEndpoint>,
    #[serde(default)]
    pub last_seen: u64,
    #[serde(default)]
    pub expires_at: u64,
    #[serde(default)]
    pub peer_count: u32,
    #[serde(default)]
    pub can_invite: bool,
    #[serde(default)]
    pub online: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingEnrolItem {
    pub id: String,
    pub device_name: String,
    pub device_id: String,
    pub sas: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingQuickStartItem {
    pub session_id: String,
    pub joiner_device_id: String,
    pub joiner_device_name: String,
    pub sas: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BleNudgeItem {
    pub host_device_id: String,
    #[serde(default)]
    pub host_device_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PairingAgentSnapshot {
    pub device_id: String,
    pub device_name: String,
    pub fabric_id: String,
    pub can_invite: bool,
    pub peer_count: u32,
    pub peers: Vec<(String, String)>,
    pub pairing: Option<PairingStatus>,
    pub active_join: Option<JoinCode>,
    pub pending_enrols: Vec<PendingEnrolItem>,
    pub pending_quick_starts: Vec<PendingQuickStartItem>,
    pub ble_nudge: Option<BleNudgeItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingStatus {
    pub active: bool,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub expires_at: Option<u64>,
    #[serde(default)]
    pub candidates: Vec<PairingCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStatusSummary {
    #[serde(default)]
    pub device_name: String,
    pub device_id: String,
    pub fabric_id: String,
    #[serde(default)]
    pub algorithm: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UxpIdentity {
    pub version: u32,
    pub algorithm: String,
    pub device_name: String,
    pub device_id: String,
    /// Raw 1,952-byte ML-DSA-65 public key (base64url), empty when `agent_managed == true`.
    pub public_key: String,
    /// 32-byte ML-DSA-65 deterministic seed (base64url). Never leaves this device.
    secret_key: String,
    /// 3,309-byte ML-DSA-65 `pop` signature for `op-device-add` in this fabric (base64url).
    pub enrol_pop: String,
    pub role: String,
    pub fabric: FabricMembership,
    pub created_at: u64,
    #[serde(default)]
    pub agent_managed: bool,
}

impl UxpIdentity {
    pub fn default_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        PathBuf::from(home).join(".config/minos/uxp-identity.json")
    }

    pub fn root_key_path_for(identity_path: &Path) -> PathBuf {
        identity_path.with_file_name("uxp-fabric-root.json")
    }

    pub fn default_device_name() -> String {
        fs::read_to_string("/etc/hostname")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| std::env::var("HOSTNAME").ok())
            .unwrap_or_else(|| "minos".into())
    }

    /// Create a new ML-DSA-65 device key and a standalone fabric (genesis root key written separately).
    pub fn create_standalone(device_name: &str, identity_path: &Path) -> Result<Self, IdentityError> {
        let device_seed = random_seed()?;
        let root_seed = random_seed()?;
        let root_pub = pubkey_from_seed(&root_seed);
        let fabric_kid = kid(&root_pub);

        let root_file = serde_json::json!({
            "warning": "UXP fabric ROOT key (ML-DSA-65). Move this file offline (or into hardware) once enrolment is done.",
            "algorithm": "ml-dsa-65",
            "fabric_id": fabric_id_string(&fabric_kid),
            "public_key": B64.encode(root_pub),
            "secret_key": B64.encode(root_seed),
            "created_at": now_unix(),
        });
        write_private(
            &Self::root_key_path_for(identity_path),
            &serde_json::to_string_pretty(&root_file).map_err(|e| IdentityError::Format(e.to_string()))?,
        )?;

        Self::assemble(
            device_name,
            device_seed,
            &fabric_kid,
            FabricMembership::Standalone {
                fabric_id: fabric_id_string(&fabric_kid),
                root_public_key: B64.encode(root_pub),
            },
        )
    }

    /// Create a new ML-DSA-65 device key bound to an invitation; ENROL is completed by the UXP daemon.
    pub fn create_joining(device_name: &str, invite: &EnrolInvite) -> Result<Self, IdentityError> {
        if invite.is_expired(now_unix()) {
            return Err(IdentityError::Invite("invitation has expired; ask for a new one".into()));
        }
        let device_seed = random_seed()?;
        Self::assemble(
            device_name,
            device_seed,
            &invite.fabric_kid,
            FabricMembership::PendingEnrol {
                fabric_id: fabric_id_string(&invite.fabric_kid),
                admin_key_hash: B64.encode(invite.admin_key_hash),
                admin_device_id: device_id_from_key_hash(&invite.admin_key_hash),
                endpoints: invite.endpoints.clone(),
                invite_secret: B64.encode(invite.secret),
                invite_expires_at: invite.expires_at,
            },
        )
    }

    /// Record a completed fabric enrolment returned by the running `uxp-agent`.
    pub fn create_enrolled(
        device_name: &str,
        fabric_id: &str,
        peer_name: &str,
        peer_device_id: &str,
    ) -> Result<Self, IdentityError> {
        let device_seed = random_seed()?;
        let fabric_kid = kid_from_fabric_id(fabric_id).unwrap_or_else(|| {
            let mut k = [0u8; 16];
            k.copy_from_slice(&blake3::hash(fabric_id.as_bytes()).as_bytes()[..16]);
            k
        });
        Self::assemble(
            device_name,
            device_seed,
            &fabric_kid,
            FabricMembership::Enrolled {
                fabric_id: fabric_id.to_string(),
                peer_name: peer_name.to_string(),
                peer_device_id: peer_device_id.to_string(),
            },
        )
    }

    /// Record the running `uxp-agent`'s real identity without inventing a throwaway keypair.
    pub fn from_agent_summary(
        summary: &AgentStatusSummary,
        fabric: FabricMembership,
    ) -> Result<Self, IdentityError> {
        let dev_id = summary.device_id.trim();
        let fab_id = summary.fabric_id.trim();
        if dev_id.is_empty() || fab_id.is_empty() {
            return Err(IdentityError::Format(
                "uxp-agent status missing device_id or fabric_id".into(),
            ));
        }
        let dev_name = summary.device_name.trim();
        let device_name = if dev_name.is_empty() {
            Self::default_device_name()
        } else {
            dev_name.to_string()
        };
        let algorithm = if summary.algorithm.trim().is_empty() {
            "ml-dsa-65".to_string()
        } else {
            summary.algorithm.trim().to_string()
        };
        Ok(Self {
            version: 2,
            algorithm,
            device_name,
            device_id: dev_id.to_string(),
            public_key: String::new(),
            secret_key: String::new(),
            enrol_pop: String::new(),
            role: "full".into(),
            fabric,
            created_at: now_unix(),
            agent_managed: true,
        })
    }

    /// Record an enrolled fabric identity using the real `device_id` from `uxp-agent`.
    pub fn create_enrolled_with_device_id(
        device_name: &str,
        device_id: &str,
        fabric_id: &str,
        peer_name: &str,
        peer_device_id: &str,
    ) -> Result<Self, IdentityError> {
        let summary = AgentStatusSummary {
            device_name: device_name.to_string(),
            device_id: device_id.to_string(),
            fabric_id: fabric_id.to_string(),
            algorithm: "ml-dsa-65".into(),
        };
        Self::from_agent_summary(
            &summary,
            FabricMembership::Enrolled {
                fabric_id: fabric_id.to_string(),
                peer_name: peer_name.to_string(),
                peer_device_id: peer_device_id.to_string(),
            },
        )
    }

    fn assemble(
        device_name: &str,
        device_seed: Seed,
        fabric_kid: &Kid,
        fabric: FabricMembership,
    ) -> Result<Self, IdentityError> {
        let pubkey = pubkey_from_seed(&device_seed);
        let pop = enrol_pop(&device_seed, fabric_kid)?;
        Ok(Self {
            version: 2,
            algorithm: "ml-dsa-65".into(),
            device_name: device_name.trim().to_string(),
            device_id: device_id(&pubkey),
            public_key: B64.encode(pubkey),
            secret_key: B64.encode(device_seed),
            enrol_pop: B64.encode(pop),
            role: "full".into(),
            fabric,
            created_at: now_unix(),
            agent_managed: false,
        })
    }

    pub fn seed(&self) -> Result<Seed, IdentityError> {
        let seed: Seed = B64
            .decode(&self.secret_key)
            .map_err(|e| IdentityError::Format(e.to_string()))?
            .try_into()
            .map_err(|_| IdentityError::Format("secret seed must be 32 bytes".into()))?;
        Ok(seed)
    }

    pub fn public_key_bytes(&self) -> Result<[u8; PUBKEY_LEN], IdentityError> {
        Ok(pubkey_from_seed(&self.seed()?))
    }

    pub fn load_from(path: &Path) -> Result<Option<Self>, IdentityError> {
        if !path.exists() {
            return Ok(None);
        }
        let id: Self = serde_json::from_str(&fs::read_to_string(path)?)
            .map_err(|e| IdentityError::Format(e.to_string()))?;
        if id.algorithm != "ml-dsa-65" {
            return Err(IdentityError::Format(format!(
                "unsupported key algorithm '{}' (expected ml-dsa-65)",
                id.algorithm
            )));
        }
        if !id.agent_managed {
            // Self-check: the stored seed must match the advertised DeviceID.
            let pk = id.public_key_bytes()?;
            if device_id(&pk) != id.device_id {
                return Err(IdentityError::Format("device_id does not match key".into()));
            }
        } else if id.device_id.trim().is_empty() {
            return Err(IdentityError::Format(
                "agent-managed identity missing device_id".into(),
            ));
        }
        Ok(Some(id))
    }

    pub fn save_to(&self, path: &Path) -> Result<(), IdentityError> {
        let data = serde_json::to_string_pretty(self).map_err(|e| IdentityError::Format(e.to_string()))?;
        write_private(path, &data)?;
        Ok(())
    }

    /// Short, human-checkable form of the DeviceID for the UI.
    pub fn short_device_id(&self) -> String {
        self.device_id.chars().take(12).collect()
    }
}

/// Verify an ML-DSA-65 signature against a raw 1,952-byte public key.
pub fn verify_ml_dsa_65(pubkey: &[u8; PUBKEY_LEN], msg: &[u8], sig: &[u8; SIGNATURE_LEN]) -> bool {
    ml_dsa_65::PublicKey::try_from_bytes(*pubkey)
        .map(|vk| vk.verify(msg, sig, &[]))
        .unwrap_or(false)
}

/// Default path of the local `uxp-agent` Unix control socket on Linux/MinOS.
pub fn default_agent_socket() -> PathBuf {
    if let Ok(p) = std::env::var("UXP_AGENT_SOCKET") {
        return PathBuf::from(p);
    }
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        return PathBuf::from(dir).join("uxp-agent.sock");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".config/uxp/uxp-agent.sock")
}

const MAX_AGENT_RPC_LINE_BYTES: usize = 1024 * 1024;

#[cfg(unix)]
fn agent_socket_rpc(
    socket_path: &Path,
    req: &serde_json::Value,
    default_err: &str,
) -> Result<serde_json::Value, IdentityError> {
    agent_socket_rpc_with_timeout(socket_path, req, default_err, None)
}

#[cfg(unix)]
fn agent_socket_rpc_with_timeout(
    socket_path: &Path,
    req: &serde_json::Value,
    default_err: &str,
    timeout: Option<Duration>,
) -> Result<serde_json::Value, IdentityError> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(socket_path)?;
    if let Some(t) = timeout {
        stream.set_read_timeout(Some(t))?;
        stream.set_write_timeout(Some(t))?;
    }
    let mut line = serde_json::to_string(req).map_err(|e| IdentityError::Format(e.to_string()))?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    (&mut reader)
        .take((MAX_AGENT_RPC_LINE_BYTES + 1) as u64)
        .read_line(&mut reply)?;
    if reply.len() > MAX_AGENT_RPC_LINE_BYTES {
        return Err(IdentityError::Format(
            "uxp-agent response exceeded maximum line size".into(),
        ));
    }
    let val: serde_json::Value =
        serde_json::from_str(reply.trim()).map_err(|e| IdentityError::Format(e.to_string()))?;
    if val.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(val.get("result").cloned().unwrap_or(serde_json::Value::Null))
    } else {
        let msg = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or(default_err);
        Err(IdentityError::Invite(msg.to_string()))
    }
}

/// Forward a `uxp-enrol:` join request to the running local `uxp-agent` over its Unix socket.
#[cfg(unix)]
pub fn join_via_agent_socket(socket_path: &Path, uri: &str) -> Result<serde_json::Value, IdentityError> {
    agent_socket_rpc(
        socket_path,
        &serde_json::json!({ "cmd": "join", "uri": uri }),
        "uxp-agent join failed",
    )
}

/// Forward a Phase-2 `uxp-enrol:` join request immediately after a confirmed BLE Quick-Start
/// exchange so `uxp-agent` does not flash a second, different 6-digit code over `active_join`.
#[cfg(unix)]
pub fn join_via_agent_socket_preconfirmed(
    socket_path: &Path,
    uri: &str,
) -> Result<serde_json::Value, IdentityError> {
    agent_socket_rpc(
        socket_path,
        &serde_json::json!({ "cmd": "join", "uri": uri, "ble_preconfirmed": true }),
        "uxp-agent join failed",
    )
}

/// Query the local `uxp-agent` status over its Unix socket.
#[cfg(unix)]
pub fn query_agent_status(socket_path: &Path) -> Result<serde_json::Value, IdentityError> {
    agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({ "cmd": "status" }),
        "uxp-agent status failed",
        Some(Duration::from_secs(1)),
    )
}

/// Query a concise `AgentStatusSummary` from `uxp-agent` with a 1s read/write timeout.
#[cfg(unix)]
pub fn agent_status_via_socket(sock: &Path) -> Result<AgentStatusSummary, String> {
    let val = query_agent_status(sock).map_err(|e| e.to_string())?;
    let summary: AgentStatusSummary =
        serde_json::from_value(val).map_err(|e| format!("invalid uxp-agent status: {e}"))?;
    if summary.device_id.trim().is_empty() || summary.fabric_id.trim().is_empty() {
        return Err("uxp-agent status missing device_id or fabric_id".into());
    }
    Ok(summary)
}

#[cfg(not(unix))]
pub fn agent_status_via_socket(_sock: &Path) -> Result<AgentStatusSummary, String> {
    Err("uxp-agent Unix socket unavailable on this platform".into())
}

/// The confirmation code of a join in progress on the local `uxp-agent`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct JoinCode {
    pub sas: String,
    /// The user has to confirm on this device too that the codes match (Bluetooth quick start).
    #[serde(default)]
    pub needs_confirmation: bool,
}

/// Return the confirmation code of an in-progress join on the local `uxp-agent`, if any.
#[cfg(unix)]
pub fn active_join_code(socket_path: &Path) -> Option<JoinCode> {
    let val = query_agent_status(socket_path).ok()?;
    serde_json::from_value(val.get("active_join")?.clone()).ok()
}

/// Put the local `uxp-agent` into explicit Pairing Mode (`"invite"` or `"join"`).
#[cfg(unix)]
pub fn start_pairing_via_socket(
    socket_path: &Path,
    role: &str,
    ttl_secs: u64,
    device_name: Option<&str>,
) -> Result<PairingStatus, IdentityError> {
    let mut req = serde_json::json!({
        "cmd": "start_pairing",
        "role": role,
        "ttl_secs": ttl_secs,
    });
    if let Some(name) = device_name.map(str::trim).filter(|s| !s.is_empty()) {
        req["device_name"] = serde_json::Value::String(name.to_string());
    }
    let val = agent_socket_rpc(socket_path, &req, "could not start Pairing Mode")?;
    serde_json::from_value(val).map_err(|e| IdentityError::Format(e.to_string()))
}

/// Close Pairing Mode on the local `uxp-agent`.
#[cfg(unix)]
pub fn stop_pairing_via_socket(socket_path: &Path) -> Result<(), IdentityError> {
    let _ = agent_socket_rpc(
        socket_path,
        &serde_json::json!({ "cmd": "stop_pairing" }),
        "could not stop Pairing Mode",
    )?;
    Ok(())
}

/// Fetch the current `pairing` section from `uxp-agent` status, if available.
#[cfg(unix)]
pub fn pairing_status_via_socket(socket_path: &Path) -> Option<PairingStatus> {
    let val = query_agent_status(socket_path).ok()?;
    let pairing = val.get("pairing")?.clone();
    serde_json::from_value(pairing).ok()
}

/// Fetch a single atomic snapshot of `uxp-agent`'s pairing, peer, SAS, and BLE host/nudge state.
#[cfg(unix)]
pub fn pairing_snapshot_via_socket(socket_path: &Path) -> Option<PairingAgentSnapshot> {
    let val = query_agent_status(socket_path).ok()?;
    let peers_arr = val.get("peers").and_then(|v| v.as_array());
    let peers: Vec<(String, String)> = peers_arr
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let id = p.get("device_id")?.as_str()?.to_string();
            let alias = p
                .get("alias")
                .and_then(|a| a.as_str())
                .unwrap_or("fabric peer")
                .to_string();
            Some((id, alias))
        })
        .collect();
    let list = |key: &str| val.get(key).cloned().unwrap_or(serde_json::Value::Null);
    Some(PairingAgentSnapshot {
        device_id: val
            .get("device_id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        device_name: val
            .get("device_name")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        fabric_id: val
            .get("fabric_id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        can_invite: val
            .get("can_invite")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        peer_count: peers.len() as u32,
        peers,
        pairing: val
            .get("pairing")
            .and_then(|p| serde_json::from_value(p.clone()).ok()),
        active_join: val
            .get("active_join")
            .and_then(|a| serde_json::from_value(a.clone()).ok()),
        pending_enrols: serde_json::from_value(list("pending_enrols")).unwrap_or_default(),
        pending_quick_starts: serde_json::from_value(list("pending_quick_starts"))
            .unwrap_or_default(),
        ble_nudge: val
            .get("ble_nudge")
            .and_then(|n| serde_json::from_value(n.clone()).ok()),
    })
}

#[cfg(not(unix))]
pub fn pairing_snapshot_via_socket(_socket_path: &Path) -> Option<PairingAgentSnapshot> {
    None
}

#[cfg(unix)]
pub fn decide_enrol_via_socket(
    socket_path: &Path,
    id: &str,
    approve: bool,
) -> Result<(), IdentityError> {
    let (cmd, timeout) = if approve {
        // Match `uxp-keyd` 180s interactive PIN prompt window on `uxp-approve` (+10s slack).
        ("approve_enrol", Duration::from_secs(190))
    } else {
        ("reject_enrol", Duration::from_secs(15))
    };
    let _ = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({ "cmd": cmd, "id": id }),
        "decide_enrol failed",
        Some(timeout),
    )?;
    Ok(())
}

#[cfg(not(unix))]
pub fn decide_enrol_via_socket(
    _socket_path: &Path,
    _id: &str,
    _approve: bool,
) -> Result<(), IdentityError> {
    Err(IdentityError::Invite("Unix sockets required".into()))
}

#[cfg(unix)]
pub fn quick_start_host_write_via_socket(
    socket_path: &Path,
    peer: &str,
    chunk_b64: &str,
) -> Result<(), IdentityError> {
    let _ = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({
            "cmd": "quick_start_host_write",
            "peer": peer,
            "chunk_b64": chunk_b64,
        }),
        "quick_start_host_write failed",
        Some(Duration::from_secs(4)),
    )?;
    Ok(())
}

#[cfg(unix)]
pub fn quick_start_host_read_via_socket(
    socket_path: &Path,
    session_tag: u8,
    stage: u8,
    chunk_idx: u8,
) -> Option<Vec<u8>> {
    let val = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({
            "cmd": "quick_start_host_read",
            "session_tag": session_tag,
            "stage": stage,
            "chunk_idx": chunk_idx,
        }),
        "quick_start_host_read failed",
        Some(Duration::from_secs(3)),
    )
    .ok()?;
    let b64 = val.get("chunk_b64")?.as_str()?;
    B64.decode(b64.trim()).ok()
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
pub fn quick_start_host_decide_via_socket(
    socket_path: &Path,
    session_id: &str,
    approved: bool,
    wifi_ssid: Option<String>,
    wifi_password: Option<String>,
    owner_user: Option<String>,
    owner_full_name: Option<String>,
) -> Result<(), IdentityError> {
    let _ = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({
            "cmd": "quick_start_host_decide",
            "session_id": session_id,
            "approved": approved,
            "wifi_ssid": wifi_ssid,
            "wifi_password": wifi_password,
            "owner_user": owner_user,
            "owner_full_name": owner_full_name,
        }),
        "quick_start_host_decide failed",
        Some(Duration::from_secs(10)),
    )?;
    Ok(())
}

#[cfg(not(unix))]
#[allow(clippy::too_many_arguments)]
pub fn quick_start_host_decide_via_socket(
    _socket_path: &Path,
    _session_id: &str,
    _approved: bool,
    _wifi_ssid: Option<String>,
    _wifi_password: Option<String>,
    _owner_user: Option<String>,
    _owner_full_name: Option<String>,
) -> Result<(), IdentityError> {
    Err(IdentityError::Invite("Unix sockets required".into()))
}

#[cfg(unix)]
pub fn clear_ble_nudge_via_socket(socket_path: &Path, host_device_id: &str) {
    let _ = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({
            "cmd": "clear_ble_nudge",
            "host_device_id": host_device_id,
        }),
        "clear_ble_nudge failed",
        Some(Duration::from_secs(2)),
    );
}

#[cfg(not(unix))]
pub fn clear_ble_nudge_via_socket(_socket_path: &Path, _host_device_id: &str) {}

/// Connect to a discovered Pairing Mode peer by its `device_id`.
#[cfg(unix)]
pub fn pair_peer_via_socket(
    socket_path: &Path,
    device_id: &str,
) -> Result<serde_json::Value, IdentityError> {
    agent_socket_rpc(
        socket_path,
        &serde_json::json!({ "cmd": "pair_peer", "device_id": device_id }),
        "uxp-agent pairing failed",
    )
}

/// Register an externally discovered Pairing Mode candidate (e.g. via BlueZ BLE GATT) in `uxp-agent`.
#[cfg(unix)]
pub fn submit_pairing_candidate_via_socket(
    socket_path: &Path,
    candidate: &PairingCandidate,
) -> Result<(), IdentityError> {
    let _ = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({
            "cmd": "submit_pairing_candidate",
            "candidate": {
                "device_id": candidate.device_id,
                "device_name": candidate.device_name,
                "fabric_id": candidate.fabric_id,
                "role": candidate.role,
                "medium": candidate.medium,
                "invite_uri": candidate.invite_uri,
                "endpoints": [],
                "last_seen": 0,
                "expires_at": candidate.expires_at,
                "peer_count": candidate.peer_count,
                "can_invite": candidate.can_invite,
                "online": candidate.online,
            }
        }),
        "submit_pairing_candidate failed",
        Some(Duration::from_secs(2)),
    )?;
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub struct QuickStartBeginReply {
    pub session_id: String,
    pub session_tag: u8,
    pub joiner_device_id: String,
    pub hello_chunks_b64: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct QuickStartBootstrapReply {
    pub status: String,
    #[serde(default)]
    pub approved: bool,
    #[serde(default)]
    pub wifi_ssid: Option<String>,
    #[serde(default)]
    pub wifi_password: Option<String>,
    #[serde(default)]
    pub invite_uri: Option<String>,
    #[serde(default)]
    pub owner_user: Option<String>,
    #[serde(default)]
    pub owner_full_name: Option<String>,
}

#[cfg(unix)]
pub fn quick_start_begin_via_socket(
    socket_path: &Path,
    host_device_id: &str,
    device_name: Option<&str>,
) -> Result<QuickStartBeginReply, IdentityError> {
    let val = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({
            "cmd": "quick_start_begin",
            "host_device_id": host_device_id,
            "device_name": device_name,
        }),
        "quick_start_begin failed",
        Some(Duration::from_secs(5)),
    )?;
    serde_json::from_value(val).map_err(|e| IdentityError::Format(e.to_string()))
}

/// Pass the host's reply to `uxp-agent` and return the chunks of this device's nonce.
#[cfg(unix)]
pub fn quick_start_accept_reply_via_socket(
    socket_path: &Path,
    session_id: &str,
    chunks_b64: &[String],
) -> Result<Vec<String>, IdentityError> {
    let mut val = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({
            "cmd": "quick_start_accept_reply",
            "session_id": session_id,
            "chunks_b64": chunks_b64,
        }),
        "quick_start_accept_reply failed",
        Some(Duration::from_secs(5)),
    )?;
    serde_json::from_value(val["nonce_chunks_b64"].take())
        .map_err(|e| IdentityError::Format(e.to_string()))
}

/// Pass the host's nonce to `uxp-agent`, which then has the code to show ([`active_join_code`]).
#[cfg(unix)]
pub fn quick_start_accept_host_nonce_via_socket(
    socket_path: &Path,
    session_id: &str,
    chunks_b64: &[String],
) -> Result<(), IdentityError> {
    agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({
            "cmd": "quick_start_accept_host_nonce",
            "session_id": session_id,
            "chunks_b64": chunks_b64,
        }),
        "quick_start_accept_host_nonce failed",
        Some(Duration::from_secs(5)),
    )
    .map(|_| ())
}

/// Tell `uxp-agent` that the user confirmed that the other device shows the code `sas`.
#[cfg(unix)]
pub fn quick_start_confirm_via_socket(socket_path: &Path, sas: &str) -> Result<(), IdentityError> {
    agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({ "cmd": "quick_start_confirm", "sas": sas }),
        "quick_start_confirm failed",
        Some(Duration::from_secs(5)),
    )
    .map(|_| ())
}

#[cfg(unix)]
pub fn quick_start_open_bootstrap_via_socket(
    socket_path: &Path,
    session_id: &str,
    chunks_b64: &[String],
) -> Result<QuickStartBootstrapReply, IdentityError> {
    let val = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({
            "cmd": "quick_start_open_bootstrap",
            "session_id": session_id,
            "chunks_b64": chunks_b64,
        }),
        "quick_start_open_bootstrap failed",
        Some(Duration::from_secs(5)),
    )?;
    serde_json::from_value(val).map_err(|e| IdentityError::Format(e.to_string()))
}

#[cfg(unix)]
pub fn quick_start_cancel_via_socket(socket_path: &Path) {
    let _ = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({ "cmd": "quick_start_cancel" }),
        "quick_start_cancel failed",
        Some(Duration::from_secs(1)),
    );
}

/// Non-secret user account & MinOS preference metadata mirrored across a personal UXP fabric.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirroredFabricProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub real_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_peer: Option<String>,
    /// True when `username` came directly from `home/.minos/profile.json` or a peer's `sys/info`
    /// rather than being inferred heuristically from a device hostname.
    #[serde(default)]
    pub authoritative_user: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_intent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_comms: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_offload: Option<bool>,
}

const RESERVED_PROFILE_USERNAMES: &[&str] = &[
    "root",
    "nobody",
    "daemon",
    "bin",
    "sys",
    "sync",
    "minos-setup",
    "cosmic-greeter",
    "greetd",
    "messagebus",
    "systemd-network",
    "systemd-resolve",
    "systemd-timesync",
];

pub fn sanitize_mirrored_username(raw: &str) -> Option<String> {
    let lowered: String = raw
        .trim()
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_' || *c == '-')
        .take(31)
        .collect();
    let first = lowered.chars().next()?;
    if !(first.is_ascii_lowercase() || first == '_') {
        return None;
    }
    if RESERVED_PROFILE_USERNAMES.contains(&lowered.as_str()) {
        return None;
    }
    Some(lowered)
}

pub fn sanitize_mirrored_real_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    if RESERVED_PROFILE_USERNAMES.contains(&lower.as_str()) {
        return None;
    }
    Some(cleaned)
}

/// Conservative fallback when pairing with an older `uxp-agent` peer that doesn't yet expose
/// `"user"` / `"full_name"` in `sys/info` (e.g. `"Carlo's MacBook Pro"` or `"carlo-mac"`).
pub fn infer_profile_from_peer_alias(alias: &str) -> (Option<String>, Option<String>) {
    const GENERIC_DEVICE_WORDS: &[&str] = &[
        "mac",
        "macbook",
        "mbp",
        "mba",
        "imac",
        "studio",
        "mini",
        "minos",
        "linux",
        "nixos",
        "uxp",
        "desktop",
        "laptop",
        "workstation",
        "server",
        "node",
        "host",
        "pc",
        "vm",
        "qemu",
    ];

    let trimmed = alias.trim();
    if trimmed.is_empty() {
        return (None, None);
    }

    // Case 1: Possessive friendly name ("Carlo's MacBook Pro" / "Carlo’s iMac").
    for sep in ["'s ", "’s "] {
        if let Some((owner, _rest)) = trimmed.split_once(sep) {
            let real = sanitize_mirrored_real_name(owner);
            let first_word = owner.split_whitespace().next().unwrap_or(owner);
            let user = sanitize_mirrored_username(first_word)
                .filter(|u| !GENERIC_DEVICE_WORDS.contains(&u.as_str()));
            if user.is_some() {
                return (user, real);
            }
        }
    }

    // Case 2: Hyphenated hostname ("carlo-macbook", "carlo-desktop").
    if let Some((prefix, suffix)) = trimmed.split_once('-') {
        let suffix_first = suffix
            .split('-')
            .next()
            .unwrap_or(suffix)
            .to_ascii_lowercase();
        if GENERIC_DEVICE_WORDS.contains(&suffix_first.as_str())
            && let Some(user) = sanitize_mirrored_username(prefix)
            && !GENERIC_DEVICE_WORDS.contains(&user.as_str())
        {
            let mut chars = user.chars();
            let title = match chars.next() {
                Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
                None => user.clone(),
            };
            return (Some(user), Some(title));
        }
    }

    (None, None)
}

fn decode_ctl_text_field(val: &serde_json::Value) -> Option<String> {
    if let Some(txt) = val.get("text").and_then(|t| t.as_str()) {
        return Some(txt.to_string());
    }
    let b64 = val.get("data_b64").and_then(|d| d.as_str())?;
    let bytes = B64.decode(b64).ok()?;
    String::from_utf8(bytes).ok()
}

/// Query a newly paired `uxp-agent` for user/account metadata from `home/.minos/profile.json`
/// and connected peers' `sys/info`.
#[cfg(unix)]
pub fn mirror_profile_via_socket(
    socket_path: &Path,
    fallback_peer_name: Option<&str>,
) -> MirroredFabricProfile {
    let mut profile = MirroredFabricProfile {
        source_peer: fallback_peer_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        ..Default::default()
    };

    // 1. Check replicated `home/.minos/profile.json` (contains username, real_name & MinOS prefs).
    if let Ok(home_res) = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({ "cmd": "home_read", "path": ".minos/profile.json" }),
        "home_read failed",
        Some(Duration::from_millis(1200)),
    ) && let Some(txt) = decode_ctl_text_field(&home_res)
        && let Ok(parsed) = serde_json::from_str::<MirroredFabricProfile>(&txt)
    {
        profile.username = parsed.username.as_deref().and_then(sanitize_mirrored_username);
        profile.real_name = parsed
            .real_name
            .as_deref()
            .and_then(sanitize_mirrored_real_name);
        if profile.username.is_some() {
            profile.authoritative_user = true;
        }
        profile.ai_enabled = parsed.ai_enabled;
        profile.ai_provider = parsed.ai_provider;
        profile.ai_model = parsed.ai_model;
        profile.auto_intent = parsed.auto_intent;
        profile.confirm_comms = parsed.confirm_comms;
        profile.voice_offload = parsed.voice_offload;
    }

    // 2. Query connected peers' `sys/info` directly over QUIC for immediate owner user + full_name.
    let mut peer_aliases: Vec<String> = Vec::new();
    if let Ok(status) = query_agent_status(socket_path)
        && let Some(peers) = status.get("peers").and_then(|p| p.as_array())
    {
        for p in peers {
            let peer_id = p.get("device_id").and_then(|v| v.as_str()).unwrap_or("");
            let alias = p.get("alias").and_then(|v| v.as_str()).unwrap_or("");
            if !alias.is_empty() {
                if profile.source_peer.is_none() {
                    profile.source_peer = Some(alias.to_string());
                }
                peer_aliases.push(alias.to_string());
            }
            if (profile.username.is_none() || profile.real_name.is_none()) && !peer_id.is_empty() {
                if let Ok(read_res) = agent_socket_rpc_with_timeout(
                    socket_path,
                    &serde_json::json!({
                        "cmd": "read",
                        "peer": peer_id,
                        "path": "sys/info"
                    }),
                    "peer sys/info read failed",
                    Some(Duration::from_millis(2500)),
                ) && let Some(txt) = decode_ctl_text_field(&read_res)
                    && let Ok(info) = serde_json::from_str::<serde_json::Value>(&txt)
                {
                    if profile.username.is_none()
                        && let Some(u) = info
                            .get("user")
                            .and_then(|v| v.as_str())
                            .and_then(sanitize_mirrored_username)
                    {
                        profile.username = Some(u);
                        profile.authoritative_user = true;
                        if !alias.is_empty() {
                            profile.source_peer = Some(alias.to_string());
                        }
                    }
                    if profile.real_name.is_none()
                        && let Some(full) = info
                            .get("full_name")
                            .and_then(|v| v.as_str())
                            .and_then(sanitize_mirrored_real_name)
                    {
                        profile.real_name = Some(full);
                    }
                }
            }
        }
    }

    // 3. If username was found without a separate full_name, derive a tidy capitalized display name.
    if profile.real_name.is_none()
        && let Some(ref u) = profile.username
    {
        let mut chars = u.chars();
        if let Some(first) = chars.next() {
            profile.real_name = Some(format!("{}{}", first.to_ascii_uppercase(), chars.as_str()));
        }
    }

    // 4. Fallback: infer suggested editable defaults from peer alias if peer ran an older uxp-agent.
    if profile.username.is_none() {
        if let Some(ref peer_name) = profile.source_peer {
            peer_aliases.push(peer_name.clone());
        }
        for alias in &peer_aliases {
            let (u, r) = infer_profile_from_peer_alias(alias);
            if u.is_some() {
                profile.username = u;
                if profile.real_name.is_none() {
                    profile.real_name = r;
                }
                break;
            }
        }
    }

    profile
}

#[cfg(not(unix))]
pub fn mirror_profile_via_socket(
    _socket_path: &Path,
    fallback_peer_name: Option<&str>,
) -> MirroredFabricProfile {
    MirroredFabricProfile {
        source_peer: fallback_peer_name.map(str::to_string),
        ..Default::default()
    }
}

/// Publish non-secret MinOS account & preference metadata to `uxp://<fabric>/home/.minos/profile.json`
/// so future devices added to the same fabric can mirror them during first-boot onboarding.
#[cfg(unix)]
pub fn publish_profile_via_socket(
    socket_path: &Path,
    profile: &MirroredFabricProfile,
) -> Result<(), IdentityError> {
    let payload =
        serde_json::to_vec_pretty(profile).map_err(|e| IdentityError::Format(e.to_string()))?;
    let _ = agent_socket_rpc_with_timeout(
        socket_path,
        &serde_json::json!({
            "cmd": "home_write",
            "path": ".minos/profile.json",
            "data_b64": B64.encode(payload),
        }),
        "home_write .minos/profile.json failed",
        Some(Duration::from_secs(2)),
    )?;
    Ok(())
}

#[cfg(not(unix))]
pub fn publish_profile_via_socket(
    _socket_path: &Path,
    _profile: &MirroredFabricProfile,
) -> Result<(), IdentityError> {
    Ok(())
}

/// Read the active user's `(username, real_name)` from POSIX `getpwuid_r` (skipping system accounts).
#[cfg(unix)]
pub fn detect_local_user_profile() -> (Option<String>, Option<String>) {
    use std::ffi::CStr;

    let uid = unsafe { libc::geteuid() };
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let mut buf = vec![0u8; 4096];
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            &mut pwd,
            buf.as_mut_ptr().cast::<libc::c_char>(),
            buf.len(),
            &mut result,
        )
    };
    if rc == 0 && !result.is_null() {
        let user = if pwd.pw_name.is_null() {
            None
        } else {
            unsafe { CStr::from_ptr(pwd.pw_name) }
                .to_str()
                .ok()
                .and_then(sanitize_mirrored_username)
        };
        if user.is_none() {
            return (None, None);
        }
        let full = if pwd.pw_gecos.is_null() {
            None
        } else {
            unsafe { CStr::from_ptr(pwd.pw_gecos) }
                .to_str()
                .ok()
                .and_then(|g| g.split(',').next())
                .and_then(sanitize_mirrored_real_name)
        };
        return (user, full);
    }
    (None, None)
}

#[cfg(not(unix))]
pub fn detect_local_user_profile() -> (Option<String>, Option<String>) {
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b32_matches_rfc4648_vectors() {
        assert_eq!(b32(b""), "");
        assert_eq!(b32(b"f"), "my");
        assert_eq!(b32(b"fo"), "mzxq");
        assert_eq!(b32(b"foobar"), "mzxw6ytboi");
    }

    #[test]
    fn device_id_is_26_char_kid() {
        let pk = pubkey_from_seed(&[7u8; 32]);
        let id = device_id(&pk);
        assert!(id.starts_with("d-"));
        assert_eq!(id.len(), 2 + 26);
        assert_eq!(id, device_id_from_key_hash(&key_hash(&pk)));
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("minos-uxp-id-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn standalone_roundtrip_is_private_and_verifiable() {
        let dir = tmpdir("standalone");
        let path = dir.join("uxp-identity.json");
        let id = UxpIdentity::create_standalone("minos-desktop", &path).unwrap();
        assert_eq!(id.algorithm, "ml-dsa-65");
        id.save_to(&path).unwrap();
        let loaded = UxpIdentity::load_from(&path).unwrap().unwrap();
        assert_eq!(loaded, id);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for p in [path.clone(), UxpIdentity::root_key_path_for(&path)] {
                assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
            }
        }

        // pop verifies under the ML-DSA-65 device key.
        let FabricMembership::Standalone { root_public_key, .. } = &id.fabric else {
            panic!("expected standalone");
        };
        let root: [u8; PUBKEY_LEN] = B64.decode(root_public_key).unwrap().try_into().unwrap();
        let pk = id.public_key_bytes().unwrap();
        let mut msg = b"uxp-enrol".to_vec();
        msg.extend_from_slice(&kid(&root));
        msg.extend_from_slice(&pk);
        let sig: [u8; SIGNATURE_LEN] = B64.decode(&id.enrol_pop).unwrap().try_into().unwrap();
        assert!(verify_ml_dsa_65(&pk, &msg, &sig));
        let _ = fs::remove_dir_all(dir);
    }

    fn make_invite(exp: u64) -> String {
        make_invite_with_priority(exp, None)
    }

    fn make_invite_with_priority(exp: u64, priority: Option<u32>) -> String {
        use ciborium::Value;
        let admin_pk = pubkey_from_seed(&[3u8; 32]);
        let admin_kh = key_hash(&admin_pk);
        let mut ep_fields = vec![
            (Value::Integer(1.into()), Value::Array(vec![Value::Text("uxp/1".into())])),
            (Value::Integer(2.into()), Value::Text("10.0.2.2".into())),
            (Value::Integer(3.into()), Value::Integer(7443.into())),
        ];
        if let Some(p) = priority {
            ep_fields.push((Value::Integer(4.into()), Value::Integer(p.into())));
        }
        let ep = Value::Map(ep_fields);
        let invite = Value::Map(vec![
            (Value::Integer(1.into()), Value::Integer(1.into())),
            (Value::Integer(2.into()), Value::Bytes(vec![9u8; 16])),
            (Value::Integer(3.into()), Value::Bytes(admin_kh.to_vec())),
            (Value::Integer(4.into()), Value::Array(vec![ep])),
            (Value::Integer(5.into()), Value::Bytes(vec![1u8; 16])),
            (Value::Integer(6.into()), Value::Integer(exp.into())),
        ]);
        let mut buf = Vec::new();
        ciborium::into_writer(&invite, &mut buf).unwrap();
        format!("uxp-enrol:{}", B64.encode(buf))
    }

    #[test]
    fn parses_spec_invite_and_creates_pending_identity() {
        let inv = EnrolInvite::parse(&make_invite(now_unix() + 600)).unwrap();
        assert_eq!(inv.endpoints[0].addr, "10.0.2.2");
        assert_eq!(inv.endpoints[0].port, 7443);
        assert_eq!(inv.endpoints[0].priority, 0);
        let id = UxpIdentity::create_joining("vm", &inv).unwrap();
        assert_eq!(id.fabric.fabric_id(), fabric_id_string(&[9u8; 16]));
        assert!(matches!(id.fabric, FabricMembership::PendingEnrol { .. }));
    }

    #[test]
    fn kid_from_fabric_id_roundtrips_and_endpoint_priority_roundtrips() {
        let kid_bytes: Kid = [0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 1, 2, 3, 4, 5, 6, 7, 8];
        let fid = fabric_id_string(&kid_bytes);
        assert_eq!(kid_from_fabric_id(&fid), Some(kid_bytes));
        assert_eq!(kid_from_fabric_id(&fid.to_ascii_uppercase()), Some(kid_bytes));
        assert_eq!(kid_from_fabric_id("f-demo1234"), None);
        assert_eq!(kid_from_fabric_id("d-aaaaaaaaaaaaaaaaaaaaaaaaaa"), None);

        let inv = EnrolInvite::parse(&make_invite_with_priority(now_unix() + 600, Some(42))).unwrap();
        assert_eq!(inv.endpoints[0].priority, 42);
    }

    #[test]
    fn agent_managed_identity_roundtrips_without_throwaway_keypair() {
        let dir = tmpdir("agent-managed");
        let path = dir.join("uxp-identity.json");
        let kid_bytes: Kid = [7u8; 16];
        let fid = fabric_id_string(&kid_bytes);
        let id = UxpIdentity::create_enrolled_with_device_id(
            "minos-laptop",
            "d-aaaaaaaaaaaaaaaaaaaaaaaaaa",
            &fid,
            "macbook",
            "d-bbbbbbbbbbbbbbbbbbbbbbbbbb",
        )
        .unwrap();
        assert!(id.agent_managed);
        assert_eq!(id.device_id, "d-aaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert!(id.public_key.is_empty());
        id.save_to(&path).unwrap();
        let loaded = UxpIdentity::load_from(&path).unwrap().unwrap();
        assert_eq!(loaded, id);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn agent_status_summary_deserializes_and_creates_identity() {
        let fab = fabric_id_string(&[5u8; 16]);
        let json = serde_json::json!({
            "device_name": "minos-node",
            "device_id": "d-cccccccccccccccccccccccccc",
            "fabric_id": fab,
            "algorithm": "ml-dsa-65"
        });
        let summary: AgentStatusSummary = serde_json::from_value(json).unwrap();
        assert_eq!(summary.device_name, "minos-node");
        assert_eq!(summary.device_id, "d-cccccccccccccccccccccccccc");
        assert_eq!(summary.fabric_id, fab);

        let id = UxpIdentity::from_agent_summary(
            &summary,
            FabricMembership::Standalone {
                fabric_id: summary.fabric_id.clone(),
                root_public_key: String::new(),
            },
        )
        .unwrap();
        assert!(id.agent_managed);
        assert_eq!(id.device_id, summary.device_id);
        assert_eq!(id.fabric.fabric_id(), summary.fabric_id);
    }

    #[cfg(unix)]
    #[test]
    fn agent_socket_status_summary_roundtrip() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let dir = tmpdir("status-summary");
        let sock = dir.join("uxp-agent.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let fab = fabric_id_string(&[5u8; 16]);
        let fab_srv = fab.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
            assert_eq!(req.get("cmd").and_then(|v| v.as_str()), Some("status"));
            let resp = serde_json::json!({
                "ok": true,
                "result": {
                    "device_name": "minos-node",
                    "device_id": "d-cccccccccccccccccccccccccc",
                    "fabric_id": fab_srv,
                    "algorithm": "ml-dsa-65"
                }
            });
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            stream.write_all(out.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        let summary = agent_status_via_socket(&sock).unwrap();
        assert_eq!(summary.device_name, "minos-node");
        assert_eq!(summary.device_id, "d-cccccccccccccccccccccccccc");
        assert_eq!(summary.fabric_id, fab);

        server.join().unwrap();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_expired_and_malformed_invites() {
        let inv = EnrolInvite::parse(&make_invite(1)).unwrap();
        assert!(UxpIdentity::create_joining("vm", &inv).is_err());
        assert!(EnrolInvite::parse("uxp-enrol:!!!").is_err());
        assert!(EnrolInvite::parse("https://example.org").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn agent_socket_status_and_join_roundtrip() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let dir = tmpdir("sock");
        let sock = dir.join("uxp-agent.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                let resp = match req.get("cmd").and_then(|v| v.as_str()) {
                    Some("status") => serde_json::json!({
                        "ok": true,
                        "result": { "active_join": { "sas": "482910", "needs_confirmation": true } }
                    }),
                    Some("join") => serde_json::json!({
                        "ok": true,
                        "result": { "joined_peer": "macbook" }
                    }),
                    _ => serde_json::json!({ "ok": false, "error": "unexpected cmd" }),
                };
                let mut out = serde_json::to_string(&resp).unwrap();
                out.push('\n');
                stream.write_all(out.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
        });

        assert_eq!(
            active_join_code(&sock),
            Some(JoinCode {
                sas: "482910".into(),
                needs_confirmation: true,
            })
        );
        let joined = join_via_agent_socket(&sock, "uxp-enrol:test").unwrap();
        assert_eq!(
            joined.get("joined_peer").and_then(|v| v.as_str()),
            Some("macbook")
        );

        server.join().unwrap();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn enrolled_identity_roundtrip_loads_cleanly() {
        let dir = tmpdir("enrolled");
        let path = dir.join("uxp-identity.json");
        let id = UxpIdentity::create_enrolled("minos-vm", "f-demo1234", "macbook", "d-mac1234")
            .unwrap();
        id.save_to(&path).unwrap();
        let loaded = UxpIdentity::load_from(&path).unwrap().unwrap();
        assert_eq!(loaded, id);
        assert_eq!(loaded.fabric.fabric_id(), "f-demo1234");
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn agent_socket_pairing_flow_roundtrip() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let dir = tmpdir("pairing-sock");
        let sock = dir.join("uxp-agent.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                let cand = serde_json::json!({
                    "device_id": "d-macbook123",
                    "device_name": "macbook",
                    "fabric_id": "f-fab123",
                    "role": "invite",
                    "medium": "lan",
                    "last_seen": 100,
                    "expires_at": 200
                });
                let resp = match req.get("cmd").and_then(|v| v.as_str()) {
                    Some("start_pairing") => serde_json::json!({
                        "ok": true,
                        "result": {
                            "active": true,
                            "role": "join",
                            "expires_at": 200,
                            "candidates": []
                        }
                    }),
                    Some("status") => serde_json::json!({
                        "ok": true,
                        "result": {
                            "pairing": {
                                "active": true,
                                "role": "join",
                                "expires_at": 200,
                                "candidates": [cand]
                            }
                        }
                    }),
                    Some("pair_peer") => serde_json::json!({
                        "ok": true,
                        "result": {
                            "joined_peer": "macbook",
                            "device_id": "d-macbook123",
                            "fabric_id": "f-fab123"
                        }
                    }),
                    Some("stop_pairing") => serde_json::json!({
                        "ok": true,
                        "result": { "active": false, "candidates": [] }
                    }),
                    _ => serde_json::json!({ "ok": false, "error": "unexpected cmd" }),
                };
                let mut out = serde_json::to_string(&resp).unwrap();
                out.push('\n');
                stream.write_all(out.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
        });

        let st = start_pairing_via_socket(&sock, "join", 120, Some("minos-vm")).unwrap();
        assert!(st.active);
        let polled = pairing_status_via_socket(&sock).unwrap();
        assert_eq!(polled.candidates.len(), 1);
        assert_eq!(polled.candidates[0].device_name, "macbook");
        let joined = pair_peer_via_socket(&sock, "d-macbook123").unwrap();
        assert_eq!(
            joined.get("joined_peer").and_then(|v| v.as_str()),
            Some("macbook")
        );
        stop_pairing_via_socket(&sock).unwrap();

        server.join().unwrap();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn infers_and_sanitizes_mirrored_profiles() {
        assert_eq!(sanitize_mirrored_username("carlo"), Some("carlo".into()));
        assert_eq!(sanitize_mirrored_username("root"), None);
        assert_eq!(sanitize_mirrored_username("minos-setup"), None);
        assert_eq!(
            infer_profile_from_peer_alias("Carlo's MacBook Pro"),
            (Some("carlo".into()), Some("Carlo".into()))
        );
        assert_eq!(
            infer_profile_from_peer_alias("carlo-mac"),
            (Some("carlo".into()), Some("Carlo".into()))
        );
        assert_eq!(infer_profile_from_peer_alias("minos-desktop"), (None, None));
    }

    #[cfg(unix)]
    #[test]
    fn mirrors_and_publishes_fabric_profile_over_agent_socket() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let dir = tmpdir("mirror-profile");
        let sock = dir.join("uxp-agent.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            for incoming in listener.incoming().take(3) {
                let mut stream = incoming.unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                let resp = match req.get("cmd").and_then(|v| v.as_str()) {
                    Some("home_read") => serde_json::json!({
                        "ok": false,
                        "error": "not found"
                    }),
                    Some("status") => serde_json::json!({
                        "ok": true,
                        "result": {
                            "device_id": "d-newlaptop",
                            "fabric_id": "f-fab123",
                            "peers": [
                                { "device_id": "d-mac123", "alias": "macbook-pro" }
                            ]
                        }
                    }),
                    Some("read") => serde_json::json!({
                        "ok": true,
                        "result": {
                            "text": "{\"alias\":\"macbook-pro\",\"user\":\"carlo\",\"full_name\":\"Carlo\"}"
                        }
                    }),
                    _ => serde_json::json!({ "ok": false, "error": "unexpected" }),
                };
                let mut out = serde_json::to_string(&resp).unwrap();
                out.push('\n');
                stream.write_all(out.as_bytes()).unwrap();
            }
        });

        let mirrored = mirror_profile_via_socket(&sock, Some("macbook-pro"));
        assert_eq!(mirrored.username.as_deref(), Some("carlo"));
        assert_eq!(mirrored.real_name.as_deref(), Some("Carlo"));
        assert_eq!(mirrored.source_peer.as_deref(), Some("macbook-pro"));
        assert!(mirrored.authoritative_user);

        server.join().unwrap();
        let _ = fs::remove_dir_all(dir);
    }
}

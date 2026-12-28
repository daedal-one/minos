//! Publisher-signed OS release verification and durable monotonic rollback watermarks.

use crate::cmdline::BootCmdline;
use crate::{BootError, atomic_write_private_json, encode_hex, hex32_serde};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD as B64_STD, URL_SAFE_NO_PAD as B64_URL};
use fips204::ml_dsa_65;
use fips204::traits::{KeyGen, SerDes, Signer, Verifier};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const PUBKEY_LEN: usize = ml_dsa_65::PK_LEN;
pub const SIGNATURE_LEN: usize = ml_dsa_65::SIG_LEN;
pub const SEED_LEN: usize = 32;

const RELEASE_DOMAIN: &[u8] = b"minos-os-release-v1\0";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseStatement {
    pub generation: u64,
    #[serde(with = "hex32_serde")]
    pub root_cid: [u8; 32],
    #[serde(with = "hex32_serde")]
    pub uki_hash: [u8; 32],
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::opt_hex32_serde"
    )]
    pub rescue_uki_hash: Option<[u8; 32]>,
    pub timestamp: u64,
}

impl ReleaseStatement {
    /// Canonical domain-separated bytes signed by the offline publisher key.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(RELEASE_DOMAIN.len() + 8 + 32 + 32 + 8 + 33);
        buf.extend_from_slice(RELEASE_DOMAIN);
        buf.extend_from_slice(&self.generation.to_be_bytes());
        buf.extend_from_slice(&self.root_cid);
        buf.extend_from_slice(&self.uki_hash);
        buf.extend_from_slice(&self.timestamp.to_be_bytes());
        if let Some(rescue_hash) = &self.rescue_uki_hash {
            buf.push(1);
            buf.extend_from_slice(rescue_hash);
        }
        buf
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRelease {
    pub statement: ReleaseStatement,
    /// Base64url (unpadded) publisher signature over `statement.signing_bytes()`.
    pub signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer_id: Option<String>,
}

impl SignedRelease {
    /// Verify the publisher signature against at least one trusted public key.
    pub fn verify_against_keys(&self, trusted_keys: &[[u8; PUBKEY_LEN]]) -> Result<(), BootError> {
        if trusted_keys.is_empty() {
            return Err(BootError::InvalidSignature);
        }
        let sig_raw = B64_URL
            .decode(self.signature.trim().trim_end_matches('='))
            .map_err(|e| BootError::ReleaseFormat(format!("invalid signature encoding: {e}")))?;
        let sig: [u8; SIGNATURE_LEN] = sig_raw
            .try_into()
            .map_err(|_| BootError::ReleaseFormat("unexpected signature length".into()))?;
        let msg = self.statement.signing_bytes();

        for pk_bytes in trusted_keys {
            if let Ok(vk) = ml_dsa_65::PublicKey::try_from_bytes(*pk_bytes)
                && vk.verify(&msg, &sig, &[])
            {
                return Ok(());
            }
        }
        Err(BootError::InvalidSignature)
    }

    pub fn load_from_file(path: &Path) -> Result<Self, BootError> {
        let data = fs::read(path).map_err(|e| BootError::io(path, e))?;
        serde_json::from_slice(&data)
            .map_err(|e| BootError::ReleaseFormat(format!("invalid release JSON: {e}")))
    }
}

/// Derive the 1,952-byte publisher public key from a 32-byte deterministic seed.
pub fn public_key_from_seed(seed: &[u8; SEED_LEN]) -> [u8; PUBKEY_LEN] {
    let (pk, _sk) = ml_dsa_65::KG::keygen_from_seed(seed);
    pk.into_bytes()
}

/// Sign a `ReleaseStatement` using a deterministic 32-byte publisher seed.
pub fn sign_release(
    statement: ReleaseStatement,
    seed: &[u8; SEED_LEN],
) -> Result<SignedRelease, BootError> {
    let (pk, sk) = ml_dsa_65::KG::keygen_from_seed(seed);
    let mut rnd = [0u8; 32];
    getrandom::fill(&mut rnd)
        .map_err(|e| BootError::ReleaseFormat(format!("randomness unavailable: {e}")))?;
    let msg = statement.signing_bytes();
    let sig = sk
        .try_sign_with_seed(&rnd, &msg, &[])
        .map_err(|e| BootError::ReleaseFormat(format!("signing failed: {e}")))?;
    let pk_digest = blake3::hash(&pk.into_bytes());
    Ok(SignedRelease {
        statement,
        signature: B64_URL.encode(sig),
        signer_id: Some(encode_hex(&pk_digest.as_bytes()[..8])),
    })
}

/// Parse a trusted publisher public key from raw bytes or UTF-8 base64url/base64/hex text.
pub fn parse_public_key_bytes(raw: &[u8]) -> Result<[u8; PUBKEY_LEN], BootError> {
    if raw.len() == PUBKEY_LEN {
        let mut out = [0u8; PUBKEY_LEN];
        out.copy_from_slice(raw);
        ml_dsa_65::PublicKey::try_from_bytes(out)
            .map_err(|e| BootError::InvalidPublicKey(format!("{e:?}")))?;
        return Ok(out);
    }

    let text = std::str::from_utf8(raw)
        .map_err(|_| BootError::InvalidPublicKey("unexpected public key size".into()))?
        .trim();

    if let Ok(decoded) = B64_URL.decode(text.trim_end_matches('='))
        && decoded.len() == PUBKEY_LEN
    {
        return parse_public_key_bytes(&decoded);
    }
    if let Ok(decoded) = B64_STD.decode(text)
        && decoded.len() == PUBKEY_LEN
    {
        return parse_public_key_bytes(&decoded);
    }
    if text.len() == PUBKEY_LEN * 2
        && let Ok(decoded) = decode_hex_var(text)
    {
        return parse_public_key_bytes(&decoded);
    }

    Err(BootError::InvalidPublicKey(
        "could not decode publisher public key".into(),
    ))
}

fn decode_hex_var(s: &str) -> Result<Vec<u8>, ()> {
    if !s.len().is_multiple_of(2) {
        return Err(());
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = match pair[0] {
            b'0'..=b'9' => pair[0] - b'0',
            b'a'..=b'f' => pair[0] - b'a' + 10,
            b'A'..=b'F' => pair[0] - b'A' + 10,
            _ => return Err(()),
        };
        let lo = match pair[1] {
            b'0'..=b'9' => pair[1] - b'0',
            b'a'..=b'f' => pair[1] - b'a' + 10,
            b'A'..=b'F' => pair[1] - b'A' + 10,
            _ => return Err(()),
        };
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

pub fn load_public_keys(paths: &[PathBuf]) -> Result<Vec<[u8; PUBKEY_LEN]>, BootError> {
    let mut keys = Vec::with_capacity(paths.len());
    for path in paths {
        let raw = fs::read(path).map_err(|e| BootError::io(path, e))?;
        keys.push(parse_public_key_bytes(&raw)?);
    }
    Ok(keys)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedGeneration {
    pub generation: u64,
    #[serde(with = "hex32_serde")]
    pub root_cid: [u8; 32],
    #[serde(with = "hex32_serde")]
    pub uki_hash: [u8; 32],
    /// This generation has booted healthy at least once. The latest one to do so is
    /// [`RollbackWatermark::blessed_generation`].
    pub blessed: bool,
    pub admitted_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackWatermark {
    pub version: u32,
    pub watermark: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blessed_generation: Option<u64>,
    #[serde(default)]
    pub pinned: Vec<PinnedGeneration>,
}

impl Default for RollbackWatermark {
    fn default() -> Self {
        Self {
            version: 1,
            watermark: 0,
            blessed_generation: None,
            pinned: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootAuthorization {
    PinnedLocal {
        generation: u64,
        blessed: bool,
        offline_fallback: bool,
    },
    NewlyAdmitted {
        generation: u64,
    },
}

impl RollbackWatermark {
    pub fn path_for_state(state_dir: &Path) -> PathBuf {
        state_dir.join("cache/uxp/db/watermark.json")
    }

    pub fn load_or_init(state_dir: &Path) -> Result<Self, BootError> {
        let path = Self::path_for_state(state_dir);
        if !path.exists() {
            return Ok(Self::default());
        }
        let data = fs::read(&path).map_err(|e| BootError::io(&path, e))?;
        serde_json::from_slice(&data)
            .map_err(|e| BootError::ReleaseFormat(format!("invalid watermark file: {e}")))
    }

    pub fn save(&self, state_dir: &Path) -> Result<(), BootError> {
        let path = Self::path_for_state(state_dir);
        atomic_write_private_json(&path, self)
    }

    pub fn find_pinned(&self, generation: u64) -> Option<&PinnedGeneration> {
        self.pinned.iter().find(|p| p.generation == generation)
    }

    pub fn is_locally_pinned(&self, generation: u64, root_cid: &[u8; 32]) -> bool {
        self.pinned
            .iter()
            .any(|p| p.generation == generation && &p.root_cid == root_cid)
    }

    /// Verify and admit a newly staged remote release, enforcing monotonic `generation > watermark`.
    pub fn admit_remote_release(
        &mut self,
        release: &SignedRelease,
        trusted_keys: &[[u8; PUBKEY_LEN]],
        now: u64,
    ) -> Result<(), BootError> {
        release.verify_against_keys(trusted_keys)?;
        let stmt = &release.statement;
        if stmt.generation == 0 || stmt.generation <= self.watermark {
            return Err(BootError::RollbackRejected {
                generation: stmt.generation,
                watermark: self.watermark,
            });
        }
        self.watermark = stmt.generation;
        if let Some(existing) = self
            .pinned
            .iter_mut()
            .find(|p| p.generation == stmt.generation)
        {
            existing.root_cid = stmt.root_cid;
            existing.uki_hash = stmt.uki_hash;
            existing.admitted_at = now;
        } else {
            self.pinned.push(PinnedGeneration {
                generation: stmt.generation,
                root_cid: stmt.root_cid,
                uki_hash: stmt.uki_hash,
                blessed: false,
                admitted_at: now,
            });
            self.pinned.sort_by_key(|p| p.generation);
        }
        Ok(())
    }

    /// Authorize the booted UKI generation in initrd.
    ///
    /// Critical invariant (`system-architecture.md` §5):
    /// If the booted UKI pins an *already-admitted, locally pinned* generation `N`
    /// (for example after `systemd-boot` falls back from failed `N+1+3.efi` to blessed `N.efi`),
    /// `uxp-boot` resumes `N` offline without rejecting it against `N+1`'s watermark, while
    /// strictly blocking newly staged / unpinned releases whose sequence `<= watermark`.
    pub fn authorize_boot(
        &mut self,
        cmdline: &BootCmdline,
        remote_release: Option<&SignedRelease>,
        trusted_keys: &[[u8; PUBKEY_LEN]],
        now: u64,
    ) -> Result<BootAuthorization, BootError> {
        if let Some(pinned) = self.find_pinned(cmdline.generation) {
            if pinned.root_cid != cmdline.root_cid {
                return Err(BootError::Cmdline(format!(
                    "generation {} root CID does not match pinned local record",
                    cmdline.generation
                )));
            }
            return Ok(BootAuthorization::PinnedLocal {
                generation: cmdline.generation,
                blessed: pinned.blessed,
                offline_fallback: cmdline.offline_fallback,
            });
        }

        if cmdline.offline_fallback {
            return Err(BootError::UnpinnedFallback {
                generation: cmdline.generation,
            });
        }

        let release = remote_release.ok_or(BootError::UnpinnedFallback {
            generation: cmdline.generation,
        })?;
        if release.statement.generation != cmdline.generation
            || release.statement.root_cid != cmdline.root_cid
        {
            return Err(BootError::ReleaseFormat(
                "release statement does not match booted generation and root CID".into(),
            ));
        }

        self.admit_remote_release(release, trusted_keys, now)?;
        Ok(BootAuthorization::NewlyAdmitted {
            generation: cmdline.generation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn test_seed(tag: u8) -> [u8; 32] {
        [tag; 32]
    }

    fn test_digest(tag: u8) -> [u8; 32] {
        *blake3::hash(&[tag; 16]).as_bytes()
    }

    #[test]
    fn verifies_signed_release_and_rejects_tampering() {
        let seed = test_seed(0x11);
        let pk = public_key_from_seed(&seed);
        let stmt = ReleaseStatement {
            generation: 42,
            root_cid: test_digest(1),
            uki_hash: test_digest(2),
            rescue_uki_hash: None,
            timestamp: 1_700_000_042,
        };
        let mut signed = sign_release(stmt, &seed).unwrap();
        assert!(signed.verify_against_keys(&[pk]).is_ok());

        // Tamper generation -> fails verification
        signed.statement.generation = 41;
        assert!(matches!(
            signed.verify_against_keys(&[pk]),
            Err(BootError::InvalidSignature)
        ));

        // Untrusted key -> fails verification
        let other_pk = public_key_from_seed(&test_seed(0x22));
        signed.statement.generation = 42;
        assert!(matches!(
            signed.verify_against_keys(&[other_pk]),
            Err(BootError::InvalidSignature)
        ));
    }

    #[test]
    fn watermark_blocks_downgrades_and_persists_atomically() {
        let tmp = TempDir::new().unwrap();
        let seed = test_seed(0x33);
        let pk = public_key_from_seed(&seed);

        let mut wm = RollbackWatermark::load_or_init(tmp.path()).unwrap();
        let rel42 = sign_release(
            ReleaseStatement {
                generation: 42,
                root_cid: test_digest(42),
                uki_hash: test_digest(142),
                rescue_uki_hash: None,
                timestamp: 1000,
            },
            &seed,
        )
        .unwrap();
        wm.admit_remote_release(&rel42, &[pk], 1000).unwrap();
        wm.save(tmp.path()).unwrap();

        let mut reloaded = RollbackWatermark::load_or_init(tmp.path()).unwrap();
        assert_eq!(reloaded.watermark, 42);
        assert!(reloaded.is_locally_pinned(42, &test_digest(42)));

        // Replaying 42 or downgrading to 41 as a remote release must fail
        let replay42 = sign_release(rel42.statement.clone(), &seed).unwrap();
        assert!(matches!(
            reloaded.admit_remote_release(&replay42, &[pk], 1001),
            Err(BootError::RollbackRejected {
                generation: 42,
                watermark: 42
            })
        ));
        let downgrade41 = sign_release(
            ReleaseStatement {
                generation: 41,
                root_cid: test_digest(41),
                uki_hash: test_digest(141),
                rescue_uki_hash: None,
                timestamp: 1002,
            },
            &seed,
        )
        .unwrap();
        assert!(matches!(
            reloaded.admit_remote_release(&downgrade41, &[pk], 1002),
            Err(BootError::RollbackRejected {
                generation: 41,
                watermark: 42
            })
        ));
    }

    #[test]
    fn allows_offline_fallback_boot_of_pinned_generation_n_even_when_watermark_is_n_plus_1() {
        let tmp = TempDir::new().unwrap();
        let seed = test_seed(0x44);
        let pk = public_key_from_seed(&seed);

        let mut wm = RollbackWatermark::default();
        let cid_42 = test_digest(42);
        let cid_43 = test_digest(43);

        let rel42 = sign_release(
            ReleaseStatement {
                generation: 42,
                root_cid: cid_42,
                uki_hash: test_digest(142),
                rescue_uki_hash: None,
                timestamp: 1000,
            },
            &seed,
        )
        .unwrap();
        wm.admit_remote_release(&rel42, &[pk], 1000).unwrap();
        wm.blessed_generation = Some(42);
        wm.pinned[0].blessed = true;

        // Stage generation 43 -> advances watermark to 43 while keeping 42 pinned
        let rel43 = sign_release(
            ReleaseStatement {
                generation: 43,
                root_cid: cid_43,
                uki_hash: test_digest(143),
                rescue_uki_hash: None,
                timestamp: 2000,
            },
            &seed,
        )
        .unwrap();
        wm.admit_remote_release(&rel43, &[pk], 2000).unwrap();
        wm.save(tmp.path()).unwrap();
        assert_eq!(wm.watermark, 43);

        // Simulate systemd-boot falling back from failed 43+3.efi to blessed 42.efi offline
        let mut reloaded = RollbackWatermark::load_or_init(tmp.path()).unwrap();
        let fallback_cmdline = BootCmdline {
            generation: 42,
            root_cid: cid_42,
            state_dir: tmp.path().to_path_buf(),
            offline_fallback: true,
        };
        let auth = reloaded
            .authorize_boot(&fallback_cmdline, None, &[], 3000)
            .expect("pinned blessed generation N must resume offline despite watermark N+1");
        assert_eq!(
            auth,
            BootAuthorization::PinnedLocal {
                generation: 42,
                blessed: true,
                offline_fallback: true,
            }
        );

        // Meanwhile, booting an unpinned older generation 41 (or tampered CID) must still fail
        let bad_cid_cmdline = BootCmdline {
            generation: 42,
            root_cid: test_digest(99),
            state_dir: tmp.path().to_path_buf(),
            offline_fallback: true,
        };
        assert!(reloaded.authorize_boot(&bad_cid_cmdline, None, &[], 3000).is_err());

        let unpinned_41 = BootCmdline {
            generation: 41,
            root_cid: test_digest(41),
            state_dir: tmp.path().to_path_buf(),
            offline_fallback: false,
        };
        let rel41 = sign_release(
            ReleaseStatement {
                generation: 41,
                root_cid: test_digest(41),
                uki_hash: test_digest(141),
                rescue_uki_hash: None,
                timestamp: 3000,
            },
            &seed,
        )
        .unwrap();
        assert!(matches!(
            reloaded.authorize_boot(&unpinned_41, Some(&rel41), &[pk], 3000),
            Err(BootError::RollbackRejected {
                generation: 41,
                watermark: 43
            })
        ));
    }

    #[test]
    fn parses_public_key_formats() {
        let pk = public_key_from_seed(&test_seed(0x55));
        assert_eq!(parse_public_key_bytes(&pk).unwrap(), pk);
        let b64 = B64_URL.encode(pk);
        assert_eq!(parse_public_key_bytes(b64.as_bytes()).unwrap(), pk);
        let hex_str = encode_hex(&pk);
        assert_eq!(parse_public_key_bytes(hex_str.as_bytes()).unwrap(), pk);
    }
}

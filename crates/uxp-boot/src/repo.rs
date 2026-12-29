//! Hybrid HTTPS + UXP Fabric Peer OS Update Repository, Publisher, Delta Client, and Blob GC.
//!
//! Repository layout (static, zero-server-state — works identically on Cloudflare R2 / S3 / Nginx,
//! local disk, or exported by a UXP fabric peer at `/uxp/dev/<peer>/fs/os`):
//!
//! ```text
//! <repo>/
//! ├── channels/<arch>/<channel>.json     # ChannelHead (embeds ML-DSA-65 SignedRelease)
//! ├── channels/<arch>/<channel>.<key>.json # Newest release signed with that key
//! ├── releases/gen-<N>.json              # SignedRelease
//! ├── manifests/<root_cid>.json          # GenerationManifest (blob list for delta hydration & GC)
//! ├── images/<root_cid>.erofs            # Deterministic composefs EROFS metadata image
//! ├── ukis/minos-gen<N>.efi              # Unified Kernel Image (PE-signed when Secure Boot enabled)
//! ├── patches/00..ff/<cid>[.<base>].zst  # Compressed patches that rebuild blobs and UKIs (`patch`)
//! └── blobs/00..ff/<blake3_cid>          # Content-addressed deduplicated store file blobs
//! ```

use crate::cas_fuse::{
    FetchProgressFn, fetch_upstream_object_with_progress, probe_upstream_object,
};
use crate::erofs::{
    ErofsOptions, ManifestBlob, build_erofs_from_store_paths, extract_cas_redirect_cids,
    validate_erofs_superblock,
};
use crate::initrd::CasStore;
use crate::patch::{PatchEntry, best_patch, publish_patches};
use crate::release::{
    PUBKEY_LEN, ReleaseStatement, RollbackWatermark, SEED_LEN, SignedRelease, public_key_from_seed,
    sign_release,
};
use crate::stage::{StageUpdateOptions, StageUpdateResult, stage_update};
use crate::{
    BootError, atomic_write_bytes, atomic_write_json, atomic_write_private_bytes, decode_hex_32,
    encode_hex, ensure_state_layout, hex32_serde,
};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use zeroize::Zeroize;

const MAX_DECOMPRESSED_METADATA_BYTES: u64 = 512 * 1024 * 1024;

pub(crate) fn gzip_compress_bytes(raw: &[u8]) -> Result<Vec<u8>, BootError> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw)
        .map_err(|e| BootError::ReleaseFormat(format!("gzip compress failed: {e}")))?;
    enc.finish()
        .map_err(|e| BootError::ReleaseFormat(format!("gzip finalize failed: {e}")))
}

fn gzip_decompress_bounded(gz: &[u8], max_bytes: u64) -> Result<Vec<u8>, BootError> {
    let decoder = GzDecoder::new(gz);
    let mut out = Vec::new();
    decoder
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| BootError::ReleaseFormat(format!("invalid gzip metadata stream: {e}")))?;
    if out.len() as u64 > max_bytes {
        return Err(BootError::ReleaseFormat(format!(
            "decompressed metadata exceeded {max_bytes} byte cap"
        )));
    }
    Ok(out)
}

pub const DEFAULT_CHANNEL: &str = "stable";

/// Determine the canonical Nix system architecture identifier for the running binary.
pub fn current_arch() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "x86_64-linux"
    } else if cfg!(target_arch = "aarch64") {
        "aarch64-linux"
    } else {
        "unknown-linux"
    }
}

/// Content-addressed blob inventory for one published OS generation (`manifests/<root_cid>.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenerationManifest {
    pub generation: u64,
    pub arch: String,
    #[serde(with = "hex32_serde")]
    pub root_cid: [u8; 32],
    #[serde(with = "hex32_serde")]
    pub uki_hash: [u8; 32],
    pub erofs_size: u64,
    pub uki_size: u64,
    pub total_logical_bytes: u64,
    pub total_inodes: u64,
    pub blobs: Vec<ManifestBlob>,
    /// Smaller downloads for some blobs and boot images; absent from older releases.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<PatchEntry>,
}

/// Channel pointer (`channels/<arch>/<channel>.json`) carrying the ML-DSA-65 `SignedRelease`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHead {
    pub channel: String,
    pub arch: String,
    pub latest_generation: u64,
    pub release: SignedRelease,
}

/// Machine-readable status snapshot exposed to `cosmic-applet-uxp` and `uxp-mcp-bridge`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStatusSnapshot {
    pub current_generation: Option<u64>,
    pub staged_generation: Option<u64>,
    pub available_generation: Option<u64>,
    pub channel: String,
    pub arch: String,
    pub active_source: Option<String>,
    pub last_checked_unix: u64,
    pub delta_blobs_fetched: usize,
    pub reused_blobs: usize,
    pub delta_bytes_fetched: u64,
}

pub struct PublishOptions {
    pub repo_dir: PathBuf,
    pub store_root: PathBuf,
    pub store_paths: Vec<PathBuf>,
    pub uki_path: PathBuf,
    pub rescue_uki_path: Option<PathBuf>,
    pub generation: u64,
    pub channel: String,
    pub arch: String,
    pub publisher_seed: [u8; SEED_LEN],
    pub timestamp: u64,
}

#[derive(Debug, Clone)]
pub struct PublishResult {
    pub generation: u64,
    pub root_cid_hex: String,
    pub uki_hash_hex: String,
    pub blob_count: usize,
    pub erofs_size: u64,
    pub uki_size: u64,
    pub channel_path: PathBuf,
    pub release_path: PathBuf,
}

/// Generate a fresh 32-byte `ML-DSA-65` publisher seed and its 1,952-byte public key files.
pub fn generate_publisher_keypair(out_dir: &Path) -> Result<(PathBuf, PathBuf), BootError> {
    fs::create_dir_all(out_dir).map_err(|e| BootError::io(out_dir, e))?;
    let mut seed = [0u8; SEED_LEN];
    getrandom::fill(&mut seed)
        .map_err(|e| BootError::ReleaseFormat(format!("randomness unavailable: {e}")))?;
    let pubkey = public_key_from_seed(&seed);

    let seed_path = out_dir.join("publisher.seed");
    let pub_path = out_dir.join("publisher.pub");

    let mut seed_text = format!("{}\n", encode_hex(&seed));
    let write_res = atomic_write_private_bytes(&seed_path, seed_text.as_bytes());
    seed.zeroize();
    seed_text.zeroize();
    write_res?;
    atomic_write_bytes(&pub_path, format!("{}\n", encode_hex(&pubkey)).as_bytes())?;
    Ok((seed_path, pub_path))
}

/// Parse a 32-byte publisher seed from raw 32 bytes or 64-char hex text.
pub fn load_publisher_seed(path: &Path) -> Result<[u8; SEED_LEN], BootError> {
    let raw = fs::read(path).map_err(|e| BootError::io(path, e))?;
    if raw.len() == SEED_LEN {
        let mut seed = [0u8; SEED_LEN];
        seed.copy_from_slice(&raw);
        return Ok(seed);
    }
    let text = std::str::from_utf8(&raw)
        .map_err(|_| BootError::InvalidPublicKey("publisher seed must be 32 raw bytes or 64-hex".into()))?
        .trim();
    decode_hex_32(text)
}

/// Publish a complete NixOS store closure + UKI into a static content-addressed repository,
/// signing the release with `ML-DSA-65` and atomically updating `channels/<arch>/<channel>.json`.
pub fn publish_release(opts: &PublishOptions) -> Result<PublishResult, BootError> {
    let cas = CasStore::new(opts.repo_dir.join("blobs"));
    let built = build_erofs_from_store_paths(
        &opts.store_root,
        &opts.store_paths,
        &cas,
        &ErofsOptions::default(),
    )?;

    let uki_bytes = fs::read(&opts.uki_path).map_err(|e| BootError::io(&opts.uki_path, e))?;
    let uki_hash = *blake3::hash(&uki_bytes).as_bytes();
    let root_cid_hex = encode_hex(&built.root_cid);
    let uki_hash_hex = encode_hex(&uki_hash);

    // 1. Write content-addressed EROFS metadata image (+ `.erofs.gz` ~15x compressed companion for fast OTA pulls)
    let erofs_rel = format!("images/{root_cid_hex}.erofs");
    atomic_write_bytes(&opts.repo_dir.join(&erofs_rel), &built.erofs_bytes)?;
    let erofs_gz = gzip_compress_bytes(&built.erofs_bytes)?;
    atomic_write_bytes(
        &opts.repo_dir.join(format!("{erofs_rel}.gz")),
        &erofs_gz,
    )?;

    // 2. Write UKI (and optional rescue UKI, pinning its BLAKE3 digest in ReleaseStatement)
    let uki_rel = format!("ukis/minos-gen{}.efi", opts.generation);
    atomic_write_bytes(&opts.repo_dir.join(&uki_rel), &uki_bytes)?;
    let rescue_bytes = match &opts.rescue_uki_path {
        Some(path) => Some(fs::read(path).map_err(|e| BootError::io(path, e))?),
        None => None,
    };
    if let Some(bytes) = &rescue_bytes {
        atomic_write_bytes(&opts.repo_dir.join("ukis/minos-rescue.efi"), bytes)?;
    }
    let rescue_uki_hash = rescue_bytes
        .as_ref()
        .map(|bytes| *blake3::hash(bytes).as_bytes());

    // 3. Write patches and GenerationManifest (+ `.json.gz` compressed companion for fast OTA pulls)
    let mut manifest = GenerationManifest {
        generation: opts.generation,
        arch: opts.arch.clone(),
        root_cid: built.root_cid,
        uki_hash,
        erofs_size: built.erofs_bytes.len() as u64,
        uki_size: uki_bytes.len() as u64,
        total_logical_bytes: built.total_logical_bytes,
        total_inodes: built.total_inodes,
        blobs: built.blobs.clone(),
        patches: Vec::new(),
    };
    let images: Vec<&[u8]> = std::iter::once(&uki_bytes)
        .chain(&rescue_bytes)
        .map(Vec::as_slice)
        .collect();
    manifest.patches = publish_patches(&opts.repo_dir, &cas, &manifest, &images)?;
    let manifest_path = opts
        .repo_dir
        .join(format!("manifests/{root_cid_hex}.json"));
    atomic_write_json(&manifest_path, &manifest)?;
    let manifest_raw = fs::read(&manifest_path).map_err(|e| BootError::io(&manifest_path, e))?;
    let manifest_gz = gzip_compress_bytes(&manifest_raw)?;
    atomic_write_bytes(
        &opts
            .repo_dir
            .join(format!("manifests/{root_cid_hex}.json.gz")),
        &manifest_gz,
    )?;

    // 4. Sign and write ReleaseStatement
    let signed = sign_release(
        ReleaseStatement {
            generation: opts.generation,
            root_cid: built.root_cid,
            uki_hash,
            rescue_uki_hash,
            timestamp: opts.timestamp,
        },
        &opts.publisher_seed,
    )?;
    let release_path = opts
        .repo_dir
        .join(format!("releases/gen-{}.json", opts.generation));
    atomic_write_json(&release_path, &signed)?;

    // 5. Also export trusted publisher.pub for easy client bootstrapping
    let pubkey = public_key_from_seed(&opts.publisher_seed);
    atomic_write_bytes(
        &opts.repo_dir.join("publisher.pub"),
        format!("{}\n", encode_hex(&pubkey)).as_bytes(),
    )?;

    // 6. Atomically update channel head last so clients never observe a dangling head
    let head = ChannelHead {
        channel: opts.channel.clone(),
        arch: opts.arch.clone(),
        latest_generation: opts.generation,
        release: signed,
    };
    let channel_path = opts
        .repo_dir
        .join("channels")
        .join(&opts.arch)
        .join(format!("{}.json", opts.channel));
    let key_path = channel_path.with_file_name(key_head_name(&opts.channel, &pubkey));
    atomic_write_json(&key_path, &head)?;
    atomic_write_json(&channel_path, &head)?;

    Ok(PublishResult {
        generation: opts.generation,
        root_cid_hex,
        uki_hash_hex,
        blob_count: built.blobs.len(),
        erofs_size: built.erofs_bytes.len() as u64,
        uki_size: uki_bytes.len() as u64,
        channel_path,
        release_path,
    })
}

/// Name of the head that holds the newest release signed with `key`. When the publisher's key is
/// replaced, a computer that knows only the old one finds here the release that brings the new one.
fn key_head_name(channel: &str, key: &[u8; PUBKEY_LEN]) -> String {
    let id = encode_hex(&blake3::hash(key).as_bytes()[..8]);
    format!("{channel}.{id}.json")
}

fn fetch_channel_head(
    source: &str,
    file: &str,
    channel: &str,
    arch: &str,
    trusted_keys: &[[u8; PUBKEY_LEN]],
) -> Result<ChannelHead, BootError> {
    let bytes = probe_upstream_object(source, &format!("channels/{arch}/{file}"))?;
    let head: ChannelHead = serde_json::from_slice(&bytes).map_err(|e| {
        BootError::ReleaseFormat(format!("malformed channel head from {source}: {e}"))
    })?;
    if head.arch != arch || head.channel != channel {
        return Err(BootError::ReleaseFormat(format!(
            "channel/arch mismatch from {source} (got {}/{})",
            head.arch, head.channel
        )));
    }
    if head.latest_generation != head.release.statement.generation {
        return Err(BootError::ReleaseFormat(
            "channel latest_generation does not match signed statement".into(),
        ));
    }
    head.release.verify_against_keys(trusted_keys)?;
    Ok(head)
}

/// Discover ordered update sources across the personal UXP fabric:
/// 1. Live `uxp-agent` Unix control sockets (`/run/user/*/uxp-agent.sock` or `$UXP_AGENT_SOCKET`)
///    exposing replicated `home/os-repo` or enrolled fabric peers (`peer/<alias>/fs/os`) — avoids
///    root-vs-user FUSE mount permission issues and requires zero external URLs.
/// 2. Mounted `/uxp/dev/<peer>/fs/os` and `/uxp/home/os-repo` directories.
/// 3. Optional explicit local/test repository paths (e.g. USB `seed-install`).
pub fn discover_hybrid_sources(uxp_root: Option<&Path>, configured_sources: &[String]) -> Vec<String> {
    let mut ordered = Vec::new();
    let mut seen = BTreeSet::new();

    let mut sock_sources_found = false;
    if uxp_root.is_some() {
        for sock_src in discover_live_uxp_socket_sources() {
            sock_sources_found = true;
            if seen.insert(sock_src.clone()) {
                ordered.push(sock_src);
            }
        }
    }

    // Avoid walking the FUSE mount `/uxp/dev/*` when live uxp-agent sockets were already
    // discovered: probing offline peer directories over FUSE triggers synchronous kernel
    // lookup timeouts on top of the direct socket path.
    if let Some(root) = uxp_root
        && !(sock_sources_found && root == Path::new("/uxp"))
    {
        let dev_dir = root.join("dev");
        if let Ok(entries) = fs::read_dir(&dev_dir) {
            let mut peer_paths: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path().join("fs/os"))
                .filter(|p| p.join("channels").exists() || p.join("blobs").exists())
                .collect();
            peer_paths.sort();
            for p in peer_paths {
                let s = p.to_string_lossy().into_owned();
                if seen.insert(s.clone()) {
                    ordered.push(s);
                }
            }
        }
        let shared_repo = root.join("home/os-repo");
        if shared_repo.join("channels").exists() {
            let s = shared_repo.to_string_lossy().into_owned();
            if seen.insert(s.clone()) {
                ordered.push(s);
            }
        }
    }

    for src in configured_sources {
        let trimmed = src.trim().trim_end_matches('/').to_string();
        if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
            ordered.push(trimmed);
        }
    }

    ordered
}

#[cfg(unix)]
fn is_unix_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_socket())
        .unwrap_or(false)
}

#[cfg(unix)]
fn discover_live_uxp_socket_sources() -> Vec<String> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    const MAX_AGENT_LINE_BYTES: u64 = 16 * 1024 * 1024;

    let mut sockets = Vec::new();
    if let Ok(explicit) = std::env::var("UXP_AGENT_SOCKET") {
        let p = PathBuf::from(explicit);
        if is_unix_socket(&p) {
            sockets.push(p);
        }
    }
    if let Ok(rt) = std::env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(rt).join("uxp-agent.sock");
        if is_unix_socket(&p) && !sockets.contains(&p) {
            sockets.push(p);
        }
    }
    if let Ok(entries) = fs::read_dir("/run/uxp-agent") {
        for entry in entries.flatten() {
            let p = entry.path().join("ctl.sock");
            if is_unix_socket(&p) && !sockets.contains(&p) {
                sockets.push(p);
            }
        }
    }
    if let Ok(entries) = fs::read_dir("/run/user") {
        for entry in entries.flatten() {
            let p = entry.path().join("uxp-agent.sock");
            if is_unix_socket(&p) && !sockets.contains(&p) {
                sockets.push(p);
            }
        }
    }

    let mut out = Vec::new();
    let mut seen_devices = BTreeSet::new();
    for sock in sockets {
        if !is_unix_socket(&sock) {
            continue;
        }
        let sock_str = sock.to_string_lossy();
        let Ok(mut stream) = UnixStream::connect(&sock) else {
            continue;
        };
        let timeout = Some(Duration::from_secs(5));
        let _ = stream.set_read_timeout(timeout);
        let _ = stream.set_write_timeout(timeout);
        if stream.write_all(b"{\"cmd\":\"status\"}\n").is_err() {
            continue;
        }
        let mut line = String::new();
        if BufReader::new((&stream).take(MAX_AGENT_LINE_BYTES))
            .read_line(&mut line)
            .is_err()
        {
            continue;
        }
        if line.len() as u64 >= MAX_AGENT_LINE_BYTES && !line.ends_with('\n') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            continue;
        };
        let Some(res) = v.get("result") else {
            continue;
        };
        if res
            .get("fabric_id")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .is_none()
        {
            continue;
        }
        // Deduplicate multiple socket paths (e.g. /run/uxp-agent/*/ctl.sock and
        // /run/user/*/uxp-agent.sock) pointing to the same uxp-agent instance.
        if let Some(dev_id) = res
            .get("device_id")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            && !seen_devices.insert(dev_id.to_string())
        {
            continue;
        }

        // 1. Online enrolled fabric peers (`dev/<peer>/fs/os`) first — skip offline peers so
        //    we don't block on multi-attempt dial timeouts before reaching healthy peers.
        if let Some(peers) = res.get("peers").and_then(|p| p.as_array()) {
            for peer_obj in peers {
                if peer_obj.get("online").and_then(|v| v.as_bool()) == Some(false) {
                    continue;
                }
                let name = peer_obj
                    .get("alias")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| peer_obj.get("device_id").and_then(|s| s.as_str()));
                if let Some(peer_name) = name {
                    out.push(format!("uxp-sock://{sock_str}::peer/{peer_name}/fs/os"));
                }
            }
        }

        // 2. Replicated personal fabric `home/os-repo` (UXP-STORE)
        out.push(format!("uxp-sock://{sock_str}::home/os-repo"));
    }
    out
}

#[cfg(not(unix))]
fn discover_live_uxp_socket_sources() -> Vec<String> {
    Vec::new()
}

#[derive(Debug, Clone)]
pub struct DiscoveredUpdate {
    pub source: String,
    pub head: ChannelHead,
    pub current_watermark: u64,
    pub blessed_generation: Option<u64>,
    pub staged_generation: Option<u64>,
    pub is_newer: bool,
}

/// Query hybrid sources (LAN UXP peers + HTTPS origins), verify `ML-DSA-65` publisher signatures,
/// and return the highest valid signed channel head.
pub fn check_for_updates(
    state_dir: &Path,
    uxp_root: Option<&Path>,
    configured_sources: &[String],
    channel: &str,
    arch: &str,
    trusted_keys: &[[u8; PUBKEY_LEN]],
    now: u64,
) -> Result<Option<DiscoveredUpdate>, BootError> {
    let wm = RollbackWatermark::load_or_init(state_dir)?;
    let sources = discover_hybrid_sources(uxp_root, configured_sources);
    if sources.is_empty() {
        return Err(BootError::Cmdline(
            "no update sources configured or discovered under /uxp/dev/*/fs/os".into(),
        ));
    }

    let mut best: Option<(String, ChannelHead)> = None;
    let mut last_err: Option<BootError> = None;

    for source in &sources {
        tty_stage_active("1/5", &format!("Probing {source}..."));
        let fetch = |file: &str| fetch_channel_head(source, file, channel, arch, trusted_keys);
        let heads = match fetch(&format!("{channel}.json")) {
            Err(BootError::InvalidSignature) => {
                last_err = Some(BootError::InvalidSignature);
                trusted_keys
                    .iter()
                    .filter_map(|key| fetch(&key_head_name(channel, key)).ok())
                    .collect()
            }
            Err(e) => {
                last_err = Some(e);
                Vec::new()
            }
            Ok(head) => vec![head],
        };
        for head in heads {
            if best.as_ref().is_none_or(|(_, prev)| {
                head.release.statement.generation > prev.release.statement.generation
            }) {
                best = Some((source.clone(), head));
            }
        }
    }

    let Some((winner_source, winner_head)) = best else {
        return match last_err {
            Some(e) => Err(e),
            None => Ok(None),
        };
    };

    let remote_gen = winner_head.release.statement.generation;
    let is_newer = remote_gen > wm.watermark;
    let staged_generation = wm
        .pinned
        .iter()
        .filter(|p| !p.blessed)
        .map(|p| p.generation)
        .max();

    let status = UpdateStatusSnapshot {
        current_generation: wm.blessed_generation,
        staged_generation,
        available_generation: if is_newer { Some(remote_gen) } else { None },
        channel: channel.to_string(),
        arch: arch.to_string(),
        active_source: Some(winner_source.clone()),
        last_checked_unix: now,
        ..Default::default()
    };
    let _ = write_update_status(state_dir, &status);

    Ok(Some(DiscoveredUpdate {
        source: winner_source,
        head: winner_head,
        current_watermark: wm.watermark,
        blessed_generation: wm.blessed_generation,
        staged_generation,
        is_newer,
    }))
}

pub struct PullUpdateOptions {
    pub state_dir: PathBuf,
    pub esp_dir: PathBuf,
    pub uxp_root: Option<PathBuf>,
    pub sources: Vec<String>,
    pub channel: String,
    pub arch: String,
    pub trusted_keys: Vec<[u8; PUBKEY_LEN]>,
    pub current_generation: Option<u64>,
    /// Fetch all blobs synchronously during staging (recommended for offline fallback reliability).
    /// When false, only metadata (`<root_cid>.erofs`) + UKI are staged and blobs hydrate lazily.
    pub hydrate_all_blobs: bool,
    /// Re-read and BLAKE3-hash every existing local CAS blob on disk during Phase 1 instead of
    /// trusting `(exists && st_size == manifest.size)` on the root-owned LUKS2 CAS directory.
    pub verify_cached_blobs: bool,
    pub now: u64,
}

#[derive(Debug, Clone)]
pub struct PullUpdateResult {
    pub staged: Option<StageUpdateResult>,
    pub checked_generation: u64,
    pub source_used: String,
    pub delta_blobs_fetched: usize,
    pub reused_blobs: usize,
    pub delta_bytes_fetched: u64,
}

fn tty_progress_enabled() -> bool {
    let progress_json = std::env::var_os("UXP_BOOT_PROGRESS_JSON")
        .is_some_and(|v| v == "1" || v == "true");
    !progress_json && std::io::stderr().is_terminal()
}

fn tty_stage_active(stage: &str, detail: &str) {
    if tty_progress_enabled() {
        let mut stderr = std::io::stderr();
        let _ = write!(stderr, "\r  \x1b[1;36m[{stage}]\x1b[0m {detail}\x1b[K");
        let _ = stderr.flush();
    }
}

fn tty_stage_done(stage: &str, summary: &str) {
    if tty_progress_enabled() {
        let mut stderr = std::io::stderr();
        let _ = writeln!(stderr, "\r  \x1b[1;32m[{stage}]\x1b[0m {summary}\x1b[K");
        let _ = stderr.flush();
    }
}

fn render_byte_progress_bar(
    stage_label: &str,
    done_bytes: u64,
    total_bytes: Option<u64>,
    elapsed: Duration,
) -> String {
    let secs = elapsed.as_secs_f64();
    let rate_mib = if secs > 0.05 {
        (done_bytes as f64 / (1024.0 * 1024.0)) / secs
    } else {
        0.0
    };
    if let Some(total) = total_bytes.filter(|&t| t > 0) {
        let frac = (done_bytes as f64 / total as f64).clamp(0.0, 1.0);
        const BAR_WIDTH: usize = 20;
        let filled = ((frac * BAR_WIDTH as f64).round() as usize).min(BAR_WIDTH);
        let empty = BAR_WIDTH - filled;
        let eta_str = if done_bytes > 0 && total > done_bytes && secs > 0.3 {
            let rate_bps = done_bytes as f64 / secs;
            let rem = ((total - done_bytes) as f64 / rate_bps).round() as u64;
            format!("ETA {}", format_eta(rem))
        } else if done_bytes >= total {
            "done".to_string()
        } else {
            "ETA --:--".to_string()
        };
        format!(
            "  \x1b[1;36m[{stage_label}]\x1b[0m \x1b[1;36m[\x1b[0;36m{}\x1b[90m{}\x1b[1;36m]\x1b[0m \x1b[1m{:5.1}%\x1b[0m  {}/{}  {rate_mib:.1} MiB/s  {eta_str}",
            "█".repeat(filled),
            "░".repeat(empty),
            frac * 100.0,
            format_bytes_human(done_bytes),
            format_bytes_human(total),
        )
    } else {
        format!(
            "  \x1b[1;36m[{stage_label}]\x1b[0m {}  {rate_mib:.1} MiB/s",
            format_bytes_human(done_bytes),
        )
    }
}

/// Check, delta-fetch (preferring LAN UXP peers per-blob, falling back to HTTPS origins),
/// BLAKE3-verify every artifact, and atomically stage the candidate UKI + `/persist` checkpoint.
pub fn pull_and_stage_update(opts: &PullUpdateOptions) -> Result<PullUpdateResult, BootError> {
    ensure_state_layout(&opts.state_dir)?;
    let is_tty = tty_progress_enabled();

    tty_stage_active(
        "1/5",
        &format!(
            "Checking signed channel '{}' ({}) across UXP fabric...",
            opts.channel, opts.arch
        ),
    );
    let discovered = check_for_updates(
        &opts.state_dir,
        opts.uxp_root.as_deref(),
        &opts.sources,
        &opts.channel,
        &opts.arch,
        &opts.trusted_keys,
        opts.now,
    )?
    .ok_or_else(|| BootError::Command("no valid signed channel head found".into()))?;

    let release = discovered.head.release;
    let target_gen = release.statement.generation;
    if !discovered.is_newer {
        tty_stage_done(
            "OK",
            &format!(
                "System is already up to date (Generation {target_gen} via {})",
                discovered.source
            ),
        );
        return Ok(PullUpdateResult {
            staged: None,
            checked_generation: target_gen,
            source_used: discovered.source,
            delta_blobs_fetched: 0,
            reused_blobs: 0,
            delta_bytes_fetched: 0,
        });
    }
    tty_stage_done(
        "1/5",
        &format!(
            "Found signed Generation {target_gen} (current watermark: Gen {}) via {}",
            discovered.current_watermark, discovered.source
        ),
    );

    let mut all_sources = vec![discovered.source.clone()];
    for src in discover_hybrid_sources(opts.uxp_root.as_deref(), &opts.sources) {
        if src != discovered.source {
            all_sources.push(src);
        }
    }
    let root_cid_hex = encode_hex(&release.statement.root_cid);

    // 1. Fetch & verify EROFS metadata image (preferring ~15x smaller `.erofs.gz` over network/UXP,
    //    verifying `BLAKE3(decompressed_erofs) == release.statement.root_cid`).
    let meta_start = Instant::now();
    let erofs_rel = format!("images/{root_cid_hex}.erofs");
    let erofs_progress = |done: u64, total: Option<u64>| {
        if is_tty {
            let line = render_byte_progress_bar(
                "2/5 Metadata",
                done,
                total,
                meta_start.elapsed(),
            );
            let mut stderr = std::io::stderr();
            let _ = write!(stderr, "\r{line}\x1b[K");
            let _ = stderr.flush();
        }
    };
    let erofs_cb: Option<FetchProgressFn<'_>> = is_tty.then_some(&erofs_progress);
    let (erofs_bytes, erofs_wire_bytes) = fetch_verified_metadata_maybe_gzipped(
        &all_sources,
        &erofs_rel,
        &release.statement.root_cid,
        erofs_cb,
    )?;
    tty_stage_active("2/5", "Validating EROFS superblock & CAS inode redirects...");
    validate_erofs_superblock(&erofs_bytes)?;
    let erofs_cids = extract_cas_redirect_cids(&erofs_bytes)?;

    // 2. Fetch GenerationManifest (preferring `.json.gz` over network/UXP) and authenticate its
    //    blob list against signed EROFS redirects.
    let manifest_rel = format!("manifests/{root_cid_hex}.json");
    let mf_start = Instant::now();
    let mf_progress = |done: u64, total: Option<u64>| {
        if is_tty {
            let line = render_byte_progress_bar("2/5 Manifest", done, total, mf_start.elapsed());
            let mut stderr = std::io::stderr();
            let _ = write!(stderr, "\r{line}\x1b[K");
            let _ = stderr.flush();
        }
    };
    let mf_cb: Option<FetchProgressFn<'_>> = is_tty.then_some(&mf_progress);
    let (manifest_bytes, mf_wire_bytes) =
        fetch_first_available_maybe_gzipped(&all_sources, &manifest_rel, mf_cb)?;
    let mut manifest: GenerationManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| BootError::ReleaseFormat(format!("invalid generation manifest: {e}")))?;
    if manifest.root_cid != release.statement.root_cid || manifest.generation != target_gen {
        return Err(BootError::ReleaseFormat(
            "generation manifest does not match signed release statement".into(),
        ));
    }
    let mut manifest_cids = BTreeSet::new();
    for blob in &mut manifest.blobs {
        blob.cid = blob.cid.to_ascii_lowercase();
        decode_hex_32(&blob.cid)?;
        if !manifest_cids.insert(blob.cid.clone()) {
            return Err(BootError::ReleaseFormat(format!(
                "duplicate blob CID {} in generation manifest",
                blob.cid
            )));
        }
    }
    if manifest_cids != erofs_cids {
        return Err(BootError::ReleaseFormat(format!(
            "generation manifest blob set does not match signed EROFS redirects (manifest={}, erofs={})",
            manifest_cids.len(),
            erofs_cids.len()
        )));
    }
    tty_stage_done(
        "2/5",
        &format!(
            "Verified store metadata ({} blobs, {} logical; {} transferred in {:.1}s)",
            manifest.blobs.len(),
            format_bytes_human(manifest.total_logical_bytes),
            format_bytes_human(erofs_wire_bytes.saturating_add(mf_wire_bytes)),
            meta_start.elapsed().as_secs_f64(),
        ),
    );

    let cas = CasStore::new(opts.state_dir.join("cache/uxp/blobs"));
    cas.ensure_shard_dirs()?;

    let mut delta_blobs_fetched = 0usize;
    let mut reused_blobs = 0usize;
    let mut delta_bytes_fetched = 0u64;

    if opts.hydrate_all_blobs && !manifest.blobs.is_empty() {
        let stats = hydrate_manifest_blobs(
            &cas,
            &all_sources,
            &manifest.blobs,
            &manifest.patches,
            opts.verify_cached_blobs,
        )?;
        delta_blobs_fetched = stats.fetched_blobs;
        reused_blobs = stats.reused_blobs;
        delta_bytes_fetched = stats.fetched_bytes;
    }

    // 3. Fetch & verify candidate UKI (`BLAKE3(uki) == release.statement.uki_hash`) + optional rescue UKI
    let uki_stage_start = Instant::now();
    let uki_rel = format!("ukis/minos-gen{target_gen}.efi");
    let has_rescue = release.statement.rescue_uki_hash.is_some();
    let uki_label = if has_rescue {
        "5/5 UKI 1/2 "
    } else {
        "5/5 UKI     "
    };
    let uki_progress = |done: u64, total: Option<u64>| {
        if is_tty {
            let line = render_byte_progress_bar(uki_label, done, total, uki_stage_start.elapsed());
            let mut stderr = std::io::stderr();
            let _ = write!(stderr, "\r{line}\x1b[K");
            let _ = stderr.flush();
        }
    };
    let uki_cb: Option<FetchProgressFn<'_>> = is_tty.then_some(&uki_progress);
    let (uki_bytes, _) = fetch_patched_or_whole(
        &all_sources,
        &cas,
        best_patch(&manifest.patches, &encode_hex(&release.statement.uki_hash), &cas),
        &uki_rel,
        &release.statement.uki_hash,
        uki_cb,
    )?;

    // 3b. If the signed statement pins a rescue UKI digest, verify `ukis/minos-rescue.efi` before
    //     accepting or PE-signing it onto the ESP.
    let verified_rescue_bytes = match release.statement.rescue_uki_hash {
        Some(ref expected_rescue_hash) => {
            let rescue_start = Instant::now();
            let rescue_progress = |done: u64, total: Option<u64>| {
                if is_tty {
                    let line = render_byte_progress_bar(
                        "5/5 UKI 2/2 ",
                        done,
                        total,
                        rescue_start.elapsed(),
                    );
                    let mut stderr = std::io::stderr();
                    let _ = write!(stderr, "\r{line}\x1b[K");
                    let _ = stderr.flush();
                }
            };
            let rescue_cb: Option<FetchProgressFn<'_>> = is_tty.then_some(&rescue_progress);
            let (bytes, _) = fetch_patched_or_whole(
                &all_sources,
                &cas,
                best_patch(&manifest.patches, &encode_hex(expected_rescue_hash), &cas),
                "ukis/minos-rescue.efi",
                expected_rescue_hash,
                rescue_cb,
            )?;
            Some(bytes)
        }
        None => None,
    };

    tty_stage_active(
        "5/5",
        "PE-signing UKIs with device Secure Boot key & snapshotting /persist...",
    );

    // 4. Persist verified EROFS, manifest, and release statement locally before staging UKI on ESP
    atomic_write_bytes(
        &opts
            .state_dir
            .join(format!("cache/uxp/images/{root_cid_hex}.erofs")),
        &erofs_bytes,
    )?;
    atomic_write_json(
        &opts
            .state_dir
            .join(format!("cache/uxp/manifests/{root_cid_hex}.json")),
        &manifest,
    )?;
    atomic_write_json(
        &opts
            .state_dir
            .join(format!("cache/uxp/releases/gen-{target_gen}.json")),
        &release,
    )?;

    // 5. Stage UKI atomically onto ESP + XFS reflink /persist checkpoint + advance watermark
    let staged = stage_update(&StageUpdateOptions {
        state_dir: opts.state_dir.clone(),
        esp_dir: opts.esp_dir.clone(),
        release,
        uki_bytes,
        trusted_keys: opts.trusted_keys.clone(),
        current_generation: opts.current_generation.or(discovered.blessed_generation),
        now: opts.now,
    })?;

    if let Some(rescue_bytes) = verified_rescue_bytes {
        let signed_rescue = crate::secure_boot::sign_efi_with_device_key_if_available(
            &opts.state_dir,
            &rescue_bytes,
        )?;
        atomic_write_bytes(
            &opts.esp_dir.join("EFI/Linux/minos-rescue.efi"),
            &signed_rescue,
        )?;
    }

    tty_stage_done(
        "5/5",
        &format!(
            "Signed & staged Generation {} at {} in {:.1}s (reboot to activate)",
            staged.staged_generation,
            staged.uki_dest_path.display(),
            uki_stage_start.elapsed().as_secs_f64(),
        ),
    );

    let status = UpdateStatusSnapshot {
        current_generation: opts.current_generation.or(discovered.blessed_generation),
        staged_generation: Some(staged.staged_generation),
        available_generation: None,
        channel: opts.channel.clone(),
        arch: opts.arch.clone(),
        active_source: Some(discovered.source.clone()),
        last_checked_unix: opts.now,
        delta_blobs_fetched,
        reused_blobs,
        delta_bytes_fetched,
    };
    let _ = write_update_status(&opts.state_dir, &status);

    Ok(PullUpdateResult {
        staged: Some(staged),
        checked_generation: target_gen,
        source_used: discovered.source,
        delta_blobs_fetched,
        reused_blobs,
        delta_bytes_fetched,
    })
}

pub(crate) struct HydrateStats {
    fetched_blobs: usize,
    reused_blobs: usize,
    fetched_bytes: u64,
}

fn format_bytes_human(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * KIB;
    const GIB: f64 = 1024.0 * MIB;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn format_eta(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

fn render_progress_bar(
    label: &str,
    done_blobs: usize,
    total_blobs: usize,
    done_bytes: u64,
    total_bytes: u64,
    elapsed: Duration,
    use_color: bool,
) -> String {
    let frac = if total_bytes > 0 {
        (done_bytes as f64 / total_bytes as f64).clamp(0.0, 1.0)
    } else if total_blobs > 0 {
        (done_blobs as f64 / total_blobs as f64).clamp(0.0, 1.0)
    } else {
        1.0
    };
    const BAR_WIDTH: usize = 20;
    let filled = ((frac * BAR_WIDTH as f64).round() as usize).min(BAR_WIDTH);
    let empty = BAR_WIDTH - filled;

    let secs = elapsed.as_secs_f64();
    let rate_mib = if secs > 0.05 {
        (done_bytes as f64 / (1024.0 * 1024.0)) / secs
    } else {
        0.0
    };
    let eta_str = if done_bytes > 0 && total_bytes > done_bytes && secs > 0.5 {
        let rate_bps = done_bytes as f64 / secs;
        let rem = ((total_bytes - done_bytes) as f64 / rate_bps).round() as u64;
        format!("ETA {}", format_eta(rem))
    } else if done_blobs >= total_blobs {
        "done".to_string()
    } else {
        "ETA --:--".to_string()
    };

    let filled_bar = "█".repeat(filled);
    let empty_bar = "░".repeat(empty);
    if use_color {
        format!(
            "  {label} \x1b[1;36m[\x1b[0;36m{filled_bar}\x1b[90m{empty_bar}\x1b[1;36m]\x1b[0m \x1b[1m{:5.1}%\x1b[0m  {done_blobs}/{total_blobs}  {}/{}  {rate_mib:.1} MiB/s  {eta_str}",
            frac * 100.0,
            format_bytes_human(done_bytes),
            format_bytes_human(total_bytes),
        )
    } else {
        format!(
            "  {label} [{filled_bar}{empty_bar}] {:5.1}%  {done_blobs}/{total_blobs}  {}/{}  {rate_mib:.1} MiB/s  {eta_str}",
            frac * 100.0,
            format_bytes_human(done_bytes),
            format_bytes_human(total_bytes),
        )
    }
}

/// Two-phase parallel CAS hydration:
/// 1. Verify existing local CAS blobs so SSD hash checks do not skew network transfer rate/ETA.
/// 2. Download only missing delta blobs (scheduled largest-first so a single large blob never stalls
///    at 99% on one worker thread), followed by a single store sync at the end.
pub(crate) fn hydrate_manifest_blobs(
    cas: &CasStore,
    sources: &[String],
    blobs: &[ManifestBlob],
    patches: &[PatchEntry],
    verify_cached_blobs: bool,
) -> Result<HydrateStats, BootError> {
    let total_blobs = blobs.len();
    let total_bytes: u64 = blobs.iter().map(|b| b.size).sum();
    let progress_json = std::env::var_os("UXP_BOOT_PROGRESS_JSON")
        .is_some_and(|v| v == "1" || v == "true");
    let is_tty = !progress_json && std::io::stderr().is_terminal();
    let show_progress = !progress_json && (is_tty || total_blobs >= 256);

    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4)
        .min(total_blobs.max(1));

    // Phase 1: Parallel local cache check (`stat` size match in <100 ms by default on the
    // root-owned LUKS2 CAS store, or full BLAKE3 disk scrub when `verify_cached_blobs` is true).
    let verify_next = AtomicUsize::new(0);
    let verify_done_blobs = AtomicUsize::new(0);
    let verify_done_bytes = AtomicU64::new(0);
    let reused_blobs = AtomicUsize::new(0);
    let reused_bytes = AtomicU64::new(0);
    let verify_abort = AtomicBool::new(false);
    let verify_finished = AtomicBool::new(false);
    let verify_err: Mutex<Option<BootError>> = Mutex::new(None);
    let missing_indices: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    let verify_start = Instant::now();
    let check_label = if verify_cached_blobs {
        "3/5 Verifying "
    } else {
        "3/5 Cache scan"
    };

    std::thread::scope(|s| {
        if show_progress {
            let db_ref = &verify_done_blobs;
            let dbytes_ref = &verify_done_bytes;
            let fin_ref = &verify_finished;
            s.spawn(move || {
                let mut stderr = std::io::stderr();
                let mut last_pct_step = 0usize;
                while !fin_ref.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(120));
                    if fin_ref.load(Ordering::Relaxed) {
                        break;
                    }
                    let db = db_ref.load(Ordering::Relaxed);
                    let dbytes = dbytes_ref.load(Ordering::Relaxed);
                    if is_tty {
                        let line = render_progress_bar(
                            check_label,
                            db,
                            total_blobs,
                            dbytes,
                            total_bytes,
                            verify_start.elapsed(),
                            true,
                        );
                        let _ = write!(stderr, "\r{line}\x1b[K");
                        let _ = stderr.flush();
                    } else {
                        let pct = if total_blobs > 0 {
                            (db * 100) / total_blobs
                        } else {
                            100
                        };
                        if pct >= last_pct_step + 25 {
                            last_pct_step = (pct / 25) * 25;
                            let line = render_progress_bar(
                                check_label.trim(),
                                db,
                                total_blobs,
                                dbytes,
                                total_bytes,
                                verify_start.elapsed(),
                                false,
                            );
                            let _ = writeln!(stderr, "{line}");
                        }
                    }
                }
            });
        }

        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let next_ref = &verify_next;
            let db_ref = &verify_done_blobs;
            let dbytes_ref = &verify_done_bytes;
            let rb_ref = &reused_blobs;
            let rbytes_ref = &reused_bytes;
            let abort_ref = &verify_abort;
            let err_ref = &verify_err;
            let missing_ref = &missing_indices;

            handles.push(s.spawn(move || {
                let mut local_missing = Vec::new();
                loop {
                    if abort_ref.load(Ordering::Relaxed) {
                        break;
                    }
                    let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= total_blobs {
                        break;
                    }
                    let blob = &blobs[idx];
                    match decode_hex_32(&blob.cid) {
                        Ok(expected_cid) => {
                            let local_path = cas.blob_path(&blob.cid);
                            let is_cached = if verify_cached_blobs {
                                local_path.exists() && cas.read_verified_blob(&expected_cid).is_ok()
                            } else {
                                fs::metadata(&local_path)
                                    .is_ok_and(|m| m.is_file() && m.len() == blob.size)
                            };
                            if is_cached {
                                rb_ref.fetch_add(1, Ordering::Relaxed);
                                rbytes_ref.fetch_add(blob.size, Ordering::Relaxed);
                            } else {
                                local_missing.push(idx);
                            }
                            dbytes_ref.fetch_add(blob.size, Ordering::Relaxed);
                            db_ref.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(err) => {
                            abort_ref.store(true, Ordering::Relaxed);
                            let mut guard = err_ref.lock().unwrap_or_else(|e| e.into_inner());
                            if guard.is_none() {
                                *guard = Some(err);
                            }
                            break;
                        }
                    }
                }
                if !local_missing.is_empty() {
                    missing_ref
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .extend(local_missing);
                }
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        verify_finished.store(true, Ordering::Relaxed);
    });

    if let Some(err) = verify_err.into_inner().unwrap_or_else(|e| e.into_inner()) {
        if show_progress && is_tty {
            let _ = writeln!(std::io::stderr());
        }
        return Err(err);
    }

    let rb = reused_blobs.load(Ordering::Relaxed);
    let rbytes = reused_bytes.load(Ordering::Relaxed);
    let missing = missing_indices
        .into_inner()
        .unwrap_or_else(|e| e.into_inner());
    let missing_unpacked: u64 = missing.iter().map(|&i| blobs[i].size).sum();
    let mut missing: Vec<(&ManifestBlob, Option<&PatchEntry>)> = missing
        .into_iter()
        .map(|i| (&blobs[i], best_patch(patches, &blobs[i].cid, cas)))
        .collect();
    let download_size = |&(blob, patch): &(&ManifestBlob, Option<&PatchEntry>)| {
        patch.map_or(blob.size, |p| p.size)
    };
    // Schedule largest downloads first to eliminate long single-thread tail stalls at 98-99%.
    missing.sort_by_key(|m| std::cmp::Reverse(download_size(m)));

    let missing_count = missing.len();
    let missing_bytes: u64 = missing.iter().map(download_size).sum();

    if show_progress {
        let mut stderr = std::io::stderr();
        let summary = format!(
            "{rb}/{total_blobs} blobs reused locally ({}), {missing_count} delta blobs to fetch ({}, {} unpacked) [{:.1}s]",
            format_bytes_human(rbytes),
            format_bytes_human(missing_bytes),
            format_bytes_human(missing_unpacked),
            verify_start.elapsed().as_secs_f64(),
        );
        if is_tty {
            let _ = writeln!(stderr, "\r  \x1b[1;32m[3/5]\x1b[0m Cache check: {summary}\x1b[K");
        } else {
            let _ = writeln!(stderr, "  Cache check: {summary}");
        }
    }

    if missing.is_empty() {
        if show_progress && is_tty {
            let _ = writeln!(
                std::io::stderr(),
                "  \x1b[1;32m[4/5]\x1b[0m All store blobs already present in local CAS"
            );
        }
        return Ok(HydrateStats {
            fetched_blobs: 0,
            reused_blobs: rb,
            fetched_bytes: 0,
        });
    }

    // Phase 2: Parallel network download of missing delta blobs only.
    let dl_workers = worker_count.min(missing_count.max(1));
    let next_idx = AtomicUsize::new(0);
    let done_blobs = AtomicUsize::new(0);
    let done_bytes = AtomicU64::new(0);
    let fetched_blobs = AtomicUsize::new(0);
    let fetched_bytes = AtomicU64::new(0);
    let abort = AtomicBool::new(false);
    let finished = AtomicBool::new(false);
    let first_err: Mutex<Option<BootError>> = Mutex::new(None);
    let dl_start = Instant::now();

    std::thread::scope(|s| {
        if progress_json {
            let done_blobs_ref = &done_blobs;
            let done_bytes_ref = &done_bytes;
            let finished_ref = &finished;
            s.spawn(move || {
                let mut stderr = std::io::stderr();
                let emit = |stderr: &mut std::io::Stderr, db: usize, dbytes: u64| {
                    let secs = dl_start.elapsed().as_secs_f64().max(0.001);
                    let rate_bps = (dbytes as f64 / secs) as u64;
                    let _ = writeln!(
                        stderr,
                        "{{\"phase\":\"hydrate\",\"done_blobs\":{db},\"total_blobs\":{missing_count},\"done_bytes\":{dbytes},\"total_bytes\":{missing_bytes},\"rate_bps\":{rate_bps}}}"
                    );
                    let _ = stderr.flush();
                };
                emit(&mut stderr, 0, 0);
                while !finished_ref.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(120));
                    emit(
                        &mut stderr,
                        done_blobs_ref.load(Ordering::Relaxed),
                        done_bytes_ref.load(Ordering::Relaxed),
                    );
                }
                emit(
                    &mut stderr,
                    done_blobs_ref.load(Ordering::Relaxed),
                    done_bytes_ref.load(Ordering::Relaxed),
                );
            });
        } else if show_progress {
            let done_blobs_ref = &done_blobs;
            let done_bytes_ref = &done_bytes;
            let finished_ref = &finished;
            s.spawn(move || {
                let mut stderr = std::io::stderr();
                let mut last_pct_step = 0usize;
                while !finished_ref.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(120));
                    let db = done_blobs_ref.load(Ordering::Relaxed);
                    let dbytes = done_bytes_ref.load(Ordering::Relaxed);
                    if is_tty {
                        let line = render_progress_bar(
                            "4/5 Delta blobs",
                            db,
                            missing_count,
                            dbytes,
                            missing_bytes,
                            dl_start.elapsed(),
                            true,
                        );
                        let _ = write!(stderr, "\r{line}\x1b[K");
                        let _ = stderr.flush();
                    } else {
                        let pct = if missing_count > 0 {
                            (db * 100) / missing_count
                        } else {
                            100
                        };
                        if pct >= last_pct_step + 10 {
                            last_pct_step = (pct / 10) * 10;
                            let line = render_progress_bar(
                                "4/5 Delta blobs",
                                db,
                                missing_count,
                                dbytes,
                                missing_bytes,
                                dl_start.elapsed(),
                                false,
                            );
                            let _ = writeln!(stderr, "{line}");
                        }
                    }
                }
            });
        }

        let missing_slice = missing.as_slice();
        let mut handles = Vec::with_capacity(dl_workers);
        for _ in 0..dl_workers {
            let next_idx_ref = &next_idx;
            let done_blobs_ref = &done_blobs;
            let done_bytes_ref = &done_bytes;
            let fetched_blobs_ref = &fetched_blobs;
            let fetched_bytes_ref = &fetched_bytes;
            let abort_ref = &abort;
            let first_err_ref = &first_err;

            handles.push(s.spawn(move || {
                loop {
                    if abort_ref.load(Ordering::Relaxed) {
                        break;
                    }
                    let pos = next_idx_ref.fetch_add(1, Ordering::Relaxed);
                    if pos >= missing_slice.len() {
                        break;
                    }
                    let (blob, patch) = missing_slice[pos];
                    let res: Result<(), BootError> = (|| {
                        let expected_cid = decode_hex_32(&blob.cid)?;
                        let blob_rel = format!("blobs/{}/{}", &blob.cid[..2], blob.cid);
                        let blob_reported = AtomicU64::new(0);
                        let chunk_progress = |done: u64, _total: Option<u64>| {
                            let prev = blob_reported.fetch_max(done, Ordering::Relaxed);
                            if done > prev {
                                done_bytes_ref.fetch_add(done - prev, Ordering::Relaxed);
                            }
                        };
                        let (bytes, len) = fetch_patched_or_whole(
                            sources,
                            cas,
                            patch,
                            &blob_rel,
                            &expected_cid,
                            Some(&chunk_progress),
                        )?;
                        cas.write_preverified_blob_unsynced(&blob.cid, &bytes)?;
                        fetched_bytes_ref.fetch_add(len, Ordering::Relaxed);
                        fetched_blobs_ref.fetch_add(1, Ordering::Relaxed);
                        let target_bytes = len.max(patch.map_or(blob.size, |p| p.size));
                        let already = blob_reported.load(Ordering::Relaxed);
                        if target_bytes > already {
                            done_bytes_ref.fetch_add(target_bytes - already, Ordering::Relaxed);
                        }
                        done_blobs_ref.fetch_add(1, Ordering::Relaxed);
                        Ok(())
                    })();
                    if let Err(err) = res {
                        abort_ref.store(true, Ordering::Relaxed);
                        let mut guard = first_err_ref.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.is_none() {
                            *guard = Some(err);
                        }
                        break;
                    }
                }
            }));
        }

        for h in handles {
            let _ = h.join();
        }
        finished.store(true, Ordering::Relaxed);
    });

    if let Some(err) = first_err.into_inner().unwrap_or_else(|e| e.into_inner()) {
        if show_progress && is_tty {
            let _ = writeln!(std::io::stderr());
        }
        return Err(err);
    }

    let fb = fetched_blobs.load(Ordering::Relaxed);
    let fbytes = fetched_bytes.load(Ordering::Relaxed);

    if fb > 0 {
        if show_progress && is_tty {
            let mut stderr = std::io::stderr();
            let _ = write!(
                stderr,
                "\r  4/5 Delta blobs \x1b[1;36m[\x1b[0;36m{}\x1b[1;36m]\x1b[0m \x1b[1m100.0%\x1b[0m  Flushing to disk...\x1b[K",
                "█".repeat(20)
            );
            let _ = stderr.flush();
        }
        cas.sync_store()?;
    }

    if show_progress {
        let elapsed = dl_start.elapsed();
        let secs = elapsed.as_secs_f64().max(0.001);
        let rate_mib = (fbytes as f64 / (1024.0 * 1024.0)) / secs;
        let mut stderr = std::io::stderr();
        if is_tty {
            let _ = writeln!(
                stderr,
                "\r  \x1b[1;32m[4/5]\x1b[0m Downloaded & verified {fb} delta blobs ({}) in {:.1}s ({rate_mib:.1} MiB/s)\x1b[K",
                format_bytes_human(fbytes),
                elapsed.as_secs_f64(),
            );
        } else {
            let _ = writeln!(
                stderr,
                "  Downloaded & verified {fb} delta blobs ({}) in {:.1}s ({rate_mib:.1} MiB/s)",
                format_bytes_human(fbytes),
                elapsed.as_secs_f64(),
            );
        }
    }

    Ok(HydrateStats {
        fetched_blobs: fb,
        reused_blobs: rb,
        fetched_bytes: fbytes,
    })
}

fn prefers_compressed_metadata(source: &str) -> bool {
    let s = source.trim();
    let lower = s.to_ascii_lowercase();
    lower.starts_with("uxp-sock://")
        || lower.starts_with("https://")
        || lower.starts_with("http://")
        || s.starts_with("/uxp/")
}

pub(crate) fn fetch_first_available_maybe_gzipped(
    sources: &[String],
    rel_path: &str,
    on_progress: Option<FetchProgressFn<'_>>,
) -> Result<(Vec<u8>, u64), BootError> {
    let gz_rel = format!("{rel_path}.gz");
    let mut errs = Vec::new();
    for src in sources {
        let candidates: [(&str, bool); 2] = if prefers_compressed_metadata(src) {
            [(&gz_rel, true), (rel_path, false)]
        } else {
            [(rel_path, false), (&gz_rel, true)]
        };
        for (cand_rel, is_gz) in candidates {
            match fetch_upstream_object_with_progress(src, cand_rel, on_progress) {
                Ok(wire) => {
                    let wire_len = wire.len() as u64;
                    if is_gz {
                        match gzip_decompress_bounded(&wire, MAX_DECOMPRESSED_METADATA_BYTES) {
                            Ok(raw) => return Ok((raw, wire_len)),
                            Err(e) => errs.push(format!("{src} ({cand_rel}): {e}")),
                        }
                    } else {
                        return Ok((wire, wire_len));
                    }
                }
                Err(e) => errs.push(format!("{src} ({cand_rel}): {e}")),
            }
        }
    }
    if errs.len() == 1 {
        return Err(BootError::Command(errs.remove(0)));
    }
    Err(BootError::Command(format!(
        "unable to fetch {rel_path} from any source ({})",
        errs.join("; ")
    )))
}

pub(crate) fn fetch_verified_metadata_maybe_gzipped(
    sources: &[String],
    rel_path: &str,
    expected_cid: &[u8; 32],
    on_progress: Option<FetchProgressFn<'_>>,
) -> Result<(Vec<u8>, u64), BootError> {
    let gz_rel = format!("{rel_path}.gz");
    let expected_hex = encode_hex(expected_cid);
    let mut last_integrity = false;
    let mut errs = Vec::new();
    for src in sources {
        let candidates: [(&str, bool); 2] = if prefers_compressed_metadata(src) {
            [(&gz_rel, true), (rel_path, false)]
        } else {
            [(rel_path, false), (&gz_rel, true)]
        };
        for (cand_rel, is_gz) in candidates {
            match fetch_upstream_object_with_progress(src, cand_rel, on_progress) {
                Ok(wire) => {
                    let wire_len = wire.len() as u64;
                    let bytes = if is_gz {
                        match gzip_decompress_bounded(&wire, MAX_DECOMPRESSED_METADATA_BYTES) {
                            Ok(raw) => raw,
                            Err(e) => {
                                errs.push(format!("{src} ({cand_rel}): {e}"));
                                continue;
                            }
                        }
                    } else {
                        wire
                    };
                    if blake3::hash(&bytes).as_bytes() == expected_cid {
                        return Ok((bytes, wire_len));
                    }
                    last_integrity = true;
                    errs.push(format!(
                        "{src} ({cand_rel}): BLAKE3 mismatch (expected {expected_hex})"
                    ));
                }
                Err(e) => errs.push(format!("{src} ({cand_rel}): {e}")),
            }
        }
    }
    if last_integrity {
        return Err(BootError::IntegrityMismatch { cid: expected_hex });
    }
    if errs.is_empty() {
        return Err(BootError::IntegrityMismatch { cid: expected_hex });
    }
    Err(BootError::Command(format!(
        "failed fetching verified {rel_path}: {}",
        errs.join(" | ")
    )))
}

fn fetch_from_any_verified_with_progress(
    sources: &[String],
    rel_path: &str,
    expected_cid: &[u8; 32],
    on_progress: Option<FetchProgressFn<'_>>,
) -> Result<Vec<u8>, BootError> {
    let expected_hex = encode_hex(expected_cid);
    let mut last_integrity = false;
    let mut errs = Vec::new();
    for src in sources {
        match fetch_upstream_object_with_progress(src, rel_path, on_progress) {
            Ok(bytes) => {
                if blake3::hash(&bytes).as_bytes() == expected_cid {
                    return Ok(bytes);
                }
                last_integrity = true;
                errs.push(format!("{src}: BLAKE3 mismatch (expected {expected_hex})"));
            }
            Err(e) => errs.push(format!("{src}: {e}")),
        }
    }
    if last_integrity {
        return Err(BootError::IntegrityMismatch { cid: expected_hex });
    }
    if errs.is_empty() {
        return Err(BootError::IntegrityMismatch { cid: expected_hex });
    }
    Err(BootError::Command(format!(
        "failed fetching verified {rel_path}: {}",
        errs.join(" | ")
    )))
}

/// Fetch a file as `patch` when there is one, falling back to the whole file at `rel_path`.
/// Either way the result matches `expected_cid`. Also returns the bytes downloaded.
fn fetch_patched_or_whole(
    sources: &[String],
    cas: &CasStore,
    patch: Option<&PatchEntry>,
    rel_path: &str,
    expected_cid: &[u8; 32],
    on_progress: Option<FetchProgressFn<'_>>,
) -> Result<(Vec<u8>, u64), BootError> {
    if let Some(patch) = patch {
        let patch_rel = patch.rel_path()?;
        for src in sources {
            let rebuilt = fetch_upstream_object_with_progress(src, &patch_rel, on_progress)
                .and_then(|wire| Ok((patch.apply(cas, &wire)?, wire.len() as u64)));
            match rebuilt {
                Ok((bytes, len)) if blake3::hash(&bytes).as_bytes() == expected_cid => {
                    return Ok((bytes, len));
                }
                Ok(_) => tracing::warn!("{src} ({patch_rel}): BLAKE3 mismatch after patching"),
                Err(e) => tracing::warn!("{src} ({patch_rel}): {e}"),
            }
        }
    }
    let bytes = fetch_from_any_verified_with_progress(sources, rel_path, expected_cid, on_progress)?;
    let len = bytes.len() as u64;
    Ok((bytes, len))
}

/// Garbage-collect unreferenced CAS blobs, EROFS images, and manifests not pinned in `watermark.json`.
pub fn gc_unpinned_store_objects(state_dir: &Path) -> Result<(usize, u64), BootError> {
    let wm = RollbackWatermark::load_or_init(state_dir)?;
    if wm.pinned.is_empty() {
        return Ok((0, 0));
    }

    let mut keep_root_cids = BTreeSet::new();
    let mut keep_blobs = BTreeSet::new();

    for pin in &wm.pinned {
        let root_hex = encode_hex(&pin.root_cid);
        let manifest_path = state_dir.join(format!("cache/uxp/manifests/{root_hex}.json"));
        let raw = fs::read(&manifest_path).map_err(|e| BootError::io(&manifest_path, e))?;
        let manifest: GenerationManifest = serde_json::from_slice(&raw)
            .map_err(|e| BootError::ReleaseFormat(format!("invalid local manifest: {e}")))?;

        let erofs_path = state_dir.join(format!("cache/uxp/images/{root_hex}.erofs"));
        let erofs_bytes = fs::read(&erofs_path).map_err(|e| BootError::io(&erofs_path, e))?;
        if blake3::hash(&erofs_bytes).as_bytes() != &pin.root_cid {
            return Err(BootError::IntegrityMismatch { cid: root_hex });
        }
        let erofs_cids = extract_cas_redirect_cids(&erofs_bytes)?;

        keep_root_cids.insert(root_hex);
        for b in manifest.blobs {
            keep_blobs.insert(b.cid.to_ascii_lowercase());
        }
        keep_blobs.extend(erofs_cids);
    }

    let (ext_erofs, ext_blobs) = crate::ext::collect_pinned_extension_objects(state_dir);
    keep_root_cids.extend(ext_erofs);
    keep_blobs.extend(ext_blobs);

    let mut removed_count = 0usize;
    let mut freed_bytes = 0u64;

    let blobs_root = state_dir.join("cache/uxp/blobs");
    if blobs_root.exists() {
        for shard_entry in fs::read_dir(&blobs_root).map_err(|e| BootError::io(&blobs_root, e))? {
            let shard_entry = shard_entry.map_err(|e| BootError::io(&blobs_root, e))?;
            if !shard_entry.path().is_dir() {
                continue;
            }
            for blob_entry in
                fs::read_dir(shard_entry.path()).map_err(|e| BootError::io(shard_entry.path(), e))?
            {
                let blob_entry =
                    blob_entry.map_err(|e| BootError::io(shard_entry.path(), e))?;
                let Some(name) = blob_entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                if !keep_blobs.contains(&name) {
                    let size = blob_entry.metadata().map(|m| m.len()).unwrap_or(0);
                    fs::remove_file(blob_entry.path())
                        .map_err(|e| BootError::io(blob_entry.path(), e))?;
                    removed_count += 1;
                    freed_bytes += size;
                }
            }
        }
    }

    for subdir in ["cache/uxp/images", "cache/uxp/manifests"] {
        let dir = state_dir.join(subdir);
        if !dir.exists() {
            continue;
        }
        for entry in fs::read_dir(&dir).map_err(|e| BootError::io(&dir, e))? {
            let entry = entry.map_err(|e| BootError::io(&dir, e))?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let stem = name
                .strip_suffix(".erofs.gz")
                .or_else(|| name.strip_suffix(".json.gz"))
                .or_else(|| name.strip_suffix(".erofs"))
                .or_else(|| name.strip_suffix(".json"));
            if let Some(cid_hex) = stem
                && cid_hex.len() == 64
                && !keep_root_cids.contains(cid_hex)
            {
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                fs::remove_file(entry.path()).map_err(|e| BootError::io(entry.path(), e))?;
                removed_count += 1;
                freed_bytes += size;
            }
        }
    }

    Ok((removed_count, freed_bytes))
}

pub fn update_status_path(state_dir: &Path) -> PathBuf {
    state_dir.join("cache/uxp/db/update-status.json")
}

pub fn write_update_status(
    state_dir: &Path,
    status: &UpdateStatusSnapshot,
) -> Result<(), BootError> {
    atomic_write_json(&update_status_path(state_dir), status)?;
    let run_status = Path::new("/run/minos/update-status.json");
    if let Some(parent) = run_status.parent()
        && parent.exists()
    {
        let _ = atomic_write_json(run_status, status);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bless::{BlessOptions, bless_generation};
    use tempfile::TempDir;

    /// Bytes zstd cannot compress, different for each seed.
    fn noise(seed: u8, len: usize) -> Vec<u8> {
        let mut out = vec![0; len];
        blake3::Hasher::new_keyed(&[seed; 32])
            .finalize_xof()
            .fill(&mut out);
        out
    }

    /// A minimal PE image with `.linux` and `.initrd` sections and `extra` trailing bytes.
    fn boot_image(kernel: &[u8], initrd: &[u8], extra: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; 0x100];
        out[0x3c] = 0x40;
        out[0x40..0x44].copy_from_slice(b"PE\0\0");
        out[0x46] = 2;
        let mut start = out.len();
        for (header, name, data) in [(0x58, &b".linux"[..], kernel), (0x80, b".initrd", initrd)] {
            out[header..header + name.len()].copy_from_slice(name);
            let len = (data.len() as u32).to_le_bytes();
            out[header + 8..header + 12].copy_from_slice(&len);
            out[header + 16..header + 20].copy_from_slice(&len);
            out[header + 20..header + 24].copy_from_slice(&(start as u32).to_le_bytes());
            start += data.len();
        }
        [&out, kernel, initrd, extra].concat()
    }

    #[test]
    fn patches_shrink_updates_and_bad_patches_fall_back_to_whole_files() {
        let tmp = TempDir::new().unwrap();
        let repo_dir = tmp.path().join("repo");
        let store_root = tmp.path().join("nix/store");
        let seed = [0x51; 32];
        let kernel = noise(1, 300_000);

        let publish = |generation: u64| {
            let mut app = noise(2, 400_000);
            app[200_000] ^= generation as u8;
            let mut initrd = noise(3, 500_000);
            initrd[100_000] ^= generation as u8;
            let package = store_root.join(format!("{generation}{generation}{generation}-app"));
            fs::create_dir_all(&package).unwrap();
            fs::write(package.join("app"), &app).unwrap();
            fs::write(package.join("kernel"), &kernel).unwrap();
            fs::write(package.join("initrd"), &initrd).unwrap();
            fs::write(package.join("text"), vec![generation as u8; 300_000]).unwrap();
            let uki = tmp.path().join("uki.efi");
            let rescue = tmp.path().join("rescue.efi");
            let cmdline = format!("gen={generation}");
            fs::write(&uki, boot_image(&kernel, &initrd, cmdline.as_bytes())).unwrap();
            fs::write(&rescue, boot_image(&kernel, &initrd, b"rescue")).unwrap();
            publish_release(&PublishOptions {
                repo_dir: repo_dir.clone(),
                store_root: store_root.clone(),
                store_paths: vec![package],
                uki_path: uki,
                rescue_uki_path: Some(rescue),
                generation,
                channel: "stable".into(),
                arch: "x86_64-linux".into(),
                publisher_seed: seed,
                timestamp: 1000 * generation,
            })
            .unwrap()
        };
        let pull = |device: &str, generation: u64| {
            let result = pull_and_stage_update(&PullUpdateOptions {
                state_dir: tmp.path().join(device).join("state"),
                esp_dir: tmp.path().join(device).join("esp"),
                uxp_root: None,
                sources: vec![repo_dir.to_string_lossy().into()],
                channel: "stable".into(),
                arch: "x86_64-linux".into(),
                trusted_keys: vec![public_key_from_seed(&seed)],
                current_generation: None,
                hydrate_all_blobs: true,
                verify_cached_blobs: false,
                now: 1000 * generation + 10,
            })
            .unwrap();
            assert_eq!(result.checked_generation, generation);
            assert!(result.staged.is_some());
            result
        };

        publish(1);
        let first = pull("steady", 1);
        assert!(first.delta_bytes_fetched >= 1_500_000);
        pull("skips", 1);

        // Whole boot images are gone from the repository, so they can only come from patches.
        publish(2);
        let hide = |generation: u64| {
            for name in [format!("minos-gen{generation}"), "minos-rescue".into()] {
                fs::remove_file(repo_dir.join(format!("ukis/{name}.efi"))).unwrap();
            }
        };
        hide(2);
        let second = pull("steady", 2);
        assert_eq!((second.delta_blobs_fetched, second.reused_blobs), (3, 1));
        assert!(second.delta_bytes_fetched < 5_000, "{second:?}");

        // A device that skipped generation 2 patches straight from generation 1.
        publish(3);
        hide(3);
        assert!(pull("skips", 3).delta_bytes_fetched < 5_000);

        // An old blob missing from the repository does not block the next release.
        let mut old_app = noise(2, 400_000);
        old_app[200_000] ^= 3;
        let old_cid = blake3::hash(&old_app).to_hex().to_string();
        fs::remove_file(CasStore::new(repo_dir.join("blobs")).blob_path(&old_cid)).unwrap();

        // Damaged patches cost bandwidth, not correctness.
        publish(4);
        let mut damaged = 0;
        for shard in fs::read_dir(repo_dir.join("patches")).unwrap() {
            for patch in fs::read_dir(shard.unwrap().path()).unwrap() {
                fs::write(patch.unwrap().path(), b"garbage").unwrap();
                damaged += 1;
            }
        }
        assert!(damaged > 0);
        assert!(pull("steady", 4).delta_bytes_fetched >= 1_200_000);
        let cas = CasStore::new(tmp.path().join("steady/state/cache/uxp/blobs"));
        let mut app = noise(2, 400_000);
        app[200_000] ^= 4;
        assert!(cas.read_verified_blob(blake3::hash(&app).as_bytes()).is_ok());
    }

    #[test]
    fn end_to_end_publish_hybrid_delta_pull_stage_bless_and_gc() {
        let tmp = TempDir::new().unwrap();
        let store_root = tmp.path().join("nix/store");
        let repo_dir = tmp.path().join("repo");
        let uxp_root = tmp.path().join("uxp");
        let peer_os_dir = uxp_root.join("dev/builder/fs/os");
        let state_dir = tmp.path().join("mnt/state");
        let esp_dir = tmp.path().join("boot");

        let seed = [0x44; 32];
        let pubkey = public_key_from_seed(&seed);

        // Build Generation 1 store closure (shared base blob + gen1-only blob)
        let pkg_base = store_root.join("111-glibc-2.40");
        let pkg_app_v1 = store_root.join("222-minos-shell-1.0");
        fs::create_dir_all(&pkg_base).unwrap();
        fs::create_dir_all(&pkg_app_v1).unwrap();
        fs::write(pkg_base.join("libc.so"), vec![0xaa; 8192]).unwrap();
        fs::write(pkg_app_v1.join("shell"), vec![0xbb; 4096]).unwrap();

        let uki1 = tmp.path().join("uki1.efi");
        fs::write(&uki1, b"signed-uki-gen-1-pe-binary").unwrap();

        let pub1 = publish_release(&PublishOptions {
            repo_dir: repo_dir.clone(),
            store_root: store_root.clone(),
            store_paths: vec![pkg_base.clone(), pkg_app_v1.clone()],
            uki_path: uki1,
            rescue_uki_path: None,
            generation: 1,
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            publisher_seed: seed,
            timestamp: 1000,
        })
        .unwrap();
        assert_eq!(pub1.blob_count, 2);

        // Client pulls & stages Gen 1, then blesses Gen 1
        let pull1 = pull_and_stage_update(&PullUpdateOptions {
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            uxp_root: None,
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: None,
            hydrate_all_blobs: true,
            verify_cached_blobs: false,
            now: 1010,
        })
        .unwrap();
        assert_eq!(pull1.delta_blobs_fetched, 2);
        assert_eq!(pull1.reused_blobs, 0);
        bless_generation(&BlessOptions {
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            generation: 1,
        })
        .unwrap();

        // Publish Generation 2 (keeps `pkg_base` 8 KiB unchanged, updates `minos-shell` to v2!)
        let pkg_app_v2 = store_root.join("333-minos-shell-2.0");
        fs::create_dir_all(&pkg_app_v2).unwrap();
        fs::write(pkg_app_v2.join("shell"), vec![0xcc; 6144]).unwrap();
        let uki2 = tmp.path().join("uki2.efi");
        fs::write(&uki2, b"signed-uki-gen-2-pe-binary").unwrap();

        publish_release(&PublishOptions {
            repo_dir: repo_dir.clone(),
            store_root: store_root.clone(),
            store_paths: vec![pkg_base.clone(), pkg_app_v2.clone()],
            uki_path: uki2,
            rescue_uki_path: None,
            generation: 2,
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            publisher_seed: seed,
            timestamp: 2000,
        })
        .unwrap();

        // Expose repo on LAN UXP peer `/uxp/dev/builder/fs/os` -> hybrid discovery picks UXP peer first!
        fs::create_dir_all(peer_os_dir.parent().unwrap()).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&repo_dir, &peer_os_dir).unwrap();

        let pull2 = pull_and_stage_update(&PullUpdateOptions {
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            uxp_root: Some(uxp_root.clone()),
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: Some(1),
            hydrate_all_blobs: true,
            verify_cached_blobs: false,
            now: 2010,
        })
        .unwrap();

        // Verified delta behavior: reused `libc.so` (1 blob), fetched only `minos-shell-2.0` (1 blob = 6144 B)!
        assert!(pull2.source_used.contains("dev/builder/fs/os"));
        assert_eq!(pull2.reused_blobs, 1);
        assert_eq!(pull2.delta_blobs_fetched, 1);
        assert_eq!(pull2.delta_bytes_fetched, 6144);
        assert!(esp_dir.join("EFI/Linux/minos-gen1.efi").exists());
        assert!(esp_dir.join("EFI/Linux/minos-gen2+3.efi").exists());

        // Publish & stage & bless Generation 3 -> unpins Gen 1, then GC reclaims Gen 1's exclusive blob!
        let pkg_app_v3 = store_root.join("444-minos-shell-3.0");
        fs::create_dir_all(&pkg_app_v3).unwrap();
        fs::write(pkg_app_v3.join("shell"), vec![0xdd; 5120]).unwrap();
        let uki3 = tmp.path().join("uki3.efi");
        fs::write(&uki3, b"signed-uki-gen-3-pe-binary").unwrap();

        bless_generation(&BlessOptions {
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            generation: 2,
        })
        .unwrap();

        publish_release(&PublishOptions {
            repo_dir: repo_dir.clone(),
            store_root: store_root.clone(),
            store_paths: vec![pkg_base, pkg_app_v3],
            uki_path: uki3,
            rescue_uki_path: None,
            generation: 3,
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            publisher_seed: seed,
            timestamp: 3000,
        })
        .unwrap();

        pull_and_stage_update(&PullUpdateOptions {
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            uxp_root: Some(uxp_root),
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: Some(2),
            hydrate_all_blobs: true,
            verify_cached_blobs: false,
            now: 3010,
        })
        .unwrap();

        bless_generation(&BlessOptions {
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            generation: 3,
        })
        .unwrap();

        // bless_generation automatically ran GC and reclaimed Gen 1's exclusive EROFS, manifest, and blob!
        assert!(
            !state_dir
                .join(format!("cache/uxp/images/{}.erofs", pub1.root_cid_hex))
                .exists(),
            "Gen 1 EROFS should be garbage-collected upon blessing Gen 3"
        );
        let gen1_exclusive_cid = encode_hex(blake3::hash(&vec![0xbb; 4096]).as_bytes());
        let cas_local = CasStore::new(state_dir.join("cache/uxp/blobs"));
        assert!(
            !cas_local.blob_path(&gen1_exclusive_cid).exists(),
            "Gen 1 exclusive blob should be garbage-collected upon blessing Gen 3"
        );
        // Shared base blob (`libc.so`) is still pinned by Gen 2 and Gen 3!
        let shared_cid = encode_hex(blake3::hash(&vec![0xaa; 8192]).as_bytes());
        assert!(
            cas_local.blob_path(&shared_cid).exists(),
            "Shared blob must remain intact"
        );

        // Second GC pass is idempotent (0 remaining orphans).
        let (removed, _freed) = gc_unpinned_store_objects(&state_dir).unwrap();
        assert_eq!(removed, 0);
    }

    #[test]
    fn pull_and_stage_update_rejects_forged_empty_or_extra_blob_manifest() {
        let tmp = TempDir::new().unwrap();
        let store_root = tmp.path().join("nix/store");
        let repo_dir = tmp.path().join("repo");
        let state_dir = tmp.path().join("mnt/state");
        let esp_dir = tmp.path().join("boot");

        let seed = [0x51; 32];
        let pubkey = public_key_from_seed(&seed);

        let pkg = store_root.join("aaa-app-1.0");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("payload.bin"), vec![0xab; 4096]).unwrap();

        let uki = tmp.path().join("uki1.efi");
        fs::write(&uki, b"signed-uki-1").unwrap();

        let pub1 = publish_release(&PublishOptions {
            repo_dir: repo_dir.clone(),
            store_root,
            store_paths: vec![pkg],
            uki_path: uki,
            rescue_uki_path: None,
            generation: 1,
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            publisher_seed: seed,
            timestamp: 1000,
        })
        .unwrap();

        let manifest_path = repo_dir.join(format!("manifests/{}.json", pub1.root_cid_hex));
        let valid_manifest: GenerationManifest =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();

        // 1. Forge `"blobs": []` while ChannelHead, EROFS, and UKI signatures remain valid.
        let mut empty_manifest = valid_manifest.clone();
        empty_manifest.blobs.clear();
        atomic_write_json(&manifest_path, &empty_manifest).unwrap();

        let err_empty = pull_and_stage_update(&PullUpdateOptions {
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            uxp_root: None,
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: None,
            hydrate_all_blobs: true,
            verify_cached_blobs: false,
            now: 1001,
        })
        .unwrap_err();
        assert!(matches!(err_empty, BootError::ReleaseFormat(_)));

        // 2. Forge an extra unreferenced junk blob CID in manifest.
        let mut extra_manifest = valid_manifest;
        extra_manifest.blobs.push(ManifestBlob {
            cid: encode_hex(blake3::hash(b"junk-unreferenced-blob").as_bytes()),
            size: 22,
        });
        atomic_write_json(&manifest_path, &extra_manifest).unwrap();

        let err_extra = pull_and_stage_update(&PullUpdateOptions {
            state_dir,
            esp_dir,
            uxp_root: None,
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: None,
            hydrate_all_blobs: true,
            verify_cached_blobs: false,
            now: 1002,
        })
        .unwrap_err();
        assert!(matches!(err_extra, BootError::ReleaseFormat(_)));
    }

    #[test]
    fn gc_normalizes_uppercase_manifests_and_fails_closed_when_pinned_artifact_missing() {
        let tmp = TempDir::new().unwrap();
        let store_root = tmp.path().join("nix/store");
        let repo_dir = tmp.path().join("repo");
        let state_dir = tmp.path().join("mnt/state");
        let esp_dir = tmp.path().join("boot");

        let seed = [0x52; 32];
        let pubkey = public_key_from_seed(&seed);

        let pkg = store_root.join("bbb-app-1.0");
        fs::create_dir_all(&pkg).unwrap();
        let active_bytes = vec![0xcd; 2048];
        fs::write(pkg.join("active.bin"), &active_bytes).unwrap();
        let active_cid = encode_hex(blake3::hash(&active_bytes).as_bytes());

        let uki = tmp.path().join("uki1.efi");
        fs::write(&uki, b"signed-uki-1").unwrap();

        let pub1 = publish_release(&PublishOptions {
            repo_dir: repo_dir.clone(),
            store_root,
            store_paths: vec![pkg],
            uki_path: uki,
            rescue_uki_path: None,
            generation: 1,
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            publisher_seed: seed,
            timestamp: 1000,
        })
        .unwrap();

        pull_and_stage_update(&PullUpdateOptions {
            state_dir: state_dir.clone(),
            esp_dir,
            uxp_root: None,
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: None,
            hydrate_all_blobs: true,
            verify_cached_blobs: false,
            now: 1001,
        })
        .unwrap();

        let cas = CasStore::new(state_dir.join("cache/uxp/blobs"));
        // Seed an unpinned orphan blob that should be deleted only when GC succeeds.
        let orphan_cid = encode_hex(&cas.write_verified_blob(b"orphan-garbage").unwrap());
        assert!(cas.blob_path(&orphan_cid).exists());

        // Rewrite local manifest with uppercase hex CIDs; GC must normalize and keep active_cid.
        let local_manifest_path =
            state_dir.join(format!("cache/uxp/manifests/{}.json", pub1.root_cid_hex));
        let mut local_manifest: GenerationManifest =
            serde_json::from_slice(&fs::read(&local_manifest_path).unwrap()).unwrap();
        for b in &mut local_manifest.blobs {
            b.cid = b.cid.to_ascii_uppercase();
        }
        atomic_write_json(&local_manifest_path, &local_manifest).unwrap();

        let (removed, _) = gc_unpinned_store_objects(&state_dir).unwrap();
        assert_eq!(removed, 1);
        assert!(!cas.blob_path(&orphan_cid).exists());
        assert!(cas.blob_path(&active_cid).exists());

        // Plant another orphan blob, then remove the active manifest -> GC must fail closed without deleting!
        let orphan2_cid = encode_hex(&cas.write_verified_blob(b"orphan-must-survive-err").unwrap());
        fs::remove_file(&local_manifest_path).unwrap();
        assert!(gc_unpinned_store_objects(&state_dir).is_err());
        assert!(cas.blob_path(&orphan2_cid).exists());
        assert!(cas.blob_path(&active_cid).exists());

        // Restore manifest, then corrupt/remove EROFS image -> GC must also fail closed!
        atomic_write_json(&local_manifest_path, &local_manifest).unwrap();
        let erofs_path = state_dir.join(format!("cache/uxp/images/{}.erofs", pub1.root_cid_hex));
        fs::write(&erofs_path, b"corrupt-erofs").unwrap();
        assert!(gc_unpinned_store_objects(&state_dir).is_err());
        assert!(cas.blob_path(&orphan2_cid).exists());
        assert!(cas.blob_path(&active_cid).exists());
    }

    #[test]
    fn pull_and_stage_update_verifies_signed_rescue_uki_and_rejects_tampering() {
        let tmp = TempDir::new().unwrap();
        let store_root = tmp.path().join("nix/store");
        let repo_dir = tmp.path().join("repo");
        let state_dir = tmp.path().join("mnt/state");
        let esp_dir = tmp.path().join("boot");

        let seed = [0x63; 32];
        let pubkey = public_key_from_seed(&seed);

        let pkg = store_root.join("ccc-app-1.0");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("hello.txt"), b"rescue-update-test").unwrap();

        let uki = tmp.path().join("uki1.efi");
        let rescue_uki = tmp.path().join("rescue.efi");
        fs::write(&uki, b"signed-uki-gen1").unwrap();
        fs::write(&rescue_uki, b"authentic-rescue-uki").unwrap();

        publish_release(&PublishOptions {
            repo_dir: repo_dir.clone(),
            store_root,
            store_paths: vec![pkg],
            uki_path: uki,
            rescue_uki_path: Some(rescue_uki),
            generation: 1,
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            publisher_seed: seed,
            timestamp: 2000,
        })
        .unwrap();

        // Tamper with `ukis/minos-rescue.efi` in the published repo -> update MUST be refused
        // before anything is staged onto the ESP.
        let repo_rescue_path = repo_dir.join("ukis/minos-rescue.efi");
        fs::write(&repo_rescue_path, b"evil-tampered-rescue-uki").unwrap();

        let err = pull_and_stage_update(&PullUpdateOptions {
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            uxp_root: None,
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: None,
            hydrate_all_blobs: true,
            verify_cached_blobs: false,
            now: 2001,
        })
        .unwrap_err();
        assert!(
            matches!(err, BootError::IntegrityMismatch { .. }),
            "expected IntegrityMismatch on tampered rescue UKI, got {err:?}"
        );
        assert!(!esp_dir.join("EFI/Linux/minos-rescue.efi").exists());
        assert!(!esp_dir.join("EFI/Linux/minos-gen1.efi").exists());

        // Restore authentic rescue UKI -> update succeeds and installs verified rescue UKI.
        fs::write(&repo_rescue_path, b"authentic-rescue-uki").unwrap();
        let res = pull_and_stage_update(&PullUpdateOptions {
            state_dir,
            esp_dir: esp_dir.clone(),
            uxp_root: None,
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: None,
            hydrate_all_blobs: true,
            verify_cached_blobs: false,
            now: 2002,
        })
        .unwrap();
        assert!(res.staged.is_some());
        assert_eq!(
            fs::read(esp_dir.join("EFI/Linux/minos-rescue.efi")).unwrap(),
            b"authentic-rescue-uki"
        );
    }

    #[test]
    fn a_computer_that_missed_the_new_key_still_finds_the_release_that_brings_it() {
        let tmp = TempDir::new().unwrap();
        let repo_dir = tmp.path().join("repo");
        let store_root = tmp.path().join("nix/store");
        let pkg = store_root.join("eee-pkg-1.0");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("file"), b"content").unwrap();
        let uki = tmp.path().join("uki.efi");
        fs::write(&uki, b"signed-uki").unwrap();
        let (old, new) = ([0x11; 32], [0x22; 32]);
        for (generation, seed) in [(1, old), (2, old), (3, new), (4, new)] {
            publish_release(&PublishOptions {
                repo_dir: repo_dir.clone(),
                store_root: store_root.clone(),
                store_paths: vec![pkg.clone()],
                uki_path: uki.clone(),
                rescue_uki_path: None,
                generation,
                channel: "stable".into(),
                arch: "x86_64-linux".into(),
                publisher_seed: seed,
                timestamp: 3000 + generation,
            })
            .unwrap();
        }
        let sources = [repo_dir.to_string_lossy().into_owned()];
        let newest = |seeds: &[[u8; 32]]| {
            let keys: Vec<_> = seeds.iter().map(public_key_from_seed).collect();
            let state = tmp.path().join("state");
            check_for_updates(&state, None, &sources, "stable", "x86_64-linux", &keys, 4000)
                .map(|found| found.unwrap().head.latest_generation)
        };
        assert_eq!(newest(&[old]).unwrap(), 2);
        assert_eq!(newest(&[old, new]).unwrap(), 4);
        assert_eq!(newest(&[new]).unwrap(), 4);
        assert!(matches!(newest(&[[0x33; 32]]), Err(BootError::InvalidSignature)));
    }

    #[test]
    fn publish_writes_gzipped_metadata_and_pull_verifies_gz_only_and_rejects_tampered_gz() {
        let tmp = TempDir::new().unwrap();
        let store_root = tmp.path().join("nix/store");
        let repo_dir = tmp.path().join("repo");
        let state_dir = tmp.path().join("mnt/state");
        let esp_dir = tmp.path().join("boot");

        let seed = [0x71; 32];
        let pubkey = public_key_from_seed(&seed);

        let pkg = store_root.join("ddd-repetitive-pkg-1.0");
        fs::create_dir_all(&pkg).unwrap();
        for idx in 0..24 {
            fs::write(
                pkg.join(format!("module-{idx:02}.bin")),
                vec![(idx as u8).wrapping_add(0x20); 8192],
            )
            .unwrap();
        }

        let uki = tmp.path().join("uki1.efi");
        fs::write(&uki, b"signed-uki-gz-test").unwrap();

        let pub1 = publish_release(&PublishOptions {
            repo_dir: repo_dir.clone(),
            store_root,
            store_paths: vec![pkg],
            uki_path: uki,
            rescue_uki_path: None,
            generation: 1,
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            publisher_seed: seed,
            timestamp: 3000,
        })
        .unwrap();

        let erofs_raw = repo_dir.join(format!("images/{}.erofs", pub1.root_cid_hex));
        let erofs_gz = repo_dir.join(format!("images/{}.erofs.gz", pub1.root_cid_hex));
        let mf_raw = repo_dir.join(format!("manifests/{}.json", pub1.root_cid_hex));
        let mf_gz = repo_dir.join(format!("manifests/{}.json.gz", pub1.root_cid_hex));

        assert!(erofs_raw.exists() && erofs_gz.exists());
        assert!(mf_raw.exists() && mf_gz.exists());
        assert!(
            fs::metadata(&erofs_gz).unwrap().len() < fs::metadata(&erofs_raw).unwrap().len(),
            "compressed EROFS metadata should be smaller than raw EROFS"
        );

        // Remove raw `.erofs` and `.json` so only `.erofs.gz` and `.json.gz` exist in the repo.
        let authentic_erofs_gz = fs::read(&erofs_gz).unwrap();
        fs::remove_file(&erofs_raw).unwrap();
        fs::remove_file(&mf_raw).unwrap();

        // Tamper with `.erofs.gz` using valid gzip bytes wrapping altered EROFS payload -> must fail closed!
        let forged_gz = gzip_compress_bytes(b"tampered-decompressed-erofs-payload").unwrap();
        fs::write(&erofs_gz, &forged_gz).unwrap();
        let err = pull_and_stage_update(&PullUpdateOptions {
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            uxp_root: None,
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: None,
            hydrate_all_blobs: true,
            verify_cached_blobs: false,
            now: 3001,
        })
        .unwrap_err();
        assert!(
            matches!(err, BootError::IntegrityMismatch { .. }),
            "expected IntegrityMismatch on tampered .erofs.gz, got {err:?}"
        );

        // Restore authentic `.erofs.gz` -> pull decompresses, verifies BLAKE3 root_cid, and stages cleanly!
        fs::write(&erofs_gz, &authentic_erofs_gz).unwrap();
        let pulled = pull_and_stage_update(&PullUpdateOptions {
            state_dir: state_dir.clone(),
            esp_dir,
            uxp_root: None,
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: None,
            hydrate_all_blobs: true,
            verify_cached_blobs: false,
            now: 3002,
        })
        .unwrap();
        assert!(pulled.staged.is_some());
        assert_eq!(pulled.delta_blobs_fetched, 24);
        assert!(
            state_dir
                .join(format!("cache/uxp/images/{}.erofs", pub1.root_cid_hex))
                .exists()
        );
    }

    #[test]
    fn fast_cache_scan_heals_size_mismatch_and_verify_cache_heals_same_size_corruption() {
        let tmp = TempDir::new().unwrap();
        let store_root = tmp.path().join("nix/store");
        let repo_dir = tmp.path().join("repo");
        let state_dir = tmp.path().join("mnt/state");
        let esp_dir = tmp.path().join("boot");

        let seed = [0x72; 32];
        let pubkey = public_key_from_seed(&seed);

        let pkg1 = store_root.join("eee-base-1.0");
        fs::create_dir_all(&pkg1).unwrap();
        let authentic_blob = vec![0x5a; 8192];
        fs::write(pkg1.join("lib.so"), &authentic_blob).unwrap();
        let blob_cid_hex = encode_hex(blake3::hash(&authentic_blob).as_bytes());

        // Seed local CAS cache prior to pull.
        ensure_state_layout(&state_dir).unwrap();
        let cas = CasStore::new(state_dir.join("cache/uxp/blobs"));
        cas.write_verified_blob(&authentic_blob).unwrap();
        let cached_path = cas.blob_path(&blob_cid_hex);

        // Truncate cached blob (wrong size): even fast mode (`verify_cached_blobs: false`) detects
        // `st_size != manifest.size` and re-fetches & heals the blob!
        fs::write(&cached_path, &authentic_blob[..100]).unwrap();

        let uki1 = tmp.path().join("uki1.efi");
        fs::write(&uki1, b"uki-gen1").unwrap();
        publish_release(&PublishOptions {
            repo_dir: repo_dir.clone(),
            store_root: store_root.clone(),
            store_paths: vec![pkg1.clone()],
            uki_path: uki1,
            rescue_uki_path: None,
            generation: 1,
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            publisher_seed: seed,
            timestamp: 4000,
        })
        .unwrap();

        let pull1 = pull_and_stage_update(&PullUpdateOptions {
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            uxp_root: None,
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: None,
            hydrate_all_blobs: true,
            verify_cached_blobs: false,
            now: 4001,
        })
        .unwrap();
        assert_eq!(pull1.delta_blobs_fetched, 1);
        assert_eq!(pull1.reused_blobs, 0);
        assert_eq!(fs::read(&cached_path).unwrap(), authentic_blob);

        bless_generation(&BlessOptions {
            state_dir: state_dir.clone(),
            esp_dir: esp_dir.clone(),
            generation: 1,
        })
        .unwrap();

        // Corrupt 1 byte in-place (preserving exact 8192-byte size), then publish Gen 2 and pull
        // with `verify_cached_blobs: true` (`--verify-cache`) -> detects BLAKE3 mismatch and heals!
        let mut same_size_corrupt = authentic_blob.clone();
        same_size_corrupt[42] ^= 0xff;
        fs::write(&cached_path, &same_size_corrupt).unwrap();

        let uki2 = tmp.path().join("uki2.efi");
        fs::write(&uki2, b"uki-gen2").unwrap();
        publish_release(&PublishOptions {
            repo_dir: repo_dir.clone(),
            store_root,
            store_paths: vec![pkg1],
            uki_path: uki2,
            rescue_uki_path: None,
            generation: 2,
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            publisher_seed: seed,
            timestamp: 4010,
        })
        .unwrap();

        let pull2 = pull_and_stage_update(&PullUpdateOptions {
            state_dir,
            esp_dir,
            uxp_root: None,
            sources: vec![repo_dir.to_string_lossy().into()],
            channel: "stable".into(),
            arch: "x86_64-linux".into(),
            trusted_keys: vec![pubkey],
            current_generation: Some(1),
            hydrate_all_blobs: true,
            verify_cached_blobs: true,
            now: 4011,
        })
        .unwrap();
        assert_eq!(pull2.delta_blobs_fetched, 1);
        assert_eq!(pull2.reused_blobs, 0);
        assert_eq!(fs::read(&cached_path).unwrap(), authentic_blob);
    }
}

//! Voice-first pipeline: PipeWire capture, live waveform sampling, on-demand local STT/TTS
//! model downloading (`whisper.cpp` + `piper`), UXP peer offload (`ipc/voice`), and spoken
//! consent parsing.
//!
//! Models are downloaded on first voice use into `$XDG_DATA_HOME/minos/voice/` rather than
//! baked into `/nix/store`, keeping the base OS closure compact.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const DEFAULT_WHISPER_MODEL_FILENAME: &str = "ggml-tiny.en.bin";
const DEFAULT_WHISPER_MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.en.bin";
const DEFAULT_WHISPER_MODEL_SHA256: &str =
    "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f";

const DEFAULT_PIPER_MODEL_FILENAME: &str = "en_US-lessac-medium.onnx";
const DEFAULT_PIPER_CONFIG_FILENAME: &str = "en_US-lessac-medium.onnx.json";
const DEFAULT_PIPER_MODEL_URL: &str =
    "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_US/lessac/medium/en_US-lessac-medium.onnx";
const DEFAULT_PIPER_MODEL_SHA256: &str =
    "5efe09e69902187827af646e1a6e9d269dee769f9877d17b16b1b46eeaaf019f";
const DEFAULT_PIPER_CONFIG_URL: &str =
    "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_US/lessac/medium/en_US-lessac-medium.onnx.json";

pub const MAX_VOICE_MODEL_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_VOICE_CONFIG_BYTES: usize = 1024 * 1024;

static TMP_PART_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceRoute {
    Local,
    Offloaded { peer: String },
}

impl VoiceRoute {
    pub fn label(&self) -> String {
        match self {
            VoiceRoute::Local => "Local".into(),
            VoiceRoute::Offloaded { peer } => format!("@{peer}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoicePeer {
    pub name: String,
    pub has_voice_service: bool,
    pub rtt_ms: u32,
    pub gpu_capable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceConsentReply {
    AllowOnce,
    AllowSession,
    Deny,
}

/// Select the best STT/TTS route: local-first, automatically offloading to the
/// lowest-RTT GPU-capable peer exposing `ipc/voice` when RTT <= `max_offload_rtt_ms`.
pub fn select_voice_route(peers: &[VoicePeer], max_offload_rtt_ms: u32) -> VoiceRoute {
    let best = peers
        .iter()
        .filter(|p| p.has_voice_service && p.gpu_capable && p.rtt_ms <= max_offload_rtt_ms)
        .min_by_key(|p| p.rtt_ms);

    match best {
        Some(peer) => VoiceRoute::Offloaded {
            peer: peer.name.clone(),
        },
        None => VoiceRoute::Local,
    }
}

fn tokenize_consent_words(transcript: &str) -> Vec<String> {
    transcript
        .split_whitespace()
        .filter_map(|raw| {
            let normalized = raw.replace('’', "'");
            let stripped = normalized
                .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'')
                .to_lowercase();
            if stripped.is_empty() {
                None
            } else {
                Some(stripped)
            }
        })
        .collect()
}

/// Parse short spoken replies when `minos-launcher` is paused on a Consent Card.
pub fn parse_voice_consent(transcript: &str) -> Option<VoiceConsentReply> {
    const NEGATION_TOKENS: &[&str] = &[
        "no", "not", "don't", "dont", "never", "deny", "cancel", "stop", "reject", "decline",
        "abort",
    ];

    let trimmed = transcript.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tokens = tokenize_consent_words(trimmed);
    if tokens.is_empty() {
        return None;
    }

    // Any negation token immediately denies, even if an affirmative word also appears.
    if tokens.iter().any(|t| NEGATION_TOKENS.contains(&t.as_str())) {
        return Some(VoiceConsentReply::Deny);
    }

    // Questions never grant consent.
    if trimmed.contains('?')
        || matches!(
            tokens.first().map(String::as_str),
            Some("what" | "why" | "how" | "which")
        )
    {
        return None;
    }

    let phrase = tokens.join(" ");
    match phrase.as_str() {
        "allow session"
        | "allow for session"
        | "allow this session"
        | "allow for this session"
        | "allow always"
        | "allow for 10 minutes"
        | "allow for ten minutes" => Some(VoiceConsentReply::AllowSession),
        "allow" | "allow once" | "yes" | "confirm" | "approve" | "go ahead" => {
            Some(VoiceConsentReply::AllowOnce)
        }
        _ => None,
    }
}

/// Return the user's persistent voice model cache directory (`~/.local/share/minos/voice`).
pub fn voice_models_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("MINOS_VOICE_MODELS_DIR") {
        return PathBuf::from(dir);
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("minos/voice");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".local/share/minos/voice")
}

/// Return the private runtime temporary directory for transient PipeWire WAV buffers.
pub fn voice_runtime_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("minos-voice");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join(".cache/minos-voice");
        }
    }
    #[cfg(unix)]
    let uid_tag = unsafe { libc::geteuid() };
    #[cfg(not(unix))]
    let uid_tag = 0u32;
    std::env::temp_dir().join(format!("minos-voice-{uid_tag}"))
}

fn ensure_private_dir_0700(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        match fs::symlink_metadata(dir) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(format!(
                        "refusing non-directory or symlink at {}",
                        dir.display()
                    ));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(dir)
                    .map_err(|err| format!("failed to create {}: {err}", dir.display()))?;
            }
            Err(e) => {
                return Err(format!("failed to inspect {}: {e}", dir.display()));
            }
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("failed setting 0700 on {}: {e}", dir.display()))?;
        let meta = fs::symlink_metadata(dir)
            .map_err(|e| format!("failed verifying {}: {e}", dir.display()))?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(format!("{} is not a real directory", dir.display()));
        }
        let euid = unsafe { libc::geteuid() };
        if meta.uid() != euid {
            return Err(format!(
                "{} is owned by uid {} (expected {euid})",
                dir.display(),
                meta.uid()
            ));
        }
        if (meta.mode() & 0o077) != 0 {
            return Err(format!(
                "{} has overly permissive mode {:o}",
                dir.display(),
                meta.mode() & 0o777
            ));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir).map_err(|e| format!("failed to create {}: {e}", dir.display()))
    }
}

fn ensure_voice_runtime_dir() -> Result<PathBuf, String> {
    let dir = voice_runtime_dir();
    ensure_private_dir_0700(&dir)?;
    Ok(dir)
}

fn create_private_file_0600(path: &Path) -> Result<File, String> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
        .map_err(|e| format!("failed creating private file {}: {e}", path.display()))
}

struct RemoveOnDrop(Option<PathBuf>);

impl RemoveOnDrop {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if let Some(ref p) = self.0 {
            let _ = fs::remove_file(p);
        }
    }
}

pub fn stt_model_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("MINOS_WHISPER_MODEL_PATH") {
        return PathBuf::from(explicit);
    }
    voice_models_dir().join(DEFAULT_WHISPER_MODEL_FILENAME)
}

pub fn tts_model_paths() -> (PathBuf, PathBuf) {
    if let Ok(explicit) = std::env::var("MINOS_PIPER_MODEL_PATH") {
        let onnx = PathBuf::from(&explicit);
        let cfg = PathBuf::from(format!("{explicit}.json"));
        return (onnx, cfg);
    }
    let dir = voice_models_dir();
    (
        dir.join(DEFAULT_PIPER_MODEL_FILENAME),
        dir.join(DEFAULT_PIPER_CONFIG_FILENAME),
    )
}

pub fn is_stt_model_cached() -> bool {
    let p = stt_model_path();
    p.exists() && p.metadata().map(|m| m.len() > 1024 * 1024).unwrap_or(false)
}

pub fn enforce_https_and_size(
    url: &str,
    content_length: Option<u64>,
    max_bytes: usize,
    allow_http_for_tests: bool,
) -> Result<(), String> {
    let allowed = url.starts_with("https://") || (allow_http_for_tests && url.starts_with("http://"));
    if !allowed {
        return Err(format!(
            "refusing insecure voice model URL (https:// required): {url}"
        ));
    }
    if let Some(len) = content_length
        && len > max_bytes as u64
    {
        return Err(format!(
            "voice model response size {len} bytes exceeds limit of {max_bytes} bytes"
        ));
    }
    Ok(())
}

pub fn format_sha256_hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn verify_sha256_hex(actual_hex: &str, expected_hex: &str) -> Result<(), String> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid expected SHA-256 hex digest".into());
    }
    let actual = actual_hex.trim().to_ascii_lowercase();
    if actual != expected {
        return Err(format!(
            "voice model SHA-256 mismatch: expected {expected}, got {actual}"
        ));
    }
    Ok(())
}

fn resolve_pinned_model_sha256(
    url: &str,
    default_url: &str,
    default_sha256: &str,
    env_var: &str,
) -> Result<String, String> {
    if let Ok(val) = std::env::var(env_var) {
        let trimmed = val.trim().to_string();
        if !trimmed.is_empty() {
            return Ok(trimmed);
        }
    }
    if url == default_url {
        Ok(default_sha256.to_string())
    } else {
        Err(format!(
            "{env_var} is required when overriding the default model URL"
        ))
    }
}

/// Ensure the local `whisper.cpp` model exists, downloading it atomically on first use.
pub async fn ensure_stt_model() -> Result<PathBuf, String> {
    let dest = stt_model_path();
    if is_stt_model_cached() {
        return Ok(dest);
    }
    let url = std::env::var("MINOS_WHISPER_MODEL_URL")
        .unwrap_or_else(|_| DEFAULT_WHISPER_MODEL_URL.to_string());
    let expected_sha = resolve_pinned_model_sha256(
        &url,
        DEFAULT_WHISPER_MODEL_URL,
        DEFAULT_WHISPER_MODEL_SHA256,
        "MINOS_WHISPER_MODEL_SHA256",
    )?;
    download_model_atomic(&url, &dest, MAX_VOICE_MODEL_BYTES, Some(&expected_sha), false).await?;
    Ok(dest)
}

/// Ensure the local `piper` TTS ONNX voice + JSON config exist, downloading on first use.
pub async fn ensure_tts_model() -> Result<PathBuf, String> {
    let (onnx, cfg) = tts_model_paths();
    if !onnx.exists() {
        let url = std::env::var("MINOS_PIPER_MODEL_URL")
            .unwrap_or_else(|_| DEFAULT_PIPER_MODEL_URL.to_string());
        let expected_sha = resolve_pinned_model_sha256(
            &url,
            DEFAULT_PIPER_MODEL_URL,
            DEFAULT_PIPER_MODEL_SHA256,
            "MINOS_PIPER_MODEL_SHA256",
        )?;
        download_model_atomic(&url, &onnx, MAX_VOICE_MODEL_BYTES, Some(&expected_sha), false).await?;
    }
    if !cfg.exists() {
        let url = std::env::var("MINOS_PIPER_CONFIG_URL")
            .unwrap_or_else(|_| DEFAULT_PIPER_CONFIG_URL.to_string());
        let expected_sha = std::env::var("MINOS_PIPER_CONFIG_SHA256")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        download_model_atomic(
            &url,
            &cfg,
            MAX_VOICE_CONFIG_BYTES,
            expected_sha.as_deref(),
            true,
        )
        .await?;
    }
    Ok(onnx)
}

async fn download_model_atomic(
    url: &str,
    dest: &Path,
    max_bytes: usize,
    expected_sha256: Option<&str>,
    require_json: bool,
) -> Result<(), String> {
    download_model_atomic_inner(url, dest, max_bytes, expected_sha256, require_json, false).await
}

async fn download_model_atomic_inner(
    url: &str,
    dest: &Path,
    max_bytes: usize,
    expected_sha256: Option<&str>,
    require_json: bool,
    allow_http_for_tests: bool,
) -> Result<(), String> {
    enforce_https_and_size(url, None, max_bytes, allow_http_for_tests)?;
    let parent = dest
        .parent()
        .ok_or_else(|| format!("destination {} has no parent directory", dest.display()))?;
    ensure_private_dir_0700(parent)?;

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("failed to download voice model from {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "voice model download failed with HTTP {} ({url})",
            resp.status()
        ));
    }
    enforce_https_and_size(url, resp.content_length(), max_bytes, allow_http_for_tests)?;

    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("model");
    let seq = TMP_PART_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{file_name}.part.{}.{seq}", std::process::id()));
    let mut file = create_private_file_0600(&tmp)?;
    let mut cleanup = RemoveOnDrop::new(tmp.clone());

    let mut hasher = Sha256::new();
    let mut total_bytes: usize = 0;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("failed reading voice model stream: {e}"))?
    {
        total_bytes = total_bytes
            .checked_add(chunk.len())
            .ok_or_else(|| "voice model download size overflow".to_string())?;
        if total_bytes > max_bytes {
            return Err(format!(
                "voice model stream exceeded {max_bytes} byte limit"
            ));
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .map_err(|e| format!("failed writing {}: {e}", tmp.display()))?;
    }
    file.flush()
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("failed syncing {}: {e}", tmp.display()))?;
    drop(file);

    let actual_hex = format_sha256_hex(&hasher.finalize());
    if let Some(expected) = expected_sha256 {
        verify_sha256_hex(&actual_hex, expected)?;
    }
    if require_json {
        let raw = fs::read(&tmp)
            .map_err(|e| format!("failed reading config {}: {e}", tmp.display()))?;
        serde_json::from_slice::<serde_json::Value>(&raw)
            .map_err(|e| format!("voice config at {url} is not valid JSON: {e}"))?;
    }

    fs::rename(&tmp, dest).map_err(|e| format!("failed finalizing {}: {e}", dest.display()))?;
    cleanup.disarm();
    Ok(())
}

/// Discover voice-capable fabric peers visible under `/uxp/dev/*`.
pub fn discover_voice_peers(uxp_root: &Path) -> Vec<VoicePeer> {
    let mut peers = Vec::new();
    let dev_dir = uxp_root.join("dev");
    let Ok(entries) = fs::read_dir(dev_dir) else {
        return peers;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let info_str = fs::read_to_string(path.join("sys/info")).unwrap_or_default();
        let has_voice = path.join("ipc/voice").exists() || info_str.contains("\"voice\":true");
        let gpu_capable = info_str.contains("gpu")
            || info_str.contains("cuda")
            || info_str.contains("rocm")
            || info_str.contains("metal")
            || name.contains("builder");
        let rtt_ms = fs::read_to_string(path.join("sys/rtt_ms"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(15);
        peers.push(VoicePeer {
            name,
            has_voice_service: has_voice,
            rtt_ms,
            gpu_capable,
        });
    }
    peers
}

/// Active PipeWire microphone capture session (`pw-record` -> 16 kHz mono 16-bit WAV).
pub struct VoiceRecorder {
    child: Child,
    wav_path: PathBuf,
    stopped: bool,
    delete_on_drop: bool,
}

impl VoiceRecorder {
    pub fn start() -> Result<Self, String> {
        let dir = ensure_voice_runtime_dir()?;
        let wav_path = dir.join("voice-input.wav");
        let _ = fs::remove_file(&wav_path);
        // Pre-create with mode 0600 inside the 0700 runtime directory.
        drop(create_private_file_0600(&wav_path)?);

        let child = Command::new("pw-record")
            .args([
                "--format=s16",
                "--rate=16000",
                "--channels=1",
            ])
            .arg(&wav_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                let _ = fs::remove_file(&wav_path);
                format!(
                    "Unable to start PipeWire microphone capture (`pw-record`): {e}"
                )
            })?;

        Ok(Self {
            child,
            wav_path,
            stopped: false,
            delete_on_drop: true,
        })
    }

    pub fn wav_path(&self) -> &Path {
        &self.wav_path
    }

    /// Sample the tail of the growing 16-bit PCM WAV file into an 8-bar Unicode waveform pill.
    pub fn sample_waveform(&self) -> String {
        sample_wav_waveform_bars(&self.wav_path).unwrap_or_else(|| "▂▃▅▃▂▁▂▃".into())
    }

    fn terminate_child(&mut self) {
        if self.stopped {
            return;
        }
        #[cfg(unix)]
        {
            let pid = self.child.id().to_string();
            let _ = Command::new("kill").args(["-INT", &pid]).status();
        }
        for _ in 0..30 {
            if let Ok(Some(_)) = self.child.try_wait() {
                self.stopped = true;
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stopped = true;
    }

    /// Gracefully stop `pw-record` (`SIGINT` finalizes the WAV header) and return the WAV path.
    pub fn stop(mut self) -> Result<PathBuf, String> {
        self.terminate_child();
        self.delete_on_drop = false;
        Ok(self.wav_path.clone())
    }

    /// Stop recording and immediately delete the temporary WAV file.
    pub fn cancel(mut self) {
        self.terminate_child();
        self.delete_on_drop = true;
        let _ = fs::remove_file(&self.wav_path);
    }
}

impl Drop for VoiceRecorder {
    fn drop(&mut self) {
        self.terminate_child();
        if self.delete_on_drop {
            let _ = fs::remove_file(&self.wav_path);
        }
    }
}

/// Compute an 8-column Unicode waveform (`▁`..`█`) from the latest 16-bit PCM samples of `wav_path`.
pub fn sample_wav_waveform_bars(wav_path: &Path) -> Option<String> {
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let mut f = File::open(wav_path).ok()?;
    let len = f.metadata().ok()?.len();
    if len <= 60 {
        return None;
    }
    let window = 4096u64.min(len.saturating_sub(44)) & !1;
    if window < 16 {
        return None;
    }
    f.seek(SeekFrom::End(-(window as i64))).ok()?;
    let mut buf = vec![0u8; window as usize];
    f.read_exact(&mut buf).ok()?;

    let samples: Vec<i16> = buf
        .chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect();
    let bucket_len = (samples.len() / 8).max(1);
    let mut out = String::with_capacity(24);
    for b in 0..8 {
        let slice = &samples[(b * bucket_len).min(samples.len())..((b + 1) * bucket_len).min(samples.len())];
        if slice.is_empty() {
            out.push('▁');
            continue;
        }
        let sum_sq: f64 = slice.iter().map(|&s| (s as f64) * (s as f64)).sum();
        let rms = (sum_sq / slice.len() as f64).sqrt();
        // Normalize conversational speech (~300..9000 RMS on 16-bit PCM) across 0..=7
        let norm = ((rms / 6500.0).sqrt().clamp(0.0, 1.0) * 7.0).round() as usize;
        out.push(BARS[norm.min(7)]);
    }
    Some(out)
}

/// Transcribe recorded 16 kHz WAV audio: tries UXP peer offload first when `allow_remote_offload`
/// is `true` and `route` is `VoiceRoute::Offloaded`, falling back seamlessly to local `whisper.cpp`
/// (auto-downloading the SHA-256-verified `ggml-tiny.en.bin` on first use).
///
/// Always deletes `wav_path` immediately once transcription finishes or fails.
pub async fn transcribe_recorded_wav(
    wav_path: &Path,
    route: &VoiceRoute,
    agent_sock: &Path,
    allow_remote_offload: bool,
) -> Result<(String, Option<String>), String> {
    let _wav_cleanup = RemoveOnDrop::new(wav_path.to_path_buf());
    let meta = fs::metadata(wav_path)
        .map_err(|e| format!("recorded audio missing at {}: {e}", wav_path.display()))?;
    if meta.len() <= 128 {
        return Err("No microphone audio captured (check your input device in COSMIC Sound settings).".into());
    }

    // Why the peer refused, so the user learns it even though the local fallback works.
    let mut notice = None;
    if allow_remote_offload && let VoiceRoute::Offloaded { peer } = route {
        match try_offload_transcribe_via_uxp(wav_path, peer, agent_sock) {
            Ok(remote_text) if !remote_text.trim().is_empty() => {
                return Ok((clean_whisper_transcript(&remote_text), None));
            }
            Ok(_) => {}
            Err(error) => notice = uxp_mcp_bridge::consent::explain_error(&error, peer),
        }
    }

    let model_path = ensure_stt_model().await?;
    let wav = wav_path.to_path_buf();
    tokio::task::spawn_blocking(move || run_local_whisper(&model_path, &wav))
        .await
        .map_err(|e| format!("STT worker error: {e}"))?
        .map(|text| (text, notice))
}

fn try_offload_transcribe_via_uxp(
    wav_path: &Path,
    peer: &str,
    agent_sock: &Path,
) -> Result<String, String> {
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let audio = fs::read(wav_path).map_err(|e| e.to_string())?;
        let mut stream = UnixStream::connect(agent_sock).map_err(|e| e.to_string())?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(4)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(4)));
        let req = serde_json::json!({
            "cmd": "write",
            "peer": peer,
            "path": "ipc/voice/transcribe",
            "data_b64": B64.encode(&audio),
        });
        let mut line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
        line.push('\n');
        stream.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
        let mut reply = String::new();
        BufReader::new(stream)
            .read_line(&mut reply)
            .map_err(|e| e.to_string())?;
        let parsed: serde_json::Value = serde_json::from_str(reply.trim()).map_err(|e| e.to_string())?;
        if parsed.get("ok").and_then(|v| v.as_bool()) == Some(true)
            && let Some(b64) = parsed
                .get("result")
                .and_then(|r| r.get("data_b64"))
                .and_then(|v| v.as_str())
            && let Ok(bytes) = B64.decode(b64)
            && let Ok(txt) = String::from_utf8(bytes)
        {
            return Ok(txt);
        }
        if let Some(error) = parsed.get("error").and_then(|v| v.as_str()) {
            return Err(error.to_string());
        }
    }
    #[cfg(not(unix))]
    let _ = (wav_path, peer, agent_sock);
    Err("UXP voice offload unavailable".into())
}

fn run_local_whisper(model_path: &Path, wav_path: &Path) -> Result<String, String> {
    let candidates = ["whisper-cli", "whisper-cpp", "whisper"];
    let mut last_err = String::new();

    for bin in candidates {
        match Command::new(bin)
            .arg("-m")
            .arg(model_path)
            .arg("-f")
            .arg(wav_path)
            .arg("-nt")
            .arg("-np")
            .output()
        {
            Ok(out) if out.status.success() => {
                let raw = String::from_utf8_lossy(&out.stdout);
                let cleaned = clean_whisper_transcript(&raw);
                if cleaned.is_empty() {
                    return Err("Didn't catch any speech — try speaking a bit louder.".into());
                }
                return Ok(cleaned);
            }
            Ok(out) => {
                last_err = format!(
                    "{bin} exited with {}: {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => last_err = format!("{bin} failed: {e}"),
        }
    }

    if last_err.is_empty() {
        Err("Local speech recognizer (`whisper-cli` / `whisper-cpp`) is not installed in PATH.".into())
    } else {
        Err(last_err)
    }
}

pub fn clean_whisper_transcript(raw: &str) -> String {
    let mut parts = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Strip bracketed non-speech markers like `[BLANK_AUDIO]`, `(music)`, `[silence]`
        if (trimmed.starts_with('[') && trimmed.ends_with(']'))
            || (trimmed.starts_with('(') && trimmed.ends_with(')'))
        {
            continue;
        }
        let cleaned = trimmed
            .replace("[BLANK_AUDIO]", "")
            .replace("(blank audio)", "")
            .trim()
            .to_string();
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
    }
    parts.join(" ")
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Resolve `piper` strictly from `MINOS_PIPER_BIN` or `PATH` (packaged by NixOS).
pub fn resolve_piper_bin() -> Result<PathBuf, String> {
    if let Ok(explicit) = std::env::var("MINOS_PIPER_BIN") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if is_executable_file(&path) {
                return Ok(path);
            }
            return Err(format!(
                "MINOS_PIPER_BIN ({}) is not an executable file",
                path.display()
            ));
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("piper");
            if is_executable_file(&candidate) {
                return Ok(candidate);
            }
        }
    }
    Err("`piper` TTS executable not found in MINOS_PIPER_BIN or PATH (must be packaged by NixOS)".into())
}

/// Speak a short plain-text confirmation aloud using the NixOS-packaged `piper` + PipeWire
/// `pw-play` (with SHA-256-verified ONNX voice downloaded on first use).
pub async fn speak_reply_best_effort(text: String) {
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    let piper_bin = match resolve_piper_bin() {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "TTS unavailable");
            return;
        }
    };
    let onnx_path = match ensure_tts_model().await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "TTS voice model unavailable");
            return;
        }
    };
    let runtime_dir = match ensure_voice_runtime_dir() {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, "voice runtime directory unavailable");
            return;
        }
    };
    let out_wav = runtime_dir.join("voice-reply.wav");
    let _ = tokio::task::spawn_blocking(move || {
        let _ = fs::remove_file(&out_wav);
        if create_private_file_0600(&out_wav).is_err() {
            return;
        }
        let _cleanup = RemoveOnDrop::new(out_wav.clone());
        let Ok(mut child) = Command::new(&piper_bin)
            .arg("--model")
            .arg(&onnx_path)
            .arg("--output_file")
            .arg(&out_wav)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(trimmed.as_bytes());
            let _ = stdin.write_all(b"\n");
        }
        if child.wait().map(|s| s.success()).unwrap_or(false) {
            let _ = Command::new("pw-play")
                .arg(&out_wav)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn offloads_to_fastest_gpu_peer_within_rtt_else_stays_local() {
        let peers = vec![
            VoicePeer {
                name: "watch".into(),
                has_voice_service: false,
                rtt_ms: 4,
                gpu_capable: false,
            },
            VoicePeer {
                name: "builder".into(),
                has_voice_service: true,
                rtt_ms: 12,
                gpu_capable: true,
            },
            VoicePeer {
                name: "cloud-node".into(),
                has_voice_service: true,
                rtt_ms: 140,
                gpu_capable: true,
            },
        ];

        assert_eq!(
            select_voice_route(&peers, 50),
            VoiceRoute::Offloaded {
                peer: "builder".into()
            }
        );
        assert_eq!(select_voice_route(&peers, 5), VoiceRoute::Local);
    }

    #[test]
    fn parses_spoken_consent_replies_with_punctuation() {
        assert_eq!(parse_voice_consent("Allow."), Some(VoiceConsentReply::AllowOnce));
        assert_eq!(parse_voice_consent("yes"), Some(VoiceConsentReply::AllowOnce));
        assert_eq!(parse_voice_consent("allow once"), Some(VoiceConsentReply::AllowOnce));
        assert_eq!(parse_voice_consent("confirm!"), Some(VoiceConsentReply::AllowOnce));
        assert_eq!(parse_voice_consent("approve"), Some(VoiceConsentReply::AllowOnce));
        assert_eq!(
            parse_voice_consent("allow for session"),
            Some(VoiceConsentReply::AllowSession)
        );
        assert_eq!(
            parse_voice_consent("allow this session"),
            Some(VoiceConsentReply::AllowSession)
        );
        assert_eq!(
            parse_voice_consent("allow always"),
            Some(VoiceConsentReply::AllowSession)
        );
        assert_eq!(
            parse_voice_consent("allow for 10 minutes!"),
            Some(VoiceConsentReply::AllowSession)
        );
        // Negation & question hardening:
        assert_eq!(
            parse_voice_consent("don't allow this session"),
            Some(VoiceConsentReply::Deny)
        );
        assert_eq!(
            parse_voice_consent("never approve"),
            Some(VoiceConsentReply::Deny)
        );
        assert_eq!(
            parse_voice_consent("what is this session?"),
            None
        );
        assert_eq!(
            parse_voice_consent("why would I allow this session"),
            None
        );
        assert_eq!(parse_voice_consent("Cancel!"), Some(VoiceConsentReply::Deny));
        assert_eq!(parse_voice_consent("hmm wait"), None);
    }

    #[test]
    fn verify_sha256_hex_and_enforce_https_and_size() {
        let digest = format_sha256_hex(&Sha256::digest(b"hello minos"));
        assert!(verify_sha256_hex(&digest, &digest.to_uppercase()).is_ok());
        assert!(verify_sha256_hex(&digest, &"0".repeat(64)).is_err());
        assert!(verify_sha256_hex(&digest, "not-hex").is_err());

        assert!(enforce_https_and_size("https://example.org/model.bin", Some(1024), 2048, false).is_ok());
        assert!(enforce_https_and_size("http://example.org/model.bin", Some(1024), 2048, false).is_err());
        assert!(enforce_https_and_size("http://127.0.0.1:8080/model.bin", Some(1024), 2048, true).is_ok());
        assert!(
            enforce_https_and_size(
                "https://example.org/model.bin",
                Some((MAX_VOICE_MODEL_BYTES as u64) + 1),
                MAX_VOICE_MODEL_BYTES,
                false
            )
            .is_err()
        );
    }

    #[test]
    fn resolve_piper_bin_fails_cleanly_without_download_and_accepts_executable() {
        let _guard = ENV_LOCK.lock().unwrap();
        let prev_bin = std::env::var_os("MINOS_PIPER_BIN");
        let prev_path = std::env::var_os("PATH");

        let dir = std::env::temp_dir().join(format!("minos-piper-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        unsafe {
            std::env::remove_var("MINOS_PIPER_BIN");
            std::env::set_var("PATH", &dir);
        }
        let err = resolve_piper_bin().expect_err("must fail cleanly without piper");
        assert!(err.contains("NixOS"), "unexpected error: {err}");

        let fake_piper = dir.join("piper");
        fs::write(&fake_piper, "#!/bin/sh\nexit 0\n").unwrap();
        // Non-executable should still fail.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&fake_piper, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(resolve_piper_bin().is_err());
            fs::set_permissions(&fake_piper, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(resolve_piper_bin().unwrap(), fake_piper);

        unsafe {
            std::env::set_var("MINOS_PIPER_BIN", &fake_piper);
        }
        assert_eq!(resolve_piper_bin().unwrap(), fake_piper);

        unsafe {
            match prev_bin {
                Some(v) => std::env::set_var("MINOS_PIPER_BIN", v),
                None => std::env::remove_var("MINOS_PIPER_BIN"),
            }
            match prev_path {
                Some(v) => std::env::set_var("PATH", v),
                None => std::env::remove_var("PATH"),
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn voice_runtime_dir_uses_private_0700_dir() {
        let _guard = ENV_LOCK.lock().unwrap();
        let prev_xdg = std::env::var_os("XDG_RUNTIME_DIR");
        let dir = std::env::temp_dir().join(format!("minos-rt-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        unsafe {
            std::env::set_var("XDG_RUNTIME_DIR", &dir);
        }
        let rt = ensure_voice_runtime_dir().unwrap();
        assert_eq!(rt, dir.join("minos-voice"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&rt).unwrap().permissions().mode() & 0o777, 0o700);
        }
        let wav = rt.join("voice-input.wav");
        drop(create_private_file_0600(&wav).unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&wav).unwrap().permissions().mode() & 0o777, 0o600);
        }

        unsafe {
            match prev_xdg {
                Some(v) => std::env::set_var("XDG_RUNTIME_DIR", v),
                None => std::env::remove_var("XDG_RUNTIME_DIR"),
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleans_whisper_noise_markers_and_samples_wav_bars() {
        assert_eq!(
            clean_whisper_transcript("[BLANK_AUDIO]\n  Resize hero.png to 1920 wide. \n(music)\n"),
            "Resize hero.png to 1920 wide."
        );

        let dir = std::env::temp_dir().join(format!("minos-wav-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let wav = dir.join("sample.wav");
        let mut bytes = vec![0u8; 44];
        for i in 0..512i16 {
            let sample = (i.wrapping_mul(45)).to_le_bytes();
            bytes.extend_from_slice(&sample);
        }
        fs::write(&wav, &bytes).unwrap();
        let bars = sample_wav_waveform_bars(&wav).expect("should render 8-bar waveform");
        assert_eq!(bars.chars().count(), 8);
        let _ = fs::remove_dir_all(&dir);
    }
}

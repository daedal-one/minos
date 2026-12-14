//! Voice-first pipeline: PipeWire capture, live waveform sampling, on-demand local STT/TTS
//! model downloading (`whisper.cpp` + `piper`), UXP peer offload (`ipc/voice`), and spoken
//! consent parsing.
//!
//! Models are downloaded on first voice use into `$XDG_DATA_HOME/minos/voice/` rather than
//! baked into `/nix/store`, keeping the base OS closure compact.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const DEFAULT_WHISPER_MODEL_FILENAME: &str = "ggml-tiny.en.bin";
const DEFAULT_WHISPER_MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.en.bin";

const DEFAULT_PIPER_MODEL_FILENAME: &str = "en_US-lessac-medium.onnx";
const DEFAULT_PIPER_CONFIG_FILENAME: &str = "en_US-lessac-medium.onnx.json";
const DEFAULT_PIPER_MODEL_URL: &str =
    "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_US/lessac/medium/en_US-lessac-medium.onnx";
const DEFAULT_PIPER_CONFIG_URL: &str =
    "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_US/lessac/medium/en_US-lessac-medium.onnx.json";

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

/// Parse short spoken replies when `minos-launcher` is paused on a Consent Card.
pub fn parse_voice_consent(transcript: &str) -> Option<VoiceConsentReply> {
    let lower = transcript
        .trim()
        .trim_matches(|c: char| c.is_ascii_punctuation())
        .to_lowercase();
    if lower.contains("cancel") || lower.contains("deny") || lower == "no" || lower == "stop" {
        return Some(VoiceConsentReply::Deny);
    }
    if lower.contains("session") || lower.contains("ten minutes") || lower.contains("10 minutes") {
        return Some(VoiceConsentReply::AllowSession);
    }
    if lower == "allow" || lower == "yes" || lower == "confirm" || lower == "go ahead" {
        return Some(VoiceConsentReply::AllowOnce);
    }
    None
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

/// Return the runtime temporary directory for transient PipeWire WAV buffers.
pub fn voice_runtime_dir() -> PathBuf {
    let base = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(base).join("minos")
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

/// Ensure the local `whisper.cpp` model exists, downloading it atomically on first use.
pub async fn ensure_stt_model() -> Result<PathBuf, String> {
    let dest = stt_model_path();
    if is_stt_model_cached() {
        return Ok(dest);
    }
    let url = std::env::var("MINOS_WHISPER_MODEL_URL")
        .unwrap_or_else(|_| DEFAULT_WHISPER_MODEL_URL.to_string());
    download_model_atomic(&url, &dest).await?;
    Ok(dest)
}

/// Ensure the local `piper` TTS ONNX voice + JSON config exist, downloading on first use.
pub async fn ensure_tts_model() -> Result<PathBuf, String> {
    let (onnx, cfg) = tts_model_paths();
    if !onnx.exists() {
        let url = std::env::var("MINOS_PIPER_MODEL_URL")
            .unwrap_or_else(|_| DEFAULT_PIPER_MODEL_URL.to_string());
        download_model_atomic(&url, &onnx).await?;
    }
    if !cfg.exists() {
        let url = std::env::var("MINOS_PIPER_CONFIG_URL")
            .unwrap_or_else(|_| DEFAULT_PIPER_CONFIG_URL.to_string());
        download_model_atomic(&url, &cfg).await?;
    }
    Ok(onnx)
}

async fn download_model_atomic(url: &str, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let resp = client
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
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("failed reading voice model stream: {e}"))?;

    let tmp = dest.with_extension(format!("part.{}", std::process::id()));
    fs::write(&tmp, &bytes).map_err(|e| format!("failed writing {}: {e}", tmp.display()))?;
    fs::rename(&tmp, dest).map_err(|e| format!("failed finalizing {}: {e}", dest.display()))?;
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
}

impl VoiceRecorder {
    pub fn start() -> Result<Self, String> {
        let dir = voice_runtime_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("failed creating {}: {e}", dir.display()))?;
        let wav_path = dir.join("voice-input.wav");
        let _ = fs::remove_file(&wav_path);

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
                format!(
                    "Unable to start PipeWire microphone capture (`pw-record`): {e}"
                )
            })?;

        Ok(Self { child, wav_path })
    }

    pub fn wav_path(&self) -> &Path {
        &self.wav_path
    }

    /// Sample the tail of the growing 16-bit PCM WAV file into an 8-bar Unicode waveform pill.
    pub fn sample_waveform(&self) -> String {
        sample_wav_waveform_bars(&self.wav_path).unwrap_or_else(|| "▂▃▅▃▂▁▂▃".into())
    }

    /// Gracefully stop `pw-record` (`SIGINT` finalizes the WAV header) and return the WAV path.
    pub fn stop(mut self) -> Result<PathBuf, String> {
        #[cfg(unix)]
        {
            let pid = self.child.id().to_string();
            let _ = Command::new("kill").args(["-INT", &pid]).status();
        }
        for _ in 0..30 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return Ok(self.wav_path);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        Ok(self.wav_path)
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

/// Transcribe recorded 16 kHz WAV audio: tries UXP peer offload first when `route` is
/// `VoiceRoute::Offloaded`, falling back seamlessly to local `whisper.cpp` (auto-downloading
/// `ggml-tiny.en.bin` on first use).
pub async fn transcribe_recorded_wav(
    wav_path: &Path,
    route: &VoiceRoute,
    agent_sock: &Path,
) -> Result<String, String> {
    let meta = fs::metadata(wav_path)
        .map_err(|e| format!("recorded audio missing at {}: {e}", wav_path.display()))?;
    if meta.len() <= 128 {
        return Err("No microphone audio captured (check your input device in COSMIC Sound settings).".into());
    }

    if let VoiceRoute::Offloaded { peer } = route
        && let Ok(remote_text) = try_offload_transcribe_via_uxp(wav_path, peer, agent_sock)
        && !remote_text.trim().is_empty()
    {
        return Ok(clean_whisper_transcript(&remote_text));
    }

    let model_path = ensure_stt_model().await?;
    let wav = wav_path.to_path_buf();
    tokio::task::spawn_blocking(move || run_local_whisper(&model_path, &wav))
        .await
        .map_err(|e| format!("STT worker error: {e}"))?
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

fn standalone_piper_tarball_url() -> Option<&'static str> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_x86_64.tar.gz")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_aarch64.tar.gz")
    } else {
        None
    }
}

async fn resolve_or_download_piper_bin() -> Option<PathBuf> {
    if Command::new("piper")
        .arg("--help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
    {
        return Some(PathBuf::from("piper"));
    }
    let local_bin = voice_models_dir().join("piper/piper");
    if local_bin.exists() {
        return Some(local_bin);
    }
    let url = standalone_piper_tarball_url()?;
    let tar_path = voice_models_dir().join("piper_standalone.tar.gz");
    download_model_atomic(url, &tar_path).await.ok()?;
    let dest_dir = voice_models_dir();
    let ok = Command::new("tar")
        .arg("-xzf")
        .arg(&tar_path)
        .arg("-C")
        .arg(&dest_dir)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = fs::remove_file(&tar_path);
    if ok && local_bin.exists() {
        Some(local_bin)
    } else {
        None
    }
}

/// Speak a short plain-text confirmation aloud using local `piper` + PipeWire `pw-play`
/// (downloading the standalone C++ `piper` runtime + ONNX voice on first use so the base OS
/// closure stays free of Python/PyTorch).
pub async fn speak_reply_best_effort(text: String) {
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    let Some(piper_bin) = resolve_or_download_piper_bin().await else {
        return;
    };
    let Ok(onnx_path) = ensure_tts_model().await else {
        return;
    };
    let out_wav = voice_runtime_dir().join("voice-reply.wav");
    let _ = tokio::task::spawn_blocking(move || {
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
        assert_eq!(
            parse_voice_consent("allow for 10 minutes!"),
            Some(VoiceConsentReply::AllowSession)
        );
        assert_eq!(parse_voice_consent("Cancel!"), Some(VoiceConsentReply::Deny));
        assert_eq!(parse_voice_consent("hmm wait"), None);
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

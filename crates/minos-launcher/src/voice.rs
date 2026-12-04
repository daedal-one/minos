//! Voice-first pipeline routing and voice-confirmation parsing.
//!
//! Local-first STT/TTS (`whisper.cpp`/`moonshine` + `piper` over PipeWire) with
//! automatic transparent offload to a stronger UXP fabric peer when online and fast.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceRoute {
    Local,
    Offloaded { peer: String },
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
    let lower = transcript.trim().to_lowercase();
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
    fn parses_spoken_consent_replies() {
        assert_eq!(parse_voice_consent("allow"), Some(VoiceConsentReply::AllowOnce));
        assert_eq!(
            parse_voice_consent("allow for 10 minutes"),
            Some(VoiceConsentReply::AllowSession)
        );
        assert_eq!(parse_voice_consent("cancel"), Some(VoiceConsentReply::Deny));
        assert_eq!(parse_voice_consent("hmm wait"), None);
    }
}

//! `libcosmic` layer-shell UI view model & message contract for `minos-launcher`.
//!
//! Maps `LauncherPhase` directly to Wayland layer-shell surface geometries:
//!   - `Compact`    -> centered top-third omnibar (640x56 + results dropdown)
//!   - `Listening`  -> compact top-center waveform pill (360x48, unobstructed canvas)
//!   - `Consent`    -> expanded Action + Consent card (640x220)
//!   - `Running`    -> live tool progress strip (640x120)
//!   - `WorkingOrb` -> small, animated, draggable 44x44 orb parked anywhere on screen
//!   - `FollowUp`   -> compact summary + follow-up input (640x140)

use crate::state::LauncherPhase;

#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceGeometry {
    pub width: u32,
    pub height: u32,
    pub draggable: bool,
    pub exclusive_keyboard: bool,
}

#[derive(Debug, Clone)]
pub enum LauncherUiMessage {
    SuperTap,
    VoiceStart,
    QueryInput(String),
    Submit,
    Escape,
    OrbDragged { x: f32, y: f32 },
    OrbClicked,
}

/// Compute the Wayland layer-shell surface geometry for the current `LauncherPhase`.
pub fn surface_geometry(phase: &LauncherPhase) -> Option<SurfaceGeometry> {
    match phase {
        LauncherPhase::Hidden => None,
        LauncherPhase::Compact { .. } => Some(SurfaceGeometry {
            width: 640,
            height: 360,
            draggable: false,
            exclusive_keyboard: true,
        }),
        LauncherPhase::Onboarding { .. } => Some(SurfaceGeometry {
            width: 640,
            height: 420,
            draggable: false,
            exclusive_keyboard: true,
        }),
        LauncherPhase::Listening { .. } => Some(SurfaceGeometry {
            width: 360,
            height: 52,
            draggable: false,
            exclusive_keyboard: false,
        }),
        LauncherPhase::Consent { .. } => Some(SurfaceGeometry {
            width: 640,
            height: 220,
            draggable: false,
            exclusive_keyboard: true,
        }),
        LauncherPhase::Running { .. } => Some(SurfaceGeometry {
            width: 640,
            height: 120,
            draggable: false,
            exclusive_keyboard: false,
        }),
        LauncherPhase::WorkingOrb { .. } => Some(SurfaceGeometry {
            width: 44,
            height: 44,
            draggable: true,
            exclusive_keyboard: false,
        }),
        LauncherPhase::FollowUp { .. } => Some(SurfaceGeometry {
            width: 640,
            height: 140,
            draggable: false,
            exclusive_keyboard: true,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::{IntentDomain, ParsedIntent};

    #[test]
    fn orb_surface_is_tiny_draggable_and_non_blocking() {
        let intent = ParsedIntent {
            raw_query: "pause".into(),
            clean_text: "pause".into(),
            target_peer: "local".into(),
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Sys,
            suggested_tool: Some("sys.media.ctl".into()),
            requires_confirm: false,
            enter_hint: "↵ Media control (local)".into(),
        };
        let geom = surface_geometry(&LauncherPhase::WorkingOrb {
            task_id: "t1".into(),
            intent,
            active_tool: "sys.media.ctl".into(),
            needs_consent: None,
            x: 0.9,
            y: 0.5,
        })
        .unwrap();

        assert_eq!(geom.width, 44);
        assert_eq!(geom.height, 44);
        assert!(geom.draggable);
        assert!(!geom.exclusive_keyboard);
    }
}

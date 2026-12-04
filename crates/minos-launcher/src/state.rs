//! Unified `minos-launcher` state machine:
//!   Compact (Level 0) <-> Listening (Voice) <-> Planning / Consent / Running <-> WorkingOrb (draggable dot) <-> FollowUp

use crate::intent::{ActiveContext, EnterAction, IntentMode, ParsedIntent, resolve_enter_action};
use crate::llm::{AgentConfig, OnboardingStep, ProviderKind};
use crate::pop_ipc::SearchResult;
use crate::voice::{VoiceConsentReply, VoiceRoute, parse_voice_consent};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LauncherPhase {
    Hidden,
    /// Level 0: Compact bar with pop-launcher results + mic button + explicit EnterAction hint.
    Compact {
        query: String,
        enter_action: Option<EnterAction>,
    },
    /// First-run 3-step LLM onboarding wizard (embedded in-place, resumes pending intent on finish).
    Onboarding {
        step: OnboardingStep,
        pending_intent: Option<ParsedIntent>,
    },
    /// Voice-first minimal waveform pill (keeps active canvas visible).
    Listening {
        live_transcript: String,
        route: VoiceRoute,
    },
    /// In-place UXP capability consent card (keyboard or voice confirmable).
    Consent {
        intent: ParsedIntent,
        requested_scope: String,
    },
    /// Live MCP execution strip (expanded view).
    Running {
        task_id: String,
        intent: ParsedIntent,
        active_tool: String,
    },
    /// Small, animated, draggable orb parked at screen edge while working.
    WorkingOrb {
        task_id: String,
        intent: ParsedIntent,
        active_tool: String,
        needs_consent: Option<String>,
        x: f32,
        y: f32,
    },
    /// Completed with quick follow-up input and Focus App / Undo buttons.
    FollowUp {
        task_id: String,
        summary: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum LauncherEffect {
    ActivatePopItem(u32),
    DispatchIntent {
        task_id: String,
        intent: ParsedIntent,
        confirmed: bool,
    },
    CancelTask(String),
}

pub struct LauncherMachine {
    pub phase: LauncherPhase,
    pub mode: IntentMode,
    pub context: ActiveContext,
    pub pop_results: Vec<SearchResult>,
    pub agent_config: Option<AgentConfig>,
    orb_pos: (f32, f32),
    next_task_seq: u64,
}

impl Default for LauncherMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl LauncherMachine {
    pub fn new() -> Self {
        Self::with_config(Some(AgentConfig::default_for(
            ProviderKind::Gemini,
            String::new(),
        )))
    }

    pub fn with_config(agent_config: Option<AgentConfig>) -> Self {
        let mode = agent_config
            .as_ref()
            .map(|c| c.intent_mode)
            .unwrap_or(IntentMode::Automatic);
        Self {
            phase: LauncherPhase::Hidden,
            mode,
            context: ActiveContext::default(),
            pop_results: Vec::new(),
            agent_config,
            orb_pos: (0.94, 0.5), // normalized right-edge default, freely draggable
            next_task_seq: 1,
        }
    }

    /// Complete the 3-step onboarding wizard and immediately resume any pending intent.
    pub fn on_onboarding_complete(&mut self, config: AgentConfig) -> Option<LauncherEffect> {
        self.mode = config.intent_mode;
        self.agent_config = Some(config);
        let pending = match self.phase.clone() {
            LauncherPhase::Onboarding { pending_intent, .. } => pending_intent,
            _ => None,
        };
        if let Some(intent) = pending {
            self.submit_intent(intent, false)
        } else {
            self.phase = LauncherPhase::Compact {
                query: String::new(),
                enter_action: None,
            };
            None
        }
    }

    /// Tap `Super`: open Level 0 bar, or expand `WorkingOrb` back into its live view.
    pub fn on_super_tap(&mut self) {
        match self.phase.clone() {
            LauncherPhase::WorkingOrb {
                task_id,
                intent,
                active_tool,
                needs_consent,
                ..
            } => {
                if let Some(scope) = needs_consent {
                    self.phase = LauncherPhase::Consent {
                        intent,
                        requested_scope: scope,
                    };
                } else {
                    self.phase = LauncherPhase::Running {
                        task_id,
                        intent,
                        active_tool,
                    };
                }
            }
            LauncherPhase::Hidden | LauncherPhase::FollowUp { .. } => {
                self.phase = LauncherPhase::Compact {
                    query: String::new(),
                    enter_action: None,
                };
            }
            _ => {}
        }
    }

    /// Hold `Super` (>300ms) or click mic: enter voice-first minimal waveform pill.
    pub fn on_voice_start(&mut self, route: VoiceRoute) {
        self.phase = LauncherPhase::Listening {
            live_transcript: String::new(),
            route,
        };
    }

    pub fn on_query_changed(&mut self, query: String, pop_results: Vec<SearchResult>) {
        self.pop_results = pop_results;
        let enter_action =
            resolve_enter_action(&query, &self.pop_results, &self.context, self.mode);
        self.phase = LauncherPhase::Compact {
            query,
            enter_action,
        };
    }

    pub fn on_enter(&mut self) -> Option<LauncherEffect> {
        match self.phase.clone() {
            LauncherPhase::Compact {
                enter_action: Some(EnterAction::PopLauncherItem { id, .. }),
                ..
            } => {
                self.phase = LauncherPhase::Hidden;
                Some(LauncherEffect::ActivatePopItem(id))
            }
            LauncherPhase::Compact {
                enter_action: Some(EnterAction::RunIntent(intent)),
                ..
            } => self.submit_intent(intent, false),
            LauncherPhase::Consent { intent, .. } => self.submit_intent(intent, true),
            _ => None,
        }
    }

    /// Finalize a spoken utterance (handles both normal intents and voice-confirmable Consent).
    pub fn on_voice_final(&mut self, transcript: String) -> Option<LauncherEffect> {
        if let LauncherPhase::Consent { intent, .. } = self.phase.clone() {
            return match parse_voice_consent(&transcript) {
                Some(VoiceConsentReply::AllowOnce | VoiceConsentReply::AllowSession) => {
                    self.submit_intent(intent, true)
                }
                Some(VoiceConsentReply::Deny) => {
                    self.phase = LauncherPhase::Hidden;
                    None
                }
                None => None,
            };
        }

        let action = resolve_enter_action(&transcript, &[], &self.context, IntentMode::Automatic)?;
        match action {
            EnterAction::RunIntent(intent) => self.submit_intent(intent, false),
            EnterAction::PopLauncherItem { id, .. } => {
                self.phase = LauncherPhase::Hidden;
                Some(LauncherEffect::ActivatePopItem(id))
            }
        }
    }

    /// `Esc` or clicking the canvas: collapses a running task into the draggable `WorkingOrb`
    /// without killing it; dismisses idle bars.
    pub fn on_escape(&mut self) {
        match self.phase.clone() {
            LauncherPhase::Running {
                task_id,
                intent,
                active_tool,
            } => {
                self.phase = LauncherPhase::WorkingOrb {
                    task_id,
                    intent,
                    active_tool,
                    needs_consent: None,
                    x: self.orb_pos.0,
                    y: self.orb_pos.1,
                };
            }
            LauncherPhase::WorkingOrb { .. } => {}
            _ => {
                self.phase = LauncherPhase::Hidden;
            }
        }
    }

    /// Drag the `WorkingOrb` to a new normalized screen position `(0.0..=1.0, 0.0..=1.0)`.
    pub fn move_orb(&mut self, x: f32, y: f32) {
        let nx = x.clamp(0.0, 1.0);
        let ny = y.clamp(0.0, 1.0);
        self.orb_pos = (nx, ny);
        if let LauncherPhase::WorkingOrb {
            x: ref mut ox,
            y: ref mut oy,
            ..
        } = self.phase
        {
            *ox = nx;
            *oy = ny;
        }
    }

    pub fn on_task_completed(&mut self, task_id: String, summary: String) {
        self.phase = LauncherPhase::FollowUp { task_id, summary };
    }

    fn submit_intent(&mut self, intent: ParsedIntent, confirmed: bool) -> Option<LauncherEffect> {
        if self.agent_config.is_none() {
            self.phase = LauncherPhase::Onboarding {
                step: OnboardingStep::ChooseProvider,
                pending_intent: Some(intent),
            };
            return None;
        }
        if intent.requires_confirm && !confirmed {
            let scope = format!(
                "confirm:{}@{}",
                intent.suggested_tool.as_deref().unwrap_or("intent"),
                intent.target_peer
            );
            self.phase = LauncherPhase::Consent {
                intent,
                requested_scope: scope,
            };
            return None;
        }

        let task_id = format!("task-{}", self.next_task_seq);
        self.next_task_seq += 1;
        let active_tool = intent
            .suggested_tool
            .clone()
            .unwrap_or_else(|| "general".into());

        self.phase = LauncherPhase::Running {
            task_id: task_id.clone(),
            intent: intent.clone(),
            active_tool,
        };

        Some(LauncherEffect::DispatchIntent {
            task_id,
            intent,
            confirmed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_task_collapses_to_draggable_orb_and_reexpands_on_super() {
        let mut m = LauncherMachine::new();
        m.on_super_tap();
        m.on_query_changed("pause music on @laptop".into(), vec![]);

        let effect = m.on_enter().expect("should dispatch");
        assert!(matches!(effect, LauncherEffect::DispatchIntent { .. }));
        assert!(matches!(m.phase, LauncherPhase::Running { .. }));

        // Pressing Esc hands off to draggable WorkingOrb without cancelling
        m.on_escape();
        assert!(matches!(m.phase, LauncherPhase::WorkingOrb { .. }));

        // Dragging orb persists position
        m.move_orb(0.12, 0.85);
        if let LauncherPhase::WorkingOrb { x, y, .. } = m.phase {
            assert!((x - 0.12).abs() < 1e-5);
            assert!((y - 0.85).abs() < 1e-5);
        } else {
            panic!("expected WorkingOrb");
        }

        // Tapping Super re-expands to Running
        m.on_super_tap();
        assert!(matches!(m.phase, LauncherPhase::Running { .. }));
    }

    #[test]
    fn voice_call_pauses_on_consent_and_confirms_by_voice() {
        let mut m = LauncherMachine::new();
        m.on_voice_start(VoiceRoute::Local);
        assert!(matches!(m.phase, LauncherPhase::Listening { .. }));

        // "call Mom" pauses on Consent instead of dialing immediately
        assert_eq!(m.on_voice_final("call Mom".into()), None);
        assert!(matches!(m.phase, LauncherPhase::Consent { .. }));

        // Saying "allow" confirms and dispatches
        let effect = m.on_voice_final("allow".into()).expect("should dispatch");
        assert!(matches!(
            effect,
            LauncherEffect::DispatchIntent {
                confirmed: true,
                ..
            }
        ));
    }

    #[test]
    fn first_intent_without_config_triggers_onboarding_then_resumes() {
        let mut m = LauncherMachine::with_config(None);
        m.on_super_tap();
        m.on_query_changed("is the build on @builder done?".into(), vec![]);

        // First Enter opens 3-step onboarding with the pending intent preserved
        assert_eq!(m.on_enter(), None);
        assert!(matches!(
            m.phase,
            LauncherPhase::Onboarding {
                step: OnboardingStep::ChooseProvider,
                pending_intent: Some(_)
            }
        ));

        // Finishing onboarding immediately dispatches the pending intent
        let cfg = AgentConfig::default_for(ProviderKind::Gemini, "test-key".into());
        let effect = m.on_onboarding_complete(cfg).expect("should resume pending intent");
        assert!(matches!(effect, LauncherEffect::DispatchIntent { .. }));
        assert!(matches!(m.phase, LauncherPhase::Running { .. }));
    }
}

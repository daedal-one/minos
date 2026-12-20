//! Organic `Focus %` -> `ModelTier` governor and 100% attention budget rebalancer.

use crate::adapters::HarnessKind;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Compute & model tier assigned to an agent bubble from its user-controlled `Focus %` (`0..=100`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    /// `0%` Focus: paused/sedimented; zero background polling or LLM invocations.
    Suspended,
    /// `1..=14%` Focus: lightweight local/distilled model with 5-minute event batching.
    Local,
    /// `15..=39%` Focus: fast low-latency model with 30-second background event batching.
    Fast,
    /// `>= 40%` Focus: frontier reasoning model with immediate (`0ms`) streaming execution.
    Frontier,
}

impl ModelTier {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Frontier => "frontier",
            Self::Fast => "fast",
            Self::Local => "local",
            Self::Suspended => "suspended",
        }
    }

    pub const fn is_active(&self) -> bool {
        !matches!(self, Self::Suspended)
    }

    /// Suggested default model identifier for a given harness at this tier, or `None` if suspended.
    pub const fn default_model_for(&self, harness: HarnessKind) -> Option<&'static str> {
        match (self, harness) {
            (Self::Suspended, _) => None,
            (Self::Frontier, HarnessKind::ClaudeCode) => Some("claude-opus-4-6"),
            (Self::Fast, HarnessKind::ClaudeCode) => Some("claude-sonnet-4-6"),
            (Self::Local, HarnessKind::ClaudeCode) => Some("claude-haiku-4-5"),
            (Self::Frontier, HarnessKind::Codex) => Some("gpt-5.4"),
            (Self::Fast, HarnessKind::Codex) => Some("gpt-5.4-mini"),
            (Self::Local, HarnessKind::Codex) => Some("gpt-5.4-nano"),
            (Self::Frontier, HarnessKind::Gemini) => Some("gemini-2.5-pro"),
            (Self::Fast, HarnessKind::Gemini) => Some("gemini-2.5-flash"),
            (Self::Local, HarnessKind::Gemini) => Some("gemini-2.5-flash-lite"),
            (Self::Frontier, HarnessKind::Dsh) => Some("deepseek-reasoner"),
            (Self::Fast, HarnessKind::Dsh) => Some("deepseek-chat"),
            (Self::Local, HarnessKind::Dsh) => Some("deepseek-local"),
            (Self::Frontier, HarnessKind::OpenCode) => Some("anthropic/claude-opus-4-6"),
            (Self::Fast, HarnessKind::OpenCode) => Some("anthropic/claude-sonnet-4-6"),
            (Self::Local, HarnessKind::OpenCode) => Some("ollama/qwen2.5-coder:7b"),
            (Self::Frontier, HarnessKind::Mock) => Some("minos-mock-frontier"),
            (Self::Fast, HarnessKind::Mock) => Some("minos-mock-fast"),
            (Self::Local, HarnessKind::Mock) => Some("minos-mock-local"),
        }
    }
}

impl fmt::Display for ModelTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ModelTier {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "frontier" => Ok(Self::Frontier),
            "fast" => Ok(Self::Fast),
            "local" => Ok(Self::Local),
            "suspended" => Ok(Self::Suspended),
            other => Err(format!("unknown model tier '{other}'")),
        }
    }
}

/// Computed execution policy for a single bubble after applying `FocusGovernor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusAllocation {
    pub bubble_id: String,
    pub focus_pct: u8,
    pub tier: ModelTier,
    pub batch_window_ms: Option<u64>,
}

/// Stateless scheduler mapping `Focus %` (`0..=100`) to `ModelTier`, batching cadence,
/// and global 100% attention budget allocations across active bubbles.
#[derive(Debug, Default, Clone, Copy)]
pub struct FocusGovernor;

impl FocusGovernor {
    pub const STEP_PCT: u8 = 5;
    pub const MAX_TOTAL_FOCUS_PCT: u8 = 100;

    /// Map `focus_pct` (`0..=100`) to its `ModelTier`:
    /// - `>= 40` -> `ModelTier::Frontier`
    /// - `15..=39` -> `ModelTier::Fast`
    /// - `1..=14` -> `ModelTier::Local`
    /// - `0` -> `ModelTier::Suspended`
    pub const fn tier_for_focus(focus_pct: u8) -> ModelTier {
        match focus_pct {
            0 => ModelTier::Suspended,
            1..=14 => ModelTier::Local,
            15..=39 => ModelTier::Fast,
            _ => ModelTier::Frontier,
        }
    }

    /// Background event batching window in milliseconds for a `ModelTier`:
    /// - `Frontier` -> `Some(0)` (immediate streaming)
    /// - `Fast` -> `Some(30_000)` (30s)
    /// - `Local` -> `Some(300_000)` (5m)
    /// - `Suspended` -> `None` (paused)
    pub const fn batch_window_for_tier(tier: ModelTier) -> Option<u64> {
        match tier {
            ModelTier::Frontier => Some(0),
            ModelTier::Fast => Some(30_000),
            ModelTier::Local => Some(300_000),
            ModelTier::Suspended => None,
        }
    }

    /// Background event batching window in milliseconds directly from `focus_pct`.
    pub const fn batch_window_ms(focus_pct: u8) -> Option<u64> {
        Self::batch_window_for_tier(Self::tier_for_focus(focus_pct))
    }

    /// Snap an arbitrary percentage (`0..=100+`) to the nearest multiple of 5 in `0..=100`.
    pub const fn snap_to_step(focus_pct: u8) -> u8 {
        let clamped = if focus_pct > 100 { 100 } else { focus_pct };
        (((clamped as u16 + 2) / 5) * 5) as u8
    }

    /// Build a `FocusAllocation` descriptor for `(bubble_id, focus_pct)`.
    pub fn allocate(bubble_id: impl Into<String>, focus_pct: u8) -> FocusAllocation {
        let focus_pct = focus_pct.min(Self::MAX_TOTAL_FOCUS_PCT);
        let tier = Self::tier_for_focus(focus_pct);
        FocusAllocation {
            bubble_id: bubble_id.into(),
            focus_pct,
            tier,
            batch_window_ms: Self::batch_window_for_tier(tier),
        }
    }

    /// Update `target_id` to `new_focus` (clamped to `0..=100`) and, whenever the sum across
    /// `bubbles` would exceed `100%`, proportionally scale all other bubbles in 5%-point steps
    /// using Largest Remainder (Hamilton) rounding so the total focus never exceeds `100%`.
    pub fn rebalance_budget(
        target_id: &str,
        new_focus: u8,
        bubbles: &mut [(String, u8)],
    ) -> Vec<FocusAllocation> {
        let clamped_new = new_focus.min(Self::MAX_TOTAL_FOCUS_PCT);
        let target_idx = bubbles.iter().position(|(id, _)| id == target_id);

        if let Some(idx) = target_idx {
            for (_, f) in bubbles.iter_mut() {
                *f = (*f).min(Self::MAX_TOTAL_FOCUS_PCT);
            }
            bubbles[idx].1 = clamped_new;

            let others_sum: u32 = bubbles
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != idx)
                .map(|(_, (_, f))| u32::from(*f))
                .sum();

            if u32::from(clamped_new) + others_sum > u32::from(Self::MAX_TOTAL_FOCUS_PCT) {
                let available = u32::from(Self::MAX_TOTAL_FOCUS_PCT - clamped_new);
                scale_slice_in_steps_of_five(bubbles, Some(idx), available, others_sum);
            }
        } else {
            for (_, f) in bubbles.iter_mut() {
                *f = (*f).min(Self::MAX_TOTAL_FOCUS_PCT);
            }
            let sum_all: u32 = bubbles.iter().map(|(_, f)| u32::from(*f)).sum();
            if sum_all > u32::from(Self::MAX_TOTAL_FOCUS_PCT) {
                scale_slice_in_steps_of_five(
                    bubbles,
                    None,
                    u32::from(Self::MAX_TOTAL_FOCUS_PCT),
                    sum_all,
                );
            }
        }

        bubbles
            .iter()
            .map(|(id, focus)| Self::allocate(id.clone(), *focus))
            .collect()
    }
}

/// Automatic model-tier router & attention-relevance scorer so users never have to configure
/// manual effort/focus percentages.
#[derive(Debug, Default, Clone, Copy)]
pub struct AutoEffortRouter;

impl AutoEffortRouter {
    /// Automatically choose `ModelTier` for a turn based on prompt complexity, foreground state,
    /// and whether a native application is bound to the activity.
    pub fn select_tier(
        prompt: &str,
        is_foreground: bool,
        has_bound_native_app: bool,
    ) -> ModelTier {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return if is_foreground {
                ModelTier::Fast
            } else {
                ModelTier::Local
            };
        }

        let lower = trimmed.to_ascii_lowercase();
        let deep_reasoning_keywords = [
            "architett",
            "architect",
            "confronta",
            "compare",
            "benchmark",
            "analizza",
            "analyze",
            "refactor",
            "contratt",
            "contract",
            "pianifica",
            "strateg",
            "debug",
            "dimostra",
            "progetta",
            "ottimizza",
        ];

        let is_complex = trimmed.chars().count() > 140
            || trimmed.lines().count() >= 3
            || deep_reasoning_keywords.iter().any(|kw| lower.contains(kw));

        if is_complex {
            return ModelTier::Frontier;
        }

        if is_foreground || has_bound_native_app {
            return ModelTier::Fast;
        }

        let action_keywords = [
            "invia", "rispondi", "copia", "sposta", "firma", "comprimi", "apri", "crea", "modifica",
        ];
        if action_keywords.iter().any(|kw| lower.contains(kw)) {
            ModelTier::Fast
        } else {
            ModelTier::Local
        }
    }

    /// Compute automatic visual relevance (`0..=100`) driven by urgency and live activity
    /// rather than a manual user-set `Focus %`.
    pub const fn attention_relevance_weight(
        awaiting_approval: bool,
        is_running: bool,
        is_foreground: bool,
        has_active_app_or_output: bool,
        is_archived: bool,
    ) -> u8 {
        if is_archived {
            0
        } else if awaiting_approval {
            95
        } else if is_running && is_foreground {
            85
        } else if is_running {
            70
        } else if is_foreground || has_active_app_or_output {
            58
        } else {
            32
        }
    }
}

fn scale_slice_in_steps_of_five(
    bubbles: &mut [(String, u8)],
    skip_idx: Option<usize>,
    available_pct: u32,
    current_sum: u32,
) {
    let available_steps = (available_pct / u32::from(FocusGovernor::STEP_PCT)) as usize;
    if available_steps == 0 || current_sum == 0 {
        for (i, (_, f)) in bubbles.iter_mut().enumerate() {
            if Some(i) != skip_idx {
                *f = 0;
            }
        }
        return;
    }

    struct Candidate {
        idx: usize,
        old_focus: u8,
        base_steps: usize,
        remainder: f64,
    }

    let mut candidates = Vec::with_capacity(bubbles.len());
    let mut used_steps = 0usize;

    for (i, (_, f)) in bubbles.iter().enumerate() {
        if Some(i) == skip_idx {
            continue;
        }
        if *f == 0 {
            candidates.push(Candidate {
                idx: i,
                old_focus: 0,
                base_steps: 0,
                remainder: 0.0,
            });
            continue;
        }

        let exact_steps = (f64::from(*f) * (available_steps as f64)) / (current_sum as f64);
        let base_steps = exact_steps.floor() as usize;
        let remainder = exact_steps - (base_steps as f64);
        used_steps += base_steps;
        candidates.push(Candidate {
            idx: i,
            old_focus: *f,
            base_steps,
            remainder,
        });
    }

    let mut leftover = available_steps.saturating_sub(used_steps);

    // Sort indices of originally non-zero candidates by largest fractional remainder,
    // breaking ties by higher original focus and then stable index.
    let mut order: Vec<usize> = (0..candidates.len())
        .filter(|&ci| candidates[ci].old_focus > 0)
        .collect();
    order.sort_by(|&a, &b| {
        candidates[b]
            .remainder
            .total_cmp(&candidates[a].remainder)
            .then_with(|| candidates[b].old_focus.cmp(&candidates[a].old_focus))
            .then_with(|| candidates[a].idx.cmp(&candidates[b].idx))
    });

    for ci in order {
        if leftover == 0 {
            break;
        }
        candidates[ci].base_steps += 1;
        leftover -= 1;
    }

    for cand in candidates {
        bubbles[cand.idx].1 = (cand.base_steps as u8).saturating_mul(FocusGovernor::STEP_PCT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_focus_percentages_to_tiers_and_batch_windows() {
        assert_eq!(FocusGovernor::tier_for_focus(0), ModelTier::Suspended);
        assert_eq!(FocusGovernor::batch_window_ms(0), None);

        for pct in [1, 5, 14] {
            assert_eq!(FocusGovernor::tier_for_focus(pct), ModelTier::Local);
            assert_eq!(FocusGovernor::batch_window_ms(pct), Some(300_000));
        }
        for pct in [15, 25, 39] {
            assert_eq!(FocusGovernor::tier_for_focus(pct), ModelTier::Fast);
            assert_eq!(FocusGovernor::batch_window_ms(pct), Some(30_000));
        }
        for pct in [40, 65, 100] {
            assert_eq!(FocusGovernor::tier_for_focus(pct), ModelTier::Frontier);
            assert_eq!(FocusGovernor::batch_window_ms(pct), Some(0));
        }
    }

    #[test]
    fn rebalance_leaves_other_bubbles_untouched_when_within_budget() {
        let mut bubbles = vec![
            ("inbox".to_string(), 20),
            ("research".to_string(), 15),
            ("deploy".to_string(), 10),
        ];
        let allocs = FocusGovernor::rebalance_budget("inbox", 50, &mut bubbles);
        assert_eq!(
            bubbles,
            vec![
                ("inbox".to_string(), 50),
                ("research".to_string(), 15),
                ("deploy".to_string(), 10),
            ]
        );
        assert_eq!(allocs[0].tier, ModelTier::Frontier);
        assert_eq!(allocs[1].tier, ModelTier::Fast);
        assert_eq!(allocs[2].tier, ModelTier::Local);
    }

    #[test]
    fn rebalance_scales_other_bubbles_proportionally_in_steps_of_five() {
        let mut bubbles = vec![
            ("alpha".to_string(), 50),
            ("beta".to_string(), 30),
            ("gamma".to_string(), 20),
        ];
        let allocs = FocusGovernor::rebalance_budget("alpha", 70, &mut bubbles);

        // Remaining 30% split 30:20 -> 20% and 10% (both multiples of 5, sum == 100%).
        assert_eq!(
            bubbles,
            vec![
                ("alpha".to_string(), 70),
                ("beta".to_string(), 20),
                ("gamma".to_string(), 10),
            ]
        );
        let total: u16 = bubbles.iter().map(|(_, f)| u16::from(*f)).sum();
        assert_eq!(total, 100);
        assert_eq!(allocs[0].tier, ModelTier::Frontier);
        assert_eq!(allocs[1].tier, ModelTier::Fast);
        assert_eq!(allocs[2].tier, ModelTier::Local);
    }

    #[test]
    fn rebalance_handles_full_100_percent_solo_focus_and_overflow_clamping() {
        let mut bubbles = vec![
            ("solo".to_string(), 25),
            ("bg-1".to_string(), 45),
            ("bg-2".to_string(), 30),
        ];
        let allocs = FocusGovernor::rebalance_budget("solo", 125, &mut bubbles);
        assert_eq!(bubbles[0].1, 100);
        assert_eq!(bubbles[1].1, 0);
        assert_eq!(bubbles[2].1, 0);
        assert_eq!(allocs[1].tier, ModelTier::Suspended);
        assert_eq!(allocs[2].tier, ModelTier::Suspended);

        // Also test many equal bubbles competing for scarce budget (e.g. target=85 -> 15% left across 4 bubbles).
        let mut four = vec![
            ("t".to_string(), 20),
            ("b1".to_string(), 20),
            ("b2".to_string(), 20),
            ("b3".to_string(), 20),
            ("b4".to_string(), 20),
        ];
        FocusGovernor::rebalance_budget("t", 85, &mut four);
        let sum: u16 = four.iter().map(|(_, f)| u16::from(*f)).sum();
        assert_eq!(sum, 100);
        for (_, f) in &four[1..] {
            assert_eq!(f % 5, 0);
        }
    }

    #[test]
    fn auto_effort_router_picks_tier_from_complexity_and_context_without_manual_focus() {
        assert_eq!(
            AutoEffortRouter::select_tier(
                "Analizza e confronta l'architettura di SearchBridge v3 con i benchmark p99",
                true,
                false
            ),
            ModelTier::Frontier
        );
        assert_eq!(
            AutoEffortRouter::select_tier("Copia il PDF sulla chiavetta", true, false),
            ModelTier::Fast
        );
        assert_eq!(
            AutoEffortRouter::select_tier("controllo stato indice", false, false),
            ModelTier::Local
        );
        assert!(
            AutoEffortRouter::attention_relevance_weight(true, false, false, false, false)
                > AutoEffortRouter::attention_relevance_weight(false, true, false, false, false)
        );
    }
}

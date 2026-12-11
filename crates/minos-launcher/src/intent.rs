//! Automatic intent classifier and power-user grammar parser (`@peer`, `!app`, `ux://...`).
//!
//! Always produces an explicit `EnterAction` with a clear `enter_hint` so the user
//! knows exactly what pressing `Enter` will do.

use crate::pop_ipc::SearchResult;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntentMode {
    /// Default: automatically distinguishes app/file launches from natural-language intents.
    Automatic,
    /// Future user setting: require explicit trigger (`>` / `Shift+Enter` / voice) for AI intents.
    ExplicitOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntentDomain {
    General,
    Sys,
    Fabric,
    Pim,
    Comms,
    Craft { app: String },
    Cosmic { app: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedIntent {
    pub raw_query: String,
    pub clean_text: String,
    pub target_peer: String,
    pub pinned_app: Option<String>,
    pub rids: Vec<String>,
    pub domain: IntentDomain,
    pub suggested_tool: Option<String>,
    pub requires_confirm: bool,
    pub enter_hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnterAction {
    PopLauncherItem {
        id: u32,
        label: String,
        enter_hint: String,
    },
    RunIntent(ParsedIntent),
}

#[derive(Debug, Clone, Default)]
pub struct ActiveContext {
    pub focused_app: Option<String>,
    pub focused_rid: Option<String>,
}

/// Whether this intent is a fast, single-shot local/UXP device action that should execute
/// inline inside the transient launcher (later backed by a local fine-tuned decision model),
/// rather than promoting to the right-side conversational Assistant drawer.
pub fn is_quick_inline_intent(intent: &ParsedIntent) -> bool {
    match intent.domain {
        IntentDomain::Comms | IntentDomain::Pim | IntentDomain::Cosmic { .. } => true,
        IntentDomain::Sys => intent.suggested_tool.as_deref() != Some("sys.apps.list"),
        IntentDomain::General | IntentDomain::Fabric | IntentDomain::Craft { .. } => false,
    }
}

/// Crisp right-aligned `Enter` badge label for the highlighted AI/UXP row.
pub fn action_verb_badge(intent: &ParsedIntent) -> &'static str {
    if intent.requires_confirm {
        "↵ Confirm"
    } else if is_quick_inline_intent(intent) {
        "↵ Run"
    } else {
        "↵ Chat"
    }
}

/// Suppress noisy fuzzy `pop-launcher` matches when the user is clearly typing a
/// natural-language question, a UXP command, or using power-user tokens (`@peer`, `!app`, `>`).
pub fn should_suppress_pop_results(raw_query: &str, intent: &ParsedIntent) -> bool {
    let trimmed = raw_query.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.starts_with('=')
        || trimmed.starts_with("t:")
        || trimmed.starts_with("find ")
        || trimmed.starts_with("recent ")
    {
        return false;
    }
    if trimmed.starts_with('>') || trimmed.ends_with('?') {
        return true;
    }
    if intent.pinned_app.is_some()
        || !intent.rids.is_empty()
        || intent.target_peer != "local"
        || intent.domain != IntentDomain::General
    {
        return true;
    }
    intent.clean_text.split_whitespace().count() > 2
}

/// Resolve the primary `EnterAction` for a query given current `pop-launcher` matches.
pub fn resolve_enter_action(
    raw_query: &str,
    pop_results: &[SearchResult],
    ctx: &ActiveContext,
    mode: IntentMode,
) -> Option<EnterAction> {
    let trimmed = raw_query.trim();
    if trimmed.is_empty() {
        return None;
    }

    let explicit_prefix = trimmed.starts_with('>');
    let body = trimmed.strip_prefix('>').unwrap_or(trimmed).trim();

    if mode == IntentMode::ExplicitOnly && !explicit_prefix {
        return pop_results.first().map(|r| EnterAction::PopLauncherItem {
            id: r.id,
            label: r.name.clone(),
            enter_hint: format!("↵ Launch {}", r.name),
        });
    }

    let tokens = extract_tokens(body);
    let has_power_tokens =
        tokens.peer.is_some() || tokens.app.is_some() || !tokens.rids.is_empty();
    let word_count = tokens.clean_text.split_whitespace().count();

    let is_pop_prefix = body.starts_with('=')
        || body.starts_with("t:")
        || body.starts_with("find ")
        || body.starts_with("recent ");

    // If not forced as an intent, and there are no power-user tokens, and it's either a
    // pop-launcher plugin prefix (`= 2+2`, `t: cmd`, `find ...`) or a short app/window lookup
    // matching pop-launcher (and not a direct system/assistant command), prefer instant
    // pop-launcher activation.
    if !explicit_prefix
        && !has_power_tokens
        && (is_pop_prefix || (word_count <= 2 && !looks_like_direct_command(&tokens.clean_text)))
    {
        if let Some(top) = pop_results.first() {
            return Some(EnterAction::PopLauncherItem {
                id: top.id,
                label: top.name.clone(),
                enter_hint: format!("↵ {}", top.name),
            });
        }
    }

    Some(EnterAction::RunIntent(classify_intent(
        raw_query,
        tokens,
        ctx,
    )))
}

struct ExtractedTokens {
    clean_text: String,
    peer: Option<String>,
    app: Option<String>,
    rids: Vec<String>,
}

fn extract_tokens(input: &str) -> ExtractedTokens {
    let mut peer = None;
    let mut app = None;
    let mut rids = Vec::new();
    let mut words = Vec::new();

    for token in input.split_whitespace() {
        if let Some(p) = token.strip_prefix('@') {
            if !p.is_empty() {
                peer = Some(p.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_').to_lowercase());
                continue;
            }
        }
        if let Some(a) = token.strip_prefix('!') {
            if !a.is_empty() {
                app = Some(a.to_lowercase());
                continue;
            }
        }
        if token.starts_with("ux://") || token.starts_with("/uxp/") {
            rids.push(token.to_string());
            continue;
        }
        words.push(token);
    }

    ExtractedTokens {
        clean_text: words.join(" "),
        peer,
        app,
        rids,
    }
}

fn looks_like_direct_command(text: &str) -> bool {
    let lower = text.to_lowercase();
    let starters = [
        "brightness",
        "volume",
        "mute",
        "unmute",
        "pause",
        "play",
        "next",
        "dnd",
        "call ",
        "dial ",
        "text ",
        "timer ",
        "calendar",
        "battery",
        "open ",
        "launch ",
    ];
    starters.iter().any(|s| lower.starts_with(s))
}

fn classify_intent(raw: &str, tokens: ExtractedTokens, ctx: &ActiveContext) -> ParsedIntent {
    let lower = tokens.clean_text.to_lowercase();
    let mut rids = tokens.rids;
    if rids.is_empty() {
        if let Some(ref focused) = ctx.focused_rid {
            rids.push(focused.clone());
        }
    }

    // 1. Pinned app (`!photocraft`, `!files`, `!edit`, `!term`, `!settings`, `!player`, etc.)
    if let Some(ref app) = tokens.app {
        let peer = tokens.peer.unwrap_or_else(|| "local".into());
        let cosmic_app = match app.as_str() {
            "files" | "cosmic-files" => Some(("files", "cosmic.files.open", false)),
            "edit" | "cosmic-edit" => Some(("edit", "cosmic.edit.open", false)),
            "term" | "terminal" | "cosmic-term" => Some(("term", "cosmic.term.run", true)),
            "settings" | "cosmic-settings" => Some(("settings", "cosmic.settings.open", false)),
            "player" | "cosmic-player" => Some(("player", "cosmic.player.control", false)),
            "screenshot" | "cosmic-screenshot" => Some(("screenshot", "cosmic.screenshot.capture", false)),
            _ => None,
        };
        if let Some((c_app, tool, confirm)) = cosmic_app {
            let hint = if confirm {
                format!("↵ Run in COSMIC {c_app} (confirm)")
            } else {
                format!("↵ Run in COSMIC {c_app} ({peer})")
            };
            return ParsedIntent {
                raw_query: raw.into(),
                clean_text: tokens.clean_text,
                target_peer: peer,
                pinned_app: Some(c_app.into()),
                rids,
                domain: IntentDomain::Cosmic { app: c_app.into() },
                suggested_tool: Some(tool.into()),
                requires_confirm: confirm,
                enter_hint: hint,
            };
        }
        let hint = format!("↵ Run in {} ({})", app, peer);
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: Some(app.clone()),
            rids,
            domain: IntentDomain::Craft { app: app.clone() },
            suggested_tool: Some(format!("craft.{app}.invoke")),
            requires_confirm: false,
            enter_hint: hint,
        };
    }

    // 2. Outbound communications (`comms.*` — confirm-gated!)
    if lower.starts_with("call ") || lower.starts_with("dial ") {
        let peer = tokens.peer.unwrap_or_else(|| "phone".into());
        let hint = format!("↵ Call via @{peer} (confirm)");
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Comms,
            suggested_tool: Some("comms.telephony.dial".into()),
            requires_confirm: true,
            enter_hint: hint,
        };
    }
    if lower.starts_with("text ") || lower.starts_with("message ") || lower.starts_with("send message") {
        let peer = tokens.peer.unwrap_or_else(|| "phone".into());
        let hint = format!("↵ Send message via @{peer} (confirm)");
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Comms,
            suggested_tool: Some("comms.messages.send".into()),
            requires_confirm: true,
            enter_hint: hint,
        };
    }

    // 3. Device controls (`sys.*`)
    if lower.contains("brightness") {
        let peer = tokens.peer.unwrap_or_else(|| "local".into());
        let hint = format!("↵ Set brightness ({peer})");
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Sys,
            suggested_tool: Some("sys.display.set_brightness".into()),
            requires_confirm: false,
            enter_hint: hint,
        };
    }
    if lower.contains("volume") || lower.starts_with("mute") || lower.starts_with("unmute") {
        let peer = tokens.peer.unwrap_or_else(|| "local".into());
        let hint = format!("↵ Adjust audio ({peer})");
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Sys,
            suggested_tool: Some("sys.audio.set_volume".into()),
            requires_confirm: false,
            enter_hint: hint,
        };
    }
    if lower.contains("pause")
        || lower.contains("resume")
        || lower.contains("next track")
        || lower.starts_with("play ")
        || lower == "play"
        || lower == "next"
    {
        let peer = tokens.peer.unwrap_or_else(|| "local".into());
        let hint = format!("↵ Media control ({peer})");
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Sys,
            suggested_tool: Some("sys.media.ctl".into()),
            requires_confirm: false,
            enter_hint: hint,
        };
    }
    if lower.contains("dnd") || lower.contains("do not disturb") || lower.starts_with("silence") {
        let peer = tokens.peer.unwrap_or_else(|| "local".into());
        let hint = format!("↵ Toggle Do Not Disturb ({peer})");
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Sys,
            suggested_tool: Some("sys.dnd.set".into()),
            requires_confirm: false,
            enter_hint: hint,
        };
    }
    if lower.contains("installed app")
        || lower.contains("list app")
        || lower.contains("what app")
        || lower.contains("which app")
        || lower.contains("my apps")
        || lower == "apps"
    {
        let peer = tokens.peer.unwrap_or_else(|| "local".into());
        let hint = format!("↵ List installed apps ({peer})");
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Sys,
            suggested_tool: Some("sys.apps.list".into()),
            requires_confirm: false,
            enter_hint: hint,
        };
    }
    if lower.starts_with("open ") || lower.starts_with("launch ") {
        let peer = tokens.peer.unwrap_or_else(|| "local".into());
        let hint = format!("↵ Open app ({peer})");
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Sys,
            suggested_tool: Some("sys.apps.launch".into()),
            requires_confirm: false,
            enter_hint: hint,
        };
    }

    // 4. Cross-device monitoring (`fabric.*`)
    if lower.contains("battery")
        || lower.contains("running")
        || lower.contains("build")
        || lower.contains("devices")
        || lower.contains("status")
    {
        let peer = tokens.peer.unwrap_or_else(|| "local".into());
        let tool = if lower.contains("build") || lower.contains("running") {
            "fabric.proc.list"
        } else if lower.contains("devices") {
            "fabric.peers.list"
        } else {
            "fabric.device.status"
        };
        let hint = format!("↵ Check fabric ({peer})");
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Fabric,
            suggested_tool: Some(tool.into()),
            requires_confirm: false,
            enter_hint: hint,
        };
    }

    // 5. Personal assistant PIM (`pim.*`)
    if lower.contains("calendar") || lower.contains("schedule") {
        let peer = tokens.peer.unwrap_or_else(|| "local".into());
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Pim,
            suggested_tool: Some("pim.calendar.list".into()),
            requires_confirm: false,
            enter_hint: "↵ Check calendar".into(),
        };
    }
    if lower.contains("timer") {
        let peer = tokens.peer.unwrap_or_else(|| "local".into());
        return ParsedIntent {
            raw_query: raw.into(),
            clean_text: tokens.clean_text,
            target_peer: peer,
            pinned_app: None,
            rids: vec![],
            domain: IntentDomain::Pim,
            suggested_tool: Some("pim.timer.set".into()),
            requires_confirm: false,
            enter_hint: "↵ Start timer".into(),
        };
    }

    // 6. Context-bound Craft edit (e.g. focused window is a Craft app + edit verb)
    if let Some(ref focused) = ctx.focused_app {
        let f_lower = focused.to_lowercase();
        let is_craft = ["photocraft", "vectorcraft", "wordcraft", "pdfcraft"]
            .iter()
            .any(|c| f_lower.contains(c));
        let has_edit_verb = ["export", "resize", "crop", "layer", "align", "monochrome", "convert"]
            .iter()
            .any(|v| lower.contains(v));
        if is_craft && has_edit_verb {
            let peer = tokens.peer.unwrap_or_else(|| "local".into());
            let hint = format!("↵ Run in {focused} ({peer})");
            return ParsedIntent {
                raw_query: raw.into(),
                clean_text: tokens.clean_text,
                target_peer: peer,
                pinned_app: Some(f_lower.clone()),
                rids,
                domain: IntentDomain::Craft { app: f_lower.clone() },
                suggested_tool: Some(format!("craft.{f_lower}.invoke")),
                requires_confirm: false,
                enter_hint: hint,
            };
        }
    }

    // 7. General Q&A (zero UXP capabilities minted)
    let peer = tokens.peer.unwrap_or_else(|| "local".into());
    ParsedIntent {
        raw_query: raw.into(),
        clean_text: tokens.clean_text,
        target_peer: peer,
        pinned_app: None,
        rids: vec![],
        domain: IntentDomain::General,
        suggested_tool: None,
        requires_confirm: false,
        enter_hint: "↵ Ask MinOS".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo_result() -> Vec<SearchResult> {
        vec![SearchResult {
            id: 1,
            name: "PhotoCraft".into(),
            description: "Image Editor".into(),
            icon: None,
        }]
    }

    #[test]
    fn short_app_name_uses_pop_launcher() {
        let action = resolve_enter_action(
            "photo",
            &photo_result(),
            &ActiveContext::default(),
            IntentMode::Automatic,
        )
        .unwrap();
        assert!(matches!(
            action,
            EnterAction::PopLauncherItem { id: 1, .. }
        ));
    }

    #[test]
    fn power_user_tokens_route_to_peer_and_app() {
        let action = resolve_enter_action(
            "@builder !photocraft resize ux://me/home/brand/hero.png",
            &[],
            &ActiveContext::default(),
            IntentMode::Automatic,
        )
        .unwrap();
        match action {
            EnterAction::RunIntent(intent) => {
                assert_eq!(intent.target_peer, "builder");
                assert_eq!(intent.pinned_app.as_deref(), Some("photocraft"));
                assert_eq!(intent.rids, vec!["ux://me/home/brand/hero.png"]);
                assert_eq!(intent.suggested_tool.as_deref(), Some("craft.photocraft.invoke"));
            }
            _ => panic!("expected RunIntent"),
        }
    }

    #[test]
    fn voice_or_text_assistant_commands_classify_cleanly() {
        let call = resolve_enter_action(
            "call Mom",
            &[],
            &ActiveContext::default(),
            IntentMode::Automatic,
        )
        .unwrap();
        match call {
            EnterAction::RunIntent(i) => {
                assert_eq!(i.domain, IntentDomain::Comms);
                assert_eq!(i.target_peer, "phone");
                assert!(i.requires_confirm);
            }
            _ => panic!("expected RunIntent"),
        }

        let build = resolve_enter_action(
            "is the build on @builder done?",
            &[],
            &ActiveContext::default(),
            IntentMode::Automatic,
        )
        .unwrap();
        match build {
            EnterAction::RunIntent(i) => {
                assert_eq!(i.domain, IntentDomain::Fabric);
                assert_eq!(i.target_peer, "builder");
                assert_eq!(i.suggested_tool.as_deref(), Some("fabric.proc.list"));
            }
            _ => panic!("expected RunIntent"),
        }

        let apps = resolve_enter_action(
            "What installed apps do we have?",
            &[],
            &ActiveContext::default(),
            IntentMode::Automatic,
        )
        .unwrap();
        match apps {
            EnterAction::RunIntent(i) => {
                assert_eq!(i.domain, IntentDomain::Sys);
                assert_eq!(i.suggested_tool.as_deref(), Some("sys.apps.list"));
            }
            _ => panic!("expected RunIntent"),
        }
    }

    #[test]
    fn focused_craft_window_binds_natural_edit_intent() {
        let ctx = ActiveContext {
            focused_app: Some("VectorCraft".into()),
            focused_rid: Some("ux://me/home/brand/logo.svg".into()),
        };
        let action = resolve_enter_action(
            "make this logo monochrome and export 512px png",
            &[],
            &ctx,
            IntentMode::Automatic,
        )
        .unwrap();
        match action {
            EnterAction::RunIntent(i) => {
                assert_eq!(
                    i.domain,
                    IntentDomain::Craft {
                        app: "vectorcraft".into()
                    }
                );
                assert_eq!(i.rids, vec!["ux://me/home/brand/logo.svg"]);
            }
            _ => panic!("expected RunIntent"),
        }
    }
}

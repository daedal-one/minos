use minos_launcher::agent::{AgentOutcome, run_intent};
use minos_launcher::intent::{ActiveContext, EnterAction, IntentMode, resolve_enter_action};
use minos_launcher::llm::{AgentConfig, LlmClient, ProviderKind};
#[cfg(not(feature = "cosmic-ui"))]
use minos_launcher::state::LauncherMachine;
use std::io::{self, Write};
use std::path::PathBuf;

// Not `#[tokio::main]`: libcosmic/iced starts its own tokio executor, and tokio panics when a
// runtime is started inside another ("Cannot start a runtime from within a runtime"). Only the
// CLI paths get a runtime of their own.
fn main() {
    tracing_subscriber::fmt::init();
    let args: Vec<String> = std::env::args().collect();

    let cli_runtime = || {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime")
    };

    if args.iter().any(|a| a == "--setup") {
        cli_runtime().block_on(run_cli_onboarding());
        return;
    }

    if args.iter().any(|a| a == "--test-connection") {
        let code = cli_runtime().block_on(run_cli_test_connection());
        std::process::exit(code);
    }

    if args.iter().any(|a| a == "--sync-profile") {
        run_cli_sync_profile();
        return;
    }

    if let Some(pos) = args.iter().position(|a| a == "--ask") {
        let query = args[pos + 1..].join(" ");
        cli_runtime().block_on(run_cli_ask(&query));
        return;
    }

    #[cfg(feature = "cosmic-ui")]
    {
        let settings = args.iter().any(|a| a == "--settings");
        let first_boot = args.iter().any(|a| a == "--first-boot")
            || std::env::var("MINOS_FIRST_BOOT").as_deref() == Ok("1");
        if settings
            && !first_boot
            && std::env::var("XDG_SESSION_DESKTOP").as_deref() != Ok("minos-agentshell")
            && std::process::Command::new("cosmic-settings")
                .arg("minos")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok()
        {
            return;
        }
        let flags = minos_launcher::cosmic_app::LaunchFlags {
            background: args.iter().any(|a| a == "--background"),
            settings,
            first_boot,
            action: settings.then(|| "settings".into()),
        };
        if let Err(e) = minos_launcher::cosmic_app::run(flags) {
            tracing::error!(error = %e, "minos-launcher UI exited with error");
        }
        return;
    }

    #[cfg(not(feature = "cosmic-ui"))]
    {
        let cfg_path = AgentConfig::default_path();
        let config = AgentConfig::load_from(&cfg_path).ok().flatten();
        let machine = LauncherMachine::with_config(config);
        tracing::info!(
            phase = ?machine.phase,
            configured = machine.agent_config.is_some(),
            "minos-launcher initialized (headless)"
        );
    }
}

async fn run_cli_onboarding() {
    println!("=== Welcome to MinOS AI Setup (3 steps) ===\n");
    println!("Step 1/3 — Choose your API provider:");
    println!("  [1] Google Gemini (default: gemini-2.5-flash)");
    println!("  [2] Anthropic Claude (default: claude-sonnet-4-20250514)");
    println!("  [3] OpenAI / Compatible (default: gpt-4o-mini)");
    print!("Select [1-3] (default 1): ");
    let _ = io::stdout().flush();

    let mut choice = String::new();
    let _ = io::stdin().read_line(&mut choice);
    let provider = match choice.trim() {
        "2" => ProviderKind::Claude,
        "3" => ProviderKind::OpenAiCompatible,
        _ => ProviderKind::Gemini,
    };

    println!("\nStep 2/3 — Connect {} API Key:", provider.display_name());
    print!("API Key: ");
    let _ = io::stdout().flush();
    let mut api_key = String::new();
    let _ = io::stdin().read_line(&mut api_key);
    let api_key = api_key.trim().to_string();

    let mut cfg = AgentConfig::default_for(provider, api_key);
    print!("Model [{}]: ", cfg.model);
    let _ = io::stdout().flush();
    let mut model = String::new();
    let _ = io::stdin().read_line(&mut model);
    if !model.trim().is_empty() {
        cfg.model = model.trim().to_string();
    }

    println!("Testing connection to {}...", cfg.provider.display_name());
    let client = LlmClient::new(cfg.clone());
    match client.test_connection().await {
        Ok(ms) => println!("  ✓ Connected in {ms} ms"),
        Err(e) => println!("  ! Connection test failed ({e}) — saving anyway so you can retry"),
    }

    println!("\nStep 3/3 — MinOS Trust Defaults:");
    println!("  • Intent detection: Automatic (always shows what Enter will do)");
    println!("  • Outbound calls/messages: Always require confirmation");
    println!("  • Voice: Local-first with automatic UXP offload");

    let path = AgentConfig::default_path();
    match cfg.save_to(&path) {
        Ok(()) => println!("\n✓ Saved securely (0600) to {}", path.display()),
        Err(e) => eprintln!("Failed to save config: {e}"),
    }
}

async fn run_cli_test_connection() -> i32 {
    let path = AgentConfig::default_path();
    let cfg = match AgentConfig::load_from(&path) {
        Ok(Some(c)) => c,
        Ok(None) => {
            eprintln!("Save your AI configuration first.");
            return 1;
        }
        Err(e) => {
            eprintln!("Failed reading {}: {e}", path.display());
            return 1;
        }
    };
    if cfg.api_key.trim().is_empty() {
        eprintln!("Enter an API key first.");
        return 1;
    }
    let provider_name = cfg.provider.display_name();
    let model = cfg.model.clone();
    let client = LlmClient::new(cfg);
    match client.test_connection().await {
        Ok(ms) => {
            println!("✓ Connected to {provider_name} ({model}) in {ms} ms");
            0
        }
        Err(e) => {
            eprintln!("✗ {e}");
            1
        }
    }
}

fn run_cli_sync_profile() {
    #[cfg(unix)]
    {
        use minos_launcher::uxp_identity::{
            MirroredFabricProfile, default_agent_socket, detect_local_user_profile,
            publish_profile_via_socket,
        };
        let Some(cfg) = AgentConfig::load_from(&AgentConfig::default_path()).ok().flatten() else {
            return;
        };
        let (username, real_name) = detect_local_user_profile();
        if username.is_none() && real_name.is_none() {
            return;
        }
        let profile = MirroredFabricProfile {
            username: username.clone(),
            real_name: real_name.or(username),
            source_peer: None,
            authoritative_user: true,
            ai_enabled: Some(cfg.ai_enabled),
            ai_provider: serde_json::to_value(cfg.provider)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string)),
            ai_model: Some(cfg.model),
            auto_intent: Some(cfg.intent_mode == IntentMode::Automatic),
            confirm_comms: Some(cfg.always_confirm_comms),
            voice_offload: Some(cfg.voice_auto_offload),
        };
        let _ = publish_profile_via_socket(&default_agent_socket(), &profile);
    }
}

async fn run_cli_ask(query: &str) {
    let path = AgentConfig::default_path();
    let Some(cfg) = AgentConfig::load_from(&path).ok().flatten() else {
        eprintln!("MinOS AI is not configured yet. Run `minos-launcher --setup` first.");
        return;
    };

    let Some(EnterAction::RunIntent(intent)) =
        resolve_enter_action(query, &[], &ActiveContext::default(), IntentMode::Automatic)
    else {
        println!("No intent resolved.");
        return;
    };

    println!("{}", intent.enter_hint);
    let sock = uxp_mcp_bridge::control::default_control_socket_path().unwrap_or_else(|e| {
        tracing::warn!(error = %e, "failed to resolve uxp-mcp-bridge control socket path");
        PathBuf::new()
    });

    match run_intent(&cfg, &intent, false, &sock).await {
        Ok(AgentOutcome::Answered(text)) => println!("\n{text}"),
        Ok(AgentOutcome::ExecutedTool { tool, peer, result }) => {
            println!("\n✓ Executed {tool} on @{peer}:\n{result}");
        }
        Ok(AgentOutcome::NeedsConsent {
            tool,
            peer,
            reason,
            requested_scope,
            ..
        }) => {
            println!("\n⚠ Consent required for {tool} on @{peer} ({requested_scope}): {reason}");
        }
        Err(e) => eprintln!("Error: {e}"),
    }
}

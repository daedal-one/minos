//! `minosctl` CLI client & built-in MCP stdio server launcher (`mcp-shell`, `mcp-genui`)
//! for `minosd`.

use minos_harness::HarnessKind;
use minosd::{
    ApprovalDecision, BuiltinMcpKind, BuiltinMcpServer, MinosdClient, default_minosd_socket_path,
};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;

fn print_usage() {
    println!(
        "minosctl {ver} — Control CLI & MCP Bridge for minosd\n\n\
         USAGE:\n  \
           minosctl [--socket <PATH>] [--json] <SUBCOMMAND>\n\n\
         SUBCOMMANDS:\n  \
           status                         Show daemon health, active room, bubbles, and leases\n  \
           rooms                          List workspace rooms\n  \
           bubbles [--room <ID>]          List active and Sediment bubbles\n  \
           send <BUBBLE_ID> <PROMPT...>   Send a natural prompt / harness turn to a bubble\n  \
           pop <BUBBLE_ID>                Hold-to-Pop a bubble into the 8s Undo buffer\n  \
           restore <BUBBLE_ID>            Undo a popped bubble (or promote from Sediment)\n  \
           archive <BUBBLE_ID>            Move a bubble into the Sediment tray\n  \
           unarchive <BUBBLE_ID>          Restore a bubble from Sediment into active slots\n  \
           harness <BUBBLE_ID> <KIND>     Switch bubble harness (claude-code|codex|gemini|dsh|opencode|mock)\n  \
           trace <BUBBLE_ID>              Inspect structured trace.jsonl events for a bubble\n  \
           ui get                         Show active UiProfile, WCAG contrast, and history\n  \
           ui adapt <JSON_PATCH>          Apply a GuardrailValidator-checked UiProfile patch\n  \
           ui rollback                    Revert the most recent UI adaptation\n  \
           ui reset                       Restore factory Safe-Mode UiProfile defaults\n  \
           approve <GATE_ID>              Approve (or --deny) a pending OS-Trusted Approval Gate\n  \
           mcp-shell --bubble <ID>        Run built-in minos-shell MCP server over stdio\n  \
           mcp-genui --bubble <ID>        Run built-in minos-genui SEP-1865 MCP server over stdio",
        ver = env!("CARGO_PKG_VERSION")
    );
}

#[tokio::main]
async fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.is_empty() || raw_args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return ExitCode::SUCCESS;
    }
    if raw_args.iter().any(|a| a == "-V" || a == "--version") {
        println!("minosctl {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    // Extract `--socket <path>` and `--json` from anywhere in argv so both
    // `minosctl --socket X mcp-shell --bubble Y` and `minosctl mcp-shell --socket X --bubble Y`
    // (synthesized by `minos-harness`) work identically!
    let mut socket_override: Option<PathBuf> = None;
    let mut force_json = false;
    let mut positional: Vec<String> = Vec::with_capacity(raw_args.len());
    let mut idx = 0;
    while idx < raw_args.len() {
        match raw_args[idx].as_str() {
            "--socket" => {
                let Some(val) = raw_args.get(idx + 1) else {
                    eprintln!("error: --socket requires a path");
                    return ExitCode::from(2);
                };
                socket_override = Some(PathBuf::from(val));
                idx += 2;
            }
            "--json" => {
                force_json = true;
                idx += 1;
            }
            other => {
                positional.push(other.to_string());
                idx += 1;
            }
        }
    }

    if positional.is_empty() {
        print_usage();
        return ExitCode::from(2);
    }

    let sock_path = match socket_override {
        Some(p) => p,
        None => match default_minosd_socket_path() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("error resolving minosd socket path: {e}");
                return ExitCode::FAILURE;
            }
        },
    };

    // Handle built-in stdio MCP server modes (`mcp-shell` & `mcp-genui`)
    if positional[0] == "mcp-shell" || positional[0] == "mcp-genui" {
        let kind = if positional[0] == "mcp-shell" {
            BuiltinMcpKind::MinosShell
        } else {
            BuiltinMcpKind::MinosGenui
        };
        let bubble_id = extract_flag(&positional[1..], "--bubble")
            .or_else(|| std::env::var("MINOS_BUBBLE_ID").ok())
            .filter(|s| !s.trim().is_empty());
        let Some(bid) = bubble_id else {
            eprintln!("error: {} requires --bubble <id>", positional[0]);
            return ExitCode::from(2);
        };

        // Env only: argv is world-readable through /proc.
        let Some(token) = std::env::var("MINOS_AGENT_TOKEN")
            .ok()
            .filter(|s| !s.trim().is_empty())
        else {
            eprintln!("error: {} requires MINOS_AGENT_TOKEN", positional[0]);
            return ExitCode::from(2);
        };
        let server = BuiltinMcpServer::new_remote(kind, bid, sock_path, token);
        if let Err(e) = server.run_stdio().await {
            eprintln!("MCP server error: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let client = MinosdClient::new(sock_path);
    match run_command(&client, &positional, force_json).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

async fn run_command(
    client: &MinosdClient,
    args: &[String],
    force_json: bool,
) -> Result<(), String> {
    match args[0].as_str() {
        "status" => {
            let res = client
                .call("minosd.status", json!({}))
                .await
                .map_err(|e| e.to_string())?;
            print_value(&res, force_json);
        }

        "rooms" => {
            let res = client
                .call("minosd.room.list", json!({}))
                .await
                .map_err(|e| e.to_string())?;
            if force_json {
                print_value(&res, true);
            } else if let Some(rooms) = res.get("rooms").and_then(Value::as_array) {
                for r in rooms {
                    println!(
                        "{:<14} {} ({})",
                        r["room_id"].as_str().unwrap_or(""),
                        r["title"].as_str().unwrap_or(""),
                        r["working_dir"].as_str().unwrap_or("")
                    );
                }
            } else {
                print_value(&res, false);
            }
        }

        "bubbles" => {
            let room_filter = extract_flag(&args[1..], "--room");
            let res = client
                .call("minosd.bubble.list", json!({ "room_id": room_filter }))
                .await
                .map_err(|e| e.to_string())?;
            if force_json {
                print_value(&res, true);
            } else if let Some(bubbles) = res.get("bubbles").and_then(Value::as_array) {
                for b in bubbles {
                    let archived = b["archived"].as_bool().unwrap_or(false);
                    let tag = if archived { "sediment" } else { "active" };
                    println!(
                        "{:<18} [room: {:<10} | {:<8} | {:>3}% {:<9} | {:<11}] {}",
                        b["bubble_id"].as_str().unwrap_or(""),
                        b["room_id"].as_str().unwrap_or(""),
                        tag,
                        b["focus_pct"].as_u64().unwrap_or(0),
                        b["model_tier"].as_str().unwrap_or(""),
                        b["harness"].as_str().unwrap_or(""),
                        b["title"].as_str().unwrap_or("")
                    );
                }
            } else {
                print_value(&res, false);
            }
        }

        "send" => {
            if args.len() < 3 {
                return Err("usage: minosctl send <bubble_id> <prompt...>".to_string());
            }
            let bubble_id = &args[1];
            let prompt = args[2..].join(" ");
            let res = client
                .send_prompt(bubble_id, &prompt)
                .await
                .map_err(|e| e.to_string())?;
            if force_json {
                print_value(&res, true);
            } else {
                println!(
                    "[{} | {}] {}",
                    res["harness_executed"].as_str().unwrap_or("harness"),
                    res["model_tier"].as_str().unwrap_or("tier"),
                    res["assistant_text"].as_str().unwrap_or("")
                );
            }
        }

        "pop" => {
            let Some(bid) = args.get(1) else {
                return Err("usage: minosctl pop <bubble_id>".to_string());
            };
            let res = client
                .pop_bubble(bid)
                .await
                .map_err(|e| e.to_string())?;
            print_value(&res, force_json);
        }

        "restore" => {
            let Some(bid) = args.get(1) else {
                return Err("usage: minosctl restore <bubble_id>".to_string());
            };
            let res = client
                .restore_bubble(bid)
                .await
                .map_err(|e| e.to_string())?;
            print_value(&res, force_json);
        }

        "archive" => {
            let Some(bid) = args.get(1) else {
                return Err("usage: minosctl archive <bubble_id>".to_string());
            };
            let res = client
                .call("minosd.bubble.archive", json!({ "bubble_id": bid }))
                .await
                .map_err(|e| e.to_string())?;
            print_value(&res, force_json);
        }

        "unarchive" => {
            let Some(bid) = args.get(1) else {
                return Err("usage: minosctl unarchive <bubble_id>".to_string());
            };
            let res = client
                .call("minosd.bubble.unarchive", json!({ "bubble_id": bid }))
                .await
                .map_err(|e| e.to_string())?;
            print_value(&res, force_json);
        }

        "harness" => {
            if args.len() < 3 {
                return Err("usage: minosctl harness <bubble_id> <kind> [--focus <pct>]".to_string());
            }
            let bid = &args[1];
            let kind = HarnessKind::from_str(&args[2])?;
            let focus = extract_flag(&args[3..], "--focus")
                .and_then(|s| s.parse::<u8>().ok());
            let res = client
                .switch_harness(Some(bid), kind, focus)
                .await
                .map_err(|e| e.to_string())?;
            print_value(&res, force_json);
        }

        "trace" => {
            let Some(bid) = args.get(1) else {
                return Err("usage: minosctl trace <bubble_id> [--limit <n>]".to_string());
            };
            let limit = extract_flag(&args[2..], "--limit")
                .and_then(|s| s.parse::<usize>().ok());
            let res = client
                .list_trace(bid, limit)
                .await
                .map_err(|e| e.to_string())?;
            print_value(&res, force_json);
        }

        "ui" => {
            let Some(sub) = args.get(1).map(String::as_str) else {
                return Err("usage: minosctl ui <get|adapt|rollback|reset>".to_string());
            };
            match sub {
                "get" => {
                    let res = client.ui_get(true).await.map_err(|e| e.to_string())?;
                    print_value(&res, force_json);
                }
                "adapt" => {
                    let Some(raw_json) = args.get(2) else {
                        return Err("usage: minosctl ui adapt <json_patch> [--reason <text>]".to_string());
                    };
                    let patch: Value = serde_json::from_str(raw_json)
                        .map_err(|e| format!("invalid JSON patch: {e}"))?;
                    let reason = extract_flag(&args[3..], "--reason");
                    let res = client
                        .ui_adapt(patch, reason.as_deref())
                        .await
                        .map_err(|e| e.to_string())?;
                    print_value(&res, force_json);
                }
                "rollback" => {
                    let steps = extract_flag(&args[2..], "--steps")
                        .and_then(|s| s.parse::<usize>().ok());
                    let res = client
                        .ui_rollback(steps)
                        .await
                        .map_err(|e| e.to_string())?;
                    print_value(&res, force_json);
                }
                "reset" => {
                    let reason = extract_flag(&args[2..], "--reason");
                    let res = client
                        .ui_reset(reason.as_deref())
                        .await
                        .map_err(|e| e.to_string())?;
                    print_value(&res, force_json);
                }
                other => {
                    return Err(format!("unknown ui subcommand '{other}'"));
                }
            }
        }

        "approve" => {
            if args.len() < 2 {
                return Err("usage: minosctl approve <gate_id> [--deny]".to_string());
            }
            let gate_id = &args[1];
            // The confirm token is read from the authenticated state, never taken from argv.
            let state = client.get_state(None).await.map_err(|e| e.to_string())?;
            let token = state
                .approvals
                .iter()
                .find(|gate| &gate.approval_id == gate_id)
                .and_then(|gate| gate.confirm_token.clone())
                .ok_or_else(|| format!("no pending approval gate '{gate_id}'"))?;
            let decision = if args[2..].iter().any(|a| a == "--deny") {
                ApprovalDecision::Deny
            } else if let Some(d) = extract_flag(&args[2..], "--decision") {
                match d.as_str() {
                    "deny" => ApprovalDecision::Deny,
                    "allow_for_lease" => ApprovalDecision::AllowForLease,
                    _ => ApprovalDecision::AllowOnce,
                }
            } else {
                ApprovalDecision::AllowOnce
            };
            let res = client
                .resolve_approval(gate_id, &token, decision)
                .await
                .map_err(|e| e.to_string())?;
            print_value(&res, force_json);
        }

        other => {
            return Err(format!("unknown subcommand '{other}' (run with --help)"));
        }
    }
    Ok(())
}

fn extract_flag(args: &[String], flag: &str) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            return args.get(i + 1).cloned();
        }
        i += 1;
    }
    None
}

fn print_value(val: &Value, _raw: bool) {
    if let Ok(pretty) = serde_json::to_string_pretty(val) {
        println!("{pretty}");
    } else {
        println!("{val}");
    }
}

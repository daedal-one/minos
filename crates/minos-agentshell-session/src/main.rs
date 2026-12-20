//! `minos-agentshell-session` CLI entrypoint:
//! - `minos-agentshell-session [run] [OPTIONS]` — supervises `minosd` + Wayland compositor (`labwc`/`cage`)
//! - `minos-agentshell-session --dry-run [OPTIONS]` — emits resolved `SessionLaunchPlan` JSON without spawning
//! - `minos-agentshell-session hw-status [--pretty]` — probes battery, backlight, PipeWire & NetworkManager

use minos_agentshell_session::{
    CompositorKind, SessionConfig, build_launch_plan, discover_removable_volumes,
    discover_system_desktop_apps, probe_hardware_status, resolve_session_runtime_dir_path,
    run_session,
};
use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;

#[derive(Debug, PartialEq, Eq)]
enum CliCommand {
    Help,
    Version,
    HwStatus { pretty: bool },
    ListApps { pretty: bool },
    ListVolumes { pretty: bool },
    Run { config: SessionConfig, dry_run: bool },
}

fn print_usage() {
    println!(
        "minos-agentshell-session {ver} — MinOS AgentShell Wayland Session Supervisor & Hardware Bridge\n\n\
         USAGE:\n  \
           minos-agentshell-session [run] [OPTIONS]\n  \
           minos-agentshell-session hw-status [--pretty]\n  \
           minos-agentshell-session list-apps [--pretty]\n  \
           minos-agentshell-session list-volumes [--pretty]\n\n\
         OPTIONS:\n  \
           --compositor <cage|labwc>   Wayland compositor mode (default: labwc)\n  \
           --browser <PATH>            Ozone-Wayland browser binary (default: chromium)\n  \
           --cage-bin <PATH>           Path to cage binary (default: cage)\n  \
           --labwc-bin <PATH>          Path to labwc binary (default: labwc)\n  \
           --minosd-bin <PATH>         Path to minosd binary (default: minosd)\n  \
           --http-host <HOST>          minosd loopback host (default: 127.0.0.1)\n  \
           --http-port, --port <PORT>  minosd HTTP/WS port (default: 4319)\n  \
           --web-dir, --static-dir <P> Static AgentShell web root passed to minosd --static-dir\n  \
           --data-dir <PATH>           Persistent minosd state directory\n  \
           --default-harness <KIND>    Default execution harness passed to minosd\n  \
           --browser-arg <ARG>         Additional flag forwarded to the browser process\n  \
           --ready-timeout-ms <MS>     Max wait for minosd /api/health readiness (default: 15000)\n  \
           --no-spawn-minosd           Attach/wait for external minosd without spawning\n  \
           --dry-run                   Print JSON SessionLaunchPlan without spawning processes\n  \
           -h, --help                  Print help\n  \
           -V, --version               Print version",
        ver = env!("CARGO_PKG_VERSION")
    );
}

fn parse_cli<I: IntoIterator<Item = String>>(
    iter: I,
    base_config: SessionConfig,
) -> Result<CliCommand, String> {
    let mut args = iter.into_iter().peekable();
    match args.peek().map(String::as_str) {
        Some("-h" | "--help") => return Ok(CliCommand::Help),
        Some("-V" | "--version") => return Ok(CliCommand::Version),
        Some("hw-status" | "list-apps" | "list-volumes") => {
            let sub = args.next().unwrap();
            let mut pretty = false;
            for arg in args {
                match arg.as_str() {
                    "--pretty" => pretty = true,
                    "-h" | "--help" => return Ok(CliCommand::Help),
                    other => {
                        return Err(format!(
                            "unknown {sub} option '{other}' (expected '--pretty')"
                        ));
                    }
                }
            }
            return Ok(match sub.as_str() {
                "list-apps" => CliCommand::ListApps { pretty },
                "list-volumes" => CliCommand::ListVolumes { pretty },
                _ => CliCommand::HwStatus { pretty },
            });
        }
        Some("run") => {
            let _ = args.next();
        }
        _ => {}
    }

    let mut cfg = base_config;
    let mut dry_run = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(CliCommand::Help),
            "-V" | "--version" => return Ok(CliCommand::Version),
            "--compositor" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--compositor requires 'cage' or 'labwc'".to_string())?;
                cfg.compositor = CompositorKind::from_str(&val)?;
            }
            "--browser" => {
                cfg.browser_bin = args
                    .next()
                    .ok_or_else(|| "--browser requires a binary path".to_string())?;
            }
            "--cage-bin" => {
                cfg.cage_bin = args
                    .next()
                    .ok_or_else(|| "--cage-bin requires a binary path".to_string())?;
            }
            "--labwc-bin" => {
                cfg.labwc_bin = args
                    .next()
                    .ok_or_else(|| "--labwc-bin requires a binary path".to_string())?;
            }
            "--minosd-bin" => {
                cfg.minosd_bin = args
                    .next()
                    .ok_or_else(|| "--minosd-bin requires a binary path".to_string())?;
            }
            "--http-host" => {
                cfg.http_host = args
                    .next()
                    .ok_or_else(|| "--http-host requires a host address".to_string())?;
            }
            "--http-port" | "--port" => {
                let val = args
                    .next()
                    .ok_or_else(|| format!("{arg} requires a TCP port"))?;
                cfg.http_port = val
                    .parse::<u16>()
                    .map_err(|e| format!("invalid port '{val}': {e}"))?;
            }
            "--web-dir" | "--static-dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| format!("{arg} requires a directory path"))?;
                cfg.web_dir = Some(PathBuf::from(val));
            }
            "--data-dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--data-dir requires a directory path".to_string())?;
                cfg.data_dir = Some(PathBuf::from(val));
            }
            "--default-harness" => {
                cfg.default_harness = Some(
                    args.next()
                        .ok_or_else(|| "--default-harness requires a harness name".to_string())?,
                );
            }
            "--browser-arg" => {
                cfg.extra_browser_args.push(
                    args.next()
                        .ok_or_else(|| "--browser-arg requires an argument value".to_string())?,
                );
            }
            "--ready-timeout-ms" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--ready-timeout-ms requires milliseconds".to_string())?;
                cfg.ready_timeout_ms = val
                    .parse::<u64>()
                    .map_err(|e| format!("invalid --ready-timeout-ms '{val}': {e}"))?;
            }
            "--no-spawn-minosd" => {
                cfg.spawn_minosd = false;
            }
            "--dry-run" => {
                dry_run = true;
            }
            other => {
                return Err(format!("unknown option '{other}' (run with --help)"));
            }
        }
    }

    Ok(CliCommand::Run {
        config: cfg,
        dry_run,
    })
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cmd = match parse_cli(std::env::args().skip(1), SessionConfig::from_env()) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };

    match cmd {
        CliCommand::Help => {
            print_usage();
            ExitCode::SUCCESS
        }
        CliCommand::Version => {
            println!("minos-agentshell-session {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        CliCommand::HwStatus { pretty } => {
            let status = probe_hardware_status();
            let serialized = if pretty {
                serde_json::to_string_pretty(&status)
            } else {
                serde_json::to_string(&status)
            };
            match serialized {
                Ok(json) => {
                    println!("{json}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error serializing hardware status: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        CliCommand::ListApps { pretty } => {
            let apps = discover_system_desktop_apps();
            let serialized = if pretty {
                serde_json::to_string_pretty(&apps)
            } else {
                serde_json::to_string(&apps)
            };
            match serialized {
                Ok(json) => {
                    println!("{json}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error serializing desktop apps: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        CliCommand::ListVolumes { pretty } => {
            let volumes = discover_removable_volumes();
            let serialized = if pretty {
                serde_json::to_string_pretty(&volumes)
            } else {
                serde_json::to_string(&volumes)
            };
            match serialized {
                Ok(json) => {
                    println!("{json}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error serializing removable volumes: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        CliCommand::Run {
            config,
            dry_run: true,
        } => {
            let runtime_dir = match resolve_session_runtime_dir_path() {
                Ok(d) => d,
                Err(err) => {
                    eprintln!("error resolving runtime directory: {err}");
                    return ExitCode::FAILURE;
                }
            };
            match build_launch_plan(&config, runtime_dir) {
                Ok(plan) => match serde_json::to_string_pretty(&plan) {
                    Ok(json) => {
                        println!("{json}");
                        ExitCode::SUCCESS
                    }
                    Err(err) => {
                        eprintln!("error serializing launch plan: {err}");
                        ExitCode::FAILURE
                    }
                },
                Err(err) => {
                    eprintln!("error building launch plan: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        CliCommand::Run {
            config,
            dry_run: false,
        } => match run_session(config).await {
            Ok(0) => ExitCode::SUCCESS,
            Ok(code) => ExitCode::from((code.clamp(1, 255)) as u8),
            Err(err) => {
                eprintln!("error running AgentShell session: {err}");
                ExitCode::FAILURE
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_dry_run_cage_and_labwc_modes() {
        let parsed = parse_cli(
            [
                "--compositor",
                "cage",
                "--browser",
                "/run/current-system/sw/bin/chromium",
                "--http-port",
                "4321",
                "--web-dir",
                "/nix/store/demo-web",
                "--dry-run",
            ]
            .into_iter()
            .map(String::from),
            SessionConfig::default(),
        )
        .expect("parse_cli");

        match parsed {
            CliCommand::Run { config, dry_run } => {
                assert!(dry_run);
                assert_eq!(config.compositor, CompositorKind::Cage);
                assert_eq!(config.browser_bin, "/run/current-system/sw/bin/chromium");
                assert_eq!(config.http_port, 4321);
                assert_eq!(config.web_dir, Some(PathBuf::from("/nix/store/demo-web")));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn cli_parses_hw_status_subcommand() {
        let cmd = parse_cli(
            ["hw-status", "--pretty"].into_iter().map(String::from),
            SessionConfig::default(),
        )
        .expect("parse hw-status");
        assert_eq!(cmd, CliCommand::HwStatus { pretty: true });
    }
}

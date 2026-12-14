//! `fabric.*` provider — cross-device state, job monitoring, and consent-gated remote execution
//! across `/uxp/dev/*` and `uxp-agent`'s local Unix control socket.

use crate::policy::{ConsentTier, ToolDomain};
use crate::providers::{ProviderError, ToolProvider, ToolSpec};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::Command;

pub struct FabricProvider {
    uxp_root: PathBuf,
}

impl FabricProvider {
    pub fn new(uxp_root: impl Into<PathBuf>) -> Self {
        Self {
            uxp_root: uxp_root.into(),
        }
    }

    fn read_optional(&self, path: PathBuf) -> Option<String> {
        fs::read_to_string(path).ok().map(|s| s.trim().to_string())
    }
}

fn agent_socket_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("UXP_AGENT_SOCKET") {
        return PathBuf::from(explicit);
    }
    if let Ok(rt) = std::env::var("XDG_RUNTIME_DIR") {
        return PathBuf::from(rt).join("uxp-agent.sock");
    }
    PathBuf::from("/tmp/uxp-agent.sock")
}

#[cfg(unix)]
fn send_agent_exec_peer(peer: &str, cmd: &str) -> Option<Value> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(agent_socket_path()).ok()?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(20)));
    let req = json!({
        "cmd": "exec_peer",
        "peer": peer,
        "argv": ["/bin/sh", "-c", cmd],
    });
    let mut line = serde_json::to_string(&req).ok()?;
    line.push('\n');
    stream.write_all(line.as_bytes()).ok()?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).ok()?;
    let parsed: Value = serde_json::from_str(reply.trim()).ok()?;
    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    parsed.get("result").cloned()
}

#[cfg(not(unix))]
fn send_agent_exec_peer(_peer: &str, _cmd: &str) -> Option<Value> {
    None
}

impl ToolProvider for FabricProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "fabric.peers.list".into(),
                description: "List all UXP-enabled devices currently visible under /uxp/dev.".into(),
                domain: ToolDomain::Fabric,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({ "type": "object", "properties": {} }),
            },
            ToolSpec {
                name: "fabric.device.status".into(),
                description: "Read device health, battery, OS update status, and active foreground activity from /uxp/dev/<peer>/sys.".into(),
                domain: ToolDomain::Fabric,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "peer": { "type": "string", "description": "Target UXP peer name (defaults to request peer)" }
                    }
                }),
            },
            ToolSpec {
                name: "fabric.proc.list".into(),
                description: "Inspect active jobs, builds, or background tasks running on a UXP peer (/uxp/dev/<peer>/ipc/proc).".into(),
                domain: ToolDomain::Fabric,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "peer": { "type": "string" }
                    }
                }),
            },
            ToolSpec {
                name: "fabric.exec.run".into(),
                description: "Execute a command or build job on a target UXP fabric peer (`ipc/exec`, e.g. @builder). Requires explicit user consent.".into(),
                domain: ToolDomain::Fabric,
                consent_tier: ConsentTier::RequireConfirm,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "peer": { "type": "string", "description": "Target peer alias or device ID (e.g. 'builder')" },
                        "command": { "type": "string", "description": "Shell command to execute" },
                        "cwd": { "type": "string", "description": "Optional working directory" },
                        "wait": { "type": "boolean", "description": "Wait up to 15s for completion output (default true)" }
                    },
                    "required": ["command"]
                }),
            },
        ]
    }

    fn call(&self, tool_name: &str, peer: &str, args: &Value) -> Result<Value, ProviderError> {
        match tool_name {
            "fabric.peers.list" => {
                let dev_dir = self.uxp_root.join("dev");
                let mut peers = Vec::new();
                if dev_dir.exists() {
                    for entry in fs::read_dir(&dev_dir)? {
                        let entry = entry?;
                        if entry.file_type()?.is_dir()
                            && let Some(name) = entry.file_name().to_str()
                        {
                            peers.push(name.to_string());
                        }
                    }
                }
                peers.sort();
                Ok(json!({ "peers": peers }))
            }
            "fabric.device.status" => {
                let target = args.get("peer").and_then(Value::as_str).unwrap_or(peer);
                let sys_dir = self.uxp_root.join("dev").join(target).join("sys");
                if !sys_dir.exists() {
                    return Err(ProviderError::Unavailable(format!(
                        "peer '{}' has no mounted sys/ directory",
                        target
                    )));
                }
                let battery = self.read_optional(sys_dir.join("battery"));
                let info = self.read_optional(sys_dir.join("info"));
                let activity = self.read_optional(sys_dir.join("activity"));
                let os_update = fs::read_to_string("/run/minos/update-status.json")
                    .ok()
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok());
                Ok(json!({
                    "peer": target,
                    "battery": battery,
                    "info": info,
                    "activity": activity,
                    "os_update": os_update,
                }))
            }
            "fabric.proc.list" => {
                let target = args.get("peer").and_then(Value::as_str).unwrap_or(peer);
                let proc_dir = self.uxp_root.join("dev").join(target).join("ipc/proc");
                let mut jobs = Vec::new();
                if proc_dir.exists() {
                    for entry in fs::read_dir(&proc_dir)? {
                        let entry = entry?;
                        let name = entry.file_name().to_string_lossy().to_string();
                        let path = entry.path();
                        // Support both UXP 11-services directory layout (`ipc/proc/<id>/{status,stdio}`)
                        // and flat-file mock entries (`ipc/proc/<id>`).
                        if path.is_dir() {
                            let status = fs::read_to_string(path.join("status"))
                                .ok()
                                .and_then(|s| serde_json::from_str::<Value>(&s).ok());
                            let stdio = fs::read_to_string(path.join("stdio"))
                                .ok()
                                .map(|s| s.trim().to_string());
                            jobs.push(json!({
                                "id": name,
                                "status": status,
                                "output": stdio,
                            }));
                        } else {
                            let raw = fs::read_to_string(&path).ok();
                            let parsed = raw
                                .as_deref()
                                .and_then(|s| serde_json::from_str::<Value>(s).ok());
                            match parsed {
                                Some(obj) => jobs.push(obj),
                                None => jobs.push(json!({
                                    "id": name,
                                    "state": raw.map(|s| s.trim().to_string())
                                })),
                            }
                        }
                    }
                }
                Ok(json!({ "peer": target, "jobs": jobs }))
            }
            "fabric.exec.run" => {
                let target = args.get("peer").and_then(Value::as_str).unwrap_or(peer);
                let cmd = args
                    .get("command")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| ProviderError::InvalidArgs("missing non-empty 'command'".into()))?;
                let cwd = args.get("cwd").and_then(Value::as_str);
                let _wait = args.get("wait").and_then(Value::as_bool).unwrap_or(true);

                let full_cmd = match cwd {
                    Some(dir) if !dir.trim().is_empty() => format!("cd {} && {cmd}", dir),
                    _ => cmd.to_string(),
                };

                // 1. Live UXP Continuity `exec_peer` via `uxp-agent.sock`
                if target != "local"
                    && let Some(remote_res) = send_agent_exec_peer(target, &full_cmd)
                {
                    return Ok(json!({
                        "peer": target,
                        "transport": "uxp-quic",
                        "job": remote_res,
                    }));
                }

                // 2. Mounted `/uxp/dev/<target>/ipc/exec` FUSE file (`ExecSpawnReq` schema)
                let exec_path = self.uxp_root.join("dev").join(target).join("ipc/exec");
                if target != "local" && exec_path.exists() {
                    let spawn_req = json!({
                        "argv": ["/bin/sh", "-c", full_cmd],
                    });
                    let payload_bytes = serde_json::to_vec(&spawn_req)
                        .map_err(|e| ProviderError::InvalidArgs(e.to_string()))?;
                    fs::write(&exec_path, &payload_bytes)?;
                    return Ok(json!({
                        "peer": target,
                        "transport": "uxp-fsd",
                        "command": cmd,
                        "status": "dispatched",
                    }));
                }

                if target != "local" {
                    return Err(ProviderError::Unavailable(format!(
                        "fabric peer '{target}' is not currently reachable over UXP"
                    )));
                }

                // 3. Local execution when target == "local"
                let mut command = Command::new("/bin/sh");
                command.arg("-c").arg(cmd);
                if let Some(dir) = cwd {
                    command.current_dir(dir);
                }
                let out = command.output()?;
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                Ok(json!({
                    "peer": "local",
                    "exit_code": out.status.code(),
                    "status": if out.status.success() { "succeeded" } else { "failed" },
                    "stdout": stdout,
                    "stderr": stderr,
                }))
            }
            other => Err(ProviderError::UnknownTool(other.into())),
        }
    }
}

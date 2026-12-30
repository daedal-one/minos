//! `fabric.*` provider — cross-device state, job monitoring, and consent-gated remote execution
//! across `/uxp/dev/*` and `uxp-agent`'s local Unix control socket.

use crate::consent::explain_error;
use crate::mcp::{MAX_LINE_BYTES, read_bounded_line, validate_peer_name};
use crate::policy::{ConsentTier, ToolDomain};
use crate::providers::{ProviderError, ToolProvider, ToolSpec};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufReader, Write};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

pub struct FabricProvider {
    uxp_root: PathBuf,
}

impl FabricProvider {
    pub fn new(uxp_root: impl Into<PathBuf>) -> Self {
        Self {
            uxp_root: uxp_root.into(),
        }
    }

    /// The mount gives each value as CBOR, and as JSON under a name with `.json`.
    fn read_json(&self, path: PathBuf) -> Option<Value> {
        serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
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

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn validate_cwd(dir: &str) -> Result<(), ProviderError> {
    if dir.contains('\0') || dir.contains('\n') || dir.contains('\r') {
        return Err(ProviderError::InvalidArgs(
            "invalid 'cwd': NUL and newline characters are not allowed".into(),
        ));
    }
    Ok(())
}

fn build_exec_command(cmd: &str, cwd: Option<&str>) -> Result<String, ProviderError> {
    match cwd {
        Some(dir) if !dir.trim().is_empty() => {
            validate_cwd(dir)?;
            Ok(format!("cd -- {} && {cmd}", shell_quote(dir)))
        }
        Some(dir) => {
            validate_cwd(dir)?;
            Ok(cmd.to_string())
        }
        None => Ok(cmd.to_string()),
    }
}

#[cfg(unix)]
/// `None` when the agent gave no answer, `Some(Err)` when it refused.
fn send_agent_exec_peer(peer: &str, cmd: &str) -> Option<Result<Value, String>> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(agent_socket_path()).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let req = json!({
        "cmd": "exec_peer",
        "peer": peer,
        "argv": ["/bin/sh", "-c", cmd],
    });
    let mut line = serde_json::to_string(&req).ok()?;
    line.push('\n');
    stream.write_all(line.as_bytes()).ok()?;
    let mut reply = String::new();
    let mut reader = BufReader::new(stream);
    read_bounded_line(&mut reader, &mut reply, MAX_LINE_BYTES).ok()?;
    let parsed: Value = serde_json::from_str(reply.trim()).ok()?;
    parse_exec_reply(&parsed)
}

fn parse_exec_reply(reply: &Value) -> Option<Result<Value, String>> {
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        let error = reply.get("error").and_then(Value::as_str).unwrap_or_default();
        return Some(Err(error.to_string()));
    }
    reply.get("result").cloned().map(Ok)
}

#[cfg(not(unix))]
fn send_agent_exec_peer(_peer: &str, _cmd: &str) -> Option<Result<Value, String>> {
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
        let target = validate_peer_name(peer).map_err(ProviderError::InvalidArgs)?;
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
                let sys_dir = self.uxp_root.join("dev").join(target).join("sys");
                if !sys_dir.exists() {
                    return Err(ProviderError::Unavailable(format!(
                        "peer '{}' has no mounted sys/ directory",
                        target
                    )));
                }
                let read = |name: &str| self.read_json(sys_dir.join(name));
                let battery = read("battery.json");
                let info = read("info.json");
                let activity = read("status.json").map(|status| status["activity"].clone());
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
                let proc_dir = self.uxp_root.join("dev").join(target).join("ipc/proc");
                let mut jobs = Vec::new();
                if proc_dir.exists() {
                    for entry in fs::read_dir(&proc_dir)? {
                        let entry = entry?;
                        let name = entry.file_name().to_string_lossy().to_string();
                        let path = entry.path();
                        if path.is_dir() {
                            // A running task.
                            let stdio = fs::read(path.join("stdio")).ok();
                            jobs.push(json!({
                                "id": name,
                                "status": self.read_json(path.join("status.json")),
                                "output": stdio.map(|s| String::from_utf8_lossy(&s).trim().to_string()),
                            }));
                        } else if let Some(id) = name.strip_suffix(".json") {
                            // The record of a command that was run.
                            jobs.push(self.read_json(path).unwrap_or_else(|| json!({ "id": id })));
                        }
                    }
                }
                Ok(json!({ "peer": target, "jobs": jobs }))
            }
            "fabric.exec.run" => {
                let cmd = args
                    .get("command")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| ProviderError::InvalidArgs("missing non-empty 'command'".into()))?;
                let cwd = match args.get("cwd") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.as_str()),
                    Some(_) => return Err(ProviderError::InvalidArgs("'cwd' must be a string".into())),
                };
                let _wait = args.get("wait").and_then(Value::as_bool).unwrap_or(true);

                let full_cmd = build_exec_command(cmd, cwd)?;

                // 1. Live UXP Continuity `exec_peer` via `uxp-agent.sock`
                if target != "local" {
                    match send_agent_exec_peer(target, &full_cmd) {
                        Some(Ok(remote_res)) => {
                            return Ok(json!({
                                "peer": target,
                                "transport": "uxp-quic",
                                "job": remote_res,
                            }));
                        }
                        // A consent refusal is final: the FUSE path would only hide it.
                        Some(Err(error)) => {
                            if let Some(message) = explain_error(&error, target) {
                                return Err(ProviderError::Unavailable(message));
                            }
                        }
                        None => {}
                    }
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
                let cwd = cwd.filter(|d| !d.trim().is_empty()).map(PathBuf::from);
                let in_place = minos_sandbox::inside() || minos_sandbox::unsandboxed();
                let argv = crate::confine::argv(
                    "/bin/sh",
                    &["-c".to_string(), cmd.to_string()],
                    cwd.clone(),
                    Vec::new(),
                )?;
                let mut command = Command::new(&argv[0]);
                command.args(&argv[1..]);
                // A new sandbox enters `cwd` itself.
                if in_place && let Some(dir) = cwd {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_exec_command_posix_quotes_cwd_and_rejects_control_chars() {
        let quoted = build_exec_command("echo ok", Some("/tmp/my dir; touch /tmp/pwn")).unwrap();
        assert_eq!(
            quoted,
            "cd -- '/tmp/my dir; touch /tmp/pwn' && echo ok"
        );

        let single_quote = build_exec_command("pwd", Some("/tmp/it's here")).unwrap();
        assert_eq!(single_quote, "cd -- '/tmp/it'\\''s here' && pwd");

        // Verify shell evaluation via /bin/sh -c does NOT execute the injected `touch`
        let tmp = std::env::temp_dir().join(format!("minos-cwd-quote-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let dir_with_injection = tmp.join("a dir; touch ..\\pwn");
        let pwn_marker = tmp.join("pwn_marker");
        fs::create_dir_all(&dir_with_injection).unwrap();

        let injected_cwd = format!("{}; touch {}", dir_with_injection.display(), pwn_marker.display());
        let cmd = build_exec_command("pwd", Some(&injected_cwd)).unwrap();
        // Because the dir with literal `; touch ...` doesn't exist, `cd -- '...'` fails cleanly
        // WITHOUT executing `touch <pwn_marker>`!
        let out = Command::new("/bin/sh").arg("-c").arg(&cmd).output().unwrap();
        assert!(!out.status.success());
        assert!(!pwn_marker.exists(), "shell injection executed!");

        // Real directory with spaces works cleanly with POSIX quoting
        let space_dir = tmp.join("space dir");
        fs::create_dir_all(&space_dir).unwrap();
        let ok_cmd = build_exec_command("pwd", Some(space_dir.to_str().unwrap())).unwrap();
        let ok_out = Command::new("/bin/sh").arg("-c").arg(&ok_cmd).output().unwrap();
        assert!(ok_out.status.success());

        // NUL and newlines in cwd are rejected
        assert!(build_exec_command("pwd", Some("/tmp\0/evil")).is_err());
        assert!(build_exec_command("pwd", Some("/tmp\ntouch /tmp/pwn")).is_err());
        assert!(build_exec_command("pwd", Some("/tmp\rtouch /tmp/pwn")).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn exec_refusal_keeps_the_agents_error() {
        let refused = json!({ "ok": false, "error": "consent-required: 'ipc/exec' needs approval" });
        let error = parse_exec_reply(&refused).unwrap().unwrap_err();
        assert!(explain_error(&error, "builder").unwrap().contains("Run commands"));
        let done = json!({ "ok": true, "result": { "id": 1 } });
        assert_eq!(parse_exec_reply(&done).unwrap().unwrap()["id"], json!(1));
    }

    #[test]
    fn values_and_jobs_are_read_in_their_json_form() {
        let tmp = std::env::temp_dir().join(format!("minos-fabric-json-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let peer = tmp.join("dev/mac");
        fs::create_dir_all(peer.join("sys")).unwrap();
        fs::create_dir_all(peer.join("ipc/proc/task-1")).unwrap();
        for (name, data) in [
            ("sys/battery", &b"\xa2\x01\x18\x50\x02\xf4"[..]),
            ("sys/battery.json", br#"{"level":80,"charging":false}"#),
            ("sys/info.json", br#"{"alias":"mac"}"#),
            ("sys/status.json", br#"{"online":true,"activity":{"title":"Notes"}}"#),
            ("ipc/proc/job-1", b"\xa1\x01\x61j"),
            ("ipc/proc/job-1.json", br#"{"id":"job-1","state":"done"}"#),
            ("ipc/proc/task-1/status", b"\xa1\x01\x61t"),
            ("ipc/proc/task-1/status.json", br#"{"running":true}"#),
            ("ipc/proc/task-1/stdio", b"building\n"),
        ] {
            fs::write(peer.join(name), data).unwrap();
        }

        let provider = FabricProvider::new(&tmp);
        let status = provider.call("fabric.device.status", "mac", &json!({})).unwrap();
        assert_eq!(status["battery"]["level"], 80);
        assert_eq!(status["info"]["alias"], "mac");
        assert_eq!(status["activity"]["title"], "Notes");
        let mut jobs = provider.call("fabric.proc.list", "mac", &json!({})).unwrap()["jobs"].take();
        jobs.as_array_mut().unwrap().sort_by_key(|job| job["id"].to_string());
        let task = json!({ "id": "task-1", "status": { "running": true }, "output": "building" });
        assert_eq!(jobs, json!([{ "id": "job-1", "state": "done" }, task]));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn fabric_provider_uses_authorized_peer_and_ignores_args_peer() {
        let tmp = std::env::temp_dir().join(format!("minos-fabric-peer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("dev/local/ipc/proc")).unwrap();
        fs::write(tmp.join("dev/local/ipc/proc/local-job.json"), r#"{"id":"local-job"}"#).unwrap();
        fs::create_dir_all(tmp.join("dev/builder/ipc/proc")).unwrap();
        fs::write(tmp.join("dev/builder/ipc/proc/secret-job.json"), r#"{"id":"secret-job"}"#).unwrap();

        let provider = FabricProvider::new(&tmp);
        let res = provider
            .call(
                "fabric.proc.list",
                "local",
                &json!({ "peer": "builder" }),
            )
            .unwrap();
        assert_eq!(res["peer"], json!("local"));
        assert!(!res.to_string().contains("secret-job"));
        assert!(res.to_string().contains("local-job"));

        // Invalid peer passed directly to call() is rejected
        assert!(
            provider
                .call("fabric.proc.list", "../../tmp", &json!({}))
                .is_err()
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}

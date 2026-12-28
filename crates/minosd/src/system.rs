//! Real Linux system hardware, network (`nmcli`), Bluetooth (`bluetoothctl`/`rfkill`),
//! PipeWire audio (`wpctl`), power/session (`systemctl`/`loginctl`), and harness discovery
//! backing `minosd.system.*` and `minosd.harness.list`.

use crate::protocol::{INVALID_PARAMS, RpcError};
use minos_harness::{HarnessKind, HarnessRegistry};
use serde_json::{Value, json};
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Longest wait for a tool that only reports state.
const PROBE_LIMIT: Duration = Duration::from_secs(4);

/// `Command::output` with a time limit: `bluetoothctl` waits forever for a daemon that is not there.
fn output_within(program: &str, args: &[&str], limit: Duration) -> io::Result<Output> {
    fn drain(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        })
    }
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (stdout, stderr) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("no answer within {} s", limit.as_secs()),
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    Ok(Output {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

fn run_cmd(program: &str, args: &[&str]) -> Option<String> {
    let out = output_within(program, args, PROBE_LIMIT).ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run_cmd_status(program: &str, args: &[&str]) -> Result<(), RpcError> {
    // `nmcli` itself gives up on a connection after 90 s.
    let limit = match program {
        "wpctl" => PROBE_LIMIT,
        "bluetoothctl" => Duration::from_secs(10),
        _ => Duration::from_secs(100),
    };
    let out = output_within(program, args, limit)
        .map_err(|e| RpcError::new(-32000, format!("failed to run '{program}': {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(RpcError::new(
            -32000,
            if stderr.is_empty() {
                format!("'{program}' exited with status {:?}", out.status.code())
            } else {
                format!("'{program}' failed: {stderr}")
            },
        ));
    }
    Ok(())
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Probe Linux `/sys/class/power_supply` for primary system battery.
pub fn probe_battery() -> Value {
    let root = Path::new("/sys/class/power_supply");
    let Ok(rd) = std::fs::read_dir(root) else {
        return json!({ "present": false, "percent": null, "charging": false, "state": "unavailable" });
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if read_trimmed(&path.join("type")).as_deref() != Some("Battery") {
            continue;
        }
        if read_trimmed(&path.join("scope"))
            .is_some_and(|s| s.eq_ignore_ascii_case("device"))
        {
            continue;
        }
        let percent = read_trimmed(&path.join("capacity")).and_then(|s| s.parse::<u8>().ok());
        let state = read_trimmed(&path.join("status")).unwrap_or_else(|| "Unknown".to_string());
        let charging = state.eq_ignore_ascii_case("charging");
        return json!({
            "present": true,
            "device": entry.file_name().to_string_lossy(),
            "percent": percent,
            "charging": charging,
            "state": state.to_ascii_lowercase(),
        });
    }
    json!({ "present": false, "percent": null, "charging": false, "state": "absent" })
}

/// Probe Linux `/sys/class/backlight` for display brightness.
pub fn probe_backlight() -> Value {
    let root = Path::new("/sys/class/backlight");
    let Ok(rd) = std::fs::read_dir(root) else {
        return json!({ "available": false, "percent": null });
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let cur = read_trimmed(&path.join("brightness")).and_then(|s| s.parse::<u64>().ok());
        let max = read_trimmed(&path.join("max_brightness")).and_then(|s| s.parse::<u64>().ok());
        if let (Some(c), Some(m)) = (cur, max)
            && m > 0
        {
            let pct = ((c.min(m).saturating_mul(100) + m / 2) / m).min(100) as u8;
            return json!({
                "available": true,
                "device": entry.file_name().to_string_lossy(),
                "percent": pct,
            });
        }
    }
    json!({ "available": false, "percent": null })
}

/// Probe PipeWire default sink volume, mute state, and available output sinks via `wpctl`.
pub fn probe_audio() -> Value {
    let Some(vol_out) = run_cmd("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]) else {
        return json!({
            "available": false,
            "volume_pct": 70,
            "muted": false,
            "sinks": [],
        });
    };

    let line = vol_out.lines().next().unwrap_or_default().trim();
    let rest = line.strip_prefix("Volume:").unwrap_or(line).trim();
    let muted = rest.contains("[MUTED]");
    let num = rest
        .split_whitespace()
        .next()
        .unwrap_or("0.7")
        .replace(',', ".");
    let volume_pct = num
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| (v * 100.0).round().clamp(0.0, 150.0) as u8)
        .unwrap_or(70);

    let mut sinks = Vec::new();
    if let Some(status) = run_cmd("wpctl", &["status"]) {
        let mut in_audio = false;
        let mut in_sinks = false;
        for raw in status.lines() {
            let trimmed = raw.trim();
            if trimmed == "Audio" {
                in_audio = true;
                in_sinks = false;
                continue;
            }
            if in_audio && (trimmed == "Video" || trimmed == "Settings") {
                break;
            }
            if in_audio && trimmed.contains("Sinks:") {
                in_sinks = true;
                continue;
            }
            if in_sinks {
                if trimmed.is_empty()
                    || trimmed.contains("Sources:")
                    || trimmed.contains("Filters:")
                    || trimmed.contains("Streams:")
                    || trimmed.ends_with("─")
                    || trimmed == "│"
                {
                    if trimmed.contains("Sources:")
                        || trimmed.contains("Filters:")
                        || trimmed.contains("Streams:")
                    {
                        in_sinks = false;
                    }
                    continue;
                }
                let cleaned = trimmed.trim_start_matches(['│', '├', '└', '─', ' ']);
                let is_default = cleaned.starts_with('*');
                let after_star = cleaned.trim_start_matches('*').trim();
                if let Some((id_part, rest_part)) = after_star.split_once('.')
                    && let Ok(id) = id_part.trim().parse::<u32>()
                {
                    let name = rest_part
                        .split('[')
                        .next()
                        .unwrap_or(rest_part)
                        .trim()
                        .to_string();
                    if !name.is_empty() {
                        sinks.push(json!({
                            "id": id,
                            "name": name,
                            "is_default": is_default,
                        }));
                    }
                }
            }
        }
    }

    json!({
        "available": true,
        "volume_pct": volume_pct,
        "muted": muted,
        "sinks": sinks,
    })
}

/// Probe NetworkManager Wi-Fi, Ethernet, active connection, and nearby Wi-Fi networks via `nmcli`.
pub fn probe_network() -> Value {
    let wifi_radio = run_cmd("nmcli", &["radio", "wifi"])
        .map(|s| s.trim().eq_ignore_ascii_case("enabled"));
    let available = wifi_radio.is_some();

    let mut connected = false;
    let mut state = "unavailable".to_string();
    let mut connection: Option<String> = None;
    let mut connection_type: Option<String> = None;

    if let Some(out) = run_cmd("nmcli", &["-t", "-f", "STATE", "general"])
        && let Some(line) = out.lines().map(str::trim).find(|l| !l.is_empty())
    {
        state = line.to_string();
        let lower = state.to_ascii_lowercase();
        connected = lower.starts_with("connected") && !lower.contains("disconnected");
    }

    if let Some(out) = run_cmd(
        "nmcli",
        &["-t", "-f", "NAME,TYPE,DEVICE", "connection", "show", "--active"],
    ) {
        for line in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let parts: Vec<&str> = line.split(':').collect();
            if parts.len() >= 2 && parts[1] != "loopback" && parts[1] != "bridge" {
                connection = Some(parts[0].to_string());
                connection_type = Some(parts[1].to_string());
                connected = true;
                break;
            }
        }
    }

    let mut wifi_networks = Vec::new();
    if wifi_radio == Some(true)
        && let Some(out) = run_cmd(
            "nmcli",
            &["-t", "-f", "ACTIVE,SSID,SIGNAL,SECURITY", "dev", "wifi", "list", "--rescan", "no"],
        )
    {
        let mut seen = std::collections::HashSet::new();
        for line in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let parts: Vec<&str> = line.split(':').collect();
            if parts.len() >= 3 {
                let active = parts[0] == "yes";
                let ssid = parts[1].trim();
                if ssid.is_empty() || !seen.insert(ssid.to_string()) {
                    continue;
                }
                let signal = parts[2].parse::<u8>().unwrap_or(0);
                let security = parts.get(3).copied().unwrap_or("").to_string();
                wifi_networks.push(json!({
                    "ssid": ssid,
                    "active": active,
                    "signal": signal,
                    "security": security,
                }));
                if wifi_networks.len() >= 8 {
                    break;
                }
            }
        }
    }

    let wifi_enabled = wifi_radio.unwrap_or(false);
    let airplane = available && !wifi_enabled && !connected;

    json!({
        "available": available,
        "wifi_enabled": wifi_enabled,
        "connected": connected,
        "state": state,
        "connection": connection,
        "connection_type": connection_type,
        "airplane": airplane,
        "wifi_networks": wifi_networks,
    })
}

/// Probe Bluetooth power state and connected devices via `bluetoothctl`.
pub fn probe_bluetooth() -> Value {
    let Some(show_out) = run_cmd("bluetoothctl", &["show"]) else {
        return json!({
            "available": false,
            "powered": false,
            "connected_devices": [],
        });
    };

    let powered = show_out
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("Powered: yes"));

    let mut connected_devices = Vec::new();
    if powered
        && let Some(dev_out) = run_cmd("bluetoothctl", &["devices", "Connected"])
    {
        for line in dev_out.lines().map(str::trim) {
            if let Some(rest) = line.strip_prefix("Device ")
                && let Some((addr, name)) = rest.split_once(' ')
            {
                connected_devices.push(json!({
                    "address": addr.trim(),
                    "name": name.trim(),
                }));
            }
        }
    }

    json!({
        "available": true,
        "powered": powered,
        "connected_devices": connected_devices,
    })
}

/// Combined real hardware/system status snapshot for AgentShell menus.
pub fn get_system_status() -> Value {
    json!({
        "network": probe_network(),
        "bluetooth": probe_bluetooth(),
        "audio": probe_audio(),
        "battery": probe_battery(),
        "backlight": probe_backlight(),
    })
}

/// Execute a real network or Bluetooth toggle/connect action.
pub fn execute_network_action(params: &Value) -> Result<Value, RpcError> {
    let action = params
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'action'"))?;

    match action {
        "wifi_toggle" => {
            let cur = probe_network();
            let enable = params
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(!cur["wifi_enabled"].as_bool().unwrap_or(false));
            run_cmd_status("nmcli", &["radio", "wifi", if enable { "on" } else { "off" }])?;
        }
        "bluetooth_toggle" => {
            let cur = probe_bluetooth();
            let enable = params
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(!cur["powered"].as_bool().unwrap_or(false));
            if enable {
                let _ = run_cmd_status("rfkill", &["unblock", "bluetooth"]);
                run_cmd_status("bluetoothctl", &["power", "on"])?;
            } else {
                run_cmd_status("bluetoothctl", &["power", "off"])?;
            }
        }
        "airplane_toggle" => {
            let cur = probe_network();
            let enable = params
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(!cur["airplane"].as_bool().unwrap_or(false));
            run_cmd_status("nmcli", &["radio", "all", if enable { "off" } else { "on" }])?;
            let _ = run_cmd_status("bluetoothctl", &["power", if enable { "off" } else { "on" }]);
        }
        "wifi_connect" => {
            let ssid = params
                .get("ssid")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'ssid'"))?;
            if let Some(pw) = params.get("password").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                run_cmd_status("nmcli", &["dev", "wifi", "connect", ssid, "password", pw])?;
            } else {
                run_cmd_status("nmcli", &["dev", "wifi", "connect", ssid])?;
            }
        }
        other => {
            return Err(RpcError::new(
                INVALID_PARAMS,
                format!("unknown network action '{other}'"),
            ));
        }
    }

    Ok(json!({
        "ok": true,
        "network": probe_network(),
        "bluetooth": probe_bluetooth(),
    }))
}

/// Execute a real PipeWire audio control action via `wpctl`.
pub fn execute_audio_action(params: &Value) -> Result<Value, RpcError> {
    let action = params
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'action'"))?;

    match action {
        "set_volume" => {
            let pct = params
                .get("volume_pct")
                .and_then(Value::as_u64)
                .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'volume_pct'"))?
                .min(150);
            let arg = format!("{pct}%");
            run_cmd_status("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "0"])?;
            run_cmd_status("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", &arg])?;
        }
        "toggle_mute" => {
            run_cmd_status("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])?;
        }
        "set_sink" => {
            let sink_id = params
                .get("sink_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'sink_id'"))?;
            let id_str = sink_id.to_string();
            run_cmd_status("wpctl", &["set-default", &id_str])?;
        }
        other => {
            return Err(RpcError::new(
                INVALID_PARAMS,
                format!("unknown audio action '{other}'"),
            ));
        }
    }

    Ok(json!({
        "ok": true,
        "audio": probe_audio(),
    }))
}

/// Execute a real session or power action (`logout`, `lock`, `suspend`, `reboot`, `poweroff`).
pub fn execute_power_action(params: &Value, runtime_dir: Option<&Path>) -> Result<Value, RpcError> {
    let action = params
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'action'"))?;

    match action {
        "logout" => {
            // The session supervisor watches for this file and ends the session. This daemon is a
            // user service: it belongs to no login session that it could end itself.
            let dir = runtime_dir
                .ok_or_else(|| RpcError::new(-32000, "no AgentShell session to end".to_string()))?;
            std::fs::write(dir.join("logout"), b"1\n")
                .map_err(|e| RpcError::new(-32000, format!("cannot end the session: {e}")))?;
            Ok(json!({ "ok": true, "action": "logout" }))
        }
        "lock" => {
            run_cmd_status("loginctl", &["lock-session"])?;
            Ok(json!({ "ok": true, "action": "lock" }))
        }
        "suspend" => {
            run_cmd_status("systemctl", &["suspend"])?;
            Ok(json!({ "ok": true, "action": "suspend" }))
        }
        "reboot" => {
            run_cmd_status("systemctl", &["reboot"])?;
            Ok(json!({ "ok": true, "action": "reboot" }))
        }
        "poweroff" => {
            run_cmd_status("systemctl", &["poweroff"])?;
            Ok(json!({ "ok": true, "action": "poweroff" }))
        }
        other => Err(RpcError::new(
            INVALID_PARAMS,
            format!("unknown power action '{other}'"),
        )),
    }
}

/// Enumerate all supported AI harnesses and report which binaries are installed on `$PATH`.
pub fn list_harnesses(default_harness: HarnessKind) -> Value {
    let items: Vec<Value> = HarnessKind::ALL
        .iter()
        .map(|kind| {
            let installed = !kind.is_external()
                || HarnessRegistry::is_binary_installed(kind.default_binary());
            json!({
                "id": kind.as_str(),
                "binary": kind.default_binary(),
                "is_external": kind.is_external(),
                "installed": installed,
                "is_default": *kind == default_harness,
            })
        })
        .collect();
    let any_external_installed = items
        .iter()
        .any(|h| h["is_external"].as_bool() == Some(true) && h["installed"].as_bool() == Some(true));
    json!({
        "default_harness": default_harness.as_str(),
        "any_external_installed": any_external_installed,
        "harnesses": items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logging_out_tells_the_session_or_fails() {
        let params = json!({ "action": "logout" });
        assert!(execute_power_action(&params, None).is_err());
        let dir = tempfile::tempdir().unwrap();
        execute_power_action(&params, Some(dir.path())).unwrap();
        assert!(dir.path().join("logout").exists());
    }

    #[test]
    fn a_tool_that_never_answers_is_given_up() {
        let started = Instant::now();
        let err = output_within("sleep", &["30"], Duration::from_millis(200)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(5));
        let out = output_within("echo", &["ok"], PROBE_LIMIT).unwrap();
        assert_eq!(out.stdout, b"ok\n");
    }
}

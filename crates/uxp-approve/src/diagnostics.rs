//! Privileged telemetry collector and recovery operations broker for the `Ctrl+Alt+Shift+Esc`
//! MinOS Fleet Diagnostic & Recovery Console (`uxp-approve-screen`).
//!
//! `uxp-approve ops-daemon` listens on `/run/uxp-approve/ops.sock` (`0660 root:uxp-approve`) and
//! enforces via `SO_PEERCRED` that **only** root or the `uxp-approve` system account (`uid < 1000`)
//! can query fleet diagnostics or trigger recovery operations—never unprivileged user processes.

use crate::consent_agent::query_agent_ctl;
use crate::protocol::{Lines, SOCKET_DIR, Secret, clean, send};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tokio::io::BufReader;
use tokio::net::{UnixListener, UnixStream};

pub const OPS_SOCKET_NAME: &str = "ops.sock";
const FIRST_NORMAL_UID: u32 = 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagPeer {
    pub alias: String,
    pub device_id: String,
    pub online: bool,
    pub rtt_ms: Option<u64>,
    pub endpoint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitHealth {
    pub unit: String,
    pub state: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetDiagnostics {
    // Machine & Session
    pub hostname: String,
    pub machine_id: String,
    pub arch: String,
    pub kernel: String,
    pub uptime: String,
    pub active_user: String,
    pub active_uid: Option<u32>,
    pub session_desktop: String,
    pub session_locked: bool,

    // Deployment & Boot
    pub current_generation: String,
    pub root_cid: String,
    pub staged_update: String,
    pub rollback_generation: String,
    pub boot_blessed: String,
    pub boot_failures: Vec<String>,

    // Hardware Trust, Resources & Network
    pub secure_boot: String,
    pub tpm2_posture: String,
    pub vault_escrow: String,
    pub can_reveal_recovery_key: bool,
    pub cpu_summary: String,
    pub memory_summary: String,
    pub storage_summary: String,
    pub network_interfaces: Vec<String>,

    // UXP Fabric & Core Services
    pub uxp_device_name: String,
    pub uxp_device_id: String,
    pub uxp_fabric_id: String,
    pub uxp_listen_addr: String,
    pub uxp_consents_count: usize,
    pub keyd_posture: String,
    pub uxp_peers: Vec<DiagPeer>,
    pub units: Vec<UnitHealth>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecoveryAction {
    CheckOtaUpdate,
    RestartUxpStack,
    EscrowAndReseal,
    RestartGraphicalSession,
    RebootSystem,
    RebootFirmwareSetup,
}

impl RecoveryAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::CheckOtaUpdate => "Check & Stage OTA Update",
            Self::RestartUxpStack => "Restart UXP Services",
            Self::EscrowAndReseal => "Escrow Vault & Reseal TPM2",
            Self::RestartGraphicalSession => "Restart Graphical Session",
            Self::RebootSystem => "Reboot Machine",
            Self::RebootFirmwareSetup => "Reboot to UEFI Firmware",
        }
    }

    pub fn needs_confirmation(self) -> bool {
        matches!(
            self,
            Self::RestartGraphicalSession | Self::RebootSystem | Self::RebootFirmwareSetup
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum OpsRequest {
    Snapshot,
    RevealRecoveryKey,
    Action { action: RecoveryAction },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum OpsResponse {
    Snapshot {
        diagnostics: Box<FleetDiagnostics>,
    },
    RecoveryKey {
        key: Secret,
    },
    ActionResult {
        ok: bool,
        message: String,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Default)]
struct SeatSessionInfo {
    uid: Option<u32>,
    user: String,
    desktop: String,
    locked: bool,
    session_id: Option<String>,
}

fn run_cmd_trimmed(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn detect_seat0_session() -> SeatSessionInfo {
    let mut info = SeatSessionInfo {
        user: "None (at login greeter)".into(),
        desktop: "cosmic-greeter".into(),
        ..Default::default()
    };

    let Some(list_out) = run_cmd_trimmed("loginctl", &["list-sessions", "--no-legend"]) else {
        return info;
    };

    for line in list_out.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(&sid) = parts.first() else { continue };
        let Some(props) = run_cmd_trimmed(
            "loginctl",
            &[
                "show-session",
                sid,
                "-p",
                "Seat",
                "-p",
                "Uid",
                "-p",
                "Name",
                "-p",
                "Desktop",
                "-p",
                "State",
                "-p",
                "Type",
                "-p",
                "LockedHint",
            ],
        ) else {
            continue;
        };

        let mut seat = "";
        let mut uid: Option<u32> = None;
        let mut name = "";
        let mut desktop = "";
        let mut state = "";
        let mut stype = "";
        let mut locked = false;

        for kv in props.lines() {
            if let Some((k, v)) = kv.split_once('=') {
                match k {
                    "Seat" => seat = v.trim(),
                    "Uid" => uid = v.trim().parse().ok(),
                    "Name" => name = v.trim(),
                    "Desktop" => desktop = v.trim(),
                    "State" => state = v.trim(),
                    "Type" => stype = v.trim(),
                    "LockedHint" => locked = v.trim() == "yes",
                    _ => {}
                }
            }
        }

        if seat != "seat0" {
            continue;
        }
        if let Some(u) = uid
            && (FIRST_NORMAL_UID..=60_513).contains(&u)
            && matches!(state, "active" | "online")
            && stype != "tty"
        {
            info.uid = Some(u);
            info.user = clean(name, 32);
            info.desktop = if desktop.is_empty() {
                stype.to_string()
            } else {
                clean(desktop, 32)
            };
            info.locked = locked;
            info.session_id = Some(sid.to_string());
            return info;
        }
    }

    info
}

pub fn parse_cmdline_tokens(cmdline: &str) -> (Option<String>, Option<String>) {
    let mut generation = None;
    let mut cid = None;
    for tok in cmdline.split_whitespace() {
        if let Some(g) = tok.strip_prefix("minos.gen=") {
            generation = Some(clean(g, 24));
        } else if let Some(c) = tok.strip_prefix("minos.cid=") {
            cid = Some(clean(c, 64));
        }
    }
    (generation, cid)
}

pub fn format_uptime_secs(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

fn read_memory_summary() -> String {
    let Ok(raw) = fs::read_to_string("/proc/meminfo") else {
        return "Unavailable".into();
    };
    let mut total_kib: Option<u64> = None;
    let mut avail_kib: Option<u64> = None;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kib = rest.split_whitespace().next().and_then(|n| n.parse().ok());
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kib = rest.split_whitespace().next().and_then(|n| n.parse().ok());
        }
    }
    match (total_kib, avail_kib) {
        (Some(tot), Some(avail)) if tot > 0 => {
            let used_gib = (tot.saturating_sub(avail)) as f64 / (1024.0 * 1024.0);
            let tot_gib = tot as f64 / (1024.0 * 1024.0);
            format!("{used_gib:.1} / {tot_gib:.1} GiB used")
        }
        _ => "Unavailable".into(),
    }
}

fn read_cpu_summary() -> String {
    let model = fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|raw| {
            raw.lines()
                .find_map(|l| l.strip_prefix("model name").or_else(|| l.strip_prefix("Model")))
                .and_then(|l| l.split_once(':'))
                .map(|(_, v)| clean(v.trim(), 44))
        })
        .unwrap_or_else(|| std::env::consts::ARCH.to_string());
    let load = fs::read_to_string("/proc/loadavg")
        .ok()
        .map(|raw| {
            raw.split_whitespace()
                .take(3)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    if load.is_empty() {
        model
    } else {
        format!("{model} · load {load}")
    }
}

fn read_storage_summary() -> String {
    let target = if Path::new("/mnt/state").exists() {
        c"/mnt/state"
    } else {
        c"/"
    };
    let label = if Path::new("/mnt/state").exists() {
        "/mnt/state"
    } else {
        "/"
    };
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(target.as_ptr(), &mut st) == 0 && st.f_blocks > 0 {
            let frsize = if st.f_frsize > 0 {
                st.f_frsize as u64
            } else {
                st.f_bsize as u64
            };
            let total = (st.f_blocks as u64).saturating_mul(frsize);
            let avail = (st.f_bavail as u64).saturating_mul(frsize);
            let used = total.saturating_sub(avail);
            let gib = 1024.0 * 1024.0 * 1024.0;
            let free_pct = (avail as f64 / total as f64) * 100.0;
            return format!(
                "{label}: {:.1} / {:.1} GiB ({free_pct:.0}% free)",
                used as f64 / gib,
                total as f64 / gib
            );
        }
    }
    "Unavailable".into()
}

fn read_network_interfaces() -> Vec<String> {
    if let Some(out) = run_cmd_trimmed("ip", &["-br", "addr"]) {
        let lines: Vec<String> = out
            .lines()
            .filter_map(|line| {
                let mut cols = line.split_whitespace();
                let iface = cols.next()?;
                if iface == "lo" {
                    return None;
                }
                let state = cols.next().unwrap_or("UNKNOWN");
                let addrs: Vec<&str> = cols.take(3).collect();
                if addrs.is_empty() {
                    Some(format!("{iface} ({state})"))
                } else {
                    Some(format!("{iface} ({state}): {}", addrs.join(", ")))
                }
            })
            .collect();
        if !lines.is_empty() {
            return lines;
        }
    }
    Vec::new()
}

fn unit_state(unit: &str) -> UnitHealth {
    let state = Command::new("systemctl")
        .args(["is-active", unit])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into());
    UnitHealth {
        unit: unit.to_string(),
        state,
    }
}

fn vault_json_path() -> &'static Path {
    Path::new("/mnt/state/persist/current/var/lib/uxp/hardware-vault.json")
}

fn read_vault_recovery_key() -> Option<Secret> {
    let raw = zeroize::Zeroizing::new(fs::read_to_string(vault_json_path()).ok()?);
    let val: Value = serde_json::from_str(&raw).ok()?;
    let key = val.get("luks_recovery_key").and_then(Value::as_str)?.trim();
    (!key.is_empty()).then(|| Secret::new(key.to_string()))
}

pub async fn collect_fleet_diagnostics() -> FleetDiagnostics {
    let seat = detect_seat0_session();

    let hostname = fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| clean(&s, 48))
        .filter(|s| !s.is_empty())
        .or_else(|| run_cmd_trimmed("uname", &["-n"]))
        .unwrap_or_else(|| "minos".into());

    let machine_id = fs::read_to_string("/etc/machine-id")
        .ok()
        .map(|s| clean(s.trim(), 16))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "ephemeral".into());

    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
        .ok()
        .map(|s| clean(s.trim(), 40))
        .unwrap_or_else(|| "unknown".into());

    let uptime = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.split('.').next()?.parse().ok())
        .map(format_uptime_secs)
        .unwrap_or_else(|| "unknown".into());

    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let (cmd_gen, cmd_cid) = parse_cmdline_tokens(&cmdline);

    let update_json = [
        Path::new("/run/minos/update-status.json"),
        Path::new("/mnt/state/cache/uxp/db/update-status.json"),
    ]
    .into_iter()
    .find_map(|p| fs::read_to_string(p).ok())
    .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());

    let cur_gen_num = update_json
        .as_ref()
        .and_then(|v| v.get("current_generation").and_then(Value::as_u64));
    let current_generation = cur_gen_num
        .map(|g| format!("Gen {g}"))
        .or_else(|| cmd_gen.map(|g| format!("Gen {g}")))
        .unwrap_or_else(|| "Local / Unversioned".into());

    let root_cid = cmd_cid
        .or_else(|| {
            update_json
                .as_ref()
                .and_then(|v| v.get("current_cid").and_then(Value::as_str))
                .map(|s| clean(s, 64))
        })
        .map(|c| {
            if c.len() > 20 {
                format!("{}…{}", &c[..10], &c[c.len() - 8..])
            } else {
                c
            }
        })
        .unwrap_or_else(|| "n/a".into());

    let staged_update = match (
        cur_gen_num,
        update_json
            .as_ref()
            .and_then(|v| v.get("staged_generation").and_then(Value::as_u64)),
        update_json
            .as_ref()
            .and_then(|v| v.get("available_generation").and_then(Value::as_u64)),
    ) {
        (Some(cur), Some(st), _) if st != cur => format!("Gen {st} staged (reboot to activate)"),
        (_, None, Some(av)) if Some(av) != cur_gen_num => format!("Gen {av} available"),
        _ => "Up to date".into(),
    };

    let rollback_generation =
        fs::read_to_string("/mnt/state/persist/current/state-generation.json")
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| v.get("rollback_to").and_then(Value::as_u64))
            .map(|g| format!("Gen {g}"))
            .unwrap_or_else(|| "None recorded".into());

    let boot_blessed = match unit_state("boot-complete.target").state.as_str() {
        "active" => "Blessed (boot-complete.target active)".into(),
        other => format!("Pending ({other})"),
    };

    let mut boot_failures = Vec::new();
    if let Ok(rd) = fs::read_dir("/mnt/state/boot-failures") {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            boot_failures.push(clean(&name, 48));
        }
        boot_failures.sort();
    }

    // Hardware Trust
    let trust_json = [
        Path::new("/run/minos/hardware-trust.json"),
        Path::new("/mnt/state/persist/current/var/lib/uxp/hardware-trust.json"),
    ]
    .into_iter()
    .find_map(|p| fs::read_to_string(p).ok())
    .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());

    let secure_boot = match trust_json
        .as_ref()
        .and_then(|v| v.get("secure_boot_posture").and_then(Value::as_str))
    {
        Some("enrolled_custom") => "Enrolled (per-device PK/KEK/db)".into(),
        Some("staged_for_setup_mode") => "Staged for UEFI Setup Mode".into(),
        Some("generated_local_only") => "Generated locally (not enrolled)".into(),
        Some(other) => clean(other, 40),
        None => {
            if Path::new("/sys/firmware/efi/efivars").exists() {
                "UEFI present (trust manifest absent)".into()
            } else {
                "Not detected".into()
            }
        }
    };

    let tpm_dev = Path::new("/dev/tpmrm0").exists();
    let tpm2_posture = match (
        tpm_dev,
        trust_json
            .as_ref()
            .and_then(|v| v.get("tpm2_sealed").and_then(Value::as_bool)),
    ) {
        (true, Some(true)) => "TPM 2.0 active · LUKS2 sealed (PCR 7)".into(),
        (true, Some(false)) => "TPM 2.0 present · Disk NOT sealed".into(),
        (true, None) => "TPM 2.0 present (/dev/tpmrm0)".into(),
        (false, _) => "No /dev/tpmrm0 device".into(),
    };

    let vault_escrow = match (
        trust_json
            .as_ref()
            .and_then(|v| v.get("recovery_key_escrowed").and_then(Value::as_bool)),
        trust_json
            .as_ref()
            .and_then(|v| v.get("has_recovery_key").and_then(Value::as_bool)),
    ) {
        (Some(true), _) => "Escrowed to UXP fabric".into(),
        (_, Some(true)) => "Stored locally (pending fabric escrow)".into(),
        _ if vault_json_path().exists() => "Local hardware-vault.json present".into(),
        _ => "Not configured".into(),
    };

    let can_reveal_recovery_key =
        seat.uid.is_some() && !seat.locked && read_vault_recovery_key().is_some();

    // UXP Fabric state for active user (or first uid dir under /run/uxp-agent)
    let target_uid = seat.uid.or_else(|| {
        fs::read_dir("/run/uxp-agent")
            .ok()?
            .flatten()
            .find_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
    });

    let mut uxp_device_name = "Not running".to_string();
    let mut uxp_device_id = "—".to_string();
    let mut uxp_fabric_id = "Unpaired".to_string();
    let mut uxp_listen_addr = "—".to_string();
    let mut uxp_consents_count = 0usize;
    let mut uxp_peers = Vec::new();

    if let Some(uid) = target_uid {
        let ctl_sock = PathBuf::from(format!("/run/uxp-agent/{uid}/ctl.sock"));
        if let Ok(val) =
            query_agent_ctl(&ctl_sock, &json!({ "cmd": "status" }), Duration::from_secs(2)).await
            && let Some(res) = val.get("result")
        {
            uxp_device_name = res
                .get("device_name")
                .and_then(Value::as_str)
                .map(|s| clean(s, 36))
                .unwrap_or_else(|| "minos".into());
            uxp_device_id = res
                .get("device_id")
                .and_then(Value::as_str)
                .map(|s| clean(s, 32))
                .unwrap_or_else(|| "—".into());
            uxp_fabric_id = res
                .get("fabric_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| clean(s, 32))
                .unwrap_or_else(|| "Standalone (unpaired)".into());
            uxp_listen_addr = res
                .get("listen_addr")
                .and_then(Value::as_str)
                .map(|s| clean(s, 32))
                .unwrap_or_else(|| "—".into());
            uxp_consents_count = res
                .get("consents")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if let Some(arr) = res.get("peers").and_then(Value::as_array) {
                for p in arr {
                    let alias = p
                        .get("alias")
                        .and_then(Value::as_str)
                        .map(|s| clean(s, 28))
                        .unwrap_or_default();
                    let did = p
                        .get("device_id")
                        .and_then(Value::as_str)
                        .map(|s| clean(s, 14))
                        .unwrap_or_default();
                    let online = p.get("online").and_then(Value::as_bool).unwrap_or(false);
                    let rtt_ms = p.get("rtt_ms").and_then(Value::as_u64);
                    let endpoint = p
                        .get("endpoints")
                        .and_then(Value::as_array)
                        .and_then(|e| e.first())
                        .and_then(Value::as_str)
                        .map(|s| clean(s, 28))
                        .unwrap_or_else(|| "—".into());
                    uxp_peers.push(DiagPeer {
                        alias: if alias.is_empty() { did.clone() } else { alias },
                        device_id: did,
                        online,
                        rtt_ms,
                        endpoint,
                    });
                }
            }
        }
    }

    let keyd_posture = if let Some(uid) = target_uid {
        let key_dir = PathBuf::from(format!("/var/lib/uxp-key/{uid}"));
        let has_dev = key_dir.join("device").exists();
        let has_adm = key_dir.join("admin").exists();
        let sock_up = Path::new("/run/uxp-key/key.sock").exists();
        match (sock_up, has_dev, has_adm) {
            (true, true, true) => "Active · Device key + Admin PIN key sealed".into(),
            (true, true, false) => "Active · Device key sealed (no Admin PIN set)".into(),
            (true, false, _) => "Active · Waiting for first login unlock".into(),
            (false, _, _) => "Inactive (/run/uxp-key/key.sock absent)".into(),
        }
    } else if Path::new("/run/uxp-key/key.sock").exists() {
        "Active (no user logged in)".into()
    } else {
        "Inactive".into()
    };

    let mut unit_names = vec![
        "uxp-keyd.service".to_string(),
        "uxp-approve-broker.service".to_string(),
        "NetworkManager.service".to_string(),
        "greetd.service".to_string(),
        "minos-boot-check.service".to_string(),
    ];
    if let Some(uid) = target_uid {
        unit_names.insert(1, format!("uxp-agent@{uid}.service"));
    }
    let units = unit_names.iter().map(|u| unit_state(u)).collect();

    FleetDiagnostics {
        hostname,
        machine_id,
        arch: std::env::consts::ARCH.to_string(),
        kernel,
        uptime,
        active_user: seat.user,
        active_uid: seat.uid,
        session_desktop: seat.desktop,
        session_locked: seat.locked,
        current_generation,
        root_cid,
        staged_update,
        rollback_generation,
        boot_blessed,
        boot_failures,
        secure_boot,
        tpm2_posture,
        vault_escrow,
        can_reveal_recovery_key,
        cpu_summary: read_cpu_summary(),
        memory_summary: read_memory_summary(),
        storage_summary: read_storage_summary(),
        network_interfaces: read_network_interfaces(),
        uxp_device_name,
        uxp_device_id,
        uxp_fabric_id,
        uxp_listen_addr,
        uxp_consents_count,
        keyd_posture,
        uxp_peers,
        units,
    }
}

fn execute_recovery_action(action: RecoveryAction) -> (bool, String) {
    let seat = detect_seat0_session();
    match action {
        RecoveryAction::CheckOtaUpdate => {
            match Command::new("systemctl")
                .args(["start", "minos-updater.service"])
                .output()
            {
                Ok(out) if out.status.success() => (
                    true,
                    "OTA update check completed. Refresh snapshot to view staged status.".into(),
                ),
                Ok(out) => (
                    false,
                    format!(
                        "minos-updater exited with failure: {}",
                        clean(&String::from_utf8_lossy(&out.stderr), 140)
                    ),
                ),
                Err(e) => (false, format!("Could not start minos-updater: {e}")),
            }
        }
        RecoveryAction::RestartUxpStack => {
            let _ = Command::new("systemctl")
                .args(["restart", "uxp-keyd.service"])
                .status();
            if let Some(uid) = seat.uid {
                let unit = format!("uxp-agent@{uid}.service");
                match Command::new("systemctl").args(["restart", &unit]).status() {
                    Ok(st) if st.success() => {
                        (true, format!("Restarted uxp-keyd and {unit}."))
                    }
                    Ok(_) => (false, format!("Restarted uxp-keyd, but {unit} failed.")),
                    Err(e) => (false, format!("Failed restarting {unit}: {e}")),
                }
            } else {
                (true, "Restarted uxp-keyd.service.".into())
            }
        }
        RecoveryAction::EscrowAndReseal => {
            let _ = Command::new("systemctl")
                .args(["start", "minos-vault-escrow.service"])
                .status();
            match Command::new("minos-reseal-tpm2").output() {
                Ok(out) if out.status.success() => {
                    (true, "TPM 2.0 PCR 7 resealed and vault escrow triggered.".into())
                }
                Ok(out) => (
                    false,
                    format!(
                        "Vault escrow triggered; minos-reseal-tpm2 reported: {}",
                        clean(&String::from_utf8_lossy(&out.stderr), 140)
                    ),
                ),
                Err(_) => (
                    true,
                    "Triggered minos-vault-escrow.service (minos-reseal-tpm2 not present).".into(),
                ),
            }
        }
        RecoveryAction::RestartGraphicalSession => {
            if let Some(sid) = seat.session_id {
                let _ = Command::new("loginctl")
                    .args(["terminate-session", &sid])
                    .status();
                (true, format!("Terminated graphical session {sid}; returning to greeter."))
            } else {
                match Command::new("systemctl")
                    .args(["restart", "greetd.service"])
                    .status()
                {
                    Ok(st) if st.success() => (true, "Restarted greetd.service.".into()),
                    _ => (false, "Could not restart greetd.service.".into()),
                }
            }
        }
        RecoveryAction::RebootSystem => {
            let _ = Command::new("systemctl").arg("reboot").spawn();
            (true, "Rebooting system…".into())
        }
        RecoveryAction::RebootFirmwareSetup => {
            match Command::new("systemctl")
                .args(["reboot", "--firmware-setup"])
                .output()
            {
                Ok(out) if out.status.success() => (true, "Rebooting into UEFI firmware…".into()),
                Ok(out) => (
                    false,
                    format!(
                        "UEFI firmware reboot unsupported: {}",
                        clean(&String::from_utf8_lossy(&out.stderr), 140)
                    ),
                ),
                Err(e) => (false, format!("Reboot command failed: {e}")),
            }
        }
    }
}

/// Privileged root helper serving `/run/uxp-approve/ops.sock` (`0660 root:uxp-approve`) strictly
/// to the `uxp-approve` system account (`uid < 1000`) for the VT12 Fleet Diagnostic Console.
pub async fn serve_ops_daemon(socket_dir: &Path, allowed_gid: Option<u32>) -> io::Result<()> {
    let sock_path = socket_dir.join(OPS_SOCKET_NAME);
    let _ = fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path)?;
    fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o660))?;
    if let Some(gid) = allowed_gid {
        let c_path = std::ffi::CString::new(sock_path.as_os_str().as_encoded_bytes())
            .map_err(io::Error::other)?;
        unsafe {
            let _ = libc::chown(c_path.as_ptr(), 0, gid);
        }
    }

    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            let _ = handle_ops_client(stream).await;
        });
    }
}

async fn handle_ops_client(stream: UnixStream) -> io::Result<()> {
    let my_uid = unsafe { libc::geteuid() };
    let caller_uid = stream.peer_cred()?.uid();
    if my_uid == 0 && caller_uid >= FIRST_NORMAL_UID {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "fleet ops socket is restricted to the system diagnostic console",
        ));
    }

    let (read_half, mut write_half) = stream.into_split();
    let mut lines = Lines::new(BufReader::new(read_half));
    while let Some(req) = lines.next::<OpsRequest>().await? {
        let resp = match req {
            OpsRequest::Snapshot => {
                let diag = collect_fleet_diagnostics().await;
                OpsResponse::Snapshot {
                    diagnostics: Box::new(diag),
                }
            }
            OpsRequest::RevealRecoveryKey => {
                let seat = detect_seat0_session();
                if seat.uid.is_none() || seat.locked {
                    OpsResponse::Error {
                        message: "Unlock a user session before revealing the LUKS2 recovery key."
                            .into(),
                    }
                } else {
                    match read_vault_recovery_key() {
                        Some(key) => OpsResponse::RecoveryKey { key },
                        None => OpsResponse::Error {
                            message: "No local recovery key in hardware-vault.json (already escrowed & scrubbed, or unavailable).".into(),
                        },
                    }
                }
            }
            OpsRequest::Action { action } => {
                let (ok, message) = tokio::task::spawn_blocking(move || execute_recovery_action(action))
                    .await
                    .unwrap_or((false, "Action worker failed.".into()));
                OpsResponse::ActionResult { ok, message }
            }
        };
        send(&mut write_half, &resp).await?;
    }
    Ok(())
}

pub async fn request_ops(req: &OpsRequest) -> io::Result<OpsResponse> {
    let sock_path = PathBuf::from(format!("{SOCKET_DIR}/{OPS_SOCKET_NAME}"));
    let stream = UnixStream::connect(&sock_path).await?;
    let (read_half, mut write_half) = stream.into_split();
    send(&mut write_half, req).await?;
    let mut lines = Lines::new(BufReader::new(read_half));
    lines
        .next::<OpsResponse>()
        .await?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "ops daemon closed socket"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minos_kernel_cmdline_generation_and_cid() {
        let (g, c) = parse_cmdline_tokens(
            "init=/nix/store/abc-minos/init quiet splash minos.gen=11 minos.cid=38c444cdbf3db2af",
        );
        assert_eq!(g.as_deref(), Some("11"));
        assert_eq!(c.as_deref(), Some("38c444cdbf3db2af"));
    }

    #[test]
    fn formats_uptimes_readably() {
        assert_eq!(format_uptime_secs(125), "2m");
        assert_eq!(format_uptime_secs(7380), "2h 3m");
        assert_eq!(format_uptime_secs(90_120), "1d 1h 2m");
    }

    #[tokio::test]
    async fn ops_socket_roundtrips_diagnostics_snapshot() {
        let dir = tempfile::Builder::new()
            .prefix("minos-ops-")
            .tempdir_in("/tmp")
            .unwrap();
        let sock_path = dir.path().join(OPS_SOCKET_NAME);
        let listener = UnixListener::bind(&sock_path).unwrap();
        tokio::spawn(async move {
            if let Ok((s, _)) = listener.accept().await {
                let _ = handle_ops_client(s).await;
            }
        });

        let stream = UnixStream::connect(&sock_path).await.unwrap();
        let (rh, mut wh) = stream.into_split();
        send(&mut wh, &OpsRequest::Snapshot).await.unwrap();
        let mut lines = Lines::new(BufReader::new(rh));
        let resp = lines.next::<OpsResponse>().await.unwrap().unwrap();
        match resp {
            OpsResponse::Snapshot { diagnostics } => {
                assert!(!diagnostics.arch.is_empty());
            }
            other => panic!("expected Snapshot, got {other:?}"),
        }
    }
}

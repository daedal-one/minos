//! First-boot NetworkManager (`nmcli`) helper for wireless bare-metal laptops.
//!
//! During `minos-firstboot-session`, bare `cosmic-comp` runs without a desktop panel applet, so
//! "Add this to my devices" offers an inline Wi-Fi picker whenever the machine needs to join a
//! local wireless network before discovering UXP peers. Because
//! `/etc/NetworkManager/system-connections` is bind-mounted onto `/mnt/state/persist/current`,
//! any Wi-Fi network joined here persists automatically into the user's normal desktop session.

use std::collections::HashMap;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkSummary {
    pub online: bool,
    pub label: String,
    pub wifi_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub secured: bool,
    pub signal: u8,
    pub in_use: bool,
}

/// Unescape `nmcli -t` colon-escaped fields (`\:` -> `:`, `\\` -> `\`).
fn split_nmcli_terse_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                cur.push(next);
            }
        } else if c == ':' {
            fields.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    fields.push(cur);
    fields
}

pub fn parse_nmcli_device_status(stdout: &str) -> NetworkSummary {
    let mut wifi_available = false;
    let mut connected_wifi: Option<String> = None;
    let mut connected_eth: Option<String> = None;
    let mut connected_other: Option<String> = None;

    for raw in stdout.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let parts = split_nmcli_terse_line(line);
        if parts.len() < 3 {
            continue;
        }
        let dev_type = parts[0].trim();
        let state = parts[1].trim();
        let conn = parts[2].trim();

        if dev_type == "wifi" {
            wifi_available = true;
        }
        if state == "connected" {
            match dev_type {
                "wifi" => {
                    connected_wifi = Some(if conn.is_empty() {
                        "Wi-Fi connected".into()
                    } else {
                        format!("Wi-Fi · {conn}")
                    });
                }
                "ethernet" => {
                    connected_eth = Some(if conn.is_empty() {
                        "Ethernet connected".into()
                    } else {
                        format!("Ethernet · {conn}")
                    });
                }
                "loopback" | "bridge" | "tun" => {}
                _ if !conn.is_empty() => {
                    connected_other = Some(conn.to_string());
                }
                _ => {}
            }
        }
    }

    if let Some(label) = connected_wifi.or(connected_eth).or(connected_other) {
        NetworkSummary {
            online: true,
            label,
            wifi_available,
        }
    } else {
        NetworkSummary {
            online: false,
            label: if wifi_available {
                "Not connected to Wi-Fi".into()
            } else {
                "Offline".into()
            },
            wifi_available,
        }
    }
}

pub fn parse_nmcli_wifi_list(stdout: &str) -> Vec<WifiNetwork> {
    let mut by_ssid: HashMap<String, WifiNetwork> = HashMap::new();

    for raw in stdout.lines() {
        let line = raw.trim_end();
        if line.is_empty() {
            continue;
        }
        let parts = split_nmcli_terse_line(line);
        if parts.len() < 4 {
            continue;
        }
        let in_use = parts[0].trim() == "*";
        let ssid = parts[1].trim().to_string();
        if ssid.is_empty() || ssid == "--" {
            continue;
        }
        let security = parts[2].trim();
        let secured = !security.is_empty() && security != "--";
        let signal = parts[3].trim().parse::<u8>().unwrap_or(0);

        let candidate = WifiNetwork {
            ssid: ssid.clone(),
            secured,
            signal,
            in_use,
        };
        match by_ssid.get_mut(&ssid) {
            Some(existing) => {
                if candidate.in_use || (!existing.in_use && candidate.signal > existing.signal) {
                    *existing = candidate;
                }
            }
            None => {
                by_ssid.insert(ssid, candidate);
            }
        }
    }

    let mut list: Vec<WifiNetwork> = by_ssid.into_values().collect();
    list.sort_by(|a, b| {
        b.in_use
            .cmp(&a.in_use)
            .then_with(|| b.signal.cmp(&a.signal))
            .then_with(|| a.ssid.cmp(&b.ssid))
    });
    list.truncate(10);
    list
}

pub fn query_network_summary() -> NetworkSummary {
    let Ok(out) = Command::new("nmcli")
        .args(["-t", "-f", "TYPE,STATE,CONNECTION", "dev", "status"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return NetworkSummary::default();
    };
    if !out.status.success() {
        return NetworkSummary::default();
    }
    parse_nmcli_device_status(&String::from_utf8_lossy(&out.stdout))
}

pub fn scan_wifi_networks(rescan: bool) -> Result<Vec<WifiNetwork>, String> {
    let rescan_arg = if rescan { "yes" } else { "auto" };
    let out = Command::new("nmcli")
        .args([
            "-t",
            "-f",
            "IN-USE,SSID,SECURITY,SIGNAL",
            "dev",
            "wifi",
            "list",
            "--rescan",
            rescan_arg,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("NetworkManager unavailable: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "Could not scan Wi-Fi networks.".into()
        } else {
            stderr
        });
    }
    Ok(parse_nmcli_wifi_list(&String::from_utf8_lossy(&out.stdout)))
}

pub fn connect_wifi_network(ssid: &str, password: &str) -> Result<String, String> {
    let trimmed_ssid = ssid.trim();
    if trimmed_ssid.is_empty() {
        return Err("Select a Wi-Fi network first.".into());
    }
    let mut cmd = Command::new("nmcli");
    cmd.args(["--wait", "20", "dev", "wifi", "connect", trimmed_ssid]);
    if !password.is_empty() {
        cmd.args(["password", password]);
    }
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed invoking nmcli: {e}"))?;
    if out.status.success() {
        Ok(format!("Connected to {trimmed_ssid}"))
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        Err(if detail.is_empty() {
            format!("Could not connect to {trimmed_ssid}")
        } else {
            detail
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nmcli_device_status_and_escaped_wifi_list() {
        let status = "\
wifi:connected:Home\\:5G
ethernet:unavailable:
lo:connected (externally):lo
";
        let summary = parse_nmcli_device_status(status);
        assert!(summary.online);
        assert!(summary.wifi_available);
        assert_eq!(summary.label, "Wi-Fi · Home:5G");

        let offline = "wifi:disconnected:\nethernet:unavailable:\n";
        let off_sum = parse_nmcli_device_status(offline);
        assert!(!off_sum.online);
        assert!(off_sum.wifi_available);

        let wifi_out = "\
 :Studio\\:Guest::42
*:Home\\:5G:WPA2 WPA3:88
 :Home\\:5G:WPA2:61
 :--:WPA2:50
";
        let nets = parse_nmcli_wifi_list(wifi_out);
        assert_eq!(nets.len(), 2);
        assert_eq!(nets[0].ssid, "Home:5G");
        assert!(nets[0].in_use);
        assert!(nets[0].secured);
        assert_eq!(nets[0].signal, 88);
        assert_eq!(nets[1].ssid, "Studio:Guest");
        assert!(!nets[1].secured);
    }
}

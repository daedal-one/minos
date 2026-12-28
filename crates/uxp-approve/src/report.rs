//! The text in the console's device code: what support needs first, short enough for a phone.

use crate::diagnostics::FleetDiagnostics;

/// Keeps the code coarse enough to scan from a screen.
const MAX: usize = 640;

/// Plain lines, since any phone shows those. Never holds a secret: the console is open to whoever
/// is at the device.
pub fn device_report(d: &FleetDiagnostics) -> String {
    let mut lines = vec![
        format!("MinOS device {}", d.hostname),
        format!("System: {}, {}, Linux {}", d.current_generation, d.arch, d.kernel),
        format!("Root: {}", d.root_cid),
        format!("Update: {}", d.staged_update),
        format!("Secure Boot: {}", d.secure_boot),
        format!("Disk: {}", d.tpm2_posture),
    ];
    if !d.limited {
        lines.insert(1, format!("Machine: {}", d.machine_id));
        lines.push(format!("UXP node: {}", d.uxp_device_id));
        lines.push(format!("Fabric: {}", d.uxp_fabric_id));
    }
    if let Some(tag) = d.owner.as_ref().map(|o| &o.asset_tag)
        && !tag.is_empty()
    {
        lines.insert(1, format!("Asset tag: {tag}"));
    }
    if !d.boot_failures.is_empty() {
        lines.push(format!("Boot failures: {}", d.boot_failures.len()));
    }
    let failed: Vec<_> = d
        .units
        .iter()
        .filter(|u| u.state == "failed")
        .map(|u| u.unit.as_str())
        .collect();
    if !failed.is_empty() {
        lines.push(format!("Failed: {}", failed.join(", ")));
    }
    lines.extend(d.network_interfaces.iter().map(|n| format!("Net: {n}")));

    let mut out = String::new();
    for line in lines {
        let line = ascii(&line);
        if out.len() + line.len() < MAX {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

/// Codes do not say which encoding they use, so some readers garble anything else.
fn ascii(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '·' | '—' | '–' => '-',
            '…' => '~',
            c if c.is_ascii() => c,
            _ => '?',
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::UnitHealth;

    #[test]
    fn stays_short_ascii_and_complete_where_it_counts() {
        let d = FleetDiagnostics {
            hostname: "tablet-ü".into(),
            root_cid: "a".repeat(64),
            units: vec![UnitHealth {
                unit: "greetd.service".into(),
                state: "failed".into(),
            }],
            network_interfaces: vec!["wlan0: ".to_string() + &"f".repeat(90); 12],
            ..Default::default()
        };
        let text = device_report(&d);
        assert!(text.is_ascii() && text.len() <= MAX);
        assert!(text.contains(&"a".repeat(64)));
        assert!(text.contains("Failed: greetd.service\n"));
        assert!(text.ends_with('\n'));
    }
}

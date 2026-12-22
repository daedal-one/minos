//! Wording for UXP consent: service names, peer-chosen text and refusals.
//!
//! Nothing here asks for or grants access. Only the owner does that, from the MinOS UI.

/// Peer-chosen text made safe to show as one plain line: no control or direction-changing
/// characters, at most `max_chars`.
pub fn display_text(raw: &str, max_chars: usize) -> String {
    let mut chars = raw
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|&c| {
            !c.is_control()
                && !matches!(c, '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        });
    let mut out: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out.trim().to_string()
}

/// What a service lets a device do. Unknown services keep their raw name so none is hidden.
pub fn service_label(service: &str) -> String {
    match service {
        "ipc/clip" => "Read and change the clipboard",
        "ipc/notif" => "See and send notifications",
        "ipc/plumb" => "Hand off links and files",
        "ipc/camera" => "Use the camera",
        "ipc/audio/source" => "Listen to the microphone",
        "ipc/input" => "Control the keyboard and pointer",
        "ipc/way" => "See the screen",
        "ipc/voice" => "Use voice features",
        "ipc/exec" => "Run commands",
        "ipc/proc" => "Manage running programs",
        "ipc/sms" => "Read and send text messages",
        "ipc/calls" => "See phone calls",
        "ipc/location" => "See the location",
        "ipc/bt" => "Use Bluetooth",
        "ipc/sensors/hr" => "Read the heart rate",
        "ipc/sensors/spo2" => "Read blood oxygen",
        "ipc/sensors/steps" => "Read the step count",
        other => return display_text(other, 64),
    }
    .to_string()
}

/// Turn a `uxp-agent` refusal from `peer` into what the user has to do about it.
pub fn explain_error(error: &str, peer: &str) -> Option<String> {
    let peer = display_text(peer, 64);
    if let Some((_, rest)) = error.split_once("consent-required") {
        let what = match rest.split('\'').nth(1) {
            Some(path) => {
                // The refusal names the path asked for, which may lie below the service.
                let path = path.trim_matches('/');
                // Services named by more than two segments.
                let deep = [
                    "ipc/audio/source",
                    "ipc/sensors/hr",
                    "ipc/sensors/spo2",
                    "ipc/sensors/steps",
                ];
                let service = deep
                    .into_iter()
                    .find(|s| path.starts_with(s))
                    .map(str::to_string)
                    .unwrap_or_else(|| path.split('/').take(2).collect::<Vec<_>>().join("/"));
                format!("\"{}\"", service_label(&service))
            }
            None => "this".into(),
        };
        Some(format!(
            "The owner of \"{peer}\" has not allowed this device to do {what}. To ask, open the \
             MinOS UXP panel item on this device and choose Request access for \"{peer}\", then \
             press Allow on \"{peer}\". Only a person can request or approve this."
        ))
    } else if error.contains("consent-denied") {
        Some(format!(
            "The owner of \"{peer}\" declined or did not answer the access request. Approval \
             has to be given on \"{peer}\"; only a person can request or approve this."
        ))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_are_named_and_unknown_ones_stay_visible() {
        assert_eq!(service_label("ipc/way"), "See the screen");
        assert_eq!(
            service_label("ipc/audio/source"),
            "Listen to the microphone"
        );
        assert_eq!(service_label("ipc/teleport"), "ipc/teleport");
        assert_eq!(service_label("ipc/\u{202e}evil\n"), "ipc/evil");
    }

    #[test]
    fn peer_text_is_one_bounded_plain_line() {
        assert_eq!(
            display_text("hi\r\n\u{1b}[31mAllow\u{202e}\u{200b}", 200),
            "hi  [31mAllow"
        );
        let long = display_text(&"x".repeat(5000), 200);
        assert_eq!(long.chars().count(), 201);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn refusals_say_which_device_approves_and_how_to_ask() {
        let msg = explain_error(
            "consent-required: 'ipc/exec' needs its owner's approval (sys/consent request-access)",
            "builder",
        )
        .unwrap();
        assert!(msg.contains("\"builder\"") && msg.contains("\"Run commands\""));
        assert!(msg.contains("Request access") && msg.contains("Allow"));
        let below = explain_error("consent-required: 'ipc/voice/transcribe' ...", "mac").unwrap();
        assert!(below.contains("\"Use voice features\""), "{below}");
        assert!(
            explain_error("consent-denied: the user declined", "mac")
                .unwrap()
                .contains("declined")
        );
        assert_eq!(explain_error("exec failed", "mac"), None);
    }
}

//! Where the AgentShell wants its native windows, on the way to the compositor.
//!
//! The shell draws the frame of each native window and reports it with `minosd.stage.update`. The
//! compositor (`nixos/patches/cosmic-comp-agentshell-stage.patch`) listens on [`SOCKET_NAME`] next
//! to the `minosd` socket and takes the whole layout as one JSON datagram per change.

use crate::protocol::NativeAppSession;
use serde::Deserialize;
use serde_json::json;
use std::path::Path;

pub const SOCKET_NAME: &str = "stage.sock";

#[derive(Debug, Clone, Default, Deserialize)]
pub struct StageLayout {
    /// A menu or prompt of the shell must not be covered by native windows.
    #[serde(default)]
    pub overlay: bool,
    /// The visible windows; all others are hidden.
    #[serde(default)]
    pub windows: Vec<StageWindow>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StageWindow {
    pub session_id: String,
    /// `x, y, width, height` as fractions of the screen.
    pub rect: [f64; 4],
}

fn message(
    layout: &StageLayout,
    apps: &[NativeAppSession],
    closing: Option<&NativeAppSession>,
) -> serde_json::Value {
    let mut windows: Vec<_> = apps
        .iter()
        .map(|app| {
            let shown = layout.windows.iter().find(|w| w.session_id == app.session_id);
            json!({ "pid": app.pid, "app_id": app.app_id, "rect": shown.map(|w| w.rect) })
        })
        .collect();
    if let Some(app) = closing {
        windows.push(json!({ "pid": app.pid, "app_id": app.app_id, "close": true }));
    }
    json!({ "overlay": layout.overlay, "windows": windows })
}

/// Returns whether a compositor received the layout.
pub fn send(
    socket: &Path,
    layout: &StageLayout,
    apps: &[NativeAppSession],
    closing: Option<&NativeAppSession>,
) -> bool {
    #[cfg(unix)]
    {
        let Ok(sender) = std::os::unix::net::UnixDatagram::unbound() else {
            return false;
        };
        // A compositor that hangs must not hang the daemon too.
        let _ = sender.set_nonblocking(true);
        sender
            .send_to(message(layout, apps, closing).to_string().as_bytes(), socket)
            .is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = (socket, layout, apps, closing);
        false
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{MinosStateStore, PeerRole};
    use serde_json::Value;
    use std::os::unix::net::UnixDatagram;

    fn layout(value: Value) -> StageLayout {
        serde_json::from_value(value).unwrap()
    }

    /// Drive the store as the shell does, reading what the compositor would.
    #[test]
    fn the_compositor_learns_which_windows_to_show_hide_and_close() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("run/minosd.sock");
        std::fs::create_dir(tmp.path().join("run")).unwrap();
        let store = MinosStateStore::open_with_options(
            tmp.path().join("data"),
            Some(socket.clone()),
            1000,
            false,
        )
        .unwrap();
        let compositor = UnixDatagram::bind(socket.with_file_name(SOCKET_NAME)).unwrap();
        compositor.set_nonblocking(true).unwrap();
        let received = || {
            let mut buf = [0; 4096];
            let mut last = None;
            while let Ok(len) = compositor.recv(&mut buf) {
                last = Some(serde_json::from_slice::<Value>(&buf[..len]).unwrap());
            }
            last
        };
        let launch = |app: &str| {
            store
                .launch_native_app(
                    &PeerRole::TrustedUi,
                    Some("main-workspace"),
                    app,
                    None,
                    None,
                    false,
                )
                .unwrap()
        };

        let term = launch("cosmic-term");
        assert_eq!(term.exec_args, ["--no-daemon"]);
        assert_eq!(received(), None, "windows float until the shell reports");

        let rect = [0.4, 0.1, 0.5, 0.8];
        store.update_stage(layout(
            json!({ "windows": [{ "session_id": term.session_id, "rect": rect }] }),
        ));
        launch("cosmic-files");
        let windows = &received().unwrap()["windows"];
        assert_eq!(windows[0]["app_id"], "cosmic-term");
        assert_eq!(windows[0]["rect"], json!(rect));
        assert_eq!(windows[1]["app_id"], "cosmic-files");
        assert_eq!(windows[1]["rect"], Value::Null);

        store.close_native_app(&term.session_id).unwrap();
        let windows = &received().unwrap()["windows"];
        assert_eq!(windows[0]["app_id"], "cosmic-files");
        assert_eq!(windows[1]["app_id"], "cosmic-term");
        assert_eq!(windows[1]["close"], true);
    }
}

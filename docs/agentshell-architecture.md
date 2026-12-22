# MinOS AgentShell Architecture & Operator Guide

MinOS supports **two first-class Wayland desktop personalities** on the exact same machine, sharing the same user account, UXP capability fabric, and active AI state without duplicating daemons or splitting `$HOME`:

1. **COSMIC (`minos.cosmic`)** — Window-centric pure-Rust `libcosmic` desktop (`cosmic-comp`, `minos-launcher`, `cosmic-applet-uxp`, ArtCraft suite) for traditional multi-app spatial workflows.
2. **MinOS AgentShell (`minos.agentShell`)** — Focus-centric **Organic Focus** workspace driven by `minosd`, rendering Rooms, Bubbles, Catalog Lenses, SEP-1865 MCP Apps, and the POSIX PTY Hood Latch inside an Ozone-Wayland shell.

---

## 1. Side-by-Side Coexistence on One Machine

Enabling `minos.agentShell.enable = true` alongside `minos.cosmic.enable = true` requires **zero patches** to `cosmic-comp` or `cosmic-greeter`:

```nix
{
  minos.cosmic.enable = true;
  minos.agentShell = {
    enable = true;
    compositor = "labwc"; # or "cage" for pure single-surface kiosk
    httpPort = 4319;
  };
  minos.uxp.enable = true;
}
```

### Login Session Switcher (`cosmic-greeter`)
`nixos/modules/agentshell.nix` builds a standard Freedesktop Wayland session package (`passthru.providedSessions = [ "minos-agentshell" ];`) installing `/run/current-system/sw/share/wayland-sessions/minos-agentshell.desktop` and registers it in `services.displayManager.sessionPackages`. At the `cosmic-greeter` login screen, the session selector offers **`COSMIC`** and **`MinOS AgentShell`** side-by-side.

### Shared Per-User Spine
Logging into either session unlocks the **same** encrypted `systemd-homed` `.home` volume and attaches to the **same** user-level services:

| Layer | Shared Service / Path | Role Across Both Sessions |
| :--- | :--- | :--- |
| **Home & Credentials** | `systemd-homed` (`/home/<user>`, `~/.local/share/minos`) | Single LUKS2 `.home` container, workspace files, Room/Bubble SQLite/JSON state, and UI adaptation history. |
| **Session & Bubble Daemon** | `minosd.service` (`$XDG_RUNTIME_DIR/minos-mcp/minosd.sock` + `127.0.0.1:4319`) | Rooms, Organic Focus Bubbles, persistent POSIX PTY ring buffers, SEP-1865 MCP App serving, and Guarded UI Adaptation (`minosd/v1`). |
| **Capability & Fabric Bridge** | `uxp-mcp-bridge.service` (`$XDG_RUNTIME_DIR/minos-mcp/uxp-mcp-bridge.sock` + `/uxp`) | Holder-bound UXP capability leases, panic revoke, peer offload (`@builder`, `@phone`), and ArtCraft MCP tools. |

Because Bubbles, Tasks, Lenses, and POSIX PTYs live inside `minosd` rather than the display compositor, you can start a multi-agent build in **MinOS AgentShell**, log out, switch to **COSMIC** in `cosmic-greeter` (or inspect via `minosctl`), and resume the exact same Bubbles and live PTY history.

---

## 2. Session Supervisor (`minos-agentshell-session`)

`crates/minos-agentshell-session` is a pure-Rust Wayland session wrapper invoked by `minos-agentshell.desktop`:

1. **Secure Runtime Directory (`0700`):** Verifies or creates `$XDG_RUNTIME_DIR/minos-mcp` (`0700`, UID-checked, refusing `/tmp` fallback) via `uxp_mcp_bridge::control::ensure_secure_runtime_dir_from`.
2. **Wayland Session Environment:** Exports `XDG_CURRENT_DESKTOP=MinOS-AgentShell`, `XDG_SESSION_DESKTOP=minos-agentshell`, `XDG_SESSION_TYPE=wayland`, `MOZ_ENABLE_WAYLAND=1`, and `NIXOS_OZONE_WL=1` into child processes and the `systemd --user` / D-Bus activation environment.
3. **Zero-Blank-Screen `minosd` Readiness Gate:** Probes `GET http://127.0.0.1:<port>/api/health`. If `systemd --user` `minosd.service` is already healthy, `minos-agentshell-session` attaches immediately; otherwise it spawns `minosd --http-listen 127.0.0.1:<port> --static-dir <webPackage>` and polls `/api/health` until `{"ok": true, "service": "minosd"}` before starting the compositor.
4. **Hardware Telemetry CLI (`hw-status`):** `minos-agentshell-session hw-status` outputs structured JSON probing Linux `/sys/class/power_supply` (battery % & charging), `/sys/class/backlight` (display brightness %), PipeWire (`wpctl get-volume @DEFAULT_AUDIO_SINK@`), and NetworkManager (`nmcli -t -f STATE,CONNECTION general`) with graceful fallbacks when absent.

### `labwc` Hybrid App-Docking Stage vs `cage` Appliance Mode

AgentShell implements a **three-tier surface model** (`Native Cards`, `SEP-1865 MCP Apps`, and **Real Docked Applications**):

| Mode | Command & Window Rules | When to Use |
| :--- | :--- | :--- |
| **`labwc`** *(default)* | `labwc -s "<browser> --app=http://127.0.0.1:4319 --start-fullscreen ..."` with `$LABWC_CONFIG_DIR/rc.xml` synthesized by `provision_labwc_config_dir()` | **Recommended daily driver.** Runs AgentShell fullscreen while docking borderless native Wayland `xdg_toplevel` apps (`wordcraft`, `pdfcraft`, `photocraft`, `vectorcraft`, `minos-stage-*`) directly into the Split Detail or Full Stage slot, and floating `minos-pip*` / `*Picture-in-Picture*` media or call windows always-on-top in the bottom-right corner. |
| **`cage`** | `cage -s -- <browser> --app=http://127.0.0.1:4319 --kiosk ...` | **Dedicated single-surface appliance.** Pure wlroots single-window kiosk fallback. |

`minos-agentshell-session` also exposes desktop app discovery (`.desktop` + `ArtCraft` catalog) and `udisks2` removable USB/SD volume discovery, atomic copy, and safe unmount:

```sh
minos-agentshell-session --compositor labwc --dry-run
minos-agentshell-session hw-status --pretty
minos-agentshell-session list-apps --pretty
minos-agentshell-session list-volumes --pretty
```

---

## 3. Security Boundaries inside AgentShell

### Origin-Isolated SEP-1865 MCP Apps (`*.views.localhost`)
AgentShell separates the **Trusted Shell Host** from untrusted **Generative UI / MCP App** surfaces at the browser origin boundary:

- **Trusted Host Zone (`http://127.0.0.1:4319` / `http://minos.localhost:4319`):** Owns the `/ws` JSON-RPC 2.0 `PeerRole::TrustedUi` channel, Omni-Input bar, OS-Trusted Approval Gate banners (`confirm_token` resolution), Panic Revoke button, and UI Reset controls. Cross-origin requests from `*.views.localhost` to trusted endpoints receive `403 Forbidden`.
- **Guest MCP App Zone (`http://<view_uuid>.views.localhost:4319/frame`):** Every SEP-1865 `mcp_app` Lens runs inside a unique UUIDv4 subdomain origin (resolved natively to `127.0.0.1` by Chromium and `systemd-resolved` per RFC 6761) with a per-resource Content Security Policy (`default-src 'none'`, explicit allowlists only) and an injected `window.McpExtApps` `postMessage` guest SDK. Guest iframes have **zero** direct access to `minosd.sock`, `/ws`, or `PeerRole::TrustedUi` RPCs; tool calls traverse `AppBridge`, which the shell executes with its own `TrustedUi` session: it refuses approval resolution and UI reset by name, but a guest can still make the shell create tasks, adapt the UI or send a prompt to its bubble.

### `minosd` Authentication
Every connection starts anonymous. The trusted role needs the UI secret (`minosd.ui-token`, `0600`, beside the socket) or a browser session token obtained with a single-use bootstrap code; each agent gets a token that works only for its own bubble and never upgrades. Protocol details are in `minosd-protocol.md` §2.

### What the credentials do and do not protect
**They do stop:**
- another local user, over TCP or the socket;
- web pages, including other loopback ports and guest `*.views.localhost` frames;
- an agent, or any other local process, that only speaks the protocol: it cannot approve, read `confirm_token`, or get a shell without a token, and an agent token gives no way to the trusted role.

**They do not stop hostile code running as your UID.** Agents are not sandboxed today: no bwrap, Landlock, seccomp or separate UID is applied to harnesses, MCP servers or PTYs. Such code can:
- connect to `$XDG_RUNTIME_DIR/uxp-agent.sock` (`0600`) and answer consent requests from paired devices (`consent_approve`, or `approve_enrol` for a new device). The panel applet is the intended place to decide, and neither `minosd` nor `uxp-mcp-bridge` forwards these commands, but an agent with a shell (a harness tool, an agent PTY, a confirmed local `fabric.exec.run`) does not need them to;
- read `minosd.ui-token`, or the bootstrap page before the browser redeems it (and so become the trusted UI);
- read the browser profile, where the session token may be written to disk, or attach to the browser process;
- read other bubbles' `mcp_config.json` and use their agent tokens;
- replace the binaries, unit files or web assets the user runs.

`minosd` sets `PR_SET_DUMPABLE=0` on Linux, which keeps same-UID processes out of its memory, but that does nothing about the files above. `minosctl` and the launcher client refuse to read the UI secret when `MINOS_AGENT_TOKEN`, `MINOS_HARNESS` or `MINOS_AGENT_PTY` is set; this prevents accidents only, since an agent can unset them.

**What a real boundary needs (not implemented).** Run every harness, its MCP servers and agent PTYs either (a) under a separate, per-user agent account (for example `DynamicUser` or a `minos-agent` UID in a transient systemd unit), or (b) in a mount, PID and network namespace sandbox (`bwrap`) that bind-mounts only the bubble workspace, its `session/mcp_config.json` and a socket on which `minosd` accepts agent tokens only. It must hide `$XDG_RUNTIME_DIR/minos-mcp` otherwise, `$XDG_RUNTIME_DIR/uxp-agent.sock`, the browser profile and the user's home, give no ptrace access to host processes, and not share the host loopback (or filter it). Agent PTYs must be spawned inside that sandbox rather than by `minosd`, or `pty.open` becomes an escape from it.

### Guarded UI Adaptation (`minosd.ui.*`)
Users and agents can personalize styles, shader presets (`metaball-aurora`, `calm-paper`, `cyber-grid`, `minimal-matte`), layout topologies (`orbital-cluster`, `docked-columns`, `focus-zen`, `grid-bento`), and lens navigation via `minosd.ui.adapt`. Every patch is validated by `GuardrailValidator` in `minosd`:
- Enforces WCAG contrast ratios across `palette` tokens and bounded blur/opacity/split-ratio ranges.
- Rejects any patch attempting to hide or rebind `trust_anchors` (`panic_revoke_visible`, `approval_gates_enforced`, `omni_input_visible`, `reset_ui_accessible`) or protected shortcuts.
- Records every revision in `ui_history` so `minosd.ui.rollback` and `minosd.ui.reset` restore known-good states in one click or keystroke.

---

## 4. The Hood Latch (`Ctrl+\`` & `Ctrl+Shift+\``)

AgentShell keeps low-level Unix power one keystroke away without cluttering calm focus:

- **`Ctrl+Backquote` (`Ctrl+\``) — Bubble Split Detail Hood Latch:** Opens and focuses the **`>_ Shell`** (live persistent POSIX PTY attached to the active Bubble's `workspace_dir` via `minosd.pty.*`) and **`◈ Trace`** (`minosd.trace.list` + live `trace.event` stream) lenses alongside the active Bubble.
- **`Ctrl+Shift+Backquote` (`Ctrl+Shift+\``) — Global Quake Supervisor Overlay:** Pulls down the system-wide supervisor console across all Rooms, exposing active Harnesses (`claude-code`, `codex`, `gemini`, `dsh`, `opencode`), live UXP capability leases, pending Approval Gates, UI revision rollback/reset, and instant Panic Revoke.

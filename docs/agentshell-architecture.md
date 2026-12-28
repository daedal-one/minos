# MinOS AgentShell Architecture & Operator Guide

MinOS supports **two first-class Wayland desktop personalities** on the exact same machine, sharing the same user account, UXP capability fabric, and active AI state without duplicating daemons or splitting `$HOME`:

1. **COSMIC (`minos.cosmic`)** — Window-centric pure-Rust `libcosmic` desktop (`cosmic-comp`, `minos-launcher`, `cosmic-applet-uxp`, ArtCraft suite) for traditional multi-app spatial workflows.
2. **MinOS AgentShell (`minos.agentShell`)** — Focus-centric **Organic Focus** workspace driven by `minosd`, rendering Rooms, Bubbles, Catalog Lenses, SEP-1865 MCP Apps, and the POSIX PTY Hood Latch inside an Ozone-Wayland shell.

---

## 1. Side-by-Side Coexistence on One Machine

Enabling `minos.agentShell.enable = true` alongside `minos.cosmic.enable = true` leaves the COSMIC session's `cosmic-comp` and `cosmic-greeter` unpatched. The AgentShell session runs its own build of `cosmic-comp` with one patch (see “Docked Applications”):

```nix
{
  minos.cosmic.enable = true;
  minos.agentShell = {
    enable = true;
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
2. **Wayland Session Environment:** Exports `XDG_CURRENT_DESKTOP=COSMIC`, `XDG_SESSION_DESKTOP=minos-agentshell`, `XDG_SESSION_TYPE=wayland`, `MOZ_ENABLE_WAYLAND=1`, and `NIXOS_OZONE_WL=1` into child processes and the `systemd --user` / D-Bus activation environment.
3. **Zero-Blank-Screen `minosd` Readiness Gate:** Probes `GET http://127.0.0.1:<port>/api/health`. If `systemd --user` `minosd.service` is already healthy, `minos-agentshell-session` attaches immediately; otherwise it spawns `minosd --http-listen 127.0.0.1:<port> --static-dir <webPackage>` and polls `/api/health` until `{"ok": true, "service": "minosd"}` before starting the compositor.
4. **Hardware Telemetry CLI (`hw-status`):** `minos-agentshell-session hw-status` outputs structured JSON probing Linux `/sys/class/power_supply` (battery % & charging), `/sys/class/backlight` (display brightness %), PipeWire (`wpctl get-volume @DEFAULT_AUDIO_SINK@`), and NetworkManager (`nmcli -t -f STATE,CONNECTION general`) with graceful fallbacks when absent.

### Docked Applications

The shell is one fullscreen browser window in `cosmic-comp <command>` (kiosk mode). Native Wayland windows are docked on top of it, where the shell draws their frame:

1. The shell launches an app with `minosd.app.launch` and draws a frame for it (`.native-window-viewport`, or the bottom-right corner for PiP).
2. `apps/agentshell/src/stage/native-stage.js` reports the visible frames with `minosd.stage.update`, and sets `overlay` while a menu or an approval prompt touches one of them.
3. `minosd` (`crates/minosd/src/stage.rs`) adds the process and app ID of each window, and sends the whole layout as one JSON datagram to `$XDG_RUNTIME_DIR/minos-mcp/stage.sock`.
4. `cosmic-comp`, patched with `nixos/patches/cosmic-comp-agentshell-stage.patch`, places the windows, minimizes those the shell does not show, and draws all of them above the shell unless `overlay` is set. Windows nobody launched through `minosd`, such as consent dialogs, float normally.

The patch also ignores the four-finger workspace swipe. It does nothing unless `MINOS_STAGE_SOCKET` is set, which `minos-agentshell-session` does for the compositor. A window is matched by process first, then by app ID, since some apps fork or hand over to a running instance; two activities with the same single-instance app (for example Firefox) therefore share its windows.

`minos-agentshell-session` also exposes desktop app discovery (`.desktop` + `ArtCraft` catalog) and `udisks2` removable USB/SD volume discovery, atomic copy, and safe unmount:

```sh
minos-agentshell-session --dry-run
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

**They do not by themselves stop hostile code running as your UID.** The agent sandbox below is what keeps agents from being such code. Anything else you run as yourself (a browser exploit, a program you installed, a user PTY) can still:
- connect to `$XDG_RUNTIME_DIR/uxp-agent.sock` (`0600`) and answer consent requests from paired devices;
- read `minosd.ui-token`, or the bootstrap page before the browser redeems it (and so become the trusted UI);
- read the browser profile, attach to the browser process, read other bubbles' `mcp_config.json`, or replace the binaries, unit files or web assets the user runs.

`minosd` sets `PR_SET_DUMPABLE=0` on Linux, which keeps same-UID processes out of its memory, but that does nothing about the files above. `minosctl` and the launcher client refuse to read the UI secret when `MINOS_AGENT_TOKEN`, `MINOS_HARNESS` or `MINOS_AGENT_PTY` is set; this prevents accidents only.

### The agent sandbox (Linux)
Every harness, the MCP servers it starts, and every PTY opened by an agent run under `pasta -- minos-sandbox-helper -- bwrap` (`crates/minos-sandbox`). Without these tools nothing starts and the turn fails with `harness '...' not started`; there is no unsandboxed fallback and no mock stands in. The tool paths are fixed at build time. macOS development builds run unsandboxed only with `MINOS_UNSANDBOXED=1`.

| | Inside the sandbox |
| :--- | :--- |
| Files | `/nix/store` read-only; `passwd`, `group`, `hosts`, `nsswitch.conf` and certificates; a private `/tmp` and `/dev`. Writable: the bubble's workspace and a private home per bubble and harness (`agent-home/<harness>`, `agent-home/shell`). `mcp_config.json` read-only. |
| Sockets | Only `/run/minos/minosd.sock`, which is `minosd-agent.sock`: it refuses the UI secret and every UI role. No `uxp-agent.sock`, D-Bus, Wayland, PipeWire or `$XDG_RUNTIME_DIR`. |
| Processes | Own user, PID, mount, IPC, UTS, cgroup and network namespaces; no capabilities, no new privileges, no nested user namespaces; dies with its parent. |
| Network | Outbound IPv4 through `pasta`, DNS forwarded to the host's resolver. No host loopback, no host abstract sockets, no forwarded ports. Private, link-local, CGNAT and multicast ranges and the host's own addresses are unreachable. |

**Credentials.** A harness cannot see `~/.claude`, `~/.codex`, `agent.json` or the like. It gets the variables in `~/.config/minos/agent-credentials/<harness>.env` (mode `0600`, `NAME=value` lines), for example `ANTHROPIC_API_KEY`, a `CLAUDE_CODE_OAUTH_TOKEN` made with `claude setup-token`, `OPENAI_API_KEY` or `GEMINI_API_KEY`. A login made inside a bubble stays, and refreshes, in that bubble's private home only. `crates/minos-harness/src/credentials.rs` is the one place to change when a key broker takes over. The harness can read its own credential and, having internet access, can send it anywhere. Harness programs must be installed system-wide.

**Bridge tools.** The bridge a harness starts is in the harness's sandbox, so whatever its tools run is too. The bridge daemon runs `fabric.exec.run` (local), the command of `cosmic.term.run` and `<app>-cli` in a sandbox of their own, with a scratch workspace and, for `craft.*`, the files named in the authorized `rids`.

**What is not enforced.**
- `_minos.confirmed` in a tool call is set by the caller: the bridge cannot tell a person's confirmation from an agent's claim. Inside a sandbox this gains nothing that the sandbox does not already allow, except for tools that reach outside through a network or a mounted fabric.
- The LAN is blocked by address range. A LAN host with a public address (IPv6 is off altogether) is reachable.
- Outbound internet is open, so what an agent can read it can also send away.
- Native apps started through `minosd.app.launch` (UI only, catalog programs, targets inside the workspace or on removable media) and apps started by the bridge daemon (`sys.apps.launch`, `cosmic.*`) run outside this sandbox, and open files the agent may have written.
- Files in a workspace are untrusted: running them, or `git` in such a directory (hooks, `config`), runs agent code as you.
- There is no seccomp filter and no resource limit; a kernel or `bwrap` bug is a way out.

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

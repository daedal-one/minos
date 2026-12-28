# `minosd` Protocol, Data Model & Security Specification

**Status:** Normative (`main` branch — shared across COSMIC and `AgentShell`)  
**Crates:** `crates/minosd` (`minosd`, `minosctl`), `crates/minos-harness`, `crates/uxp-mcp-bridge`, `crates/minos-launcher`, `crates/cosmic-applet-uxp`  
**Protocol Version:** `minosd/v1` (JSON-RPC 2.0 + RFC 6455 WebSocket + SEP-1865 MCP Apps)

This document is the authoritative wire, state, and security specification for **`minosd`**: the per-user session, Bubble, Generative UI (GenUI), persistent PTY, harness orchestration, and guarded UI-personalization daemon shared across **both** the MinOS COSMIC desktop session and the **AgentShell** spatial workspace session.

For low-level OS boot, storage, and `/uxp` fabric architecture, see [system-architecture.md](./system-architecture.md). For unified launcher UX and capability-lease design, see [ux-architecture.md](./ux-architecture.md).

---

## 1. Shared Daemon Role Across COSMIC and `AgentShell`

MinOS offers two complementary interactive environments within the same OS installation and user login (`systemd-homed` `.home` volume):

1. **Custom COSMIC Desktop Session (`cosmic-session`):** Traditional tiling/floating Wayland desktop augmented by `minos-launcher` (`Super` launcher + AI HUD + `WorkingOrb` + voice), `cosmic-applet-uxp` (panel fabric/lease pill + middle-click Panic Revoke), and `cosmic-term`.
2. **`AgentShell` Session:** Calm, spatial, voice-and-agent-first shell supporting orbital/columnar/zen/bento Bubble topologies, Fast-path Catalog lenses, origin-isolated SEP-1865 MCP App (`ui://`) frames, integrated persistent PTYs, and live shader/theme adaptation.

Rather than duplicating agent runtimes, terminal multiplexers, approval state, or theme state per UI shell, **`minosd` runs as a single `systemd --user` service (`minosd.service`) that owns canonical user-session state**. Switching between COSMIC and `AgentShell`—or running `minos-launcher` alongside `AgentShell`—attaches to the exact same live Rooms, Bubbles, PTYs, Tasks, Lenses, Approval Gates, Traces, and `UiProfile`.

```mermaid
flowchart TB
    subgraph Cosmic["COSMIC Wayland Session (libcosmic)"]
        Launcher["minos-launcher (Super HUD, WorkingOrb, Voice)"]
        Applet["cosmic-applet-uxp (Lease Pill + Panic Revoke)"]
        CosmicTerm["cosmic-term / minosctl CLI"]
    end

    subgraph AgentShellEnv["AgentShell Session (Spatial Web/Wayland Host)"]
        HostChrome["Trusted Host Chrome (http://127.0.0.1:4319)"]
        CatalogLens["Fast-Path Native Catalog Lenses"]
        GuestFrame["Origin-Isolated SEP-1865 Iframe (<view_uuid>.views.localhost:4319)"]
    end

    subgraph Daemon["minosd (crates/minosd) — Single Session Authority"]
        UdsSrv["Unix Socket Server ($XDG_RUNTIME_DIR/minos-mcp/minosd.sock, 0600)"]
        HttpWsSrv["Loopback HTTP + WS Server (127.0.0.1:4319)"]
        CoreState["Canonical Store (Rooms, Bubbles, Sediment, 8s Pop Undo, Tasks, Lenses)"]
        ApprovalMgr["OS-Trusted Approval Gate Engine (OOB confirm_token)"]
        PtyMgr["Persistent PTY Multiplexer + Ring Buffers"]
        UiEngine["UiProfile + GuardrailValidator + COSMIC Sync"]
    end

    subgraph Execution["Harness & Capability Plane"]
        Harness["crates/minos-harness (FocusGovernor, mcp_config.json, trace.jsonl)"]
        Runners["Harnesses: claude-code | codex | gemini | dsh | opencode | mock"]
        BuiltinMcp["Built-in MCP Servers: minos-shell & minos-genui"]
        Bridge["crates/uxp-mcp-bridge (PolicyEngine, CapabilityLease, 0600 sock)"]
    end

    Launcher <-->|"JSON-RPC 2.0 (UDS)"| UdsSrv
    Applet <-->|"JSON-RPC 2.0 (UDS)"| UdsSrv
    CosmicTerm <-->|"JSON-RPC 2.0 / PTY attach (UDS)"| UdsSrv

    HostChrome <-->|"JSON-RPC + Events + PTY (/ws)"| HttpWsSrv
    HostChrome --> CatalogLens
    HostChrome <-->|"SEP-1865 postMessage Bridge"| GuestFrame
    HttpWsSrv -->|"GET /frame (strict CSP + McpExtApps shim)"| GuestFrame

    UdsSrv --> CoreState
    HttpWsSrv --> CoreState
    CoreState --> ApprovalMgr
    CoreState --> PtyMgr
    CoreState --> UiEngine
    CoreState --> Harness

    Harness --> Runners
    Runners -->|"MCP stdio / socket"| BuiltinMcp
    Runners -->|"MCP + Lease ID"| Bridge
    BuiltinMcp -->|"Unprivileged Agent Client (UDS, NO confirm_token)"| UdsSrv
    Applet -->|"Middle-click Panic Revoke"| Bridge
    Launcher -->|"Mint Scoped CapabilityLease"| Bridge
```

### 1.1 Responsibilities by Component

| Component | Transport to `minosd` | Role & Authority |
| :--- | :--- | :--- |
| **`minos-launcher`** | Unix socket (`TrustedUi` peer) | Dispatches voice/text intents into `minosd.bubble.create` / `minosd.bubble.send`, mints scoped `CapabilityLease`s on `uxp-mcp-bridge`, renders `WorkingOrb` state, and resolves OS-Trusted Approval Gates using out-of-band `confirm_token`s. |
| **`cosmic-applet-uxp`** | Unix socket (`TrustedUi` peer) + `uxp-mcp-bridge.sock` | Subscribes to active Bubbles, `FocusGovernor` tier, and live UXP leases (`⚡N`). Middle-click **Panic Revoke** atomically revokes all leases in `uxp-mcp-bridge` and cancels pending gates/active agent turns in `minosd`. |
| **`cosmic-term` / `minosctl`** | Unix socket (`TrustedUi` peer) | `minosctl` scripts and inspects all `minosd.*` methods; `cosmic-term` can attach directly to persistent `minosd` PTY sessions (`minosctl pty attach <pty_id>`) so terminal sessions survive window closes and shell switches. |
| **`AgentShell`** | `127.0.0.1:4319` (`/ws`, `/api/*`) + `*.views.localhost:4319` | Full-screen spatial workspace rendering Rooms, Bubble topologies, Sediment tray, 8-second Hold-to-Pop Undo toast, Fast-path lenses, origin-isolated SEP-1865 MCP App iframes, live PTYs, and `UiProfile` shaders. |
| **`minos-harness`** | In-process library inside `minosd` | Normalizes multi-harness execution (`claude-code`, `codex`, `gemini`, `dsh`, `opencode`, `mock`), maps `Focus %` to `ModelTier` via `FocusGovernor`, synthesizes isolated per-bubble `mcp_config.json`, and appends structured `TraceEvent`s to `trace.jsonl`. |
| **`minos-shell` & `minos-genui`** | Unix socket (`AgentMcp` role, scoped by `MINOS_BUBBLE_ID`) | Built-in MCP servers exposed to harnesses for task/room/PTY/UI adaptation (`minos-shell`) and Fast-path or SEP-1865 `ui://` lens projection (`minos-genui`). Never receive `confirm_token`. |

---

## 2. Transports, Framing & Security Boundaries

`minosd` exposes two local-only transports that project the exact same canonical state machine while enforcing strict privilege separation between **OS-Trusted UI surfaces**, **Agent MCP servers**, and **Untrusted Guest MCP App iframes**.

### 2.1 Transport A: Secure Unix Domain Socket (`minosd.sock`)

#### Path Resolution & Anti-`/tmp` Invariant
`minosd` reuses the exact runtime-directory hardening semantics established in `uxp_mcp_bridge::control`:

1. `MINOSD_SOCKET` (if non-empty, validated for parent directory ownership and permissions).
2. `$XDG_RUNTIME_DIR/minos-mcp/minosd.sock` (standard `systemd` user runtime path, e.g., `/run/user/1000/minos-mcp/minosd.sock`).
3. `$HOME/.local/state/minos-mcp/minosd.sock` (fallback only when `XDG_RUNTIME_DIR` is unset).
4. **Hard Refusal of `/tmp` / `/var/tmp`:** If neither `XDG_RUNTIME_DIR` nor `HOME` resolves to a directory owned by `geteuid()` with mode `0700` (zero group/other bits, not a symlink), `minosd` refuses to start.

#### Socket Permissions & Peer Authentication
- **Parent Directory:** Created and verified with `0700` (`(meta.mode() & 0o077) == 0`), real directory (`!meta.file_type().is_symlink()`), `meta.uid() == geteuid()`.
- **Socket File:** Stale socket removal checks `meta.file_type().is_socket()` via `symlink_metadata` first (refusing to unlink regular files or symlinks). Bound under restrictive umask and explicitly `chmod`ded to `0600` before accepting connections.
- **`SO_PEERCRED` Verification:** Every accepted `UnixStream` verifies `ucred.uid == geteuid()` before reading bytes.
- **Caller Principal Classification (`PeerRole`):** Matching the UID is necessary but grants nothing, because agents run under the same UID as the user. Every connection, on either transport, starts as `PeerRole::Anonymous` and may only call `minosd.ping` / `minosd.health` / `minosd.status` (which answer `{"ok":true,"protocol":"minosd/v1"}`) and `minosd.auth`. Everything else, including `minosd.subscribe`, returns `-32007`, and no events are delivered.
- **`minosd.auth {"token": "..."}`:** the token alone decides the role. Optional `role` / `bubble_id` params must agree with it.

| Token | Where it lives | Grants |
| :--- | :--- | :--- |
| UI secret, 256 random bits | `minosd.ui-token` (`0600`) next to `minosd.sock`, in the `0700` runtime directory. Never in argv, the environment, state, traces or URLs. Reused across daemon restarts while the directory lasts. | `TrustedUi` |
| UI session token, derived from the UI secret | Browser `sessionStorage`, obtained with a bootstrap code (§2.2) | `TrustedUi` |
| Agent token, one per bubble, keyed with a random key held only in daemon memory | `MINOS_AGENT_TOKEN` in the harness environment and in the MCP server `env` of the bubble's `0600` `mcp_config.json` | `AgentMcp { bubble_id }`, locked for the life of the connection; it never upgrades |

- **Agent scope:** deny by default. An agent sees only its bubble (state, lists, events), may request approvals and read their status, and may drive only PTYs it opened in its own bubble. It cannot resolve approvals, receive `confirm_token`, switch harness, change COSMIC settings, reset the UI, create, pop or focus bubbles, switch rooms, launch apps or touch removable media.

What this does **not** protect against is described in `agentshell-architecture.md`, "What the credentials do and do not protect".

- **Agent socket:** beside `minosd.sock`, `minosd-agent.sock` speaks the same protocol but accepts agent tokens only. It is the one socket an agent sandbox sees, as `/run/minos/minosd.sock`. Agent PTYs are spawned inside such a sandbox; `cwd` is then a path inside it.

#### Wire Framing (UDS)
- **Encoding:** UTF-8 newline-delimited JSON-RPC 2.0 (`\n`, `0x0A`). Each message MUST be a single JSON object containing no unescaped raw newlines.
- **Size Limit:** Maximum frame length `MAX_FRAME_BYTES = 4_194_304` (4 MiB). Frames exceeding 4 MiB immediately fail with JSON-RPC `-32600` (`Invalid Request`) and close the stream.
- **Streaming:** Calling `minosd.subscribe` transitions (or multiplexes) the connection so `minosd` pushes asynchronous `minosd.event` JSON-RPC 2.0 notifications (`id` omitted) alongside request/response pairs matched by `id`.

---

### 2.2 Transport B: Loopback HTTP/1.1 + RFC 6455 WebSocket (`127.0.0.1:4319`)

`minosd` binds a single TCP listener strictly to **`127.0.0.1:4319`** (configurable via `MINOSD_HTTP_ADDR`, which MUST resolve to an IPv4 `127.0.0.0/8` or IPv6 `::1` loopback address unless explicitly rejected; non-loopback binds are compile/startup errors).

Because RFC 6761 (`localhost`) resolves `*.localhost` (including `<view_uuid>.views.localhost`) to `127.0.0.1` / `::1` on modern Linux (`systemd-resolved` / `nss-myhostname`) and Chromium/WebKitGTK engines, **the single listener on `127.0.0.1:4319` routes strictly by the HTTP `Host` header** into two hermetically separated security zones:

```mermaid
flowchart LR
    Listener["TCP Listener 127.0.0.1:4319"] --> HostRouter{"Inspect HTTP Host Header"}

    HostRouter -->|"Host: 127.0.0.1:4319 or localhost:4319"| HostZone["Zone 1: Trusted Host Shell API"]
    HostRouter -->|"Host: <view_uuid>.views.localhost:4319"| GuestZone["Zone 2: Untrusted Guest MCP App Origin"]
    HostRouter -->|"Any other Host (DNS Rebinding)"| Reject["421 Misdirected Request / 403 Forbidden"]

    HostZone -->|"Bearer token, or first-frame minosd.auth"| WsEp["GET /ws (JSON-RPC 2.0 + Events + PTY)"]
    HostZone -->|"Bearer token"| StateEp["GET /api/state, POST /api/rpc"]
    HostZone -->|"no credential"| OpenEp["GET /api/health, static assets"]
    HostZone -->|"single-use bootstrap code"| SessionEp["POST /api/session"]
    HostZone -->|"always 307"| DirectFrame["GET /frame/<view_uuid> to the subdomain origin"]

    GuestZone -->|"ONLY GET /frame allowed"| ServeApp["Serve SEP-1865 HTML + Strict CSP + window.McpExtApps"]
    GuestZone -->|"/ws or /api/* requested"| DenyCross["403 Forbidden (Guest Origins Blocked from Control API)"]
```

#### Zone 1: Trusted Host Shell Endpoints (`Host: 127.0.0.1:4319` or `Host: localhost:4319`)

`Host` must name a trusted host **and** the listening port (a missing or foreign `Host` gets `421`). A request that carries an `Origin` must carry exactly `http://<Host>` (or `minos-shell://host`); any other loopback port, and every guest origin, gets `403`.

`GET /api/state` needs `Authorization: Bearer <token>` (`401` otherwise). `POST /api/rpc` and `GET /ws` accept the same header, and reject an invalid one with `401`; without it they stay anonymous. Browsers cannot set headers on a WebSocket, so the web UI sends `minosd.auth` as its first frame. No credential is accepted in a query string or cookie.

**Browser bootstrap.** `minos-agentshell-session` calls `minosd.ui.bootstrap` (TrustedUi only) over the socket, which returns a code that works once and expires after 120 s. It writes a `0600` page in the runtime directory that forwards to `http://127.0.0.1:4319/#bootstrap=<code>` and passes the browser that file path, so the code never appears in argv. The UI removes the fragment, exchanges the code at `POST /api/session` (`Content-Type: application/json`, body `{"code":"..."}`, reply `{"token":"..."}`) and keeps the token in `sessionStorage`. A cookie is deliberately not used: cookies are not isolated by port, so any other loopback server the browser touched would receive it.

| Endpoint | Method | Purpose |
| :--- | :--- | :--- |
| `GET /ws` | WebSocket (RFC 6455) | Full-duplex JSON-RPC 2.0 transport, `minosd.event` subscription stream, and multiplexed PTY terminal frames (`pty.input`, `pty.output`, `pty.resize`). Text frames carry UTF-8 JSON objects up to 4 MiB. |
| `GET /api/health` | HTTP/1.1 `GET` | Lightweight health probe returning `{"ok":true,"service":"minosd","version":"...","protocol":"minosd/v1","uptime_ms":...,"revision":...}`. |
| `GET /api/state` | HTTP/1.1 `GET` | Full JSON snapshot equivalent to `minosd.state.get` (`Cache-Control: no-store`). Needs a bearer token; `confirm_token` is included **only** for `TrustedUi`, and an agent sees only its bubble. |
| `POST /api/session` | HTTP/1.1 `POST` | Exchanges a single-use bootstrap code for a UI session token. |
| `GET /frame/<view_uuid>` | HTTP/1.1 `GET` | Always `307 Temporary Redirect` to `http://<view_uuid>.views.localhost:4319/frame`: guest HTML is never served from the trusted origin. |

#### Zone 2: Origin-Isolated SEP-1865 Guest Framing (`Host: <view_uuid>.views.localhost:4319`)

Every mounted MCP App lens instance receives an ephemeral random **UUIDv4 `view_uuid`** (rotated on every mount/reload). `AgentShell` embeds the lens inside:

```html
<iframe
  src="http://9f8c2b4a-61e0-4d91-8a3c-52e170c9b114.views.localhost:4319/frame"
  sandbox="allow-scripts allow-forms"
  referrerpolicy="no-referrer"
  allow="clipboard-write 'none'; microphone 'none'; camera 'none'; geolocation 'none'"
></iframe>
```

##### Guest Origin Security Invariants
1. **Per-View RFC 6454 Web Origin:** `<view_uuid>.views.localhost:4319` is a distinct web origin from both the trusted host shell (`http://127.0.0.1:4319`) and every other active MCP App (`<other_uuid>.views.localhost:4319`). Guest scripts have zero DOM, `localStorage`, `IndexedDB`, cookie, or `BroadcastChannel` access to `AgentShell` or sibling lenses.
2. **Route Lockout on `*.views.localhost`:** Any request arriving with `Host: *.views.localhost:4319` for `/ws`, `/api/state`, `/api/health`, or any path other than `GET /frame` (and `HEAD /frame`) MUST immediately return `403 Forbidden` with `Content-Type: text/plain`.
3. **Mandatory Response Headers on `GET /frame`:**
   ```http
   HTTP/1.1 200 OK
   Content-Type: text/html;profile=mcp-app; charset=utf-8
   Content-Security-Policy: <computed-strict-csp>
   Cache-Control: no-store, max-age=0
   X-Content-Type-Options: nosniff
   Referrer-Policy: no-referrer
   Cross-Origin-Opener-Policy: same-origin
   Permissions-Policy: camera=(), microphone=(), geolocation=(), usb=(), bluetooth=(), serial=(), hid=(), payment=()
   ```
4. **Strict Baseline Content-Security-Policy:**
   By default—when `_meta.ui.csp` is absent or empty—`minosd` emits the exact baseline CSP:
   ```text
   default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; frame-ancestors http://127.0.0.1:4319 http://localhost:4319;
   ```
   *(Zero network egress: `connect-src`, `frame-src`, `media-src`, `form-action`, and external `script-src`/`img-src` fall back to `default-src 'none'`.)*
5. **Validated `_meta.ui.csp` Widening Rules:**
   Per SEP-1865, an MCP App resource MAY declare `_meta.ui.csp` with optional origin allowlists:
   - `connectDomains: Vec<String>` -> widens `connect-src`
   - `resourceDomains: Vec<String>` -> widens `img-src`, `style-src`, `script-src`, `font-src`, `media-src`
   - `frameDomains: Vec<String>` -> widens `frame-src`

   Before interpolating any entry from `_meta.ui.csp` into the `Content-Security-Policy` header, `minosd`'s `CspValidator` enforces **all** of the following checks (rejecting invalid entries and logging a trace warning, or rejecting the view outright on malformed syntax):
   - **No Header/Directive Injection:** Reject any string containing ASCII whitespace, `;`, `,`, `'`, `"`, `\r`, `\n`, or non-printable ASCII.
   - **No Wildcard Schemes or Bare Wildcards:** Reject `*`, `http://*`, `https://*`, `ws://*`, `wss://*`, `data:`, `blob:`, `javascript:`, `file:`, `'unsafe-eval'`, `'wasm-unsafe-eval'`, and `'unsafe-hashes'`.
   - **HTTPS / WSS Only (No Localhost Exfiltration):** Only explicit origin strings matching `^https://([a-z0-9-]+\.)+[a-z0-9-]+(:[1-9][0-9]{0,4})?$` (or `wss://` in `connectDomains`) are permitted. Specifically, **`localhost`, `*.localhost`, `127.0.0.0/8`, `[::1]`, `169.254.0.0/16`, and RFC 1918 private IPs (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) are FORBIDDEN** in `_meta.ui.csp` so a third-party MCP App cannot probe local daemons (`127.0.0.1:4319`, SSH, local databases, or LAN routers) via `fetch()` or `<img>` beacons.
6. **Embedded `window.McpExtApps` Shim Injection:**
   `minosd` injects a frozen, self-contained `<script>` block at the top of `<head>` (executing before any guest script, locking `Object.freeze(window.McpExtApps)`) that implements the SEP-1865 `@modelcontextprotocol/ext-apps` guest transport over `window.parent.postMessage` (detailed in [Section 5.3](#53-exact-sep-1865-modelcontextprotocolext-apps-wire-flow)).

---

## 3. Canonical Data Model & Rust Type Schemas

All types below live in `crates/minosd` (importing execution types from `crates/minos-harness` and lease references from `crates/uxp-mcp-bridge`) and serialize over JSON-RPC 2.0 using `serde` (`#[serde(rename_all = "snake_case")]` for enums unless noted).

### 3.1 Top-Level Snapshot (`DaemonStateSnapshot`)

```rust
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type RoomId = String;     // e.g. "room_work", "room_studio"
pub type BubbleId = String;   // e.g. "bub_01jfd8k2m4..."
pub type TaskId = String;     // e.g. "tsk_01jfd8p9x0..."
pub type LensId = String;     // e.g. "lns_01jfd8q3z2..."
pub type ApprovalId = String; // e.g. "apr_01jfd8r7v9..."
pub type PtyId = String;      // e.g. "pty_01jfd8s1c5..."

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStateSnapshot {
    pub protocol_version: String, // "minosd/v1"
    pub revision: u64,            // Monotonic global state sequence number
    pub timestamp_ms: u64,
    pub active_room_id: RoomId,
    pub focused_bubble_id: Option<BubbleId>,
    pub rooms: Vec<Room>,
    /// Active bubbles across rooms + Sediment archive entries.
    pub bubbles: Vec<Bubble>,
    /// Bubbles popped within the last 8,000 ms eligible for exact 1-click Undo.
    pub pop_undo_buffer: Vec<PopSnapshotSummary>,
    pub tasks: Vec<TaskItem>,
    pub lenses: Vec<LensInstance>,
    /// Pending OS-Trusted Approval Gates (`confirm_token` populated ONLY for `PeerRole::TrustedUi`).
    pub approvals: Vec<ApprovalGate>,
    pub ptys: Vec<PtySessionSummary>,
    pub focus_governor: FocusGovernorState,
    pub active_leases: Vec<LeaseSummary>,
    pub ui_profile: UiProfile,
}
```

### 3.2 Rooms (`Room`)

Rooms partition work into calm, named contexts (e.g., `"Daily"`, `"System Build"`, `"Design Studio"`). Each Room maintains its own active Bubble slots, default working directory / UXP RID scope, and optional perspective override.

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    pub room_id: RoomId,
    pub title: String,
    pub icon: String,
    pub working_dir: String,
    pub default_rid_scope: Vec<String>, // e.g. ["ux://me/home/Devel/system"]
    pub active_lens_id: Option<LensId>,
    pub perspective_name: Option<String>,
    pub created_at_ms: u64,
}
```

### 3.3 Bubbles: Active Slots, Sediment Archive & 8-Second Hold-to-Pop Undo

A **Bubble** is a stateful, multi-turn unit of human+agent work bound to a Room, a selected `HarnessKind`, optional UXP `CapabilityLease` IDs, open Lenses, and optional persistent PTYs.

#### Active Cap & Sediment Overflow Invariant
- Within the active Room, the number of `BubbleResidency::Active` bubbles NEVER exceeds `ui_profile.layout.max_active_bubbles` (`3..=12`, default `6`).
- Whenever creating, restoring, or unarchiving a Bubble would exceed `max_active_bubbles`, `minosd` selects the lowest-priority active Bubble (excluding the currently focused Bubble and any Bubble in `BubbleStatus::AwaitingApproval`, breaking ties by oldest `last_active_at_ms`) and automatically transitions it to **`BubbleResidency::Sediment`** (`SedimentReason::CapacityOverflow`), emitting a `bubble.archived` event.
- Lowering `max_active_bubbles` via `minosd.ui.adapt` immediately sweeps excess active Bubbles into Sediment using the same deterministic rule.

#### 8-Second Hold-to-Pop Snapshot & Exact Undo Invariant
Destructive dismissal in `AgentShell` and `minos-launcher` uses **Hold-to-Pop** (continuous hold gesture or `minosd.bubble.pop`):

1. When `minosd.bubble.pop` is called on `bubble_id`, `minosd` **does not immediately destroy** the Bubble's state. Instead, it removes the Bubble from `bubbles`, pauses any running harness turn (`SIGSTOP` / cooperative cancel token hold), freezes attached PTY sessions and open Lenses in place, and pushes a complete **`PopSnapshot`** into `pop_undo_buffer` with `expires_at_ms = popped_at_ms + 8_000`.
2. During the `8_000 ms` window, `minosd.bubble.restore` with `bubble_id` (or `pop_token`) **atomically restores the exact `Bubble`**, its original `slot_index` (evicting the oldest active Bubble to Sediment if the slot filled in the meantime), full `messages` transcript, open `LensInstance`s (preserving `view_uuid` if still within window), and attached `PtyId`s with zero byte loss.
3. Once `now_ms >= expires_at_ms`, `minosd`'s background reaper finalizes the pop: terminates any bubble-owned ephemeral harness subprocess, revokes bubble-bound ephemeral `CapabilityLease`s in `uxp-mcp-bridge`, closes bubble-owned Lenses, writes a `BubblePoppedFinalized` event to `trace.jsonl`, and emits `bubble.pop_expired`.

```mermaid
stateDiagram-v2
    [*] --> Active: minosd.bubble.create
    Active --> Active: focus / send / harness.switch
    Active --> AwaitingApproval: Tool hits ConsentTier::RequireConfirm
    AwaitingApproval --> Active: minosd.approval.resolve (allow / deny)
    Active --> Sediment: minosd.bubble.archive OR max_active_bubbles overflow
    Sediment --> Active: minosd.bubble.focus / restore from Sediment
    Active --> PopPendingUndo: minosd.bubble.pop (8,000 ms snapshot)
    Sediment --> PopPendingUndo: minosd.bubble.pop (8,000 ms snapshot)
    PopPendingUndo --> Active: minosd.bubble.restore (< 8,000 ms, exact slot + PTY + lenses)
    PopPendingUndo --> Finalized: 8,000 ms TTL expires (reap process & revoke leases)
    Finalized --> [*]
```

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BubbleStatus {
    Idle,
    Running,
    AwaitingApproval,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tier", rename_all = "snake_case")]
pub enum BubbleResidency {
    Active {
        slot_index: u8, // 0 .. max_active_bubbles
        pinned: bool,
    },
    Sediment {
        archived_at_ms: u64,
        reason: SedimentReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SedimentReason {
    UserArchived,
    AgentArchived,
    CapacityOverflow,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BubbleMessage {
    pub message_id: String,
    pub role: MessageRole, // user | assistant | system | tool | genui
    pub content: String,
    pub timestamp_ms: u64,
    pub model_tier: Option<ModelTier>,
    pub attached_lens_id: Option<LensId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
    System,
    Tool,
    Genui,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bubble {
    pub bubble_id: BubbleId,
    pub room_id: RoomId,
    pub title: String,
    pub status: BubbleStatus,
    pub residency: BubbleResidency,
    pub harness: HarnessKind,
    pub model_tier: ModelTier,
    pub lease_ids: Vec<String>,
    pub pty_ids: Vec<PtyId>,
    pub lens_ids: Vec<LensId>,
    /// Live context updated by SEP-1865 `ui/update-model-context`.
    pub ui_model_context: Option<serde_json::Value>,
    pub messages: Vec<BubbleMessage>,
    pub created_at_ms: u64,
    pub last_active_at_ms: u64,
}

/// Public summary exposed in `DaemonStateSnapshot.pop_undo_buffer`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PopSnapshotSummary {
    pub bubble_id: BubbleId,
    pub room_id: RoomId,
    pub title: String,
    pub previous_slot_index: Option<u8>,
    pub popped_at_ms: u64,
    pub expires_at_ms: u64, // always popped_at_ms + 8_000
}

/// Internal full snapshot retained in memory by `minosd` for 8,000 ms.
pub struct PopSnapshot {
    pub summary: PopSnapshotSummary,
    pub bubble: Bubble,
    pub frozen_lenses: Vec<LensInstance>,
    pub frozen_pty_ids: Vec<PtyId>,
}
```

### 3.4 Tasks (`TaskItem`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Todo,
    InProgress,
    Blocked,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    Low,
    Normal,
    High,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskItem {
    pub task_id: TaskId,
    pub room_id: RoomId,
    pub bubble_id: Option<BubbleId>,
    pub title: String,
    pub notes: Option<String>,
    pub status: TaskStatus,
    pub priority: TaskPriority,
    pub due_at_ms: Option<u64>,
    pub updated_at_ms: u64,
}
```

### 3.5 Lenses: Fast-Path Catalog vs SEP-1865 MCP App (`ui://`)

MinOS supports a **two-tier Generative UI architecture**:
1. **Fast-Path Built-in Catalog Lenses (`LensSpec::Catalog`):** High-frequency views (`todo`, `emails`, `chart`, `pdf`, `diff`, `trace`, `terminal`) rendered natively inside `AgentShell` / `minos-launcher` with zero iframe boot latency, full GPU shader/glass integration, and instant `UiProfile` typography/contrast inheritance.
2. **SEP-1865 MCP App Lenses (`LensSpec::McpApp`):** Arbitrary third-party MCP App `ui://` resources and bespoke agent-synthesized interactive tools isolated inside `<view_uuid>.views.localhost:4319/frame`.

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogLensKind {
    Todo,
    Emails,
    Chart,
    Pdf,
    Diff,
    Trace,
    Terminal,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiCspMeta {
    #[serde(default)]
    pub connect_domains: Vec<String>,
    #[serde(default)]
    pub resource_domains: Vec<String>,
    #[serde(default)]
    pub frame_domains: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LensSpec {
    Catalog {
        catalog_kind: CatalogLensKind,
        props: serde_json::Value,
    },
    McpApp {
        /// Ephemeral UUIDv4 determining `http://<view_uuid>.views.localhost:4319/frame`.
        view_uuid: String,
        /// Canonical MCP App URI, e.g. `ui://minos-genui/architecture-explorer` or `ui://photocraft/histogram`.
        resource_uri: String,
        /// Originating MCP server identifier for `tools/call` routing.
        mcp_server: String,
        /// Optional tool invocation bound to this view for `ui/notifications/tool-input` & `tool-result`.
        bound_tool_name: Option<String>,
        tool_input: Option<serde_json::Value>,
        tool_result: Option<serde_json::Value>,
        csp: UiCspMeta,
        prefers_border: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensInstance {
    pub lens_id: LensId,
    pub room_id: RoomId,
    pub bubble_id: Option<BubbleId>,
    pub title: String,
    pub spec: LensSpec,
    pub opened_at_ms: u64,
}
```

### 3.6 OS-Trusted Approval Gates (`ApprovalGate`)

Whenever a harness tool invocation or SEP-1865 `tools/call` triggers `uxp_mcp_bridge::policy::ConsentTier::RequireConfirm` or `ScopeDecision::RequireConsent` (e.g., outbound telephony/email, destructive command execution, or RID scope expansion outside the Bubble's current `CapabilityLease`), execution suspends on an **`ApprovalGate`** owned by `minosd`.

> [!CAUTION]
> **Non-Bypassable `confirm_token` Isolation Invariant:**
> Every `ApprovalGate` carries a 256-bit cryptographically random `confirm_token` (32 bytes from OS CSPRNG, hex-encoded, verified via constant-time byte comparison).
> 1. `confirm_token` is serialized (`Some(token)`) **ONLY** over connections authenticated as `PeerRole::TrustedUi` (`minos-launcher`, `cosmic-applet-uxp`, `minosctl` run interactively by the user, and `AgentShell` host chrome on `127.0.0.1:4319`).
> 2. `confirm_token` is **ALWAYS `None` (`#[serde(skip_serializing_if = "Option::is_none")]`)** for `PeerRole::AgentMcp` connections (`minos-shell`, `minos-genui`, harness subprocesses), is **NEVER** written to `trace.jsonl` or `mcp_config.json`, and is **NEVER** forwarded into `<view_uuid>.views.localhost:4319` iframes.
> 3. `minosd.approval.resolve` rejects any call from `PeerRole::AgentMcp` with `-32004` (`ERR_PRIVILEGED_UI_ONLY`) **and** rejects any call with a missing, expired, or mismatched `confirm_token` with `-32005` (`ERR_APPROVAL_TOKEN_INVALID`). This holds for a harness or MCP server that uses the credentials it is given. It is not a boundary against same-UID code that goes and reads the UI secret; see `agentshell-architecture.md`.

```rust
use uxp_mcp_bridge::policy::{ConsentTier, ToolDomain};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    AllowOnce,
    AllowForLease,
    Deny,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalGate {
    pub approval_id: ApprovalId,
    pub bubble_id: BubbleId,
    pub room_id: RoomId,
    pub tool_name: String,
    pub domain: ToolDomain,
    pub consent_tier: ConsentTier,
    pub target_peer: String,
    pub requested_rids: Vec<String>,
    pub arguments_preview: serde_json::Value,
    pub reason: String,
    pub status: ApprovalStatus,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    /// Out-of-band cryptographic secret populated EXCLUSIVELY for `PeerRole::TrustedUi`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm_token: Option<String>,
}
```

### 3.7 Persistent PTYs (`PtySessionSummary`) & `minos-harness` Types

```rust
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PtySize {
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub pixel_width: u16,
    #[serde(default)]
    pub pixel_height: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PtySessionSummary {
    pub pty_id: PtyId,
    pub room_id: RoomId,
    pub bubble_id: Option<BubbleId>,
    pub title: String,
    pub command: Vec<String>,
    pub cwd: String,
    pub pid: Option<u32>,
    pub alive: bool,
    pub exit_code: Option<i32>,
    pub size: PtySize,
    /// Monotonic byte offset of the PTY output stream for lossless gap-free attach after `pty.history`.
    pub write_seq_bytes: u64,
    pub scrollback_capacity_bytes: usize, // Default: 524_288 (512 KiB)
    pub created_at_ms: u64,
}

/// Multi-harness execution kinds provided by `crates/minos-harness`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessKind {
    ClaudeCode,
    Codex,
    Gemini,
    Dsh,
    Opencode,
    Mock,
}

/// `FocusGovernor` maps user/system `focus_pct` (0..=100) to a concrete `ModelTier`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    Eco,          // focus_pct: 0..=24   (fast local / lightweight flash model)
    Balanced,     // focus_pct: 25..=64  (default daily coding & assistant tier)
    DeepFocus,    // focus_pct: 65..=89  (extended thinking / multi-file architecture)
    MaxReasoning, // focus_pct: 90..=100 (maximum reasoning budget + verification pass)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FocusGovernorState {
    pub focus_pct: u8, // 0..=100
    pub active_tier: ModelTier,
    pub default_harness: HarnessKind,
}

/// Append-only audit & observability record stored in `$XDG_STATE_HOME/minos/trace.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceEvent {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub room_id: Option<RoomId>,
    pub bubble_id: Option<BubbleId>,
    pub harness: Option<HarnessKind>,
    pub model_tier: Option<ModelTier>,
    pub kind: String, // e.g. "bubble.turn.start", "mcp.tool.call", "approval.resolved", "ui.adapted"
    pub actor: String, // "user" | "system" | "agent:<bubble_id>"
    /// Redacted structured payload (`confirm_token` and raw bearer tokens are NEVER logged).
    pub payload: serde_json::Value,
}
```

---

## 4. JSON-RPC 2.0 Method Catalog

Every RPC request over `$XDG_RUNTIME_DIR/minos-mcp/minosd.sock` or `ws://127.0.0.1:4319/ws` uses standard JSON-RPC 2.0 envelopes:

```json
{ "jsonrpc": "2.0", "id": 42, "method": "minosd.<domain>.<action>", "params": { ... } }
```

### 4.1 Canonical Error Codes

| Code | Symbolic Constant | Meaning |
| :--- | :--- | :--- |
| `-32700` | `PARSE_ERROR` | Malformed UTF-8 or invalid JSON payload. |
| `-32600` | `INVALID_REQUEST` | Missing `"jsonrpc": "2.0"`, frame > 4 MiB, or unauthenticated WebSocket frame. |
| `-32601` | `METHOD_NOT_FOUND` | Unknown `minosd.*` method name. |
| `-32602` | `INVALID_PARAMS` | Schema mismatch or missing required parameter field. |
| `-32001` | `ERR_NOT_FOUND` | Referenced `room_id`, `bubble_id`, `task_id`, `lens_id`, `pty_id`, or `approval_id` does not exist. |
| `-32002` | `ERR_POP_EXPIRED` | `minosd.bubble.restore` called after the 8,000 ms `PopSnapshot` Undo TTL expired. |
| `-32003` | `ERR_CROSS_BUBBLE_FORBIDDEN` | `PeerRole::AgentMcp { bubble_id }` attempted to mutate or inspect another Bubble outside its scope. |
| `-32004` | `ERR_PRIVILEGED_UI_ONLY` | Non-`TrustedUi` client attempted a restricted operation (`minosd.approval.resolve`, `minosd.harness.switch` global override, or raw `confirm_token` read). |
| `-32007` | `ERR_UNAUTHENTICATED` | No credential, or an invalid one. |
| `-32005` | `ERR_APPROVAL_TOKEN_INVALID` | Missing, expired, or mismatched out-of-band `confirm_token` on `minosd.approval.resolve`. |
| `-32006` | `ERR_LEASE_DENIED` | `uxp-mcp-bridge` rejected the operation (master AI switch disabled or lease revoked/expired). |
| `-32010` | `ERR_GUARDRAIL_CONTRAST` | `minosd.ui.adapt` patch violated WCAG AA relative luminance contrast ratios (`4.5:1` / `3.0:1`). |
| `-32011` | `ERR_PROTECTED_CHROME` | `minosd.ui.adapt` attempted to hide protected trust chrome or rebind a reserved OS shortcut (`Super`, `Escape`, `Ctrl+Backquote`, `Ctrl+Shift+Backquote`, `Ctrl+Alt+R`). |
| `-32012` | `ERR_SANITIZATION_FAILED` | `minosd.ui.adapt` or `minosd.lens.open` failed hex color, CSS-injection, or `_meta.ui.csp` origin validation. |
| `-32013` | `ERR_ROLLBACK_EMPTY` | `minosd.ui.rollback` called when no matching prior snapshot exists in the `UiProfile` audit ring buffer. |

---

### 4.2 State & Room Methods

#### `minosd.state.get`
Returns the canonical `DaemonStateSnapshot` (optionally filtered to a single `room_id`). Redacts `confirm_token` automatically if caller is `PeerRole::AgentMcp`.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "minosd.state.get",
  "params": { "room_id": null, "include_messages": true }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 1,
  "result": {
    "protocol_version": "minosd/v1",
    "revision": 108,
    "timestamp_ms": 1797712343000,
    "active_room_id": "room_system",
    "focused_bubble_id": "bub_01jfd8k2m4",
    "rooms": [
      {
        "room_id": "room_system",
        "title": "MinOS Core",
        "icon": "cpu",
        "working_dir": "/home/carlo/Devel/system/minos",
        "default_rid_scope": ["ux://me/home/Devel/system/minos"],
        "active_lens_id": "lns_01jfd8q3z2",
        "perspective_name": "deep-build",
        "created_at_ms": 1797700000000
      }
    ],
    "bubbles": [],
    "pop_undo_buffer": [],
    "tasks": [],
    "lenses": [],
    "approvals": [],
    "ptys": [],
    "focus_governor": {
      "focus_pct": 80,
      "active_tier": "deep_focus",
      "default_harness": "claude-code"
    },
    "active_leases": [],
    "ui_profile": { "...": "see Section 6.1" }
  }
}
```

#### `minosd.room.switch`
Switches the active Room (creating it on demand if `create_if_missing: true`) and broadcasts `room.switched`.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 2,
  "method": "minosd.room.switch",
  "params": {
    "room_id": "room_design",
    "create_if_missing": true,
    "title": "Design Studio",
    "working_dir": "/home/carlo/Studio"
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 2,
  "result": {
    "revision": 109,
    "active_room_id": "room_design",
    "focused_bubble_id": null
  }
}
```

---

### 4.3 Bubble Lifecycle Methods (`create | focus | pop | restore | archive | send`)

#### `minosd.bubble.create`
Creates a new active Bubble in `room_id` (defaulting to `active_room_id`), synthesizes its isolated `mcp_config.json` via `minos-harness`, enforces the `max_active_bubbles` cap (sweeping the oldest non-focused, non-awaiting-approval Bubble to Sediment if full), and optionally dispatches an `initial_prompt`.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 3,
  "method": "minosd.bubble.create",
  "params": {
    "room_id": "room_system",
    "title": "Audit uxp-mcp-bridge leases",
    "harness": "claude-code",
    "lease_ids": ["lease_99a1bc"],
    "focus": true,
    "initial_prompt": "Inspect PolicyEngine expiry checks and summarize edge cases."
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 3,
  "result": {
    "revision": 110,
    "bubble_id": "bub_01jfd8k2m4",
    "slot_index": 0,
    "status": "running",
    "evicted_to_sediment": null
  }
}
```

#### `minosd.bubble.focus`
Focuses a Bubble. If the Bubble currently resides in `Sediment`, `minosd` promotes it back to `Active` (evicting the oldest unpinned active Bubble to Sediment if at `max_active_bubbles`).

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 4,
  "method": "minosd.bubble.focus",
  "params": { "bubble_id": "bub_01jfd8k2m4" }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 4,
  "result": {
    "revision": 111,
    "focused_bubble_id": "bub_01jfd8k2m4",
    "residency": { "tier": "active", "slot_index": 2, "pinned": false },
    "evicted_to_sediment": "bub_01jfd700aa"
  }
}
```

#### `minosd.bubble.pop`
Triggers **Hold-to-Pop**: detaches the Bubble into `pop_undo_buffer` for exactly `8_000 ms` without destroying its transcript, Lenses, or PTY scrollback.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 5,
  "method": "minosd.bubble.pop",
  "params": { "bubble_id": "bub_01jfd8k2m4" }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 5,
  "result": {
    "revision": 112,
    "bubble_id": "bub_01jfd8k2m4",
    "popped_at_ms": 1797712350000,
    "expires_at_ms": 1797712358000,
    "undo_window_ms": 8000
  }
}
```

#### `minosd.bubble.restore`
Executes exact Undo for a Bubble inside the `8_000 ms` `pop_undo_buffer` window (or promotes an archived Bubble from Sediment when `from_sediment: true`). Returns `-32002` (`ERR_POP_EXPIRED`) if the 8-second window has elapsed.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 6,
  "method": "minosd.bubble.restore",
  "params": { "bubble_id": "bub_01jfd8k2m4" }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 6,
  "result": {
    "revision": 113,
    "bubble_id": "bub_01jfd8k2m4",
    "restored_slot_index": 0,
    "restored_lens_ids": ["lns_01jfd8q3z2"],
    "restored_pty_ids": ["pty_01jfd8s1c5"]
  }
}
```

#### `minosd.bubble.archive`
Moves an active Bubble into the Room's **Sediment** archive tray (`BubbleResidency::Sediment`), freeing its active slot while preserving its entire conversation history and artifact links.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 7,
  "method": "minosd.bubble.archive",
  "params": { "bubble_id": "bub_01jfd8k2m4" }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 7,
  "result": {
    "revision": 114,
    "bubble_id": "bub_01jfd8k2m4",
    "residency": {
      "tier": "sediment",
      "archived_at_ms": 1797712360000,
      "reason": "user_archived"
    }
  }
}
```

#### `minosd.bubble.send`
Appends a user (or SEP-1865 `ui/message`) prompt to a Bubble, attaches any current `ui_model_context`, resolves the current `FocusGovernor` `ModelTier`, and streams incremental `bubble.output_delta` and `trace.appended` events.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 8,
  "method": "minosd.bubble.send",
  "params": {
    "bubble_id": "bub_01jfd8k2m4",
    "text": "Now generate an interactive flamegraph lens for the benchmark trace.",
    "source": "voice",
    "lease_ids": ["lease_99a1bc"]
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 8,
  "result": {
    "revision": 115,
    "bubble_id": "bub_01jfd8k2m4",
    "message_id": "msg_01jfd8v2b1",
    "status": "running",
    "harness": "claude-code",
    "model_tier": "deep_focus"
  }
}
```

---

### 4.4 Task Methods (`toggle | upsert`)

#### `minosd.task.toggle`
Toggles a `TaskItem` between `done` and `todo` (or advances to an explicit `status` if supplied).

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 9,
  "method": "minosd.task.toggle",
  "params": { "task_id": "tsk_01jfd8p9x0" }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 9,
  "result": {
    "revision": 116,
    "task": {
      "task_id": "tsk_01jfd8p9x0",
      "room_id": "room_system",
      "bubble_id": "bub_01jfd8k2m4",
      "title": "Verify WCAG AA contrast validator",
      "notes": null,
      "status": "done",
      "priority": "high",
      "due_at_ms": null,
      "updated_at_ms": 1797712370000
    }
  }
}
```

#### `minosd.task.upsert`
Creates a new `TaskItem` (when `task_id` is omitted) or updates an existing `TaskItem` in place.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 10,
  "method": "minosd.task.upsert",
  "params": {
    "task_id": null,
    "room_id": "room_system",
    "bubble_id": "bub_01jfd8k2m4",
    "title": "Wire cosmic-config watcher loop prevention",
    "notes": "Compare BLAKE3 digest before writing is_dark",
    "status": "in_progress",
    "priority": "high",
    "due_at_ms": null
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 10,
  "result": {
    "revision": 117,
    "task_id": "tsk_01jfd8w8n4"
  }
}
```

---

### 4.5 Lens Methods (`open | close`)

#### `minosd.lens.open`
Opens either a Fast-path Catalog lens (`kind: "catalog"`) or an origin-isolated SEP-1865 MCP App lens (`kind: "mcp_app"`). For `mcp_app`, `minosd` validates `_meta.ui.csp` via `CspValidator`, assigns a fresh UUIDv4 `view_uuid`, registers the HTML bundle for `http://<view_uuid>.views.localhost:4319/frame`, and emits `lens.opened`.

```json
// Request (SEP-1865 MCP App example)
{
  "jsonrpc": "2.0",
  "id": 11,
  "method": "minosd.lens.open",
  "params": {
    "room_id": "room_system",
    "bubble_id": "bub_01jfd8k2m4",
    "title": "Lease Topology Inspector",
    "activate": true,
    "target": {
      "kind": "mcp_app",
      "resource_uri": "ui://minos-genui/lease-inspector",
      "mcp_server": "minos-genui",
      "html": "<!doctype html><html><body><div id='app'></div><script>window.McpExtApps.initialize({name:'lease-inspector',version:'1.0.0'});</script></body></html>",
      "bound_tool_name": "minos.genui.render_app",
      "tool_input": { "filter_peer": "local" },
      "tool_result": { "active_count": 1 },
      "csp": {
        "connectDomains": [],
        "resourceDomains": [],
        "frameDomains": []
      },
      "prefers_border": true
    }
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 11,
  "result": {
    "revision": 118,
    "lens_id": "lns_01jfd8q3z2",
    "view_uuid": "9f8c2b4a-61e0-4d91-8a3c-52e170c9b114",
    "frame_url": "http://9f8c2b4a-61e0-4d91-8a3c-52e170c9b114.views.localhost:4319/frame"
  }
}
```
*(Note: In `params`, the field key is `"target"` — either `{"kind":"catalog","catalog_kind":"todo","props":{}}` or `{"kind":"mcp_app", ...}`.)*

#### `minosd.lens.close`
Closes `lens_id`, immediately deregisters its `view_uuid` so subsequent requests to `<view_uuid>.views.localhost:4319/frame` return `404 Not Found`, and emits `lens.closed`.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 12,
  "method": "minosd.lens.close",
  "params": { "lens_id": "lns_01jfd8q3z2" }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 12,
  "result": { "revision": 119, "closed": true }
}
```

---

### 4.6 OS-Trusted Approval Resolution (`minosd.approval.resolve`)

**Caller Constraint:** `PeerRole::TrustedUi` **ONLY** (`minos-launcher`, `cosmic-applet-uxp`, `minosctl`, or authenticated `AgentShell` host chrome). Requires the exact out-of-band `confirm_token` minted on the `ApprovalGate`.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 13,
  "method": "minosd.approval.resolve",
  "params": {
    "approval_id": "apr_01jfd8r7v9",
    "decision": "allow_once",
    "confirm_token": "8d4f1e29c3b7a056e19483c2b10a7f6d9e5c4b3a210987654321fedcba098765"
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 13,
  "result": {
    "revision": 120,
    "approval_id": "apr_01jfd8r7v9",
    "status": "approved",
    "bubble_status": "running"
  }
}
```

---

### 4.7 Harness & FocusGovernor Control (`minosd.harness.switch`)

Switches the active `HarnessKind` for a specific `bubble_id` (or updates the global `default_harness` when `bubble_id` is `null`) and/or adjusts `focus_pct` (`0..=100`), recalculating `ModelTier` via `FocusGovernor` and regenerating `mcp_config.json`.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 14,
  "method": "minosd.harness.switch",
  "params": {
    "bubble_id": "bub_01jfd8k2m4",
    "harness": "codex",
    "focus_pct": 95
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 14,
  "result": {
    "revision": 121,
    "bubble_id": "bub_01jfd8k2m4",
    "harness": "codex",
    "focus_governor": {
      "focus_pct": 95,
      "active_tier": "max_reasoning",
      "default_harness": "claude-code"
    }
  }
}
```

---

### 4.8 Persistent PTY Methods (`open | input | resize | history`) & Live WS Frames

#### `minosd.pty.open`
Spawns a persistent login/command PTY owned by `minosd` (`openpty` / `portable-pty`) with a 512 KiB circular scrollback buffer. Survives client WebSocket and UDS disconnects so a terminal started in `AgentShell` can be attached inside `cosmic-term` (`minosctl pty attach <pty_id>`) and vice versa.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 15,
  "method": "minosd.pty.open",
  "params": {
    "room_id": "room_system",
    "bubble_id": "bub_01jfd8k2m4",
    "title": "cargo test watch",
    "command": ["zsh", "-il"],
    "cwd": "/home/carlo/Devel/system/minos",
    "cols": 120,
    "rows": 36
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 15,
  "result": {
    "revision": 122,
    "pty_id": "pty_01jfd8s1c5",
    "pid": 41892,
    "write_seq_bytes": 0
  }
}
```

#### `minosd.pty.input`
Writes raw bytes (`data_b64` Base64-encoded for arbitrary binary/control sequences, or `data_utf8` convenience string) to the PTY master FD. *(Note: When called by `PeerRole::AgentMcp`, writing to a PTY not spawned by that agent Bubble or executing outside its lease scope triggers an `ApprovalGate`.)*

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 16,
  "method": "minosd.pty.input",
  "params": {
    "pty_id": "pty_01jfd8s1c5",
    "data_b64": "Y2FyZ28gdGVzdCAtcCBtaW5vc2QK"
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 16,
  "result": { "written_bytes": 23 }
}
```

#### `minosd.pty.resize`
Sends `TIOCSWINSZ` (`SIGWINCH`) to the PTY master FD and broadcasts `pty.resized` to all attached clients.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 17,
  "method": "minosd.pty.resize",
  "params": {
    "pty_id": "pty_01jfd8s1c5",
    "cols": 140,
    "rows": 42,
    "pixel_width": 1260,
    "pixel_height": 756
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 17,
  "result": { "ok": true }
}
```

#### `minosd.pty.history`
Returns buffered scrollback bytes (`data_b64`) from the circular ring buffer starting at `since_seq_bytes` (or the full retained tail when `since_seq_bytes` is `null`), along with `start_seq_bytes` and `end_seq_bytes` so reconnecting `xterm.js` / `cosmic-term` clients splice into live `pty.output` frames without duplicating or dropping bytes.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 18,
  "method": "minosd.pty.history",
  "params": {
    "pty_id": "pty_01jfd8s1c5",
    "since_seq_bytes": 0,
    "max_bytes": 262144
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 18,
  "result": {
    "pty_id": "pty_01jfd8s1c5",
    "truncated": false,
    "start_seq_bytes": 0,
    "end_seq_bytes": 184,
    "data_b64": "dGVzdCBydW5uZXIgb2suLi4K",
    "alive": true,
    "exit_code": null
  }
}
```

#### Low-Latency WebSocket PTY Frame Envelopes (`GET /ws`)
In addition to JSON-RPC 2.0 `minosd.pty.input` / `minosd.pty.resize` calls, `GET /ws` supports lightweight non-RPC streaming frames (distinguished by `"type": "pty.*"` without `"jsonrpc"`) for zero-overhead keystroke and output streaming:

```json
// Client -> minosd (/ws)
{ "type": "pty.input",  "pty_id": "pty_01jfd8s1c5", "data_b64": "bHMgLWxhCg==" }
{ "type": "pty.resize", "pty_id": "pty_01jfd8s1c5", "cols": 140, "rows": 42 }

// minosd -> Subscribed Clients (/ws and minosd.subscribe UDS notification wrap)
{
  "type": "pty.output",
  "pty_id": "pty_01jfd8s1c5",
  "seq_bytes": 184,
  "data_b64": "dG90YWwgMTYK"
}
```

---

### 4.9 Trace Query (`minosd.trace.list`)

Reads structured events from `minos-harness`'s append-only `trace.jsonl` store with cursor pagination and optional filtering by `room_id`, `bubble_id`, or `kind_prefix`.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 19,
  "method": "minosd.trace.list",
  "params": {
    "bubble_id": "bub_01jfd8k2m4",
    "since_seq": 500,
    "limit": 50,
    "kind_prefix": "mcp."
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 19,
  "result": {
    "events": [
      {
        "seq": 501,
        "timestamp_ms": 1797712375120,
        "room_id": "room_system",
        "bubble_id": "bub_01jfd8k2m4",
        "harness": "codex",
        "model_tier": "max_reasoning",
        "kind": "mcp.tool.call",
        "actor": "agent:bub_01jfd8k2m4",
        "payload": {
          "server": "minos-genui",
          "tool": "minos.genui.render_app",
          "duration_ms": 18,
          "outcome": "ok"
        }
      }
    ],
    "next_seq": 502
  }
}
```

---

### 4.10 Guarded UI Personalization Methods (`get | adapt | rollback | reset`)

#### `minosd.ui.get`
Returns the active `UiProfile`, the COSMIC synchronization status, and the bounded `history` ring buffer metadata (see [Section 6](#6-guarded-ui-adaptation--personalization-contract) for complete schemas and validation rules).

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 20,
  "method": "minosd.ui.get",
  "params": { "include_history": true }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 20,
  "result": {
    "ui_revision": 7,
    "profile": { "...": "full UiProfile (Section 6.1)" },
    "cosmic_sync": { "enabled": true, "last_synced_is_dark": true },
    "history": [
      {
        "ui_revision": 7,
        "timestamp_ms": 1797712200000,
        "actor": "agent:bub_01jfd8k2m4",
        "reason": "Switched to focus-zen layout and calm-paper shader for deep code review"
      }
    ]
  }
}
```

#### `minosd.ui.adapt`
Applies a sparse partial patch (`patch`) to `UiProfile`, validates the merged candidate profile through `GuardrailValidator` (WCAG AA contrast, Protected Chrome, reserved keybindings, CSS/hex sanitization, numeric bounds), records `actor` (`"user"` for `TrustedUi`, automatically forced to `"agent:<bubble_id>"` for `PeerRole::AgentMcp` regardless of what the caller passes!), appends the previous snapshot to `history`, persists atomically to `$XDG_CONFIG_HOME/minos/ui-profile.json`, synchronizes COSMIC `cosmic-config`, and broadcasts `ui.profile_changed`.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 21,
  "method": "minosd.ui.adapt",
  "params": {
    "reason": "Switch to calm high-contrast reading mode with zen layout",
    "patch": {
      "styles": {
        "theme_mode": "dark",
        "shader_preset": "calm-paper",
        "glass_blur_px": 18,
        "surface_opacity": 0.88,
        "palette": {
          "bg_void": "#0F131A",
          "surface_glass": "#18202C",
          "text_primary": "#F2F5F9",
          "text_secondary": "#A5B2C6",
          "accent_primary": "#63B3ED"
        }
      },
      "layout": {
        "topology": "focus-zen",
        "max_active_bubbles": 4
      }
    }
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 21,
  "result": {
    "revision": 123,
    "ui_revision": 8,
    "actor": "user",
    "computed_contrast": {
      "text_primary_vs_void": 16.41,
      "text_primary_vs_blended_surface": 13.87,
      "text_secondary_vs_void": 8.24
    },
    "evicted_to_sediment": [],
    "profile": { "...": "updated UiProfile" }
  }
}
```

#### `minosd.ui.rollback`
Instantly reverts `UiProfile` either by `steps` (default `1`), to a specific `target_ui_revision`, or by undoing the latest contiguous block of adaptations made by `actor_filter` (e.g. `"agent:bub_01jfd8k2m4"`).

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 22,
  "method": "minosd.ui.rollback",
  "params": { "steps": 1, "target_ui_revision": null, "actor_filter": null }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 22,
  "result": {
    "revision": 124,
    "ui_revision": 9,
    "restored_from_ui_revision": 7,
    "profile": { "...": "restored UiProfile" }
  }
}
```

#### `minosd.ui.reset`
Restores factory-verified Safe-Mode default `UiProfile` (also triggered directly by the protected `Ctrl+Alt+R` shortcut or the always-visible Safe-Mode Reset UI pill). Preserves pre-reset state in `history` so even an accidental reset can be rolled back if desired.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 23,
  "method": "minosd.ui.reset",
  "params": { "reason": "Ctrl+Alt+R Safe-Mode UI Reset" }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 23,
  "result": {
    "revision": 125,
    "ui_revision": 10,
    "profile": { "...": "default factory UiProfile" }
  }
}
```

---

### 4.11 Event Stream Subscription (`minosd.subscribe`)

Subscribes the current Unix socket stream or `/ws` connection to live server-pushed JSON-RPC 2.0 notifications (`"method": "minosd.event"`).

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 24,
  "method": "minosd.subscribe",
  "params": {
    "topics": ["state", "bubble", "task", "lens", "approval", "pty", "trace", "ui"],
    "pty_ids": ["pty_01jfd8s1c5"]
  }
}

// Response
{
  "jsonrpc": "2.0",
  "id": 24,
  "result": {
    "subscription_id": "sub_01jfd8z0k9",
    "current_revision": 125
  }
}

// Server -> Client Notification Envelope
{
  "jsonrpc": "2.0",
  "method": "minosd.event",
  "params": {
    "subscription_id": "sub_01jfd8z0k9",
    "revision": 126,
    "timestamp_ms": 1797712390000,
    "topic": "approval",
    "event": "approval.requested",
    "data": {
      "approval_id": "apr_01jfd900x1",
      "bubble_id": "bub_01jfd8k2m4",
      "tool_name": "comms.message.send",
      "confirm_token": "f19a... (included ONLY when subscriber is PeerRole::TrustedUi)"
    }
  }
}
```

**Emitted `event` Names by Topic:**
- `state`: `room.switched`, `harness.switched`, `lease.changed`, `panic_revoked`
- `bubble`: `bubble.created`, `bubble.focused`, `bubble.status_changed`, `bubble.output_delta`, `bubble.popped`, `bubble.restored`, `bubble.pop_expired`, `bubble.archived`
- `task`: `task.upserted`, `task.toggled`
- `lens`: `lens.opened`, `lens.updated`, `lens.closed`
- `approval`: `approval.requested`, `approval.resolved`, `approval.expired`
- `pty`: `pty.opened`, `pty.resized`, `pty.exited` (plus raw `pty.output` frames)
- `trace`: `trace.appended`
- `ui`: `ui.profile_changed`, `ui.guardrail_rejected`

---

### 4.12 Native Window Layout (`minosd.stage.update`)
**Allowed roles:** `TrustedUi`.

Tells the compositor where the shell shows native windows. Windows of `minosd.app.launch` sessions that are not listed are hidden. `rect` is `x, y, width, height` as fractions of the screen; `overlay` puts the shell above all windows.

```json
{
  "jsonrpc": "2.0",
  "id": 60,
  "method": "minosd.stage.update",
  "params": {
    "overlay": false,
    "windows": [{ "session_id": "app_…", "rect": [0.39, 0.3, 0.59, 0.57] }]
  }
}
```

Returns `{ "ok": true }`, also when no compositor listens (the COSMIC session).

---

## 5. Built-in MCP Servers (`minos-shell`, `minos-genui`) & SEP-1865 Wire Flow

When `minos-harness` launches or resumes any harness (`claude-code`, `codex`, `gemini`, `dsh`, `opencode`, `mock`) for `bubble_id`, it writes an isolated runtime `mcp_config.json` in `$XDG_RUNTIME_DIR/minos-mcp/bubbles/<bubble_id>/mcp_config.json` (`0600`) wiring three standard MCP servers:

1. **`uxp-mcp-bridge`:** OS, device, PIM/comms, ArtCraft, and COSMIC app tools (`sys.*`, `fabric.*`, `pim.*`, `comms.*`, `craft.*`, `cosmic.*`), gated by `MINOS_LEASE_ID`.
2. **`minos-shell`:** Workspace coordination, tasks, persistent PTYs, and guarded UI adaptation (`minos.adapt_ui`), authenticated to `minosd` strictly as `PeerRole::AgentMcp { bubble_id }`.
3. **`minos-genui`:** Fast-path Catalog lens mounting and SEP-1865 MCP App (`ui://`) synthesis & live state updates, also authenticated strictly as `PeerRole::AgentMcp { bubble_id }`.

### 5.1 `minos-shell` MCP Tool Catalog

| MCP Tool Name | Maps to `minosd` RPC | Gate / Invariant | Description |
| :--- | :--- | :--- | :--- |
| `minos.workspace_state` | `minosd.state.get` | Immediate (redacted) | Returns current Room, Tasks, open Lenses, PTY summaries, and active `UiProfile`. `confirm_token` is ALWAYS stripped. |
| `minos.task_upsert` | `minosd.task.upsert` | Immediate | Creates or updates a checklist `TaskItem` linked to the calling Bubble's Room. |
| `minos.task_toggle` | `minosd.task.toggle` | Immediate | Marks a `TaskItem` done or todo. |
| `minos.pty_open` | `minosd.pty.open` | Scoped to Bubble CWD / Lease | Opens a visible persistent PTY attached to the calling Bubble. |
| `minos.pty_exec` | `minosd.pty.input` + `history` | `RequireConfirm` outside Bubble PTY/scope | Sends commands to the Bubble's PTY and reads output slice. |
| `minos.adapt_ui` | `minosd.ui.adapt` | `GuardrailValidator` + `actor = "agent:<bubble_id>"` | Customizes `UiProfile` (theme, shader, topology, density, perspective) with mandatory `reason`. Non-bypassably checked against WCAG AA contrast and Protected Chrome rules; 1-click reversible via `minosd.ui.rollback` or `Ctrl+Alt+R`. |
| `minos.rollback_ui` | `minosd.ui.rollback` | Scoped (`actor_filter = "agent:<bubble_id>"`) | Allows an agent to undo its own UI adaptation if the user dislikes it. |

**Explicit Prohibition:** `minos-shell` exposes **NO** tool for `minosd.approval.resolve`, lease creation, master AI switch toggling, or `confirm_token` inspection.

### 5.2 `minos-genui` MCP Tool & Resource Catalog

`minos-genui` implements both standard MCP Tools and SEP-1865 `ui://` MCP Resources (`mimeType: "text/html;profile=mcp-app"`):

| MCP Tool / Resource | Purpose | SEP-1865 Metadata (`_meta.ui`) |
| :--- | :--- | :--- |
| `minos.genui.open_catalog_lens` | Opens a native zero-iframe Fast-path Catalog lens (`todo`, `emails`, `chart`, `pdf`, `diff`, `trace`, `terminal`) with structured JSON `props`. | Fast-path native host rendering (no iframe needed). |
| `minos.genui.render_app` | Synthesizes or updates a bespoke interactive HTML/SVG/Canvas SEP-1865 MCP App (`html`, `title`, `initial_data`, optional `csp`), registers `ui://minos-genui/<slug>`, and mounts `<view_uuid>.views.localhost:4319/frame`. | `_meta.ui.resourceUri = "ui://minos-genui/<slug>"`, `_meta.ui.csp` validated by `CspValidator`. |
| `minos.genui.close_lens` | Closes a lens previously opened by this Bubble. | Deregisters `view_uuid`. |
| `resources/read` (`ui://minos-genui/<slug>`) | Standard SEP-1865 resource read returning `{ "uri": "ui://...", "mimeType": "text/html;profile=mcp-app", "text": "<!doctype html>...", "_meta": { "ui": { "csp": { ... }, "prefersBorder": true } } }`. | Compatible with both `AgentShell` and external SEP-1865-capable MCP hosts. |

---

### 5.3 Exact SEP-1865 `@modelcontextprotocol/ext-apps` Wire Flow

Both third-party MCP Apps (e.g., `ui://photocraft/curves`) and bespoke agent-synthesized apps (`ui://minos-genui/*`) run inside `<view_uuid>.views.localhost:4319/frame` and speak **standard SEP-1865 JSON-RPC 2.0 over `postMessage`** via the injected `window.McpExtApps` guest shim.

```mermaid
sequenceDiagram
    participant Agent as Agent Harness
    participant Mcp as MCP Server (minos-genui / 3rd-party)
    participant Daemon as minosd (127.0.0.1:4319)
    participant Host as Host Shell (AgentShell / minos-launcher)
    participant Guest as Iframe (<view_uuid>.views.localhost:4319)

    Agent->>Mcp: tools/call (e.g. minos.genui.render_app)
    Mcp->>Daemon: minosd.lens.open (ui:// URI + HTML + _meta.ui.csp)
    Daemon->>Daemon: Validate _meta.ui.csp & mint UUIDv4 view_uuid
    Daemon-->>Host: minosd.event ("lens.opened", view_uuid, frame_url)
    Host->>Guest: Mount <iframe src="http://<view_uuid>.views.localhost:4319/frame">
    Guest->>Daemon: GET /frame (Host: <view_uuid>.views.localhost:4319)
    Daemon-->>Guest: 200 OK (text/html;profile=mcp-app + strict CSP + window.McpExtApps)

    Guest->>Host: postMessage JSON-RPC Request: "ui/initialize"
    Host->>Host: Verify event.origin & event.source === iframe.contentWindow
    Host-->>Guest: postMessage JSON-RPC Result (hostContext: theme, palette, dimensions)
    Guest->>Host: postMessage JSON-RPC Notification: "ui/notifications/initialized"

    Host-->>Guest: postMessage Notification: "ui/notifications/tool-input"
    Host-->>Guest: postMessage Notification: "ui/notifications/tool-result"

    Note over Guest,Daemon: Interactive Guest Actions (Capability-Gated)
    Guest->>Host: postMessage Request: "tools/call" (name, arguments)
    Host->>Daemon: Proxy tools/call (bound to bubble_id & CapabilityLease)
    Daemon->>Mcp: Execute tool (pauses on OS ApprovalGate if RequireConfirm!)
    Mcp-->>Daemon: Tool result
    Daemon-->>Host: Tool result
    Host-->>Guest: postMessage Response to "tools/call"

    Guest->>Host: postMessage Request: "ui/update-model-context"
    Host->>Daemon: Update bubble.ui_model_context
    Host-->>Guest: postMessage Result {}

    Guest->>Host: postMessage Request: "ui/message" (conversational turn)
    Host->>Daemon: minosd.bubble.send (role: user/genui)
    Host-->>Guest: postMessage Result {}

    Guest->>Host: postMessage Request: "ui/open-link" (url)
    Host->>Host: Validate scheme (https:// or ux:// only) + user confirm
    Host-->>Guest: postMessage Result {}
```

#### Host `postMessage` Origin Verification Rule
Before parsing or routing **any** `MessageEvent` from an embedded MCP App iframe, the host shell (`AgentShell` or `minos-launcher` WebView) MUST verify:
1. `event.source === registeredIframe.contentWindow`
2. `event.origin === "http://" + lens.view_uuid + ".views.localhost:4319"`
3. `event.data` is a plain object with `"jsonrpc": "2.0"` and serialized size `<= 1_048_576` (1 MiB).

And when posting messages *into* the iframe, the host MUST pass the exact target origin `"http://" + lens.view_uuid + ".views.localhost:4319"` (NEVER `"*"`).

#### Exact SEP-1865 JSON-RPC 2.0 Payloads (`window.McpExtApps`)

##### 1. `ui/initialize` (Guest -> Host Request & Host -> Guest Response)
```json
// Guest -> Host
{
  "jsonrpc": "2.0",
  "id": "init-1",
  "method": "ui/initialize",
  "params": {
    "protocolVersion": "2026-01-26",
    "appInfo": { "name": "lease-inspector", "version": "1.0.0" },
    "appCapabilities": { "availableDisplayModes": ["inline", "fullscreen"] }
  }
}

// Host -> Guest
{
  "jsonrpc": "2.0",
  "id": "init-1",
  "result": {
    "protocolVersion": "2026-01-26",
    "hostInfo": { "name": "MinOS-AgentShell", "version": "0.1.0" },
    "hostCapabilities": {
      "openLinks": {},
      "serverTools": { "listChanged": false },
      "logging": {}
    },
    "hostContext": {
      "theme": "dark",
      "displayMode": "inline",
      "locale": "en-US",
      "styles": {
        "variables": {
          "--color-background-primary": "#0F131A",
          "--color-background-secondary": "#18202C",
          "--color-text-primary": "#F2F5F9",
          "--color-text-secondary": "#A5B2C6",
          "--color-accent": "#63B3ED",
          "--font-scale": "1.0"
        }
      }
    }
  }
}
```
*(When `UiProfile` changes live via `minosd.ui.adapt`, the host immediately pushes `"method": "ui/notifications/host-context-changed"` with the updated `theme` and CSS custom property `variables` so MCP Apps re-theme without reloading!)*

##### 2. `ui/notifications/tool-input` (Host -> Guest Notification)
```json
{
  "jsonrpc": "2.0",
  "method": "ui/notifications/tool-input",
  "params": {
    "arguments": { "filter_peer": "local" }
  }
}
```

##### 3. `ui/notifications/tool-result` (Host -> Guest Notification)
```json
{
  "jsonrpc": "2.0",
  "method": "ui/notifications/tool-result",
  "params": {
    "content": [{ "type": "text", "text": "1 active capability lease" }],
    "structuredContent": { "active_count": 1, "peer": "local" },
    "isError": false
  }
}
```

##### 4. `tools/call` (Guest -> Host -> `minosd` -> Capability-Gated MCP Server)
Routed strictly under the owning Bubble's active `CapabilityLease` (and only to the lens's owning `mcp_server` or `uxp-mcp-bridge` tools authorized by that lease; pauses on an OS-Trusted `ApprovalGate` if `ConsentTier::RequireConfirm`):
```json
// Guest -> Host
{
  "jsonrpc": "2.0",
  "id": "call-7",
  "method": "tools/call",
  "params": {
    "name": "fabric.peers.list",
    "arguments": {}
  }
}

// Host -> Guest
{
  "jsonrpc": "2.0",
  "id": "call-7",
  "result": {
    "content": [{ "type": "text", "text": "3 peers online" }],
    "structuredContent": { "peers": ["local", "builder", "phone"] },
    "isError": false
  }
}
```

##### 5. `ui/message` (Guest -> Host -> `minosd.bubble.send`)
Appends a user-visible follow-up turn to the owning Bubble (rate-limited to prevent runaway turn loops):
```json
{
  "jsonrpc": "2.0",
  "id": "msg-2",
  "method": "ui/message",
  "params": {
    "role": "user",
    "content": [{ "type": "text", "text": "Compare latency between @local and @builder for this slice." }]
  }
}
```

##### 6. `ui/update-model-context` (Guest -> Host -> `bubble.ui_model_context`)
Silently updates the structured selection/viewport state attached to the Bubble's next turn without triggering an immediate LLM invocation:
```json
{
  "jsonrpc": "2.0",
  "id": "ctx-4",
  "method": "ui/update-model-context",
  "params": {
    "content": [{ "type": "text", "text": "Selected time range: 14:00..14:15 UTC, peer=@builder" }],
    "structuredContent": { "range": ["14:00Z", "14:15Z"], "selected_peer": "builder" }
  }
}
```

##### 7. `ui/open-link` (Guest -> Host External Navigation Request)
Host rejects any scheme other than `https://` or `ux://` (blocking `javascript:`, `data:`, `file://`, and `http://127.0.0.1`) and prompts the user before opening in browser or `cosmic-files`:
```json
{
  "jsonrpc": "2.0",
  "id": "lnk-1",
  "method": "ui/open-link",
  "params": { "url": "https://modelcontextprotocol.io" }
}
```

---

## 6. Guarded UI Adaptation & Personalization Contract

Users—or agents acting on their behalf via `minos.adapt_ui` / `minosd.ui.adapt`—can deeply personalize the look, feel, spatial topology, and navigation of MinOS, subject to **hard, non-bypassable Rust guardrails** enforced inside `minosd` before any patch is accepted, broadcast, or persisted.

### 6.1 Complete Customizable Axes & Rust Schema (`UiProfile`)

```rust
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiProfile {
    pub styles: UiStyles,
    pub layout: UiLayout,
    pub navigation: UiNavigation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiStyles {
    pub theme_mode: ThemeMode,           // dark | light
    pub palette: UiPalette,
    pub shader_preset: ShaderPreset,     // metaball-aurora | calm-paper | cyber-grid | minimal-matte
    pub glass_blur_px: u8,               // 0 ..= 40
    pub surface_opacity: f32,            // 0.35 ..= 0.98
    pub motion: UiMotion,
    pub typography: UiTypography,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiPalette {
    pub bg_void: String,          // #RRGGBB or #RRGGBBAA (effective opaque base)
    pub surface_glass: String,    // #RRGGBB or #RRGGBBAA
    pub text_primary: String,     // #RRGGBB or #RRGGBBAA
    pub text_secondary: String,   // #RRGGBB or #RRGGBBAA
    pub accent_primary: String,   // #RRGGBB or #RRGGBBAA
    pub accent_secondary: String, // #RRGGBB or #RRGGBBAA
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShaderPreset {
    MetaballAurora,
    CalmPaper,
    CyberGrid,
    MinimalMatte,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiMotion {
    pub spring_stiffness: f32, // 0.4 ..= 2.0
    pub drift_scale: f32,      // 0.0 ..= 2.0
    pub reduced_motion: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiTypography {
    pub font_scale: f32,         // 0.85 ..= 1.50
    pub font_preset: FontPreset, // system | geometric | editorial | mono
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FontPreset {
    System,
    Geometric,
    Editorial,
    Mono,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiLayout {
    pub topology: LayoutTopology,  // orbital-cluster | docked-columns | focus-zen | grid-bento
    pub detail_split_ratio: f32,   // 0.25 ..= 0.65
    pub card_density: CardDensity, // airy | comfortable | compact
    pub max_active_bubbles: u8,    // 3 ..= 12 (overflow moves into Sediment archive tray)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutTopology {
    OrbitalCluster,
    DockedColumns,
    FocusZen,
    GridBento,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CardDensity {
    Airy,
    Comfortable,
    Compact,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiNavigation {
    pub lens_nav_style: LensNavStyle,       // floating-pills | vertical-rail | keybind-tabs | minimal-breadcrumbs
    pub default_landing_lens: LandingLens,  // todo | emails | chart | pdf | last-used
    pub show_voice_hints: bool,
    pub custom_perspectives: BTreeMap<String, SavedPerspective>,
    /// Map of bindable non-protected action ID -> normalized chord (e.g. "Alt+1", "Ctrl+K").
    pub custom_keybindings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LensNavStyle {
    FloatingPills,
    VerticalRail,
    KeybindTabs,
    MinimalBreadcrumbs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LandingLens {
    Todo,
    Emails,
    Chart,
    Pdf,
    LastUsed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedPerspective {
    pub title: String,
    pub topology: LayoutTopology,
    pub default_lens: LandingLens,
    pub task_status_filter: Vec<TaskStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiAdaptationRecord {
    pub ui_revision: u64,
    pub timestamp_ms: u64,
    pub actor: String, // "user" | "agent:<bubble_id>" | "cosmic-sync"
    pub reason: String,
    pub patch: serde_json::Value,
    pub previous_profile: UiProfile,
}
```

---

### 6.2 Hard Non-Bypassable Guardrails (`GuardrailValidator`)

Every candidate `UiProfile` (after merging a partial JSON patch onto the current `UiProfile`) MUST pass all four stages of `GuardrailValidator::validate(&candidate)` in Rust before committing:

#### Guardrail 1: WCAG 2.1 AA Relative Luminance Contrast
Because glassmorphism composites semi-transparent `surface_glass` over `bg_void` at `surface_opacity`, legibility MUST hold against **both** the raw void background and the alpha-composited glass surface:

1. Parse `#RRGGBB` / `#RRGGBBAA` into `(r, g, b, a)` in `[0.0, 1.0]`. (`bg_void` alpha must be `1.0`; if `< 1.0`, reject with `ERR_SANITIZATION_FAILED`.)
2. Compute effective glass surface color `blended_surface` by Porter-Duff `source-over` compositing `surface_glass` (applying `effective_alpha = surface_glass.a * surface_opacity`) over `bg_void`, and similarly composite any translucent `text_*` color over its respective background.
3. Convert each sRGB channel $c \in [0, 1]$ to linear light:
   $$c_{\text{lin}} = \begin{cases} c / 12.92 & \text{if } c \le 0.04045 \\ ((c + 0.055) / 1.055)^{2.4} & \text{otherwise} \end{cases}$$
4. Compute WCAG 2.1 relative luminance $L = 0.2126 R_{\text{lin}} + 0.7152 G_{\text{lin}} + 0.0722 B_{\text{lin}}$ and contrast ratio:
   $$\text{contrast}(L_1, L_2) = \frac{\max(L_1, L_2) + 0.05}{\min(L_1, L_2) + 0.05}$$
5. **Mandatory Pass Thresholds (Reject with `-32010 ERR_GUARDRAIL_CONTRAST` on failure):**
   - `contrast_ratio(text_primary, bg_void) >= 4.5`
   - `contrast_ratio(text_primary, blended_surface) >= 4.5`
   - `contrast_ratio(text_secondary, bg_void) >= 3.0`
   - *(Additionally, `contrast_ratio(text_secondary, blended_surface) >= 3.0` is enforced so muted metadata inside glass cards never disappears.)*

#### Guardrail 2: Protected OS Chrome & Immutable Trust Anchors
No field exists in `UiProfile`—nor may any `custom_perspectives` or CSS variable mapping—hide, shrink below minimum hit target (`32x32 px`), zero-alpha, cover with z-index overlays, or disable:
1. **Panic-Revoke / Active AI Lease Indicator (`⚡`):** Permanently anchored in both `cosmic-applet-uxp` and `AgentShell`'s top trust bar whenever `active_leases.len() > 0` or a Bubble is `Running`.
2. **OS-Trusted Approval Gate Cards:** Rendered in a dedicated host-owned top-layer (`z-index` above all Bubbles and SEP-1865 iframes) using system-verified high-contrast chrome.
3. **Omni Command / Voice Input Entrypoint** & **Safe-Mode Reset UI Pill** (`Reset UI`).
4. **Reserved Non-Rebindable Shortcuts:**
   The following normalized key chords and system actions are permanently reserved by the OS shell. Any `custom_keybindings` entry attempting either to bind one of these chords to another action **or** to rebind a protected system action ID (`system.omni_launcher`, `system.toggle_terminal`, `system.panic_revoke`, `system.reset_ui`, `system.cancel_or_escape`) is **rejected with `-32011 ERR_PROTECTED_CHROME`**:
   - `Super` (Unified `minos-launcher` / Voice push-to-talk)
   - `Escape` (Dismiss / Cancel / Barge-out)
   - `Ctrl+Backquote` (Toggle persistent quake/bubble PTY overlay)
   - `Ctrl+Shift+Backquote` (Cycle / spawn persistent PTY session)
   - `Ctrl+Alt+R` (Instant Safe-Mode `minosd.ui.reset` — intercepted at the top-level Wayland/window-host key handler before any guest iframe or custom keymap)

#### Guardrail 3: Strict Sanitization & Numeric Bounds
- **Hex Colors:** Must match `^#[0-9A-Fa-f]{6}([0-9A-Fa-f]{2})?$`. Named colors, `rgb(...)`, `hsl(...)`, `var(...)`, or trailing tokens fail with `-32012 ERR_SANITIZATION_FAILED`.
- **Anti-CSS/HTML Injection on Strings:** Every free-form string (`reason`, perspective names/titles, keybinding action/chord tokens) is checked case-insensitively after stripping ASCII control characters. Any occurrence of `url(`, `@import`, `javascript:`, `vbscript:`, `data:`, `<script`, `</style`, `expression(`, `\0`, `{`, `}`, or `;` fails immediately with `-32012 ERR_SANITIZATION_FAILED`. Maximum string length: `64` chars for identifiers/chords, `280` chars for `reason`/`title`, max `32` `custom_perspectives`, max `128` `custom_keybindings`.
- **Numeric Bounds:** Non-finite floats (`NaN`, `±Inf`) are rejected with `-32602 INVALID_PARAMS`. Out-of-range numeric values are clamped to exact documented bounds (`glass_blur_px` `0..=40`, `surface_opacity` `0.35..=0.98`, `spring_stiffness` `0.4..=2.0`, `drift_scale` `0.0..=2.0`, `font_scale` `0.85..=1.50`, `detail_split_ratio` `0.25..=0.65`, `max_active_bubbles` `3..=12`) **before** running WCAG contrast checks, so clamped opacity/blur values are still contrast-verified.

#### Guardrail 4: Full Audit Ring Buffer & Instant Rollback
- `minosd` retains a bounded ring buffer (`MAX_UI_HISTORY = 64`) of `UiAdaptationRecord` entries persisted atomically (`write` temp -> `fsync` -> `rename`) at `$XDG_CONFIG_HOME/minos/ui-profile.json` (`0600`).
- Every agent-initiated call over `PeerRole::AgentMcp { bubble_id }` has `actor` overwritten server-side to `format!("agent:{bubble_id}")` and appends a `ui.adapted` record to `trace.jsonl`, allowing instant per-agent or single-step undo via `minosd.ui.rollback` and instant factory recovery via `minosd.ui.reset` (`Ctrl+Alt+R`).

---

### 6.3 Bidirectional COSMIC Theme Synchronization (`cosmic-config`)

To keep the custom COSMIC session (`minos-launcher`, `cosmic-applet-uxp`, `cosmic-term`, `cosmic-files`, ArtCraft apps) and `AgentShell` visually unified **without patching upstream COSMIC packages**, `minosd` runs a zero-patch `cosmic-config` synchronizer over `$XDG_CONFIG_HOME/cosmic/`:

1. **`minosd` -> COSMIC (`UiProfile` changed):**
   - Writes `"true\n"` or `"false\n"` atomically to `$XDG_CONFIG_HOME/cosmic/com.system76.CosmicTheme.Mode/v1/is_dark` matching `styles.theme_mode` (`dark` vs `light`), using the exact seam as `uxp-mcp-bridge`'s `cosmic.settings.theme`.
   - Projects `palette.accent_primary`, `palette.bg_void`, `palette.surface_glass`, and `palette.text_primary` into RON sRGB float tuples under `$XDG_CONFIG_HOME/cosmic/com.system76.CosmicTheme.{Dark,Light}.Builder/v1/{accent,bg_color,primary_container_bg,text_tint}` and `$XDG_CONFIG_HOME/cosmic/com.system76.CosmicTheme.{Dark,Light}/v1/*`, triggering live `inotify` reloads across all running `libcosmic` apps.
2. **COSMIC -> `minosd` (User toggles Dark/Light or Accent in `cosmic-settings`):**
   - `minosd` watches `com.system76.CosmicTheme.Mode/v1/is_dark` and `Builder/v1/accent` via `inotify`.
   - **Echo-Loop Prevention:** Before writing to `cosmic-config`, `minosd` records the BLAKE3 digest of the serialized RON payloads it wrote. When an `inotify` event fires whose file digest matches `last_written_digest`, `minosd` ignores it.
   - When an external change from `cosmic-settings` is detected, `minosd` constructs a candidate `UiProfile` patch (`actor: "cosmic-sync"`), validates it through `GuardrailValidator` (falling back to the nearest WCAG AA-compliant text tint if a custom COSMIC background lacks 4.5:1 contrast), updates `UiProfile`, and broadcasts `ui.profile_changed` to `AgentShell` and all SEP-1865 MCP Apps (`ui/notifications/host-context-changed`).

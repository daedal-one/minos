# MinOS UX & System Architecture

## 1. Core Design Philosophy

MinOS is a COSMIC-based, UXP-native, AI-native desktop. Its UX is built on four non-negotiable rules:

1. **One Entrypoint, Not Two.** There is no split between "app launcher" and "AI HUD". `minos-launcher` is a single `libcosmic` layer-shell surface bound to `Super` (a zero-patch replacement for `cosmic-launcher` that still delegates instant app/file/window/math lookup to `pop-launcher`).
2. **Progressive Disclosure.** Simple enough for someone who only wants to open an app or ask a question in plain English; fast and composable enough for a power user routing jobs across fabric nodes with keyboard shortcuts.
3. **Voice-First from Day One.** Keyboard and voice are not separate UIs — they feed the exact same `IntentInput` → `LauncherPhase` state machine.
4. **Agents Are UXP Principals.** No ambient access to `$HOME` or all 17 apps. Every agent session runs under a holder-bound, caveated UXP capability lease enforced by `uxp-mcp-bridge` and visible/revocable in `cosmic-applet-uxp`.

---

## 2. The Unified Entrypoint (`minos-launcher`)

### Why Launcher + HUD Must Be One Surface
Splitting `Super` (launcher) and `Super+Space` (AI HUD) forces users to decide *before* acting whether something is a "traditional desktop action" or an "AI action". In practice, user intent sits on a continuum:
- `"photocraft"` → open app
- `"hero.png"` → open file
- `"resize hero.png to 1920w"` → invoke PhotoCraft MCP
- `"@builder render timeline.fc"` → run FilmCraft headless on a workstation node

With a single unified bar, the user always starts in the exact same place.

### Progressive Disclosure Levels

| Level | Trigger | What the User Sees |
| :--- | :--- | :--- |
| **Level 0 — Calm Bar** | Tap `Super` | Familiar centered bar: subtle context chip on the left (focused app/file, e.g. `VectorCraft · logo.svg`), text input in the center, mic button + explicit **`Enter` action hint** on the right (e.g. `↵ Launch PhotoCraft` or `↵ Run in PhotoCraft`). Instant `pop-launcher` results below with zero added latency. |
| **Level 1 — Automatic Intent** | Keep typing a sentence, or speak | Intent detection is **automatic by default** (a configurable explicit-trigger mode is kept as a future option). As soon as the query resolves to an AI/MCP intent rather than an app/file launch, the highlighted row and `Enter` hint make unmistakably clear what `Enter` will do. On `Enter`, the **same bar smoothly expands downward** into an **Action Card** with plain-English plan, scope chips (`PhotoCraft`, `ux://me/home/logo.svg`, `local`/`@builder`), and **Cancel** / **Undo**. |
| **Level 2 — Power-User Grammar** | Optional tokens + keyboard | `@<node>` routes to a fabric peer (`@builder`, `@phone`); `/<path>` or `ux://...` pins explicit RID scope; `!<app>` pins a specific Craft MCP server (`!pdfcraft`). `Tab` autocompletes peers, RIDs, and tools. |

### Active-Work Presence: The Draggable Working Orb
While an agent task is running (or when you press `Esc` / click back onto your canvas to keep working), `minos-launcher` collapses into a **small, animated, draggable dot/orb** parked unobtrusively at the edge of the screen:
- **Zero obstruction:** Never blocks app toolbars or the active canvas; drag it anywhere on screen.
- **At-a-glance state:** Subtle pulse while executing, amber ring if waiting on a UXP consent decision, brief green check on completion.
- **Instant re-entry:** Click the orb (or press `Super`) to expand back into the live Action Card / Follow-up strip. The `⚡` pill in `cosmic-applet-uxp` stays in sync as the permanent top-bar anchor and panic-revoke switch.

---

## 3. Voice Interaction Model (Day-One Target)

Voice is treated as a first-class input channel into the same state machine:

- **Activation:** Hold `Super` (>300ms) for push-to-talk, click the mic icon, or bind a hardware mic key (PipeWire capture).
- **Local-First with Automatic UXP Offload:** STT (`whisper.cpp` / `moonshine`) and TTS (`piper`) run locally by default so voice works offline with low latency. When a stronger fabric peer (e.g. `@builder`) is online and reachable with low RTT, audio/inference automatically offloads over UXP (`ipc/voice`) transparently.
- **Minimal Waveform Pill:** When invoked by voice, `minos-launcher` opens as a compact **waveform pill** (or expands from the draggable orb) with live streaming transcript so your active canvas stays unobstructed.
- **Safety Gate for Voice:**
  - Read-only queries or edits scoped strictly to the focused document execute immediately with brief visual + optional spoken confirmation.
  - Scope-expanding or destructive actions pause on the **in-place Consent Card**, confirmable by voice (*"allow"* / *"cancel"*) or keyboard (`Enter` / `Esc`).
- **Barge-In:** Speaking while a task runs interrupts or queues a refinement (*"actually make it 1024 pixels wide"*).

---

## 4. The Trust & Fabric Surface (`cosmic-applet-uxp`)

Lives permanently in `cosmic-panel` (out-of-tree `libcosmic` applet, zero patches to `cosmic-panel`):

- **Top-Bar Pill:**
  - Fabric health dot + peer count (`● 3`).
  - Active AI lease indicator (`⚡1`) visible *only* when an agent holds a live UXP capability lease. Middle-click = instant **panic revoke** of all active agent leases.
- **Popup Menu (4 sections):**
  1. **Active AI Leases:** Agent principal, allowed app(s), RID prefix, remaining TTL, per-lease **Revoke**, and master AI toggle.
  2. **Fabric Devices:** Online Profile-F / Profile-L peers (`builder`, `laptop`, `phone`, `watch`), quick jump to `/uxp/dev/<peer>`, and default compute/AI node selector.
  3. **Quick Guest Share (Profile-U):** 1-click Drop-box or time-boxed read-only share → QR / OOB capability token + active guest revocation.
  4. **System & Store:** Lazy `/nix/store` & `/uxp` cache status + current OS generation / pending atomic update.
- **Device consent** (at the top of the popup; the panel icon changes and a notification is sent while something waits):
  - A paired device asking for a sensitive service is shown with its name and short id, the service in plain words, and its reason attributed to it, with **Deny** and **Allow**. Allow answers only a pointer or finger press, and not just after the list moved. Requests lapse after about 120 s.
  - What each device may use here, with **Revoke**; at pairing approval, a checkbox for each thing that would be shared.
  - **Request access** to a paired device; its owner answers there.
- Neither `minosd` nor `uxp-mcp-bridge` approves or requests consent for an agent: a refusal reaches the caller as a message for the user. This is not a boundary against agents that run a shell as the same user, which can use `uxp-agent.sock` directly (see [`agentshell-architecture.md`](agentshell-architecture.md)).

---

## 5. Agent-Agnostic Bridge (`uxp-mcp-bridge`) & Action Domains

`uxp-mcp-bridge` exposes `/uxp/dev/<host>/ipc/mcp` and speaks standard MCP, so **any** agent runtime (local Ollama/llama.cpp, Claude/Gemini API, or a remote agent on `builder`) can plug in without coupling MinOS to one LLM vendor.

Rather than only wrapping creative apps, `uxp-mcp-bridge` projects **every UXP-enabled device capability** into a uniform, capability-gated MCP tool catalog — covering everything a user expects from a personal assistant (Google Assistant / Gemini) plus cross-device observability and deep app control:

| MCP Namespace | UXP Backing Seam | Examples | Default Consent Tier |
| :--- | :--- | :--- | :--- |
| **`general` (Q&A)** | None (zero capabilities minted) | General knowledge, explanations, conversions, quick summaries | Immediate (no UXP lease needed) |
| **`sys.*` (Device Controls)** | Local D-Bus/PipeWire/logind + `/uxp/dev/<peer>/ipc/media/ctl`, `sys/*` | Screen brightness, volume, play/pause/next, DND, Wi-Fi/BT, lock, workspace switch — local or on `@laptop` / `@phone` | Immediate for non-destructive local/peer controls |
| **`fabric.*` (Cross-Device State)** | `/uxp/dev/*/sys/*`, `ipc/proc`, `uxp-ctrld` | *"What's running on my devices?"*, *"Is the build on `@builder` done?"*, battery on `@watch`/`@phone`, active foreground apps, sync/OS update status | Immediate (read-only facet) |
| **`pim.*` & `comms.*` (Assistant Tasks)** | Local/fabric PIM + `uxp-android` (`ipc/telephony`, `ipc/messages`) | Calendar, reminders, timers/alarms, contacts, messages, phone calls routed through `@phone` | Read: immediate · Outbound call/message/delete: **explicit visual/voice confirm** |
| **`craft.*` (Native Apps)** | `craft-ai-mcp` / `<app>-cli mcp` + `/uxp` (`uxp-fs`, `uxp-portal`) | `PhotoCraft`, `VectorCraft`, `WordCraft`, `PdfCraft` edits (local or offloaded via `ipc/exec` + `cap-ref`) | Scoped lease to named/focused RID; scope expansion requires consent |

```text
Agent (local / cloud / @builder)
  │  MCP + UXP Capability Lease (scoped by ToolDomain, peer, RID prefix, TTL)
  ▼
uxp-mcp-bridge  ◄──►  cosmic-applet-uxp (live lease list + revoke)
  │             ◄──►  minos-launcher    (inline consent + draggable WorkingOrb)
  ├──► sys.*     (local COSMIC/PipeWire/logind + /uxp/dev/<peer>/ipc/media/ctl)
  ├──► fabric.*  (/uxp/dev/*/sys/*, ipc/proc, uxp-ctrld — cross-device monitoring)
  ├──► pim.* / comms.* (calendar, timers, uxp-android telephony/messages)
  └──► craft.*   (PhotoCraft, VectorCraft, WordCraft, PdfCraft via /uxp)
```

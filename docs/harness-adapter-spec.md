# MinOS Multi-Harness Execution, Trace, Focus & Capability Specification

**Status:** Normative Architecture Specification (`main` branch)  
**Applies To:** `crates/minos-harness`, `crates/minosd` (`minosd` + `minosctl`), `crates/minos-launcher`, `crates/cosmic-applet-uxp`, `crates/uxp-mcp-bridge`, and `AgentShell`  
**Related Specs:** [system-architecture.md](./system-architecture.md) · [ux-architecture.md](./ux-architecture.md)

---

## 1. Multi-Harness Architecture (`crates/minos-harness`)

MinOS decouples desktop and spatial agent UX from any single LLM vendor or CLI runtime. Both the **COSMIC desktop session** (`minos-launcher` + `cosmic-applet-uxp` + `minosctl`) and the **AgentShell spatial session** share a single Rust execution engine—`crates/minos-harness`—hosted inside the per-user session daemon `minosd`.

### 1.1 Architectural Goals & Hard Invariants

1. **One Engine, Two Shells:** Neither `minos-launcher` nor `AgentShell` spawns agent CLIs directly. All agent turns, PTYs, Generative UI lenses, UI adaptations, and trace streams are supervised by `minosd` via `minos-harness`.
2. **Vendor Neutrality & Mid-Session Portability:** Any bubble can start on `claude-code`, delegate a fast edit on `codex`, inspect multimodal context on `gemini`, route through machine-local `dsh`, drop offline to `opencode` (Ollama / local OpenAI-compatible), or run deterministically under `mock` in Nix sandboxes.
3. **Zero Ambient Authority:** Harness subprocesses never inherit ambient access to `$HOME` or unleased system tools. Every turn executes under a holder-bound `CapabilityLease` minted on `uxp-mcp-bridge` and injected via a per-turn `0600` `mcp_config.json`.
4. **No `/tmp` Runtime Leakage:** Following `uxp_mcp_bridge::control::ensure_secure_runtime_dir`, all sockets, ephemeral MCP configs, and stdio FIFO/relay endpoints reside exclusively inside `$XDG_RUNTIME_DIR/minos-mcp` (or `$HOME/.local/state/minos-mcp` fallback) with `0700` directory mode and `0600` file/socket mode—never `/tmp`.
5. **Single Canonical Audit & Replay Log:** Regardless of upstream wire format, every harness stream is normalized in real time into an append-only, 8-event `trace.jsonl` per bubble inside the user's `systemd-homed` LUKS2-encrypted `.home` volume.

### 1.2 Shared Topology Across COSMIC and AgentShell

```text
┌───────────────────────────────────────────┐   ┌──────────────────────────────────────────────────┐
│           COSMIC Desktop Session          │   │               AgentShell Session                 │
│  • minos-launcher (Super HUD, WorkingOrb) │   │  • Spatial Bubble Canvas (UiProfile + Shaders)   │
│  • cosmic-applet-uxp (⚡ Lease / Panic)    │   │  • SEP-1865 MCP App Iframes (/frame/<view_uuid>) │
│  • minosctl CLI (pty / trace / harness)   │   │  • Hood Latch Drawer (Ctrl+` / Ctrl+Shift+`)     │
└─────────────────────┬─────────────────────┘   └────────────────────────┬─────────────────────────┘
                      │ Unix Socket (0700/0600)                          │ Loopback HTTP/1.1 + WS
                      │ $XDG_RUNTIME_DIR/minos-mcp/minosd.sock           │ 127.0.0.1:4319 (/ws, /frame/*)
                      │ (NDJSON JSON-RPC 2.0 + minosd.subscribe)         │ (<uuid>.views.localhost:4319)
                      └───────────────────────────┬──────────────────────┘
                                                  ▼
┌──────────────────────────────────────────────────────────────────────────────────────────────────┐
│                                      crates/minosd (minosd)                                      │
│  • Room & Bubble Lifecycle Supervisor           • SEP-1865 MCP App Origin-Isolated Frame Host    │
│  • Guarded UI Adaptation (UiProfile/Validator)  • Bubble PTY Multiplexer & Ring-Buffer Scrollback│
│  ┌────────────────────────────────────────────────────────────────────────────────────────────┐  │
│  │                                   crates/minos-harness                                     │  │
│  │  ┌─────────────────┐  ┌───────────────────┐  ┌────────────────────┐  ┌──────────────────┐  │  │
│  │  │  FocusGovernor  │  │  HarnessRegistry  │  │ McpConfigSynth     │  │   TraceStore     │  │  │
│  │  │ (Focus% → Tier) │  │ (6 Adapters)      │  │ (per-turn 0600)    │  │ (8-event JSONL)  │  │  │
│  │  └────────┬────────┘  └─────────┬─────────┘  └─────────┬──────────┘  └────────┬─────────┘  │  │
│  └───────────┼─────────────────────┼──────────────────────┼──────────────────────┼────────────┘  │
└──────────────┼─────────────────────┼──────────────────────┼──────────────────────┼───────────────┘
               │                     │                      │                      │
               ▼                     ▼                      ▼                      ▼
     [Process Group / PTY]   [claude | codex |      [Injected MCP Servers]  [$XDG_STATE_HOME/minos/
      SIGSTOP / SIGTERM /     gemini | dsh |         1. uxp-mcp-bridge       bubbles/<id>/trace.jsonl]
      SIGKILL lifecycle       opencode | mock]       2. minos-shell
                                                     3. minos-genui
                                                            │
                                                            ▼
                                            $XDG_RUNTIME_DIR/minos-mcp/
                                            ├── uxp-mcp-bridge.sock     (Control: Grant/Revoke/Panic)
                                            └── uxp-mcp-bridge.mcp.sock (Shared PolicyEngine MCP)
```

### 1.3 Crate Module Layout (`crates/minos-harness`)

```text
crates/minos-harness/src/
├── lib.rs              # Public re-exports: HarnessAdapter, HarnessRegistry, FocusGovernor, TraceEvent
├── adapter.rs          # Core trait, TurnRequest, TurnSpawnSpec, HarnessTurnHandle, HarnessCapabilities
├── adapters/
│   ├── mod.rs          # Built-in adapter registration & binary discovery (/nix/store + PATH)
│   ├── claude_code.rs  # Anthropic `claude` stream-json bidirectional adapter
│   ├── codex.rs        # OpenAI `codex exec --json` JSONL adapter
│   ├── gemini.rs       # Google `gemini --output-format stream-json` adapter
│   ├── dsh.rs          # DeepSeek Harness (`dsh`) loopback HTTP/SSE (127.0.0.1:3080) & CLI JSONL adapter
│   ├── opencode.rs     # `opencode run --format json` & local Ollama / OpenAI-compatible MCP loop
│   └── mock.rs         # Deterministic offline fixture/scripted harness for tests & UI simulation
├── trace.rs            # Canonical 8-event TraceEvent schema, O_APPEND writer, seq indexer & hydrator
├── focus.rs            # FocusGovernor (0..=100% budget -> ModelTier, batching windows, 8s Hold-to-Pop)
├── lease.rs            # Per-turn CapabilityLease minting, renewal, -32001 escalation & PanicRevoke hook
├── mcp_config.rs       # Dynamic per-turn mcp_config.json & harness-specific wrapper synthesis
└── pty.rs              # POSIX openpty supervisor, process-group isolation, scrollback & Hood Latch mux
```

### 1.4 Filesystem & Runtime State Layout

| Path | Mode | Persistence | Purpose |
| :--- | :---: | :--- | :--- |
| `$XDG_RUNTIME_DIR/minos-mcp/` | `0700` | Ephemeral (`tmpfs`) | Root secure runtime dir; refuses symlinks, wrong UID, group/other bits, or `/tmp` fallback. |
| `$XDG_RUNTIME_DIR/minos-mcp/minosd.sock` | `0600` | Ephemeral | `minosd` JSON-RPC 2.0 Unix control & subscription socket. |
| `$XDG_RUNTIME_DIR/minos-mcp/uxp-mcp-bridge.sock` | `0600` | Ephemeral | `uxp-mcp-bridge` lease control socket (`GrantLease`, `RevokeLease`, `PanicRevokeAll`). |
| `$XDG_RUNTIME_DIR/minos-mcp/uxp-mcp-bridge.mcp.sock` | `0600` | Ephemeral | Live daemon MCP socket backed by the authoritative in-memory `PolicyEngine`. |
| `$XDG_RUNTIME_DIR/minos-mcp/turns/<turn_id>/` | `0700` | Ephemeral (unlinked on `turn.end`) | Per-turn `mcp_config.json` (`0600`) and harness-scoped settings shims. |
| `$XDG_STATE_HOME/minos/bubbles/<bubble_id>/bubble.json` | `0600` | Persistent (`systemd-homed` `.home`) | Bubble metadata, active `HarnessId`, upstream vendor session map, `Focus %`, workspace `cwd`. |
| `$XDG_STATE_HOME/minos/bubbles/<bubble_id>/trace.jsonl` | `0600` | Persistent (`systemd-homed` `.home`) | Append-only canonical 8-event trace log (`MAX_LINE_BYTES = 4 MiB` per line). |
| `$XDG_STATE_HOME/minos/ui-profile.json` | `0600` | Persistent (`systemd-homed` `.home`) | Current validated `UiProfile` + ring-buffer rollback audit `history`. |

---

## 2. `HarnessAdapter` Trait & Concrete Adapters

### 2.1 Core Rust Types & `HarnessAdapter` Trait

```rust
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::pin::Pin;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use uxp_mcp_bridge::policy::CapabilityLease;

/// Canonical identifier for every supported execution harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessId {
    ClaudeCode,
    Codex,
    Gemini,
    Dsh,
    Opencode,
    Mock,
}

/// Compute/model tier selected dynamically by `FocusGovernor` from a bubble's `Focus %`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    /// Focus >= 40%: highest-reasoning frontier model, 16ms UI stream batching.
    Frontier,
    /// Focus 15..=39%: low-latency balanced coding/tool model, 80ms batching.
    Fast,
    /// Focus 1..=14%: local on-device / economy model, 250ms batching, low OS priority.
    Local,
    /// Focus == 0% (Parked / Sediment tray): no new turns scheduled; idle processes suspended.
    Suspended,
}

/// Static & probed feature flags advertised by an adapter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessCapabilities {
    pub id: HarnessId,
    pub display_name: String,
    pub binary_path: Option<PathBuf>,
    pub supports_native_mcp_config: bool,
    pub supports_native_session_resume: bool,
    pub supports_thinking_deltas: bool,
    pub supports_live_pty_attach: bool,
    pub supports_offline_local_tier: bool,
    /// Tier -> concrete model slug mapping (overridable in user config).
    pub tier_models: BTreeMap<ModelTier, String>,
}

/// Cross-harness hydration payload supplied when starting a fresh vendor session
/// or after a mid-session Hood Latch harness hot-swap.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HydratedContext {
    /// Deterministic compact XML/Markdown projection of prior `trace.jsonl` turns.
    pub canonical_transcript: String,
    /// Active SEP-1865 MCP App views currently mounted in the bubble.
    pub active_views: Vec<ActiveViewSummary>,
    /// Current validated UiProfile digest so `minos.adapt_ui` calls avoid redundant patches.
    pub ui_profile_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveViewSummary {
    pub view_uuid: String,
    pub title: String,
    pub resource_uri: String,
    pub model_context: Option<serde_json::Value>,
}

/// Everything an adapter needs to launch or resume a single turn inside a bubble.
#[derive(Debug, Clone)]
pub struct TurnSpawnSpec {
    pub bubble_id: String,
    pub turn_id: String,
    pub prompt: String,
    pub cwd: PathBuf,
    pub tier: ModelTier,
    pub model_override: Option<String>,
    /// Opaque vendor session/thread ID if this bubble already ran a turn on *this* harness
    /// with no intervening turns on a different harness.
    pub vendor_session_id: Option<String>,
    /// Populated whenever `vendor_session_id` is `None` and prior turns exist in `trace.jsonl`.
    pub hydrated_context: Option<HydratedContext>,
    /// Holder-bound capability lease minted on `uxp-mcp-bridge` for this turn.
    pub lease: CapabilityLease,
    /// Path to `0600` synthesized `mcp_config.json` in `$XDG_RUNTIME_DIR/minos-mcp/turns/<turn_id>/`.
    pub mcp_config_path: PathBuf,
    /// Ephemeral `0700` scratch directory for adapter-specific settings wrappers.
    pub turn_runtime_dir: PathBuf,
    /// Dedicated POSIX PTY slave FD or pipe mode selection.
    pub allocate_pty: bool,
    /// Sanitized environment map (includes `MINOS_BUBBLE_ID`, `MINOS_LEASE_ID`, `MINOS_TURN_ID`).
    pub env: BTreeMap<String, String>,
}

/// Control signals sent from `minosd` / `FocusGovernor` to an in-flight turn.
#[derive(Debug, Clone)]
pub enum TurnControlSignal {
    /// Deliver user approval decision for a pending `approval.requested` gate.
    ResolveApproval {
        approval_id: String,
        approved: bool,
        updated_lease_id: Option<String>,
    },
    /// Freeze process group during the 8-second Hold-to-Pop undo window (`SIGSTOP`).
    FreezeForUndo,
    /// Resume frozen process group if user clicks Undo within 8 seconds (`SIGCONT`).
    ThawFromUndo,
    /// Graceful cancellation (`SIGTERM` to `-pgid`, escalating to `SIGKILL` after `grace_ms`).
    Terminate {
        reason: TerminateReason,
        grace_ms: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminateReason {
    UserCancel,
    BubblePopped,
    PanicRevoke,
    HarnessHotSwap,
    LeaseExpired,
    DaemonShutdown,
}

/// Normalized item emitted by an adapter prior to `seq` stamping in `TraceStore`.
#[derive(Debug, Clone)]
pub enum AdapterStreamItem {
    /// Emitted when upstream assigns or rotates its native session/thread identifier.
    VendorSessionBound { vendor_session_id: String },
    /// One of the 8 canonical `TraceEventPayload` variants.
    Trace(TraceEventPayload),
}

/// Handle returned to `minosd` for supervising an active harness turn.
pub struct HarnessTurnHandle {
    pub pid: Option<u32>,
    pub pgid: Option<i32>,
    pub pty_master_fd: Option<i32>,
    pub events_rx: mpsc::Receiver<AdapterStreamItem>,
    pub control_tx: mpsc::Sender<TurnControlSignal>,
    pub completion: oneshot::Receiver<Result<TurnExitSummary, HarnessError>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnExitSummary {
    pub exit_code: Option<i32>,
    pub vendor_session_id: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub duration_ms: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    #[error("harness '{0:?}' is suspended (Focus % == 0) and cannot start a turn")]
    Suspended(HarnessId),
    #[error("harness binary not found for '{0:?}': {1}")]
    BinaryMissing(HarnessId, String),
    #[error("capability lease error: {0}")]
    Lease(String),
    #[error("upstream wire parse error on '{harness:?}': {message}")]
    WireProtocol { harness: HarnessId, message: String },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type BoxFuture<'a, T> = Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Core contract implemented by all 6 MinOS harness adapters.
pub trait HarnessAdapter: Send + Sync + 'static {
    fn id(&self) -> HarnessId;

    /// Probe binary availability, version, auth health, and supported model tiers.
    fn probe(&self) -> BoxFuture<'_, Result<HarnessCapabilities, HarnessError>>;

    /// Resolve concrete model identifier for `tier` (respecting `model_override` if set).
    fn resolve_model(&self, tier: ModelTier, model_override: Option<&str>) -> Result<String, HarnessError>;

    /// Spawn a single turn inside an isolated POSIX process group (`setsid` / `setpgid`),
    /// returning a live normalized `AdapterStreamItem` channel and control handle.
    fn spawn_turn(&self, spec: TurnSpawnSpec) -> BoxFuture<'_, Result<HarnessTurnHandle, HarnessError>>;
}
```

### 2.2 Tier-to-Model Default Matrix

When `FocusGovernor` assigns a `ModelTier` (and no explicit `model_override` is pinned on the bubble), each adapter maps the tier as follows (user-overridable in `$XDG_CONFIG_HOME/minos/harnesses.toml`):

| Adapter (`HarnessId`) | `ModelTier::Frontier` (`Focus >= 40%`) | `ModelTier::Fast` (`Focus 15..=39%`) | `ModelTier::Local` (`Focus 1..=14%`) |
| :--- | :--- | :--- | :--- |
| **`claude-code`** | `claude-opus-4-6` | `claude-sonnet-4-6` | `claude-haiku-4-5` *(or auto-delegate to `opencode` offline)* |
| **`codex`** | `gpt-5.4` | `gpt-5.4-mini` | `codex-mini-local` *(or local `--oss` Ollama provider)* |
| **`gemini`** | `gemini-2.5-pro` | `gemini-2.5-flash` | `gemini-2.5-flash-lite` |
| **`dsh`** | `deepseek-reasoner` | `deepseek-chat` | `dsh-local` (local quantized backend on `:3080`) |
| **`opencode`** | `ollama/qwen3-coder:32b` *(or configured cloud)* | `ollama/qwen3-coder:14b` | `ollama/qwen3-coder:8b` (`127.0.0.1:11434`) |
| **`mock`** | `mock-frontier-v1` | `mock-fast-v1` | `mock-local-v1` |

---

### 2.3 Concrete Adapter Specifications & Wire Translations

#### 2.3.1 `claude-code` (`ClaudeCodeAdapter`)

- **Invocation:**
  ```bash
  claude -p \
    --verbose \
    --output-format stream-json \
    --include-partial-messages \
    --mcp-config "$TURN_RUNTIME_DIR/mcp_config.json" \
    --strict-mcp-config \
    --model "$RESOLVED_MODEL" \
    ${VENDOR_SESSION_ID:+--resume "$VENDOR_SESSION_ID"} \
    "$EFFECTIVE_PROMPT"
  ```
- **Session & Hydration:** Captures `session_id` from the initial `{"type":"system","subtype":"init","session_id":"..."}` frame. `--strict-mcp-config` guarantees `claude` ignores any unscoped global MCP servers in `~/.claude.json` and uses **only** the three lease-bound MinOS MCP servers.
- **Wire Mapping:**
  - `{"type":"system","subtype":"init","session_id":S,"model":M}` → `VendorSessionBound(S)` + `turn.start`
  - `{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":T}}}` → `thought.delta`
  - `{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":T}}}` → `message.delta`
  - `{"type":"assistant","message":{"content":[{"type":"tool_use","id":ID,"name":N,"input":ARGS}]}}` → `tool.call`
  - `{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":ID,"content":OUT,"is_error":ERR}]}}` → `tool.result`
  - `{"type":"result","subtype":"success"|"error_*","duration_ms":D,"usage":U}` → `turn.end`

#### 2.3.2 `codex` (`CodexAdapter`)

- **Invocation:**
  ```bash
  codex exec \
    --json \
    --skip-git-repo-check \
    -C "$BUBBLE_CWD" \
    -m "$RESOLVED_MODEL" \
    -c 'mcp_servers.uxp-mcp-bridge={command="uxp-mcp-bridge",args=["--connect-mcp-socket"],env={MINOS_LEASE_ID="'"$MINOS_LEASE_ID"'",MINOS_BUBBLE_ID="'"$MINOS_BUBBLE_ID"'"}}' \
    -c 'mcp_servers.minos-shell={command="minosctl",args=["mcp-stdio","minos-shell"]}' \
    -c 'mcp_servers.minos-genui={command="minosctl",args=["mcp-stdio","minos-genui"]}' \
    ${VENDOR_SESSION_ID:+resume "$VENDOR_SESSION_ID"} \
    "$EFFECTIVE_PROMPT"
  ```
  *(For `ModelTier::Local` when offline, passes `--oss` pointing at `127.0.0.1:11434`.)*
- **Wire Mapping:**
  - `{"type":"thread.started","thread_id":T}` + `{"type":"turn.started"}` → `VendorSessionBound(T)` + `turn.start`
  - `{"type":"item.updated"|"item.completed","item":{"type":"reasoning","text":T}}` → `thought.delta` (diffed incrementally by byte offset per `item.id`)
  - `{"type":"item.updated"|"item.completed","item":{"type":"agent_message","text":T}}` → `message.delta`
  - `{"type":"item.started","item":{"id":ID,"type":"mcp_tool_call"|"command_execution",...}}` → `tool.call`
  - `{"type":"item.completed","item":{"id":ID,"type":"mcp_tool_call"|"command_execution","status":S,...}}` → `tool.result`
  - `{"type":"turn.completed","usage":U}` / `{"type":"turn.failed","error":E}` → `turn.end`

#### 2.3.3 `gemini` (`GeminiAdapter`)

- **Invocation:**
  `GeminiAdapter` writes a `0600` isolated settings file at `$TURN_RUNTIME_DIR/gemini-settings.json` containing `{"mcpServers": ...}` (identical to `mcp_config.json`) and exports `GEMINI_CLI_SYSTEM_SETTINGS_PATH="$TURN_RUNTIME_DIR/gemini-settings.json"` so only lease-scoped MCP servers load:
  ```bash
  GEMINI_CLI_SYSTEM_SETTINGS_PATH="$TURN_RUNTIME_DIR/gemini-settings.json" \
  gemini \
    --output-format stream-json \
    --model "$RESOLVED_MODEL" \
    ${VENDOR_SESSION_ID:+--resume "$VENDOR_SESSION_ID"} \
    -p "$EFFECTIVE_PROMPT"
  ```
- **Wire Mapping:**
  - `{"type":"init","session_id":S,"model":M}` → `VendorSessionBound(S)` + `turn.start`
  - `{"type":"thought","delta":T}` (or `{"type":"message","role":"assistant","thought":true,"content":T}`) → `thought.delta`
  - `{"type":"message","role":"assistant","delta":true,"content":T}` → `message.delta`
  - `{"type":"tool_use","tool_id":ID,"tool_name":N,"parameters":ARGS}` → `tool.call`
  - `{"type":"tool_result","tool_id":ID,"status":S,"output":OUT}` → `tool.result`
  - `{"type":"result","status":S,"stats":U}` → `turn.end`

#### 2.3.4 `dsh` (`DshAdapter` — DeepSeek Harness HTTP/SSE & CLI Stream)

`DshAdapter` supports dual local transports to integrate cleanly with MinOS's machine-local DeepSeek Harness service:
1. **Loopback HTTP/1.1 + SSE Mode (Preferred when `127.0.0.1:3080` daemon is warm):**
   - `POST http://127.0.0.1:3080/api/v1/turns` with `Accept: text/event-stream` and JSON body `{ "session_id": vendor_session_id, "model": resolved_model, "cwd": cwd, "prompt": effective_prompt, "mcp_config_path": mcp_config_path, "env": { "MINOS_BUBBLE_ID": ..., "MINOS_LEASE_ID": ... } }`.
   - Never binds or probes non-loopback interfaces; strictly enforces `127.0.0.1` loopback boundary.
2. **Subprocess CLI Stream Fallback (Cold / Standalone Mode):**
   ```bash
   dsh run \
     --format jsonl \
     --mcp-config "$TURN_RUNTIME_DIR/mcp_config.json" \
     --model "$RESOLVED_MODEL" \
     ${VENDOR_SESSION_ID:+--session "$VENDOR_SESSION_ID"} \
     --prompt "$EFFECTIVE_PROMPT"
   ```
- **Wire Mapping (SSE `event:` / CLI JSONL `type`):**
  - `turn_start` (`{"session_id":S,"model":M}`) → `VendorSessionBound(S)` + `turn.start`
  - `reasoning_delta` (`{"delta":T}` from `reasoning_content`) → `thought.delta`
  - `content_delta` (`{"delta":T}`) → `message.delta`
  - `tool_call` (`{"call_id":ID,"name":N,"arguments":ARGS}`) → `tool.call`
  - `tool_result` (`{"call_id":ID,"output":OUT,"is_error":ERR}`) → `tool.result`
  - `approval_required` (`{"approval_id":A,"tool":N,"scope":SC,"reason":R}`) → `approval.requested`
  - `turn_end` (`{"status":S,"usage":U}`) → `turn.end`

#### 2.3.5 `opencode` (`OpencodeAdapter` — OpenCode CLI & Built-in Local Ollama / OpenAI-Compatible Runner)

`OpencodeAdapter` provides first-class local and air-gapped execution (`ModelTier::Local` or explicit user selection):
1. **`opencode` CLI Mode** (when `opencode` binary is present in `/nix/store` or `PATH`):
   ```bash
   OPENCODE_CONFIG="$TURN_RUNTIME_DIR/opencode.json" \
   opencode run \
     --format json \
     --model "$RESOLVED_MODEL" \
     ${VENDOR_SESSION_ID:+--session "$VENDOR_SESSION_ID"} \
     "$EFFECTIVE_PROMPT"
   ```
   where `$TURN_RUNTIME_DIR/opencode.json` (`0600`) configures `mcp` entries pointing solely to `uxp-mcp-bridge`, `minos-shell`, and `minos-genui`.
2. **Native OpenAI-Compatible / Ollama MCP Loop Fallback** (when `opencode` CLI is absent, directly targeting `http://127.0.0.1:11434/v1/chat/completions` or configured local `base_url`):
   - `minos-harness` runs an in-process streaming SSE tool-calling loop over the three spawned MCP stdio servers (`tools/list` → OpenAI `tools` array → streaming `delta.reasoning` / `delta.content` / `delta.tool_calls` → MCP `tools/call`), guaranteeing MinOS works 100% offline with any local `llama.cpp` or `ollama` daemon with zero external CLI dependencies.

#### 2.3.6 `mock` (`MockAdapter` — Deterministic Offline Test & Simulation Harness)

- **Purpose:** Powers `cargo test --workspace`, `nix flake check` (networkless build sandboxes), UI shader/layout stress-testing in AgentShell, and deterministic CI verification of approval gates, UI guardrails, and Panic Revoke.
- **Driver Modes:**
  1. **Directive DSL in Prompt:** Prompts prefixed with `mock://` (e.g., `mock://emit-lens?kind=chart`, `mock://adapt-ui?preset=calm-paper`, `mock://trigger-consent?domain=comms`, `mock://hang-ms=30000`) deterministically emit scripted multi-step sequences with configurable inter-token delays.
  2. **Fixture Replay:** Setting `MINOS_MOCK_SCRIPT=/path/to/fixture.jsonl` replays exact `AdapterStreamItem` frames while still invoking live `uxp-mcp-bridge`, `minos-shell`, and `minos-genui` MCP tools against an in-process or temp-socket `PolicyEngine`.

### 2.4 Unified Wire-to-`TraceEvent` Translation Table

| Canonical `TraceEvent` | `claude-code` (`stream-json`) | `codex` (`exec --json`) | `gemini` (`stream-json`) | `dsh` (SSE / JSONL) | `opencode` (JSON / `/v1/chat`) | MCP / Daemon Sideband |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **`turn.start`** | `system` (`subtype: "init"`) | `thread.started` + `turn.started` | `init` | `turn_start` | `session.start` / HTTP `200` stream open | Emitted immediately on spawn if upstream buffers init |
| **`thought.delta`** | `stream_event` → `thinking_delta` | `item.updated` (`type: "reasoning"`) | `thought` (`delta`) | `reasoning_delta` (`reasoning_content`) | `part.reasoning` / `delta.reasoning` | — |
| **`message.delta`** | `stream_event` → `text_delta` | `item.updated` (`type: "agent_message"`) | `message` (`role: "assistant", delta: true`) | `content_delta` | `part.text` / `delta.content` | — |
| **`tool.call`** | `assistant` → `content[].tool_use` | `item.started` (`mcp_tool_call` / `command_execution`) | `tool_use` | `tool_call` | `part.tool_call` / `delta.tool_calls` | Normalized MCP server prefix stripped to canonical tool ID |
| **`tool.result`** | `user` → `content[].tool_result` | `item.completed` (`mcp_tool_call` / `command_execution`) | `tool_result` | `tool_result` | `part.tool_result` / MCP `tools/call` reply | Truncates inline preview > 256 KiB to content-addressed artifact ref |
| **`approval.requested`** | Permission hook / MCP `-32001` | `approval_requested` / MCP `-32001` | Tool confirm event / MCP `-32001` | `approval_required` / MCP `-32001` | Permission prompt / MCP `-32001` | Authoritatively emitted by `minosd` MCP relay on `uxp-mcp-bridge` `-32001` (`consent_required`) |
| **`ui.adapted`** | *(via `minos-genui` tool)* | *(via `minos-genui` tool)* | *(via `minos-genui` tool)* | *(via `minos-genui` tool)* | *(via `minos-genui` tool)* | Authoritatively emitted by `minosd` when `GuardrailValidator` commits or rolls back a `UiProfile` patch |
| **`turn.end`** | `result` (`success` / `error_*`) | `turn.completed` / `turn.failed` | `result` | `turn_end` | `session.idle` / `[DONE]` | Synthesized by `minos-harness` on `SIGTERM`, `PanicRevoke`, or `BubblePopped` |

---

## 3. Canonical 8-Event `TraceEvent` JSONL Schema (`trace.jsonl`)

Every bubble owns an append-only UTF-8 newline-delimited JSON file at:

```text
$XDG_STATE_HOME/minos/bubbles/<bubble_id>/trace.jsonl   (mode 0600)
```

### 3.1 Storage & Framing Invariants

1. **Closed 8-Variant Sum Type:** Only the 8 canonical `type` discriminators (`turn.start`, `thought.delta`, `message.delta`, `tool.call`, `tool.result`, `approval.requested`, `ui.adapted`, `turn.end`) may appear in `trace.jsonl`. Vendor-specific diagnostics must be mapped into these 8 variants or dropped.
2. **Strict Monotonic Sequence (`seq`):** `seq` starts at `1` per bubble and increments by `1` with no gaps. Subscribers (`minosd.subscribe`, WebSocket `/ws`, `minosctl trace --from-seq N`) use `seq` as a lossless resume cursor.
3. **Bounded Line Length:** Every serialized JSONL line (including `\n`) MUST be `<= 4,194,304` bytes (`uxp_mcp_bridge::mcp::MAX_LINE_BYTES = 4 MiB`). Oversized tool outputs store full bytes under `$XDG_STATE_HOME/minos/bubbles/<bubble_id>/blobs/<blake3>.bin` and inline a 32 KiB preview plus `blob_cid`.
4. **Crash-Safe Recovery:** Lines are written with a single buffered `write_all` ending in `\n` on an `O_APPEND` file descriptor. On `minosd` startup, if the final line lacks a trailing `\n` or fails JSON parsing (power loss mid-write), `TraceStore` truncates back to the last valid `\n` boundary before assigning the next `seq`.

### 3.2 Rust Schema Definitions

```rust
use serde::{Deserialize, Serialize};
use uxp_mcp_bridge::policy::{ConsentTier, ToolDomain};
use crate::{HarnessId, ModelTier};

pub const TRACE_SCHEMA_VERSION: u8 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceEvent {
    /// Schema version (always `1`).
    pub v: u8,
    /// Strictly monotonic 1-based sequence number within this bubble.
    pub seq: u64,
    /// Unix epoch timestamp in milliseconds.
    pub ts_ms: u64,
    /// Stable UUIDv7 / slug of the owning bubble.
    pub bubble_id: String,
    /// Stable UUIDv7 of the turn within the bubble.
    pub turn_id: String,
    /// Harness executing this turn.
    pub harness: HarnessId,
    /// Effective `ModelTier` at emission time.
    pub tier: ModelTier,
    /// Flattened `type` + `data` payload (the 8 canonical event types).
    #[serde(flatten)]
    pub payload: TraceEventPayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum TraceEventPayload {
    #[serde(rename = "turn.start")]
    TurnStart {
        model: String,
        lease_id: String,
        focus_pct: u8,
        cwd: String,
        prompt: String,
        hydrated_from_swap: bool,
        vendor_session_id: Option<String>,
    },

    #[serde(rename = "thought.delta")]
    ThoughtDelta {
        delta: String,
    },

    #[serde(rename = "message.delta")]
    MessageDelta {
        delta: String,
    },

    #[serde(rename = "tool.call")]
    ToolCall {
        call_id: String,
        /// MCP server name (`uxp-mcp-bridge`, `minos-shell`, `minos-genui`, or harness built-in).
        server: String,
        tool_name: String,
        domain: Option<ToolDomain>,
        peer: String,
        arguments: serde_json::Value,
    },

    #[serde(rename = "tool.result")]
    ToolResult {
        call_id: String,
        tool_name: String,
        is_error: bool,
        duration_ms: u64,
        output: serde_json::Value,
        /// Present if `output` exceeded inline threshold and was spilled to CAS blob storage.
        blob_cid: Option<String>,
        /// Optional SEP-1865 view UUID if this tool mounted/updated a Generative UI frame.
        view_uuid: Option<String>,
    },

    #[serde(rename = "approval.requested")]
    ApprovalRequested {
        approval_id: String,
        call_id: String,
        tool_name: String,
        domain: ToolDomain,
        peer: String,
        rids: Vec<String>,
        consent_tier: ConsentTier,
        requested_scope: String,
        reason: String,
        /// Resolution stamped when user approves/denies or gate expires (`pending` initially).
        status: ApprovalStatus,
    },

    #[serde(rename = "ui.adapted")]
    UiAdapted {
        adaptation_id: String,
        /// `"user"` or `"agent:<bubble_id>"`.
        actor: String,
        action: UiAdaptAction,
        reason: String,
        patch: serde_json::Value,
        /// Snapshot index in `minosd` rollback ring buffer.
        history_revision: u64,
        /// Contrast & guardrail verification metrics computed by `GuardrailValidator`.
        wcag_primary_void_ratio: f32,
        wcag_primary_surface_ratio: f32,
    },

    #[serde(rename = "turn.end")]
    TurnEnd {
        status: TurnEndStatus,
        duration_ms: u64,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        error_message: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
    AbortedPanicRevoke,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiAdaptAction {
    ApplyPatch,
    Rollback,
    ResetSafeMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndStatus {
    Completed,
    Failed,
    Cancelled,
    Popped,
    RevokedPanic,
    SwappedHarness,
}
```

### 3.3 Normative JSONL Wire Examples (All 8 Canonical Events)

```json
{"v":1,"seq":1,"ts_ms":1766176340100,"bubble_id":"bub-0193df8a","turn_id":"trn-0193df8b","harness":"claude-code","tier":"frontier","type":"turn.start","data":{"model":"claude-opus-4-6","lease_id":"lse-9f41c2","focus_pct":60,"cwd":"/home/carlo/Projects/brand","prompt":"Dial Mom on my phone and switch the workspace to a calm light paper theme.","hydrated_from_swap":false,"vendor_session_id":"9c4f2a10-6b88-4e21-9b22-0e4a91a20111"}}
{"v":1,"seq":2,"ts_ms":1766176340310,"bubble_id":"bub-0193df8a","turn_id":"trn-0193df8b","harness":"claude-code","tier":"frontier","type":"thought.delta","data":{"delta":"I need to invoke `comms.telephony.dial` on `@phone` (which requires user confirmation) and `minos.adapt_ui` with `calm-paper`."}}
{"v":1,"seq":3,"ts_ms":1766176340520,"bubble_id":"bub-0193df8a","turn_id":"trn-0193df8b","harness":"claude-code","tier":"frontier","type":"tool.call","data":{"call_id":"toolu_01A","server":"minos-genui","tool_name":"minos.adapt_ui","domain":null,"peer":"local","arguments":{"reason":"User requested calm light paper theme","patch":{"theme_mode":"light","shader_preset":"calm-paper","palette":{"bg_void":"#F7F4EB","surface_glass":"#EFECE2CC","text_primary":"#1C1B18","text_secondary":"#4E4B42","accent_primary":"#2B5B84","accent_secondary":"#7A5C3E"}}}}}
{"v":1,"seq":4,"ts_ms":1766176340535,"bubble_id":"bub-0193df8a","turn_id":"trn-0193df8b","harness":"claude-code","tier":"frontier","type":"ui.adapted","data":{"adaptation_id":"uia-0042","actor":"agent:bub-0193df8a","action":"apply_patch","reason":"User requested calm light paper theme","patch":{"theme_mode":"light","shader_preset":"calm-paper"},"history_revision":12,"wcag_primary_void_ratio":14.82,"wcag_primary_surface_ratio":13.61}}
{"v":1,"seq":5,"ts_ms":1766176340540,"bubble_id":"bub-0193df8a","turn_id":"trn-0193df8b","harness":"claude-code","tier":"frontier","type":"tool.result","data":{"call_id":"toolu_01A","tool_name":"minos.adapt_ui","is_error":false,"duration_ms":20,"output":{"applied":true,"history_revision":12},"blob_cid":null,"view_uuid":null}}
{"v":1,"seq":6,"ts_ms":1766176340790,"bubble_id":"bub-0193df8a","turn_id":"trn-0193df8b","harness":"claude-code","tier":"frontier","type":"tool.call","data":{"call_id":"toolu_02B","server":"uxp-mcp-bridge","tool_name":"comms.telephony.dial","domain":"comms","peer":"phone","arguments":{"target":"Mom","_minos":{"peer":"phone"}}}}
{"v":1,"seq":7,"ts_ms":1766176340805,"bubble_id":"bub-0193df8a","turn_id":"trn-0193df8b","harness":"claude-code","tier":"frontier","type":"approval.requested","data":{"approval_id":"apr-77c1","call_id":"toolu_02B","tool_name":"comms.telephony.dial","domain":"comms","peer":"phone","rids":[],"consent_tier":"require_confirm","requested_scope":"confirm:comms.telephony.dial@phone","reason":"'comms.telephony.dial' requires explicit user confirmation","status":"pending"}}
{"v":1,"seq":8,"ts_ms":1766176344120,"bubble_id":"bub-0193df8a","turn_id":"trn-0193df8b","harness":"claude-code","tier":"frontier","type":"tool.result","data":{"call_id":"toolu_02B","tool_name":"comms.telephony.dial","is_error":false,"duration_ms":3330,"output":{"dialed":"Mom","peer":"phone"},"blob_cid":null,"view_uuid":null}}
{"v":1,"seq":9,"ts_ms":1766176344600,"bubble_id":"bub-0193df8a","turn_id":"trn-0193df8b","harness":"claude-code","tier":"frontier","type":"message.delta","data":{"delta":"Switched to the Calm Paper light theme and started the call to Mom on your phone."}}
{"v":1,"seq":10,"ts_ms":1766176344710,"bubble_id":"bub-0193df8a","turn_id":"trn-0193df8b","harness":"claude-code","tier":"frontier","type":"turn.end","data":{"status":"completed","duration_ms":4610,"input_tokens":1420,"output_tokens":198,"error_message":null}}
```

---

## 4. `FocusGovernor`: Attention-Proportional Scheduling & Lifecycle

In MinOS, spatial/visual sizing and compute allocation are unified under a single conserved room budget: **`Focus %` (`0..=100`)**. Enlarging a bubble in AgentShell (or focusing an Action Card in `minos-launcher`) gives it both visual prominence and frontier reasoning horsepower; shrinking or parking bubbles automatically down-tiers their model selection, coalesces high-frequency delta wakeups, and suspends idle processes.

### 4.1 Room Focus Budget Conservation

Across all bubbles $B$ in an active Room:

$$\sum_{b \in B_{\text{active}}} \text{focus\_pct}(b) \le 100, \qquad \text{focus\_pct}(b) \in \{0, 1, \dots, 100\}$$

- **Active Window (`max_active_bubbles` in `UiProfile`, `3..=12`, default `6`):** At most `max_active_bubbles` hold `focus_pct >= 1`. When a new bubble spawns and exceeds `max_active_bubbles`, the least-recently-interacted unlocked bubble has its `focus_pct` set to `0%` and slides into the **Sediment Archive Tray** (`ModelTier::Suspended`).
- **Proportional Rebalancing:** When the user drags a bubble's size handle (or calls `minosd.bubble.set_focus`) to set bubble $k$ to $f_k \in [1, 100]$, remaining unlocked active bubbles scale proportionally to fit $100 - f_{\text{pinned}} - f_k$ using largest-remainder integer rounding so the room sum never exceeds `100`.

### 4.2 `Focus %` → `ModelTier`, Stream Batching & OS Priority Mapping

| `Focus %` Range | `ModelTier` | Stream Coalescing Window | Max Concurrent Turns | OS Process Scheduling | Mid-Turn Re-Focus Behavior |
| :---: | :--- | :---: | :---: | :--- | :--- |
| **`40% ..= 100%`** | **`ModelTier::Frontier`** | **`16 ms`** (~60 Hz smooth token streaming) | `1` active + interactive sub-tools | `nice 0` (normal interactive priority) | Immediate `16 ms` flush cadence; next turn uses `Frontier` model. |
| **`15% ..= 39%`** | **`ModelTier::Fast`** | **`80 ms`** (~12.5 Hz coalesced chunks) | `1` active | `nice +5` | Coalesces consecutive `thought.delta` / `message.delta` frames within `80 ms` before broadcasting over `/ws` & `minosd.subscribe`. |
| **`1% ..= 14%`** | **`ModelTier::Local`** | **`250 ms`** (4 Hz background digest) | `1` active (queued behind `Frontier`/`Fast` if local GPU saturated) | `nice +10`, `IOPRIO_CLASS_BE` | Coalesces deltas over `250 ms`; routes next turn to local/economy model (`opencode`/Ollama or lite tier). |
| **`0%` (Parked)** | **`ModelTier::Suspended`** | **Terminal-only** (no delta broadcasts; only `approval.requested` / `turn.end`) | **`0`** (new `turn.start` rejected with `HarnessError::Suspended`) | Idle harness workers parked; active turn completes or pauses at next tool boundary | Raising `Focus % >= 1%` restores live streaming from `trace.jsonl` `seq` cursor immediately. |

> **Important Distinction (`trace.jsonl` vs UI Broadcast Batching):** `TraceStore` records canonical events to disk without loss; the batching window (`16 ms` / `80 ms` / `250 ms`) merges adjacent `thought.delta` strings and adjacent `message.delta` strings **before** flushing both to `trace.jsonl` and `minosd.subscribe` / `/ws`, cutting JSON-RPC frame churn and WebView DOM thrashing by 10–15× on background peripheral bubbles while always flushing `tool.call`, `tool.result`, `approval.requested`, `ui.adapted`, and `turn.end` with **0 ms delay**.

### 4.3 `FocusGovernor` Rust Interface

```rust
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TierPolicy {
    pub tier: ModelTier,
    pub delta_batch_window: Duration,
    pub nice_increment: i32,
    pub allow_new_turns: bool,
}

pub struct FocusGovernor;

impl FocusGovernor {
    pub const fn classify(focus_pct: u8) -> TierPolicy {
        match focus_pct {
            40..=u8::MAX => TierPolicy {
                tier: ModelTier::Frontier,
                delta_batch_window: Duration::from_millis(16),
                nice_increment: 0,
                allow_new_turns: true,
            },
            15..=39 => TierPolicy {
                tier: ModelTier::Fast,
                delta_batch_window: Duration::from_millis(80),
                nice_increment: 5,
                allow_new_turns: true,
            },
            1..=14 => TierPolicy {
                tier: ModelTier::Local,
                delta_batch_window: Duration::from_millis(250),
                nice_increment: 10,
                allow_new_turns: true,
            },
            0 => TierPolicy {
                tier: ModelTier::Suspended,
                delta_batch_window: Duration::MAX,
                nice_increment: 15,
                allow_new_turns: false,
            },
        }
    }
}
```

### 4.4 Hold-to-Pop Process Lifecycle (8-Second Undo Window + Graceful `SIGTERM`)

Dismissing ("popping") a bubble in AgentShell or `minos-launcher` uses a **Hold-to-Pop** gesture (`450 ms` press-and-hold or `minosd.bubble.pop`) paired with an **8,000 ms non-destructive Undo window** so accidental pops never lose an active PTY build or half-written reasoning trace, while still halting side effects immediately at the moment of the pop.

```mermaid
stateDiagram-v2
    [*] --> Active: Bubble Created (Focus 1..100%)
    Active --> HoldingPop: Pointer/Key Hold (0..450ms)
    HoldingPop --> Active: Released < 450ms (Cancelled)
    HoldingPop --> PendingUndo: Hold >= 450ms (Pop Triggered at t = 0.0s)

    state PendingUndo {
        [*] --> Frozen: 1. Pause MCP tool dispatch gate\n2. killpg(-pgid, SIGSTOP)\n3. Collapse bubble to 8s Undo Toast\n4. Reclaim Focus % tentatively
    }

    PendingUndo --> Active: User clicks "Undo" (t < 8.0s)\n1. killpg(-pgid, SIGCONT)\n2. Unpause MCP gate & restore Focus %

    PendingUndo --> Reaping: Undo timer expires (t = 8.0s)
    state Reaping {
        [*] --> SigTerm: 1. Revoke Lease on uxp-mcp-bridge\n2. killpg(-pgid, SIGCONT) + killpg(-pgid, SIGTERM)\n3. Close stdin & MCP stdio pipes
        SigTerm --> Exited: Process group exits < 2.0s
        SigTerm --> SigKill: Still alive at t = 10.0s -> killpg(-pgid, SIGKILL)
        SigKill --> Exited
    }
    Exited --> Tombstoned: Append turn.end (status = "popped")\nClose PTY master & unlink turn runtime dir
    Tombstoned --> [*]
```

#### Step-by-Step Timing Contract on Hold-to-Pop

1. **`t = 0 ms` (Pop Committed, 8s Undo Window Starts):**
   - `minosd` transitions the bubble state to `PendingPopUndo { deadline_ms: now + 8000 }`.
   - The in-daemon MCP relay gate for `bubble_id` enters **Hold-Freeze**: any new incoming `tools/call` from the subprocess blocks in memory before reaching `uxp-mcp-bridge` or `minos-shell`.
   - If a harness process group (`pgid`) or bubble shell PTY child is running, `minos-harness` sends `killpg(-pgid, SIGSTOP)` to freeze CPU/filesystem activity immediately while keeping memory and PTY state intact.
   - `minosd` emits `bubble.pop_pending` (with `undo_expires_at_ms`); AgentShell / `minos-launcher` collapses the bubble into an **Undo Pop (8s)** toast pill.
2. **If `minosd.bubble.undo_pop` arrives before `t = 8,000 ms`:**
   - `minos-harness` sends `killpg(-pgid, SIGCONT)`, unfreezes the MCP relay gate, restores the bubble's previous `Focus %` (rebalancing peers), and emits `bubble.restored`. Zero tokens, PTY state, or open SEP-1865 lenses are lost.
3. **At `t = 8,000 ms` (Undo Window Expires → Graceful `SIGTERM`):**
   - `minos-harness` immediately sends `ControlRequest::RevokeLease { lease_id }` to `uxp-mcp-bridge.sock` so no late tool call can ever authorize.
   - Sends `killpg(-pgid, SIGCONT)` followed atomically by `killpg(-pgid, SIGTERM)` (POSIX requires `SIGCONT` so a `SIGSTOP`ped process group can run its `SIGTERM` cleanup handlers) and closes child `stdin`.
   - Waits up to **`2,000 ms`** (`t = 10,000 ms`) for the process group to exit cleanly.
4. **At `t = 10,000 ms` (Hard Escalation Deadline):**
   - Any surviving processes in `-pgid` receive `killpg(-pgid, SIGKILL)` and `waitpid` reaps all children (zero zombies).
   - `TraceStore` appends `turn.end` with `status: "popped"`, closes the bubble's PTY master FD, and deletes `$XDG_RUNTIME_DIR/minos-mcp/turns/<turn_id>/`.

---

## 5. UXP Capability Lease Integration & Dynamic MCP Synthesis

### 5.1 Shared `PolicyEngine` Topology (Zero Split-Brain Guarantee)

`uxp-mcp-bridge --daemon` runs once per logged-in user session and binds two `0600` sockets inside `$XDG_RUNTIME_DIR/minos-mcp/` (`0700`):
1. **`uxp-mcp-bridge.sock`** (`ControlRequest` / `ControlResponse` newline-delimited JSON) — spoken by `minosd`, `minos-launcher`, and `cosmic-applet-uxp`.
2. **`uxp-mcp-bridge.mcp.sock`** (standard MCP JSON-RPC 2.0 `initialize`, `tools/list`, `tools/call`) — backed by the **exact same in-memory `Arc<PolicyEngine>`**.

Because external CLIs (`claude`, `codex`, `gemini`, `dsh`, `opencode`) expect to launch stdio MCP commands from `mcp_config.json`, `minosd` configures each stdio MCP entry to invoke lightweight stdio-to-Unix-socket relays (`minosctl mcp-stdio <target>`) rather than standalone `PolicyEngine` instances. Every tool call from every harness therefore traverses the single authoritative `PolicyEngine` monitored by `cosmic-applet-uxp`.

### 5.2 Per-Turn Holder-Bound Lease Minting

Before `HarnessAdapter::spawn_turn` executes, `minos-harness::lease::LeaseManager` mints a turn-scoped `CapabilityLease` over `$XDG_RUNTIME_DIR/minos-mcp/uxp-mcp-bridge.sock`:

```rust
use uxp_mcp_bridge::control::{ControlClient, ControlRequest, ControlResponse, ControlTransport};
use uxp_mcp_bridge::policy::{CapabilityLease, ToolDomain, unix_now};

pub fn mint_turn_lease(
    ctrl: &ControlClient,
    bubble_id: &str,
    turn_id: &str,
    harness: HarnessId,
    scope: &BubbleScopePolicy,
) -> Result<CapabilityLease, HarnessError> {
    let lease_id = format!("lse-{bubble_id}-{turn_id}");
    let lease = CapabilityLease {
        lease_id: lease_id.clone(),
        // Displayed verbatim in `cosmic-applet-uxp` Active AI Leases list:
        principal: format!("bubble:{bubble_id} ({harness:?})"),
        allowed_domains: scope.allowed_domains.clone(), // Default: [Sys, Fabric, Craft]; Comms/Pim gated
        allowed_peers: scope.allowed_peers.clone(),     // Default: ["local"] unless @<peer> granted
        allowed_tools: scope.allowed_tools.clone(),     // Default: ["*"] within allowed_domains
        rid_prefixes: scope.rid_prefixes.clone(),       // Scoped strictly to bubble's ux:// workspace RID
        expires_at_unix: unix_now() + scope.ttl_secs,   // Default: 900s (15 min), auto-renewed while turn active
        remaining_calls: scope.max_calls_per_turn,      // Default: Some(128)
    };

    match ctrl.send(&ControlRequest::GrantLease { lease: lease.clone() })? {
        ControlResponse::Ok { .. } => Ok(lease),
        ControlResponse::Error { message } => Err(HarnessError::Lease(message)),
        other => Err(HarnessError::Lease(format!("unexpected control reply: {other:?}"))),
    }
}
```

#### Environment Variables Injected Into Harness & MCP Relay Processes

| Variable | Example Value | Purpose |
| :--- | :--- | :--- |
| `MINOS_BUBBLE_ID` | `bub-0193df8a` | Identifies owning bubble to `minosd`, `minos-shell`, and `minos-genui`, and stamps `actor: "agent:<bubble_id>"` on `UiProfile` patches. |
| `MINOS_TURN_ID` | `trn-0193df8b` | Correlates out-of-band MCP sideband events (`approval.requested`, `ui.adapted`) to the active turn in `trace.jsonl`. |
| `MINOS_LEASE_ID` | `lse-bub-0193df8a-trn-0193df8b` | Holder-bound `CapabilityLease` token automatically injected into `_minos.lease_id` by the `uxp-mcp-bridge` stdio relay. |
| `MINOS_DAEMON_SOCK` | `/run/user/1000/minos-mcp/minosd.sock` | Unix domain socket used by `minosctl mcp-stdio` relays. |
| `MINOS_MCP_SOCK` | `/run/user/1000/minos-mcp/uxp-mcp-bridge.mcp.sock` | Live `uxp-mcp-bridge --daemon` MCP Unix socket. |
| `MINOS_NO_CONTROL_SOCK` | `1` | Defensive guard ensuring any direct `uxp-mcp-bridge` invocation never attempts to rebind `uxp-mcp-bridge.sock`. |

### 5.3 Dynamic `mcp_config.json` Synthesis

For every turn, `McpConfigSynthesizer` creates `$XDG_RUNTIME_DIR/minos-mcp/turns/<turn_id>/` (`0700`) and writes `mcp_config.json` (`0600`) injecting the **three canonical MinOS MCP servers**:

```json
{
  "mcpServers": {
    "uxp-mcp-bridge": {
      "command": "/run/current-system/sw/bin/minosctl",
      "args": ["mcp-stdio", "uxp-mcp-bridge"],
      "env": {
        "MINOS_BUBBLE_ID": "bub-0193df8a",
        "MINOS_TURN_ID": "trn-0193df8b",
        "MINOS_LEASE_ID": "lse-bub-0193df8a-trn-0193df8b",
        "MINOS_DAEMON_SOCK": "/run/user/1000/minos-mcp/minosd.sock",
        "MINOS_MCP_SOCK": "/run/user/1000/minos-mcp/uxp-mcp-bridge.mcp.sock",
        "MINOS_NO_CONTROL_SOCK": "1"
      }
    },
    "minos-shell": {
      "command": "/run/current-system/sw/bin/minosctl",
      "args": ["mcp-stdio", "minos-shell"],
      "env": {
        "MINOS_BUBBLE_ID": "bub-0193df8a",
        "MINOS_TURN_ID": "trn-0193df8b",
        "MINOS_LEASE_ID": "lse-bub-0193df8a-trn-0193df8b",
        "MINOS_DAEMON_SOCK": "/run/user/1000/minos-mcp/minosd.sock"
      }
    },
    "minos-genui": {
      "command": "/run/current-system/sw/bin/minosctl",
      "args": ["mcp-stdio", "minos-genui"],
      "env": {
        "MINOS_BUBBLE_ID": "bub-0193df8a",
        "MINOS_TURN_ID": "trn-0193df8b",
        "MINOS_LEASE_ID": "lse-bub-0193df8a-trn-0193df8b",
        "MINOS_DAEMON_SOCK": "/run/user/1000/minos-mcp/minosd.sock"
      }
    }
  }
}
```

#### Responsibilities of the Three Injected MCP Servers

1. **`uxp-mcp-bridge`:**
   - Exposes `sys.*`, `fabric.*`, `pim.*`, `comms.*`, `craft.*`, and `cosmic.*` tools.
   - `minosctl mcp-stdio uxp-mcp-bridge` overwrites/injects `arguments._minos.lease_id = $MINOS_LEASE_ID` on every outbound `tools/call` before forwarding over `uxp-mcp-bridge.mcp.sock`, preventing a prompt-injected model from spoofing another bubble's `lease_id`.
   - **Inline Consent Escalation (`-32001`):** When `uxp-mcp-bridge` returns JSON-RPC error `-32001` (`data.kind == "consent_required"`, `requested_scope`), the relay **pauses** before returning the error to the LLM, notifies `minosd` to emit `TraceEvent::ApprovalRequested` (`status: "pending"`), and waits on the Trusted Approval Gate card (in AgentShell or `minos-launcher`).
     - If the user **Approves**: `minosd` widens the turn's `CapabilityLease` via `ControlRequest::GrantLease` (or sets `_minos.confirmed = true` for `ConsentTier::RequireConfirm` actions) and transparently retries the `tools/call` so the harness receives a seamless MCP result without failing the turn.
     - If the user **Denies**: the relay returns the `-32003` (`capability_denied`) error to the harness.
2. **`minos-shell`:**
   - Exposes workspace-confined command execution (`shell.exec`, `shell.pty_write`, `shell.pty_snapshot`) routed directly through the bubble's own supervised POSIX PTY inside `minosd` (so commands run by the agent appear live in the bubble's `>_ Shell` Hood Latch terminal and remain subject to `MINOS_LEASE_ID` revocation and `rid_prefixes` path confinement).
3. **`minos-genui`:**
   - Exposes SEP-1865 Generative UI & Guarded Personalization tools:
     - `minos.render_lens` / `minos.update_lens`: registers origin-isolated SEP-1865 MCP App HTML (`text/html;profile=mcp-app`) mounted at `http://127.0.0.1:4319/frame/<view_uuid>` (and `http://<view_uuid>.views.localhost:4319/frame`) with strict CSP (`default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:;` widened only by validated `_meta.ui.csp` origins) and the embedded `window.McpExtApps` SDK shim.
     - `minos.adapt_ui` / `minos.rollback_ui`: submits a `UiProfile` patch stamped with `actor = "agent:<MINOS_BUBBLE_ID>"`. `minosd` runs `GuardrailValidator` (enforcing WCAG AA contrast `>= 4.5` primary / `>= 3.0` secondary, CSS injection sanitization, numeric bounds, and non-bypassable OS chrome & shortcut reservation) before committing and emitting `TraceEvent::UiAdapted`.

### 5.4 Instant Teardown on `cosmic-applet-uxp` Panic Revoke

Middle-clicking the `⚡` pill in `cosmic-applet-uxp` (or clicking **Panic Revoke** in AgentShell's protected Trust Anchor bar, or running `minosctl panic-revoke`) triggers an immediate, deterministic system-wide halt of all active agent execution across **both** COSMIC and AgentShell:

```mermaid
sequenceDiagram
    participant User as User (Middle-Click ⚡)
    participant Applet as cosmic-applet-uxp / AgentShell Chrome
    participant Bridge as uxp-mcp-bridge (--daemon)
    participant Daemon as minosd (minos-harness)
    participant Proc as All Active Harness PGIDs

    User->>Applet: Middle-click ⚡ Panic Revoke
    par Immediate Policy Lockout (< 5 ms)
        Applet->>Bridge: ControlRequest::PanicRevokeAll (uxp-mcp-bridge.sock)
        Bridge->>Bridge: PolicyEngine::revoke_all_leases() -> clears lease table
        Bridge-->>Applet: ControlResponse::RevokedCount { count }
    and Synchronous Process & Gate Teardown (< 50 ms)
        Applet->>Daemon: minosd.security.panic_revoke (minosd.sock / :4319/ws)
        Daemon->>Daemon: 1. Abort all pending ApprovalRequested gates (-32003)\n2. Drop all active mcp-stdio relay pipes
        Daemon->>Proc: 3. killpg(-pgid, SIGCONT) + killpg(-pgid, SIGTERM)
        Note over Daemon,Proc: 500 ms hard deadline (shorter than 2s normal cancel)
        Daemon->>Proc: 4. killpg(-pgid, SIGKILL) on any survivor at +500 ms
        Daemon->>Daemon: 5. Append turn.end { status: "revoked_panic" } to trace.jsonl\n6. Unlink all $XDG_RUNTIME_DIR/minos-mcp/turns/*
        Daemon-->>Applet: Broadcast security.panic_revoked event
    end
```

**Defense-in-Depth Guarantee:** Even if `minosd` has not yet finished `SIGTERM` delivery at `+5 ms`, `PolicyEngine::revoke_all_leases()` inside `uxp-mcp-bridge` has **already** atomically cleared the lease table, so any in-flight `tools/call` arriving on `uxp-mcp-bridge.mcp.sock` fails closed instantaneously with `-32003` (`unknown or revoked lease`). Furthermore, `minosd` polls/watches `uxp-mcp-bridge.sock` (`GetStatus` / lease disappearance) every `250 ms` as a backstop so out-of-band CLI calls directly to `uxp-mcp-bridge.sock` still trigger full `minosd` process-group teardown within `<= 250 ms`.

---

## 6. Hidden Hood Latch Specification

By default, MinOS presents calm, human-centric surfaces—Action Cards and `WorkingOrb` in COSMIC, spatial Glass Bubbles and SEP-1865 Generative UI lenses in AgentShell—with zero raw JSON spam or terminal clutter. Underneath every bubble, however, sits a real POSIX PTY, a canonical `trace.jsonl` log, and a hot-swappable `HarnessAdapter` reachable instantly through the **Hidden Hood Latch**.

### 6.1 Non-Bypassable Protected Shortcuts & Chrome Invariant

Per the `GuardrailValidator` rules in `minosd`:
- **`Ctrl+Backquote` (`Ctrl+\``)** — Toggle Per-Bubble Hood Latch Drawer (`>_ Shell` | `◈ Trace` | `⇄ Harness`) for the focused bubble.
- **`Ctrl+Shift+Backquote` (`Ctrl+Shift+\``)** — Open Room-Wide Multi-Bubble Hood Matrix & Quick Harness Switcher.
- **`Ctrl+Alt+R`** — Safe-Mode Reset `UiProfile` to factory defaults.

These chords are **hard-reserved in Rust** before `UiProfile.custom_keybindings` dispatch and can **never** be unbound, shadowed, or hidden by any user or agent `minos.adapt_ui` patch.

### 6.2 Capability 1: Live Bubble PTY Inspection & Attach (`>_ Shell`)

Every bubble owns a persistent, lazy-allocated POSIX pseudo-terminal (`openpty`, `TERM=xterm-256color`) running in the bubble's `cwd` with a **256 KiB circular ring buffer** of raw ANSI output retained in `minosd` memory so attaching late immediately paints recent command history.

- **Dual Multiplexing:** Both `minos-shell` MCP commands (`shell.exec`) and interactive power-user keystrokes share or split sub-PTY tabs (`tab: "agent"` vs `tab: "user"`) inside the bubble's PTY supervisor:
  - `tab: "agent"` shows live stdout/stderr of builds, tests, or CLI harness runs; read-only by default with a 1-click **Take Wheel (Interactive)** toggle (or `--interactive` flag) to type directly into an interactive prompt or debugger (`gdb`, `cargo test`, `nix repl`).
  - `tab: "user"` spawns an interactive `$SHELL` already `cd`'d into the bubble's workspace `cwd` with `MINOS_BUBBLE_ID` exported.

#### Wire Protocol (`minosd.sock` & `127.0.0.1:4319/ws`)

| JSON-RPC Method / Notification | Direction | Payload Fields | Description |
| :--- | :---: | :--- | :--- |
| `minosd.pty.attach` | Client → `minosd` | `{ "bubble_id", "tab": "agent"\|"user", "cols": 120, "rows": 36, "read_only": false }` | Subscribes connection to PTY frames and immediately returns `{ "scrollback_b64": "..." }` snapshot. |
| `minosd.pty.input` | Client → `minosd` | `{ "bubble_id", "tab", "data_b64": "..." }` | Writes raw stdin bytes to PTY master FD (rejected if `read_only: true`). |
| `minosd.pty.resize` | Client → `minosd` | `{ "bubble_id", "tab", "cols": u16, "rows": u16 }` | Issues `ioctl(master_fd, TIOCSWINSZ, &winsize)` + `SIGWINCH` to foreground process group. |
| `minosd.pty.detach` | Client → `minosd` | `{ "bubble_id", "tab" }` | Unsubscribes connection without killing the underlying bubble PTY. |
| `pty.output` *(notification)* | `minosd` → Client | `{ "bubble_id", "tab", "seq": u64, "data_b64": "..." }` | Base64-encoded raw PTY output bytes streamed with `< 4 ms` local loopback latency. |

#### COSMIC CLI (`minosctl pty`)

```bash
# Attach raw local terminal (termios raw mode + SIGWINCH forwarding; detach with Ctrl+])
minosctl pty attach bub-0193df8a
minosctl pty attach bub-0193df8a --tab agent --read-only

# Run a one-off diagnostic command inside the bubble's workspace environment
minosctl pty exec bub-0193df8a -- git status -sb
```

### 6.3 Capability 2: Raw `trace.jsonl` Live Tail & Inspector (`◈ Trace`)

The `◈ Trace` latch view streams exact canonical `TraceEvent` envelopes with zero lossy summarization, enabling power users and harness authors to inspect exact MCP arguments, latency, token counts, WCAG contrast scores on `ui.adapted`, and `-32001` lease scope requests.

- **In AgentShell (`Ctrl+\`` → `◈ Trace` tab):**
  - Virtualized JSONL stream viewer with pill filters for each of the 8 event types (`turn.start`, `thought.delta`, `message.delta`, `tool.call`, `tool.result`, `approval.requested`, `ui.adapted`, `turn.end`), live substring/JSONPath filter, delta-coalescing toggle (expand individual `seq` frames vs merged turns), and 1-click **Copy Raw JSONL**.
- **Over `minosd` RPC (`minosd.trace.read` + `minosd.subscribe`):**
  ```json
  {"jsonrpc":"2.0","id":7,"method":"minosd.trace.subscribe","params":{"bubble_id":"bub-0193df8a","from_seq":1,"types":["tool.call","tool.result","approval.requested","ui.adapted","turn.end"]}}
  ```
- **In COSMIC (`minosctl trace`):**
  ```bash
  # Tail live canonical JSONL events from seq 1 (jq-friendly, 1 JSON object per line)
  minosctl trace bub-0193df8a -f

  # Filter strictly to tool calls, approvals, and UI adaptations since seq 50
  minosctl trace bub-0193df8a -f --from-seq 50 --type tool.call,approval.requested,ui.adapted
  ```

### 6.4 Capability 3: Mid-Session Harness Hot-Swap (`⇄ Harness`)

A user can hot-swap a bubble's active `HarnessAdapter` at any point—between turns or even **mid-turn** (e.g., interrupting a stuck `claude-code` turn and continuing immediately on `codex`, `gemini`, `dsh`, or offline `opencode`)—while keeping the exact same `bubble_id`, workspace `cwd`, mounted SEP-1865 Generative UI lenses, PTY state, and `trace.jsonl` sequence continuity.

#### Trigger Surfaces
- **AgentShell:** Press `Ctrl+\`` and select the target harness pill in the Hood Latch header (or press `Ctrl+Shift+\`` → type `codex` / `gemini` / `dsh` / `opencode` → `Enter`).
- **COSMIC (`minosctl` / `minos-launcher`):**
  ```bash
  minosctl harness list
  minosctl harness swap bub-0193df8a codex --model gpt-5.4
  minosctl harness swap bub-0193df8a opencode --tier local
  ```
- **JSON-RPC (`minosd.bubble.swap_harness`):**
  ```json
  {"jsonrpc":"2.0","id":12,"method":"minosd.bubble.swap_harness","params":{"bubble_id":"bub-0193df8a","target_harness":"codex","model_override":null,"interrupt_active_turn":true}}
  ```

#### Atomic Hot-Swap & Cross-Harness Context Hydration Protocol

```mermaid
sequenceDiagram
    participant User as User (Ctrl+` / minosctl)
    participant Daemon as minosd
    participant Old as Active Adapter (e.g. claude-code)
    participant Bridge as uxp-mcp-bridge
    participant Store as TraceStore (trace.jsonl)
    participant New as Target Adapter (e.g. codex)

    User->>Daemon: minosd.bubble.swap_harness(bub-0193df8a, "codex")
    alt Turn Currently In-Flight
        Daemon->>Old: TurnControlSignal::Terminate { reason: HarnessHotSwap, grace_ms: 1500 }
        Daemon->>Bridge: ControlRequest::RevokeLease { lease_id: old_turn_lease }
        Daemon->>Store: Append turn.end { status: "swapped_harness" }
    end
    Daemon->>New: New.probe() (verify binary & auth before mutating bubble)
    Daemon->>Daemon: Persist bubble.active_harness = "codex"\nInvalidate stale vendor_session_id_is_current flag
    Daemon-->>User: Emit bubble.harness_swapped { from: "claude-code", to: "codex", next_seq }
    Note over User,New: On Next User Prompt in bub-0193df8a:
    User->>Daemon: minosd.bubble.send_prompt("Now write the benchmarks")
    Daemon->>Store: TraceHydrator::compile_handoff(trace.jsonl, budget = 24_000 chars)
    Daemon->>Bridge: ControlRequest::GrantLease { lease_id: new_turn_lease }
    Daemon->>New: spawn_turn(TurnSpawnSpec { vendor_session_id: None, hydrated_context: Some(handoff), ... })
    New-->>Store: Append turn.start { harness: "codex", hydrated_from_swap: true, ... }
```

#### Deterministic `HydratedContext` Compilation Rules

Because `codex` cannot `--resume` an Anthropic `claude` UUID (and even if the user later swaps *back* to `claude-code`, any intervening `codex` turns would be missing from Anthropic's server-side session state), `minos-harness` tracks `(last_turn_harness, vendor_session_map)`:

1. **Same-Harness Continuity (`last_turn_harness == current_harness`):** Passes `vendor_session_id: Some(id)` and `hydrated_context: None` so native `--resume` / `thread_id` caching works at full speed and zero extra input tokens.
2. **Cross-Harness Handoff (`last_turn_harness != current_harness`):** Clears the stale vendor session entry for `current_harness`, sets `vendor_session_id: None`, and runs `TraceHydrator::compile_handoff(&trace_path)` to synthesize a compact, deterministic `<minos_session_handoff>` preamble prepended to the turn's prompt:
   - Summarizes completed turns (`turn.start` user prompts, final merged `message.delta` responses, and compact `tool.call` → `tool.result` outcome digests, omitting verbose intermediate `thought.delta` tokens to conserve context window and avoid cross-model chain-of-thought contamination).
   - Lists currently mounted SEP-1865 Generative UI lenses (`view_uuid`, `title`, and latest `ui/update-model-context` JSON state) so the new harness can immediately call `minos.update_lens` on existing views without recreating frames.
   - Records the bubble's `cwd` and current `UiProfile` digest.
   - Caps total handoff payload to `32 KiB` using tail-preserving windowing (always keeping the first turn's goal statement and the most recent $K$ turns intact, with exact `seq` range pointers if the agent needs to inspect older history).

---

## 7. Verification & Conformance Checklist

Every implementation change to `crates/minos-harness` or `crates/minosd` MUST pass the following offline-capable test suite (`cargo test --workspace` inside `nix flake check`):

1. **6-Adapter Wire Normalization Tests:** Replay recorded stdout/SSE fixtures for `claude-code`, `codex`, `gemini`, `dsh`, `opencode`, and `mock`, asserting every stream produces valid `TraceEvent` sequences starting with `turn.start`, ending with `turn.end`, monotonic `seq = 1..=N`, and line sizes `<= 4 MiB`.
2. **`FocusGovernor` Budget & Batching Tests:** Verify $\sum \text{focus\_pct} \le 100$ under arbitrary resize sequences, verify `classify(focus_pct)` boundaries (`0`, `1`, `14`, `15`, `39`, `40`, `100`), verify delta batching coalesces `thought.delta`/`message.delta` while flushing `approval.requested` and `turn.end` with zero delay, and verify `0%` bubbles reject new turns with `HarnessError::Suspended`.
3. **Hold-to-Pop 8s Undo & Reap Test:** Spawn a `mock://hang-ms=30000` subprocess group, trigger `pop`, verify `SIGSTOP` within `50 ms` and successful `SIGCONT` recovery on `undo_pop` at `+3 s`; repeat without undo and verify lease revocation + `SIGTERM` at `+8 s`, clean process-group exit, and `turn.end` (`status: "popped"`).
4. **Lease Enforcement & Panic Revoke Test:** Using `uxp_mcp_bridge::control::InProcessControl` and `UnixListener` (`0700`/`0600`, refusing `/tmp`), verify per-turn `MINOS_LEASE_ID` blocks unleased `ToolDomain::Comms` calls with `-32001` (`TraceEvent::ApprovalRequested`), succeeds upon approval, and terminates all active turns within `< 500 ms` with `status: "revoked_panic"` upon `ControlRequest::PanicRevokeAll`.
5. **Hood Latch Hot-Swap Hydration Test:** Execute Turn 1 on `mock` (impersonating `claude-code`) producing a SEP-1865 view, hot-swap bubble to `opencode` (mocked local endpoint), verify Turn 2 receives `<minos_session_handoff>` containing Turn 1's outcome and active `view_uuid` with `hydrated_from_swap: true` and continuous `seq`.

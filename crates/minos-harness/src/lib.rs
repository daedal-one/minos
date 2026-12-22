//! Multi-harness abstraction for MinOS (`minosd`, `minos-launcher`, and `AgentShell`).
//!
//! Provides:
//! - [`TraceStore`] & [`TraceEvent`]: append-only `<bubble_dir>/trace.jsonl` persistence with
//!   live `tokio::sync::broadcast` event streaming.
//! - [`FocusGovernor`] & [`ModelTier`]: Organic `Focus %` -> `ModelTier` scheduler and
//!   5%-step proportional 100% attention budget rebalancer.
//! - [`synthesize_mcp_config`] & [`mint_bubble_lease`]: `0700`/`0600` `mcp_config.json`
//!   generation wiring `uxp-mcp-bridge`, `minos-shell`, and `minos-genui`, paired with
//!   scoped UXP `CapabilityLease` minting.
//! - [`HarnessRegistry`] & [`HarnessKind`]: unified execution across `claude-code`, `codex`,
//!   `gemini`, `dsh`, `opencode`, and the deterministic offline [`MockAdapter`].

pub mod adapters;
mod credentials;
pub mod governor;
pub mod mcp_config;
pub mod trace;

pub use adapters::{
    ExternalCliAdapter, HarnessAdapter, HarnessError, HarnessKind, HarnessRegistry,
    HarnessRequest, HarnessTurnResult, HarnessUiDirective, MockAdapter, parse_claude_stream_json,
    parse_codex_json, parse_dsh_event, parse_gemini_json, parse_opencode_json, parse_stream_line,
};
pub use governor::{AutoEffortRouter, FocusAllocation, FocusGovernor, ModelTier};
pub use mcp_config::{
    McpConfigOptions, McpServerEntry, SynthesizedMcpConfig, mint_bubble_lease,
    synthesize_mcp_config, synthesize_mcp_config_with_options,
};
pub use trace::{TraceEvent, TraceEventKind, TraceEventPatch, TraceStore, unix_now_ms};

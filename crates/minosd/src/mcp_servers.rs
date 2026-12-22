//! Built-in Model Context Protocol (MCP) JSON-RPC 2.0 servers:
//! - `minos-shell`: `minos.upsert_task`, `minos.open_catalog_lens`, `minos.request_approval`,
//!   `minos.adapt_ui` (guarded by `GuardrailValidator`), `minos.list_bubbles`.
//! - `minos-genui`: `minos.render_bespoke_lens(bubble_id, title, html, structured_content, csp?)`
//!   registering dynamic SEP-1865 `ui://minos-genui/lens/<view_uuid>.html` resources
//!   (`mimeType: "text/html;profile=mcp-app"`), plus `resources/list` and `resources/read`.

use crate::client::{ClientError, MinosdClient};
use crate::protocol::{
    ApprovalSeverity, CatalogLensKind, ERR_CROSS_BUBBLE_FORBIDDEN, ERR_NOT_FOUND, INVALID_PARAMS,
    INVALID_REQUEST, MAX_FRAME_BYTES, METHOD_NOT_FOUND, McpAppResource, PeerRole, RpcError,
    RpcRequest, RpcResponse, TaskPriority, TaskStatus, strip_confirm_tokens,
};
use crate::store::MinosStateStore;
use crate::ui_guardrails::UiCspMeta;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BuiltinMcpKind {
    MinosShell,
    MinosGenui,
}

impl BuiltinMcpKind {
    pub const fn server_name(&self) -> &'static str {
        match self {
            Self::MinosShell => "minos-shell",
            Self::MinosGenui => "minos-genui",
        }
    }
}

enum McpBackend {
    InProcess(Arc<MinosStateStore>),
    Remote(MinosdClient),
}

/// MCP JSON-RPC 2.0 server bound to a specific agent `bubble_id` (`PeerRole::AgentMcp`).
pub struct BuiltinMcpServer {
    kind: BuiltinMcpKind,
    bubble_id: String,
    backend: McpBackend,
}

impl BuiltinMcpServer {
    pub fn new_in_process(
        kind: BuiltinMcpKind,
        bubble_id: impl Into<String>,
        store: Arc<MinosStateStore>,
    ) -> Self {
        Self {
            kind,
            bubble_id: bubble_id.into(),
            backend: McpBackend::InProcess(store),
        }
    }

    pub fn new_remote(
        kind: BuiltinMcpKind,
        bubble_id: impl Into<String>,
        socket_path: impl Into<std::path::PathBuf>,
        agent_token: impl Into<String>,
    ) -> Self {
        let bid = bubble_id.into();
        let client = MinosdClient::for_agent(socket_path, bid.clone(), agent_token);
        Self {
            kind,
            bubble_id: bid,
            backend: McpBackend::Remote(client),
        }
    }

    pub fn kind(&self) -> BuiltinMcpKind {
        self.kind
    }

    pub fn bubble_id(&self) -> &str {
        &self.bubble_id
    }

    fn agent_role(&self) -> PeerRole {
        PeerRole::AgentMcp {
            bubble_id: self.bubble_id.clone(),
        }
    }

    /// Run a standard newline-delimited MCP JSON-RPC 2.0 server over `stdin` / `stdout`.
    pub async fn run_stdio(&self) -> io::Result<()> {
        let stdin = tokio::io::stdin();
        let mut stdout = tokio::io::stdout();
        let mut reader = BufReader::new(stdin);
        let mut line = String::new();

        loop {
            line.clear();
            let n = reader.read_line(&mut line).await?;
            if n == 0 {
                break;
            }
            if line.len() > MAX_FRAME_BYTES {
                let err = RpcResponse::err(
                    Value::Null,
                    INVALID_REQUEST,
                    "MCP JSON-RPC frame exceeds 4 MiB limit",
                );
                let mut enc = serde_json::to_vec(&err).map_err(io::Error::other)?;
                enc.push(b'\n');
                stdout.write_all(&enc).await?;
                stdout.flush().await?;
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let req: RpcRequest = match serde_json::from_str(trimmed) {
                Ok(r) => r,
                Err(e) => {
                    let err = RpcResponse::err(Value::Null, -32700, format!("parse error: {e}"));
                    let mut enc = serde_json::to_vec(&err).map_err(io::Error::other)?;
                    enc.push(b'\n');
                    stdout.write_all(&enc).await?;
                    stdout.flush().await?;
                    continue;
                }
            };

            if let Some(resp) = self.handle_request(req).await {
                let mut enc = serde_json::to_vec(&resp).map_err(io::Error::other)?;
                enc.push(b'\n');
                stdout.write_all(&enc).await?;
                stdout.flush().await?;
            }
        }
        Ok(())
    }

    /// Process a single MCP JSON-RPC 2.0 request or notification.
    pub async fn handle_request(&self, req: RpcRequest) -> Option<RpcResponse> {
        if req.jsonrpc != "2.0" {
            return req
                .id
                .map(|id| RpcResponse::err(id, INVALID_REQUEST, "jsonrpc must be '2.0'"));
        }

        // Notifications (no `id`) produce no response frame.
        let id = req.id?;

        match req.method.as_str() {
            "initialize" => {
                let requested_ver = req
                    .params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2025-03-26");
                let capabilities = match self.kind {
                    BuiltinMcpKind::MinosShell => json!({ "tools": {} }),
                    BuiltinMcpKind::MinosGenui => json!({
                        "tools": {},
                        "resources": { "subscribe": false, "listChanged": true }
                    }),
                };
                Some(RpcResponse::ok(
                    id,
                    json!({
                        "protocolVersion": requested_ver,
                        "capabilities": capabilities,
                        "serverInfo": {
                            "name": self.kind.server_name(),
                            "version": env!("CARGO_PKG_VERSION"),
                        }
                    }),
                ))
            }
            "ping" => Some(RpcResponse::ok(id, json!({}))),
            "tools/list" => Some(RpcResponse::ok(
                id,
                json!({ "tools": self.tool_definitions() }),
            )),
            "tools/call" => {
                let Some(tool_name) = req.params.get("name").and_then(Value::as_str) else {
                    return Some(RpcResponse::err(
                        id,
                        INVALID_PARAMS,
                        "tools/call missing 'name'",
                    ));
                };
                let args = req
                    .params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match self.dispatch_tool(tool_name, args).await {
                    Ok(result) => Some(RpcResponse::ok(id, result)),
                    Err(err) => Some(RpcResponse::from_rpc_error(id, err)),
                }
            }
            "resources/list" => match self.list_resources().await {
                Ok(res) => Some(RpcResponse::ok(id, res)),
                Err(err) => Some(RpcResponse::from_rpc_error(id, err)),
            },
            "resources/read" => {
                let Some(uri) = req.params.get("uri").and_then(Value::as_str) else {
                    return Some(RpcResponse::err(
                        id,
                        INVALID_PARAMS,
                        "resources/read missing 'uri'",
                    ));
                };
                match self.read_resource(uri).await {
                    Ok(res) => Some(RpcResponse::ok(id, res)),
                    Err(err) => Some(RpcResponse::from_rpc_error(id, err)),
                }
            }
            other => Some(RpcResponse::err(
                id,
                METHOD_NOT_FOUND,
                format!("unknown MCP method '{other}'"),
            )),
        }
    }

    fn tool_definitions(&self) -> Vec<Value> {
        match self.kind {
            BuiltinMcpKind::MinosShell => vec![
                json!({
                    "name": "minos.upsert_task",
                    "description": "Create or update a task item in the active MinOS bubble/room checklist.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "task_id": { "type": "string" },
                            "title": { "type": "string" },
                            "notes": { "type": "string" },
                            "status": { "type": "string", "enum": ["todo", "in_progress", "blocked", "done"] },
                            "priority": { "type": "string", "enum": ["low", "normal", "high", "critical"] }
                        },
                        "required": ["title"]
                    }
                }),
                json!({
                    "name": "minos.open_catalog_lens",
                    "description": "Open or update a fast-path native catalog lens (todo, emails, chart, pdf, diff, trace, terminal) on this bubble.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "lens": { "type": "string", "enum": ["todo", "emails", "chart", "pdf", "diff", "trace", "terminal"] },
                            "title": { "type": "string" },
                            "props": { "type": "object" }
                        },
                        "required": ["lens"]
                    }
                }),
                json!({
                    "name": "minos.request_approval",
                    "description": "Suspend on an OS-Trusted Approval Gate before executing an outbound or high-impact operation.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "title": { "type": "string" },
                            "summary": { "type": "string" },
                            "severity": { "type": "string", "enum": ["low", "medium", "high", "critical"] },
                            "tool_name": { "type": "string" },
                            "args": { "type": "object" }
                        },
                        "required": ["title", "summary", "tool_name"]
                    }
                }),
                json!({
                    "name": "minos.adapt_ui",
                    "description": "Customize MinOS styles, spatial topology, or navigation subject to WCAG AA contrast and protected OS chrome guardrails.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "reason": { "type": "string" },
                            "patch": { "type": "object" }
                        },
                        "required": ["reason", "patch"]
                    }
                }),
                json!({
                    "name": "minos.list_bubbles",
                    "description": "List bubbles and status summaries in the current MinOS room (redacted for agent safety).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "room_id": { "type": "string" }
                        }
                    }
                }),
            ],
            BuiltinMcpKind::MinosGenui => vec![json!({
                "name": "minos.render_bespoke_lens",
                "description": "Synthesize and mount an origin-isolated SEP-1865 MCP App (ui://minos-genui/lens/<view_uuid>.html) on this bubble.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "bubble_id": { "type": "string" },
                        "title": { "type": "string" },
                        "html": { "type": "string" },
                        "structured_content": { "type": "object" },
                        "csp": {
                            "type": "object",
                            "properties": {
                                "connectDomains": { "type": "array", "items": { "type": "string" } },
                                "resourceDomains": { "type": "array", "items": { "type": "string" } },
                                "frameDomains": { "type": "array", "items": { "type": "string" } }
                            }
                        }
                    },
                    "required": ["title", "html"]
                },
                "_meta": {
                    "ui": {
                        "visibility": ["model", "app"]
                    }
                }
            })],
        }
    }

    async fn dispatch_tool(&self, tool_name: &str, args: Value) -> Result<Value, RpcError> {
        match (self.kind, tool_name) {
            (BuiltinMcpKind::MinosShell, "minos.upsert_task" | "minos.task_upsert") => {
                self.tool_upsert_task(args).await
            }
            (BuiltinMcpKind::MinosShell, "minos.open_catalog_lens") => {
                self.tool_open_catalog_lens(args).await
            }
            (BuiltinMcpKind::MinosShell, "minos.request_approval") => {
                self.tool_request_approval(args).await
            }
            (BuiltinMcpKind::MinosShell, "minos.adapt_ui") => self.tool_adapt_ui(args).await,
            (BuiltinMcpKind::MinosShell, "minos.rollback_ui") => {
                self.tool_rollback_ui(args).await
            }
            (
                BuiltinMcpKind::MinosShell,
                "minos.list_bubbles" | "minos.workspace_state",
            ) => self.tool_list_bubbles(args).await,
            (
                BuiltinMcpKind::MinosGenui,
                "minos.render_bespoke_lens" | "minos.genui.render_app",
            ) => self.tool_render_bespoke_lens(args).await,
            (BuiltinMcpKind::MinosGenui, "minos.genui.open_catalog_lens") => {
                self.tool_open_catalog_lens(args).await
            }
            _ => Err(RpcError::new(
                METHOD_NOT_FOUND,
                format!(
                    "tool '{tool_name}' is not registered on MCP server '{}'",
                    self.kind.server_name()
                ),
            )),
        }
    }

    async fn tool_upsert_task(&self, args: Value) -> Result<Value, RpcError> {
        let Some(title) = args.get("title").and_then(Value::as_str) else {
            return Err(RpcError::new(INVALID_PARAMS, "missing 'title'"));
        };
        let task_id = args
            .get("task_id")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let notes = args
            .get("notes")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let status: Option<TaskStatus> = args
            .get("status")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok());
        let priority: Option<TaskPriority> = args
            .get("priority")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok());

        let item_val = match &self.backend {
            McpBackend::InProcess(store) => {
                let item = store.upsert_task(
                    &self.agent_role(),
                    task_id,
                    None,
                    Some(self.bubble_id.clone()),
                    title.to_string(),
                    notes,
                    status,
                    priority,
                    None,
                )?;
                json!(item)
            }
            McpBackend::Remote(client) => client
                .call(
                    "minosd.task.upsert",
                    json!({
                        "task_id": task_id,
                        "bubble_id": self.bubble_id,
                        "title": title,
                        "notes": notes,
                        "status": status,
                        "priority": priority,
                    }),
                )
                .await
                .map_err(client_err_to_rpc)?,
        };

        Ok(mcp_tool_ok(
            format!("Upserted task '{title}'"),
            item_val,
            None,
        ))
    }

    async fn tool_open_catalog_lens(&self, args: Value) -> Result<Value, RpcError> {
        let lens_str = args
            .get("lens")
            .or_else(|| args.get("catalog_kind"))
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'lens'"))?;
        let Some(ck) = CatalogLensKind::parse_flexible(lens_str) else {
            return Err(RpcError::new(
                INVALID_PARAMS,
                format!("unknown catalog lens '{lens_str}'"),
            ));
        };
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let props = args
            .get("props")
            .or_else(|| args.get("data"))
            .cloned()
            .unwrap_or_else(|| json!({}));

        let lens_val = match &self.backend {
            McpBackend::InProcess(store) => {
                let inst = store.open_catalog_lens(
                    &self.agent_role(),
                    None,
                    Some(&self.bubble_id),
                    ck,
                    title,
                    props,
                )?;
                json!(inst)
            }
            McpBackend::Remote(client) => client
                .call(
                    "minosd.lens.open",
                    json!({
                        "bubble_id": self.bubble_id,
                        "title": title,
                        "target": {
                            "kind": "catalog",
                            "catalog_kind": ck,
                            "props": props,
                        }
                    }),
                )
                .await
                .map_err(client_err_to_rpc)?,
        };

        Ok(mcp_tool_ok(
            format!("Opened '{}' catalog lens", ck.as_str()),
            lens_val,
            None,
        ))
    }

    async fn tool_request_approval(&self, args: Value) -> Result<Value, RpcError> {
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Approval Required");
        let summary = args
            .get("summary")
            .or_else(|| args.get("reason"))
            .and_then(Value::as_str)
            .unwrap_or("Explicit confirmation required by MinOS policy");
        let severity = args
            .get("severity")
            .and_then(Value::as_str)
            .map(ApprovalSeverity::parse_flexible)
            .unwrap_or(ApprovalSeverity::High);
        let tool_name = args
            .get("tool_name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'tool_name'"))?;
        let tool_args = args
            .get("args")
            .or_else(|| args.get("arguments"))
            .cloned()
            .unwrap_or_else(|| json!({}));

        let mut gate_val = match &self.backend {
            McpBackend::InProcess(store) => {
                let gate = store.request_approval(
                    &self.bubble_id,
                    title,
                    summary,
                    severity,
                    tool_name,
                    tool_args,
                )?;
                // Double-assert confirm_token is None!
                debug_assert!(gate.confirm_token.is_none());
                json!(gate)
            }
            McpBackend::Remote(client) => client
                .call(
                    "minosd.approval.request",
                    json!({
                        "bubble_id": self.bubble_id,
                        "title": title,
                        "summary": summary,
                        "severity": severity,
                        "tool_name": tool_name,
                        "args": tool_args,
                    }),
                )
                .await
                .map_err(client_err_to_rpc)?,
        };

        // Defense-in-depth: strip any `confirm_token` key recursively before returning to agent!
        strip_confirm_tokens(&mut gate_val);

        Ok(mcp_tool_ok(
            format!("Approval gate opened for '{tool_name}'; awaiting OS-Trusted UI confirmation."),
            gate_val,
            None,
        ))
    }

    async fn tool_adapt_ui(&self, args: Value) -> Result<Value, RpcError> {
        let reason = args
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("Agent UI adaptation");
        let patch = args.get("patch").cloned().unwrap_or_else(|| args.clone());

        let outcome = match &self.backend {
            McpBackend::InProcess(store) => store
                .adapt_ui(&self.agent_role(), &patch, Some(reason))
                .map(|(rep, ui_rev, evicted)| {
                    json!({
                        "accepted": true,
                        "ui_revision": ui_rev,
                        "actor": self.agent_role().actor_label(),
                        "computed_contrast": rep.computed_contrast,
                        "warnings": rep.warnings,
                        "evicted_to_sediment": evicted,
                        "profile": rep.profile,
                    })
                }),
            McpBackend::Remote(client) => client
                .call(
                    "minosd.ui.adapt",
                    json!({
                        "reason": reason,
                        "patch": patch,
                    }),
                )
                .await
                .map_err(client_err_to_rpc),
        };

        match outcome {
            Ok(val) => Ok(mcp_tool_ok(
                format!("UI adaptation accepted ({reason})"),
                val,
                None,
            )),
            Err(err) => Ok(json!({
                "content": [{
                    "type": "text",
                    "text": format!("GuardrailValidator rejected UI adaptation ({}): {}", err.code, err.message),
                }],
                "structuredContent": {
                    "accepted": false,
                    "code": err.code,
                    "error": err.message,
                    "data": err.data,
                },
                "isError": true,
            })),
        }
    }

    async fn tool_rollback_ui(&self, args: Value) -> Result<Value, RpcError> {
        let steps = args
            .get("steps")
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let res = match &self.backend {
            McpBackend::InProcess(store) => {
                let (ui_rev, from_rev, profile) =
                    store.rollback_ui(&self.agent_role(), steps, None, None)?;
                json!({
                    "ui_revision": ui_rev,
                    "restored_from_ui_revision": from_rev,
                    "profile": profile,
                })
            }
            McpBackend::Remote(client) => client
                .call("minosd.ui.rollback", json!({ "steps": steps }))
                .await
                .map_err(client_err_to_rpc)?,
        };
        Ok(mcp_tool_ok("Rolled back agent UI adaptation", res, None))
    }

    async fn tool_list_bubbles(&self, args: Value) -> Result<Value, RpcError> {
        let room_filter = args.get("room_id").and_then(Value::as_str);
        let mut val = match &self.backend {
            McpBackend::InProcess(store) => {
                let snap = store.snapshot(&self.agent_role(), room_filter);
                json!({
                    "active_room_id": snap.active_room_id,
                    "focused_bubble_id": snap.focused_bubble_id,
                    "bubbles": snap.bubbles,
                })
            }
            McpBackend::Remote(client) => {
                let snap = client
                    .call("minosd.state.get", json!({ "room_id": room_filter }))
                    .await
                    .map_err(client_err_to_rpc)?;
                json!({
                    "active_room_id": snap.get("active_room_id"),
                    "focused_bubble_id": snap.get("focused_bubble_id"),
                    "bubbles": snap.get("bubbles"),
                })
            }
        };
        strip_confirm_tokens(&mut val);
        Ok(mcp_tool_ok("Listed MinOS bubbles", val, None))
    }

    async fn tool_render_bespoke_lens(&self, args: Value) -> Result<Value, RpcError> {
        let requested_bubble = args
            .get("bubble_id")
            .and_then(Value::as_str)
            .unwrap_or(&self.bubble_id);
        if requested_bubble != self.bubble_id {
            return Err(RpcError::new(
                ERR_CROSS_BUBBLE_FORBIDDEN,
                format!(
                    "minos-genui bound to '{}' cannot mount lens on '{}'",
                    self.bubble_id, requested_bubble
                ),
            ));
        }

        let title = args
            .get("title")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'title'"))?
            .to_string();
        let html = args
            .get("html")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing 'html'"))?
            .to_string();
        let structured_content = args
            .get("structured_content")
            .or_else(|| args.get("structuredContent"))
            .or_else(|| args.get("initial_data"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let csp: UiCspMeta = args
            .get("csp")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| RpcError::new(INVALID_PARAMS, format!("invalid csp: {e}")))?
            .unwrap_or_default();

        let (resource_uri, view_uuid, lens_id) = match &self.backend {
            McpBackend::InProcess(store) => {
                let (lens, resource) = store.open_mcp_app_lens(
                    &self.agent_role(),
                    None,
                    Some(&self.bubble_id),
                    title.clone(),
                    html,
                    None,
                    Some("minos-genui".to_string()),
                    Some("minos.render_bespoke_lens".to_string()),
                    Some(structured_content.clone()),
                    structured_content.clone(),
                    csp,
                    true,
                )?;
                (resource.uri, resource.view_uuid, lens.lens_id)
            }
            McpBackend::Remote(client) => {
                let res = client
                    .call(
                        "minosd.lens.open",
                        json!({
                            "bubble_id": self.bubble_id,
                            "title": title,
                            "target": {
                                "kind": "mcp_app",
                                "mcp_server": "minos-genui",
                                "html": html,
                                "bound_tool_name": "minos.render_bespoke_lens",
                                "tool_input": structured_content,
                                "tool_result": structured_content,
                                "csp": csp,
                                "prefers_border": true,
                            }
                        }),
                    )
                    .await
                    .map_err(client_err_to_rpc)?;
                let vu = res
                    .get("view_uuid")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let uri = res
                    .get("resource_uri")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("ui://minos-genui/lens/{vu}.html"));
                let lid = res
                    .get("lens_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                (uri, vu, lid)
            }
        };

        let meta = json!({
            "ui": {
                "resourceUri": resource_uri,
                "viewUuid": view_uuid,
                "lensId": lens_id,
            }
        });

        Ok(mcp_tool_ok(
            format!("Mounted SEP-1865 MCP App '{title}' ({resource_uri})"),
            structured_content,
            Some(meta),
        ))
    }

    async fn list_resources(&self) -> Result<Value, RpcError> {
        if self.kind != BuiltinMcpKind::MinosGenui {
            return Ok(json!({ "resources": [] }));
        }
        let resources: Vec<McpAppResource> = match &self.backend {
            McpBackend::InProcess(store) => store.list_mcp_resources(None),
            McpBackend::Remote(client) => {
                let raw = client
                    .call("minosd.lens.list_resources", json!({}))
                    .await
                    .map_err(client_err_to_rpc)?;
                serde_json::from_value(
                    raw.get("resources").cloned().unwrap_or_else(|| json!([])),
                )
                .unwrap_or_default()
            }
        };

        let entries: Vec<Value> = resources
            .into_iter()
            .map(|r| {
                json!({
                    "uri": r.uri,
                    "name": r.title,
                    "mimeType": "text/html;profile=mcp-app",
                    "_meta": {
                        "ui": {
                            "csp": r.csp,
                            "prefersBorder": true,
                        }
                    }
                })
            })
            .collect();
        Ok(json!({ "resources": entries }))
    }

    async fn read_resource(&self, uri: &str) -> Result<Value, RpcError> {
        if !uri.starts_with("ui://minos-genui/") {
            return Err(RpcError::new(
                ERR_NOT_FOUND,
                format!("unknown resource URI '{uri}'"),
            ));
        }

        let res: McpAppResource = match &self.backend {
            McpBackend::InProcess(store) => store
                .get_mcp_resource_by_uri(uri)
                .ok_or_else(|| RpcError::new(ERR_NOT_FOUND, format!("resource '{uri}' not found")))?,
            McpBackend::Remote(client) => {
                let raw = client
                    .call("minosd.lens.read_resource", json!({ "uri": uri }))
                    .await
                    .map_err(client_err_to_rpc)?;
                serde_json::from_value(raw)
                    .map_err(|e| RpcError::new(-32000, format!("decode error: {e}")))?
            }
        };

        Ok(json!({
            "contents": [{
                "uri": res.uri,
                "mimeType": "text/html;profile=mcp-app",
                "text": res.html,
                "_meta": {
                    "ui": {
                        "csp": res.csp,
                        "prefersBorder": true,
                    }
                }
            }]
        }))
    }
}

fn mcp_tool_ok(text: impl Into<String>, structured: Value, meta: Option<Value>) -> Value {
    let mut obj = json!({
        "content": [{
            "type": "text",
            "text": text.into(),
        }],
        "structuredContent": structured,
        "isError": false,
    });
    if let Some(m) = meta {
        obj["_meta"] = m;
    }
    obj
}

fn client_err_to_rpc(err: ClientError) -> RpcError {
    match err {
        ClientError::Rpc {
            code,
            message,
            data,
        } => {
            let mut r = RpcError::new(code, message);
            r.data = data;
            r
        }
        other => RpcError::new(-32000, other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn minos_shell_and_genui_enforce_guardrails_redact_tokens_and_serve_sep1865_resources() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MinosStateStore::open(tmp.path()).unwrap();

        let shell = BuiltinMcpServer::new_in_process(
            BuiltinMcpKind::MinosShell,
            "email-davide",
            Arc::clone(&store),
        );
        let genui = BuiltinMcpServer::new_in_process(
            BuiltinMcpKind::MinosGenui,
            "email-davide",
            Arc::clone(&store),
        );

        // 1. minos.request_approval NEVER leaks confirm_token
        let apr_resp = shell
            .handle_request(RpcRequest::new(
                1,
                "tools/call",
                json!({
                    "name": "minos.request_approval",
                    "arguments": {
                        "title": "Send reply to Davide",
                        "summary": "Outbound email",
                        "severity": "high",
                        "tool_name": "pim.mail.send",
                        "args": { "to": "alex@example.com" }
                    }
                }),
            ))
            .await
            .unwrap();
        let apr_json = serde_json::to_string(&apr_resp).unwrap();
        assert!(!apr_json.contains("confirm_token"));

        // 2. minos.adapt_ui rejects low WCAG contrast and accepts valid calm-paper light mode
        let bad_ui = shell
            .handle_request(RpcRequest::new(
                2,
                "tools/call",
                json!({
                    "name": "minos.adapt_ui",
                    "arguments": {
                        "reason": "unreadable dark on dark",
                        "patch": {
                            "palette": {
                                "bg_void": "#0A0A0A",
                                "text_primary": "#1A1A1A"
                            }
                        }
                    }
                }),
            ))
            .await
            .unwrap();
        assert_eq!(bad_ui.result.unwrap()["isError"], Value::Bool(true));

        let good_ui = shell
            .handle_request(RpcRequest::new(
                3,
                "tools/call",
                json!({
                    "name": "minos.adapt_ui",
                    "arguments": {
                        "reason": "Switch to calm-paper",
                        "patch": {
                            "theme_mode": "light",
                            "shader_preset": "calm-paper"
                        }
                    }
                }),
            ))
            .await
            .unwrap();
        let good_res = good_ui.result.unwrap();
        assert_eq!(good_res["isError"], Value::Bool(false));
        assert_eq!(
            good_res["structuredContent"]["actor"],
            Value::String("agent:email-davide".to_string())
        );

        // 3. minos.render_bespoke_lens registers ui://minos-genui/lens/<view_uuid>.html and opens McpApp lens
        let render_resp = genui
            .handle_request(RpcRequest::new(
                4,
                "tools/call",
                json!({
                    "name": "minos.render_bespoke_lens",
                    "arguments": {
                        "title": "SLA Calculator",
                        "html": "<!doctype html><html><body><h1>SLA</h1></body></html>",
                        "structured_content": { "target_p95_ms": 15.0 }
                    }
                }),
            ))
            .await
            .unwrap()
            .result
            .unwrap();

        let uri = render_resp["_meta"]["ui"]["resourceUri"]
            .as_str()
            .expect("SEP-1865 _meta.ui.resourceUri attached")
            .to_string();
        assert!(uri.starts_with("ui://minos-genui/lens/"));
        assert!(uri.ends_with(".html"));

        let list_res = genui
            .handle_request(RpcRequest::new(5, "resources/list", json!({})))
            .await
            .unwrap()
            .result
            .unwrap();
        assert_eq!(list_res["resources"].as_array().unwrap().len(), 1);

        let read_res = genui
            .handle_request(RpcRequest::new(
                6,
                "resources/read",
                json!({ "uri": uri }),
            ))
            .await
            .unwrap()
            .result
            .unwrap();
        assert_eq!(
            read_res["contents"][0]["mimeType"],
            "text/html;profile=mcp-app"
        );
        assert!(
            read_res["contents"][0]["text"]
                .as_str()
                .unwrap()
                .contains("<h1>SLA</h1>")
        );
    }
}

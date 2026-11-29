//! Stateful JSON-RPC stdio dialect adapters for codex app-server and grok acp.

use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use liftgate_types::{
    acp::{ACP_PROTOCOL_VERSION, AcpUsage, McpServerConfig},
    canonical::ReasoningEffort,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::stdio_rpc::{StatefulRpcError, StdioRpcPeer, StdioSpawnConfig};

const PARALLEL_TOOL_CALL_SETTLE_MS: u64 = 15;

/// Closed set of non-agy stateful stdio session dialects handled by liftgate-provider-stateful.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatefulDialect {
    /// OpenAI codex app-server JSON-RPC 2.0 over stdio.
    CodexAppServer,
    /// Standard ACP JSON-RPC 2.0 over stdio (grok acp and ACP-compliant CLI agents).
    GrokAcp,
}

/// Client tool declaration bridged into a stateful stdio session (`dynamicTools` or ACP tool catalog).
#[derive(Clone, Debug)]
pub struct StatefulClientToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub is_custom_freeform: bool,
}

/// Disposition chosen by the gateway when a stateful peer invokes a bridged tool in-band.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DynamicToolDisposition {
    /// Reply immediately on the open JSON-RPC request (`0-RTT` search / preflight / web_fetch) and keep the turn running.
    LocalReply { text: String, is_error: bool },
    /// Emit [`StatefulStreamEvent::ToolCall`] to the downstream client and conclude this HTTP turn with `stop_reason = "tool_use"`.
    SuspendToClient,
}

/// Base64-encoded image attachment forwarded into a stateful stdio session turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatefulInputImage {
    pub media_type: String,
    pub data: String,
}

/// Normalized turn request passed into a stateful stdio dialect adapter.
#[derive(Clone, Debug)]
pub struct StatefulTurnInput {
    pub dialect: StatefulDialect,
    pub model: String,
    pub effort: Option<ReasoningEffort>,
    pub system_instructions: Option<String>,
    pub prompt_text: String,
    pub images: Vec<StatefulInputImage>,
    pub cwd: PathBuf,
    pub mcp_servers: Vec<McpServerConfig>,
    pub dynamic_tools: Vec<StatefulClientToolSpec>,
}

/// Streaming event emitted by a stateful stdio session turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatefulStreamEvent {
    ReasoningDelta(String),
    TextDelta(String),
    ToolCall {
        id: String,
        name: String,
        arguments_json: String,
        is_custom: bool,
    },
    /// Web activity the provider ran with its own built-in tools (Codex `webSearch` items,
    /// Grok `WebSearch` / `WebFetch`), surfaced for telemetry and client web events.
    HostedWeb(HostedWebActivity),
    /// Usage of one model call (or one turn delta); consumers sum these per HTTP turn.
    Usage(AcpUsage),
    /// Whole-prompt totals reported when an ACP prompt finishes. Only meaningful when no
    /// per-call [`Self::Usage`] arrived, since a suspended prompt spans several HTTP turns.
    PromptUsageTotals(AcpUsage),
    Completed {
        stop_reason: String,
    },
}

/// One provider-hosted web action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostedWebActivity {
    Search {
        id: String,
        query: Option<String>,
    },
    Fetch {
        id: String,
        url: String,
        pattern: Option<String>,
    },
}

impl HostedWebActivity {
    /// Provider call id (a call may be reported more than once; consumers de-duplicate on it).
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Search { id, .. } | Self::Fetch { id, .. } => id,
        }
    }
}

/// Parses a Codex `item/completed` `webSearch` item (`action`: `search` / `open_page` /
/// `find_in_page`).
pub fn openai_hosted_web_activity(item: &Value) -> Option<HostedWebActivity> {
    let ty = item.get("type").and_then(Value::as_str)?;
    if !matches!(ty, "webSearch" | "web_search" | "web_search_call") {
        return None;
    }
    let id = item
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let action = item.get("action");
    let field = |k: &str| {
        action
            .and_then(|a| a.get(k))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    match action.and_then(|a| a.get("type")).and_then(Value::as_str) {
        Some("openPage" | "open_page" | "findInPage" | "find_in_page") => {
            Some(HostedWebActivity::Fetch {
                id,
                url: field("url")?,
                pattern: field("pattern"),
            })
        }
        _ => Some(HostedWebActivity::Search {
            id,
            query: item
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|q| !q.is_empty())
                .map(str::to_owned)
                .or_else(|| field("query"))
                .or_else(|| {
                    action
                        .and_then(|a| a.get("queries"))
                        .and_then(Value::as_array)
                        .and_then(|arr| {
                            arr.iter().find_map(|v| {
                                v.as_str()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_owned)
                            })
                        })
                }),
        }),
    }
}

/// Parses a Grok ACP `tool_call` for its built-in web tools (`kind: search` with
/// `rawInput.variant` `WebSearch`/`XSearch` or a `Web search:` title; `kind: fetch`).
fn grok_hosted_web_activity(upd: &Value) -> Option<HostedWebActivity> {
    let id = upd
        .get("toolCallId")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let title = upd.get("title").and_then(Value::as_str).unwrap_or_default();
    let raw = |k: &str| {
        upd.get("rawInput")
            .and_then(|r| r.get(k))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    match upd.get("kind").and_then(Value::as_str) {
        Some("search")
            if matches!(raw("variant").as_deref(), Some("WebSearch" | "XSearch"))
                || title.starts_with("Web search:")
                || title.starts_with("X search:") =>
        {
            let query = raw("query").or_else(|| {
                title
                    .split_once(':')
                    .map(|(_, q)| q.trim().to_owned())
                    .filter(|q| !q.is_empty())
            });
            // Wait for `tool_call_update` when an initial `tool_call` notification has not
            // populated the query yet, so de-duplication does not lock in an empty query.
            let is_initial_call =
                upd.get("sessionUpdate").and_then(Value::as_str) == Some("tool_call");
            let is_completed = upd.get("status").and_then(Value::as_str) == Some("completed");
            if query.is_none() && is_initial_call && !is_completed {
                return None;
            }
            Some(HostedWebActivity::Search { id, query })
        }
        _ if raw("variant").as_deref() == Some("WebFetch")
            || upd.get("kind").and_then(Value::as_str) == Some("fetch") =>
        {
            Some(HostedWebActivity::Fetch {
                id,
                url: raw("url").or_else(|| {
                    title
                        .strip_prefix("Fetch:")
                        .map(str::trim)
                        .filter(|u| !u.is_empty())
                        .map(str::to_owned)
                })?,
                pattern: raw("prompt"),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
pub(crate) fn test_codex_hosted_web_activity(item: &Value) -> Option<HostedWebActivity> {
    openai_hosted_web_activity(item)
}

#[cfg(test)]
pub(crate) fn test_grok_hosted_web_activity(upd: &Value) -> Option<HostedWebActivity> {
    grok_hosted_web_activity(upd)
}

impl StatefulDialect {
    #[must_use]
    pub fn default_args(self) -> Vec<String> {
        match self {
            Self::CodexAppServer => vec![
                // Headless app-server has no browser host; these default-on features made models
                // reach for an "unavailable browser host" instead of the caller's or built-in web
                // tools. `-c features.*` only warns on keys an older Codex does not know, unlike
                // `--disable`, which rejects them.
                "-c".to_owned(),
                "features.in_app_browser=false".to_owned(),
                "-c".to_owned(),
                "features.browser_use_external=false".to_owned(),
                "-c".to_owned(),
                "features.browser_use_full_cdp_access=false".to_owned(),
                "-c".to_owned(),
                "features.browser_annotation_api=false".to_owned(),
                "-c".to_owned(),
                "features.computer_use=false".to_owned(),
                "app-server".to_owned(),
                "--disable".to_owned(),
                "shell_tool".to_owned(),
                "--disable".to_owned(),
                "unified_exec".to_owned(),
                "--disable".to_owned(),
                "view_image".to_owned(),
                "--disable".to_owned(),
                "apps".to_owned(),
                "--disable".to_owned(),
                "browser_use".to_owned(),
                "--disable".to_owned(),
                "image_generation".to_owned(),
                "--disable".to_owned(),
                "multi_agent".to_owned(),
            ],
            Self::GrokAcp => vec![
                "agent".to_owned(),
                "--no-leader".to_owned(),
                "--always-approve".to_owned(),
                "stdio".to_owned(),
            ],
        }
    }

    /// Builds tailored CLI arguments calibrated to the target executable (`codex`, `grok`, or custom ACP binary).
    #[must_use]
    pub fn default_args_for_program(
        self,
        program: &Path,
        _enable_native_web_search: bool,
    ) -> Vec<String> {
        let stem = program
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match self {
            Self::CodexAppServer => {
                if stem.starts_with("codex") || stem.is_empty() {
                    Self::CodexAppServer.default_args()
                } else {
                    vec!["app-server".to_owned()]
                }
            }
            Self::GrokAcp => {
                if stem.starts_with("grok") || stem.is_empty() {
                    Self::GrokAcp.default_args()
                } else {
                    vec!["acp".to_owned()]
                }
            }
        }
    }
}

/// Built-in tools a `codex app-server` thread may register. Codex silently *skips* a dynamic tool
/// whose name is already registered (`ToolRegistry::register_external`), so a caller tool with
/// one of these names would be shadowed by the app-server's own sandboxed built-in.
const CODEX_BUILTIN_TOOL_NAMES: [&str; 27] = [
    "apply_patch",
    "exec",
    "exec_command",
    "write_stdin",
    "shell",
    "local_shell",
    "unified_exec",
    "update_plan",
    "view_image",
    "web_search",
    "tool_search",
    "request_user_input",
    "request_permissions",
    "spawn_agent",
    "send_message",
    "wait",
    "wait_agent",
    "list_agents",
    "interrupt_agent",
    "list_mcp_resources",
    "list_mcp_resource_templates",
    "read_mcp_resource",
    "get_context_remaining",
    "imagegen",
    "new_context",
    "wait_for_environment",
    "js_repl",
];

/// `codex app-server` dynamic tool names must match `^[a-zA-Z0-9_-]+$` (≤ 128 chars).
const CODEX_DYNAMIC_TOOL_NAME_MAX_LEN: usize = 128;

fn needs_codex_alias(name: &str) -> bool {
    name == "mcp"
        || name.starts_with("mcp__")
        || name.len() > CODEX_DYNAMIC_TOOL_NAME_MAX_LEN
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || CODEX_BUILTIN_TOOL_NAMES.contains(&name)
}

/// Renames caller tools that `codex app-server` would reject (`mcp`, `mcp__*`, invalid or overlong
/// identifiers) or shadow with a built-in (`apply_patch`, `update_plan`, …) to unique `lg_*`
/// aliases, in place. Returns `(alias, original)` pairs so calls can be mapped back.
pub fn alias_reserved_codex_tool_names(
    tools: &mut [StatefulClientToolSpec],
) -> Vec<(String, String)> {
    let mut taken: HashSet<String> = tools.iter().map(|t| t.name.clone()).collect();
    let mut aliases = Vec::new();
    for tool in tools.iter_mut() {
        if !needs_codex_alias(&tool.name) {
            continue;
        }
        let sanitized: String = tool
            .name
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                    ch
                } else {
                    '_'
                }
            })
            .take(CODEX_DYNAMIC_TOOL_NAME_MAX_LEN - 8)
            .collect();
        let base = format!("lg_{sanitized}");
        let mut alias = base.clone();
        let mut n = 2usize;
        while taken.contains(&alias) {
            alias = format!("{base}_{n}");
            n = n.saturating_add(1);
        }
        taken.insert(alias.clone());
        aliases.push((alias.clone(), std::mem::replace(&mut tool.name, alias)));
    }
    aliases
}

/// Developer note mapping aliased caller tools back to the names the harness instructions use.
#[must_use]
pub fn codex_tool_alias_note(aliases: &[(String, String)]) -> Option<String> {
    if aliases.is_empty() {
        return None;
    }
    let list: Vec<String> = aliases
        .iter()
        .map(|(alias, original)| format!("`{alias}` is the caller's `{original}`"))
        .collect();
    Some(format!(
        "<caller_tool_aliases>\nSome caller tools are exposed under gateway aliases; call them by the alias wherever instructions mention the original name: {}.\n</caller_tool_aliases>",
        list.join(", ")
    ))
}

/// Returns `true` when `program` refers to xAI's official `grok` / `grok-build` CLI.
#[must_use]
pub fn is_grok_cli_program(program: &Path) -> bool {
    program
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.to_ascii_lowercase().starts_with("grok"))
}

/// Server-initiated JSON-RPC tool-call request held open across HTTP turns while the client executes the tool.
#[derive(Clone, Debug)]
pub struct PendingRpcToolCall {
    pub call_id: String,
    pub req_id: Value,
    pub tool_name: String,
}

/// Client-supplied tool execution result delivered back into a suspended stateful session.
#[derive(Clone, Debug)]
pub struct ResumedToolOutput {
    pub call_id: String,
    pub output: String,
    pub is_error: bool,
    pub images: Vec<StatefulInputImage>,
}

/// Live dialect session handle established after `initialize` + `thread/start` or `session/new`.
#[derive(Clone, Debug)]
pub enum DialectSessionHandle {
    Codex {
        thread_id: String,
        active_model: String,
        enable_native_web_search: bool,
        /// Last cumulative `tokenUsage.total` seen on this thread; per-turn usage is the delta.
        usage_baseline: AcpUsage,
    },
    GrokAcp {
        session_id: String,
        active_model: String,
        available_models: Vec<String>,
        effort_options: Vec<String>,
        supports_effort_option: bool,
        used_meta_system_override: bool,
    },
}

impl DialectSessionHandle {
    #[must_use]
    pub fn remote_id(&self) -> &str {
        match self {
            Self::Codex { thread_id, .. } => thread_id,
            Self::GrokAcp { session_id, .. } => session_id,
        }
    }

    #[must_use]
    pub fn active_model(&self) -> &str {
        match self {
            Self::Codex { active_model, .. } | Self::GrokAcp { active_model, .. } => active_model,
        }
    }
}

/// Suspension state returned at the end of a turn step when the session remains warm.
#[derive(Debug)]
pub enum DialectTurnOutcome {
    /// Turn finished cleanly (`end_turn`, `max_tokens`, etc.); session is idle at a turn boundary.
    CompletedIdle,
    /// `codex app-server` is paused awaiting `DynamicToolCallResponse` on `pending` JSON-RPC request IDs.
    SuspendedCodexTools { pending: Vec<PendingRpcToolCall> },
    /// `grok-acp` `session/prompt` remains in flight awaiting loopback MCP or stdio tool replies.
    SuspendedAcpPrompt {
        prompt_rx: oneshot::Receiver<Result<Value, StatefulRpcError>>,
        pending_rpc: Vec<PendingRpcToolCall>,
    },
}

/// Executes a single turn over a spawned stateful stdio peer, streaming events to events_tx.
pub async fn run_turn_on_spawned_peer(
    spawn_cfg: &StdioSpawnConfig,
    input: &StatefulTurnInput,
    events_tx: &mpsc::Sender<Result<StatefulStreamEvent, StatefulRpcError>>,
) -> Result<(), StatefulRpcError> {
    run_turn_on_spawned_peer_with_handler(spawn_cfg, input, events_tx, |_, _| async {
        DynamicToolDisposition::SuspendToClient
    })
    .await
}

/// Executes a single turn over a spawned stateful stdio peer with a custom in-band tool handler.
pub async fn run_turn_on_spawned_peer_with_handler<F, Fut>(
    spawn_cfg: &StdioSpawnConfig,
    input: &StatefulTurnInput,
    events_tx: &mpsc::Sender<Result<StatefulStreamEvent, StatefulRpcError>>,
    mut on_tool_call: F,
) -> Result<(), StatefulRpcError>
where
    F: FnMut(String, Value) -> Fut + Send,
    Fut: Future<Output = DynamicToolDisposition> + Send,
{
    let peer = StdioRpcPeer::spawn(spawn_cfg)?;
    run_turn_on_peer_with_handler(&peer, input, events_tx, &mut on_tool_call).await
}

/// Executes a single turn over an already-connected [`StdioRpcPeer`] (enabling deterministic duplex unit tests).
pub async fn run_turn_on_peer(
    peer: &StdioRpcPeer,
    input: &StatefulTurnInput,
    events_tx: &mpsc::Sender<Result<StatefulStreamEvent, StatefulRpcError>>,
) -> Result<(), StatefulRpcError> {
    run_turn_on_peer_with_handler(peer, input, events_tx, |_, _| async {
        DynamicToolDisposition::SuspendToClient
    })
    .await
}

/// Executes a single turn over an already-connected [`StdioRpcPeer`] with an in-band tool-call handler.
pub async fn run_turn_on_peer_with_handler<F, Fut>(
    peer: &StdioRpcPeer,
    input: &StatefulTurnInput,
    events_tx: &mpsc::Sender<Result<StatefulStreamEvent, StatefulRpcError>>,
    mut on_tool_call: F,
) -> Result<(), StatefulRpcError>
where
    F: FnMut(String, Value) -> Fut + Send,
    Fut: Future<Output = DynamicToolDisposition> + Send,
{
    let custom_names: HashSet<String> = input
        .dynamic_tools
        .iter()
        .filter(|t| t.is_custom_freeform)
        .map(|t| t.name.clone())
        .collect();
    let mut handle = start_dialect_session(peer, input, true, false).await?;
    let (_never_tx, mut never_rx) = watch::channel(false);
    let outcome = execute_session_turn_step(
        peer,
        &mut handle,
        &custom_names,
        &input.model,
        input.effort,
        input.system_instructions.as_deref(),
        &input.prompt_text,
        &input.images,
        events_tx,
        &mut never_rx,
        &mut on_tool_call,
    )
    .await?;

    match outcome {
        DialectTurnOutcome::CompletedIdle => {}
        DialectTurnOutcome::SuspendedCodexTools { .. } => {
            let _ = peer
                .notify("turn/interrupt", &json!({ "threadId": handle.remote_id() }))
                .await;
        }
        DialectTurnOutcome::SuspendedAcpPrompt { .. } => {
            let _ = peer
                .notify(
                    "session/cancel",
                    &json!({ "sessionId": handle.remote_id() }),
                )
                .await;
        }
    }
    Ok(())
}

fn build_codex_thread_config(
    mcp_servers: &[McpServerConfig],
    enable_native_web_search: bool,
) -> Value {
    let mut cfg = serde_json::Map::new();
    // Pin upstream model_provider to `openai` so `codex app-server` never loops back into
    // Liftgate when the user's global `~/.codex/config.toml` has `model_provider = "liftgate"`.
    cfg.insert(
        "model_provider".to_owned(),
        Value::String("openai".to_owned()),
    );
    // The caller harness brings its own environment, permissions and skills context; the
    // app-server's versions describe the isolated gateway directory and its read-only sandbox,
    // which made models refuse edits that the caller's own tools would perform.
    for key in [
        "include_permissions_instructions",
        "include_environment_context",
        "include_apps_instructions",
        "include_collaboration_mode_instructions",
        "skills.include_instructions",
    ] {
        cfg.insert(key.to_owned(), Value::Bool(false));
    }
    cfg.insert(
        "web_search".to_owned(),
        Value::String(
            if enable_native_web_search {
                "live"
            } else {
                "disabled"
            }
            .to_owned(),
        ),
    );
    let mut servers = serde_json::Map::new();
    for srv in mcp_servers {
        if let Some(ref url) = srv.url {
            servers.insert(srv.name.clone(), json!({ "url": url }));
        } else if let Some(ref command) = srv.command {
            servers.insert(
                srv.name.clone(),
                json!({
                    "command": command,
                    "args": srv.args,
                }),
            );
        }
    }
    if !servers.is_empty() {
        cfg.insert("mcp_servers".to_owned(), Value::Object(servers));
    }
    Value::Object(cfg)
}

fn serialize_tool_arguments(args_val: &Value, is_custom: bool) -> String {
    if let Some(s) = args_val.as_str() {
        return s.to_owned();
    }
    if is_custom
        && let Some(obj) = args_val.as_object()
        && let Some(raw) = obj
            .get("input")
            .or_else(|| obj.get("code"))
            .or_else(|| obj.get("patch"))
            .and_then(Value::as_str)
    {
        return raw.to_owned();
    }
    args_val.to_string()
}

/// Initializes a newly-spawned `StdioRpcPeer` and opens a warm `codex app-server` thread or `grok-acp` session.
pub async fn start_dialect_session(
    peer: &StdioRpcPeer,
    input: &StatefulTurnInput,
    enable_native_web_search: bool,
    is_grok_native: bool,
) -> Result<DialectSessionHandle, StatefulRpcError> {
    start_dialect_session_with_auth(peer, input, enable_native_web_search, is_grok_native, None)
        .await
}

/// Initializes a newly-spawned `StdioRpcPeer` with optional in-memory API-key login (`codex app-server`).
pub async fn start_dialect_session_with_auth(
    peer: &StdioRpcPeer,
    input: &StatefulTurnInput,
    enable_native_web_search: bool,
    is_grok_native: bool,
    api_key: Option<&str>,
) -> Result<DialectSessionHandle, StatefulRpcError> {
    match input.dialect {
        StatefulDialect::CodexAppServer => {
            let _: Value = peer
                .request(
                    "initialize",
                    &json!({
                        "clientInfo": {
                            "name": "liftgate",
                            "title": "Liftgate Multi-Provider Gateway",
                            "version": env!("CARGO_PKG_VERSION"),
                        },
                        "capabilities": {
                            "experimentalApi": true,
                        },
                    }),
                )
                .await?;
            peer.notify("initialized", &json!({})).await?;
            if let Some(key) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
                let _: Value = peer
                    .request(
                        "account/login/start",
                        &json!({
                            "type": "apiKey",
                            "apiKey": key,
                        }),
                    )
                    .await?;
            }

            let mut thread_params = json!({
                "model": input.model,
                "cwd": input.cwd.to_string_lossy(),
                "sandbox": "read-only",
                "approvalPolicy": "never",
                "ephemeral": true,
                "config": build_codex_thread_config(&input.mcp_servers, enable_native_web_search),
            });
            if let Some(obj) = thread_params.as_object_mut() {
                if let Some(sys) = input
                    .system_instructions
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    obj.insert(
                        "developerInstructions".to_owned(),
                        Value::String(sys.to_owned()),
                    );
                }
                if !input.dynamic_tools.is_empty() {
                    let specs: Vec<Value> = input
                        .dynamic_tools
                        .iter()
                        .map(|t| {
                            json!({
                                "type": "function",
                                "name": t.name,
                                "description": t.description,
                                "inputSchema": t.input_schema,
                            })
                        })
                        .collect();
                    obj.insert("dynamicTools".to_owned(), Value::Array(specs));
                }
            }

            let thread_res: Value = peer.request("thread/start", &thread_params).await?;
            let thread_id = thread_res
                .get("thread")
                .and_then(|t| t.get("id"))
                .or_else(|| thread_res.get("threadId"))
                .and_then(Value::as_str)
                .unwrap_or("thread_default")
                .to_owned();

            Ok(DialectSessionHandle::Codex {
                thread_id,
                active_model: input.model.clone(),
                enable_native_web_search,
                usage_baseline: AcpUsage::default(),
            })
        }
        StatefulDialect::GrokAcp => {
            let trimmed_sys = input
                .system_instructions
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());

            let mut init_params = json!({
                "protocolVersion": ACP_PROTOCOL_VERSION,
                "clientCapabilities": {
                    "fs": { "readTextFile": false, "writeTextFile": false },
                    "terminal": false
                },
                "clientInfo": {
                    "name": "liftgate",
                    "version": env!("CARGO_PKG_VERSION")
                }
            });
            if is_grok_native && let Some(init_obj) = init_params.as_object_mut() {
                let mut init_meta = serde_json::Map::new();
                init_meta.insert("startupHints".to_owned(), json!({ "nonInteractive": true }));
                if let Some(sys) = trimmed_sys {
                    init_meta.insert(
                        "systemPromptOverride".to_owned(),
                        Value::String(sys.to_owned()),
                    );
                }
                init_obj.insert("_meta".to_owned(), Value::Object(init_meta));
            }

            let init_res: Value = peer.request("initialize", &init_params).await?;
            let (mut available_models, mut current_model) = extract_acp_model_catalog(&init_res);
            let initial_target_model = select_supported_acp_model(
                &input.model,
                &available_models,
                current_model.as_deref(),
            );

            let mut disallowed_tools = vec![
                "enter_plan_mode",
                "exit_plan_mode",
                "ask_user_question",
                "send_feedback",
                "memory_search",
                "memory_get",
                "send_subagent_message",
                "lsp",
                "image_gen",
                "image_edit",
                "image_to_video",
                "reference_to_video",
                "x_search",
            ];
            if !enable_native_web_search {
                disallowed_tools.push("web_search");
                disallowed_tools.push("web_fetch");
            }
            let mut allowed_tools = vec!["mcp__lg__*"];
            if enable_native_web_search {
                // Grok keeps its backend search only when the allowlist also names the
                // toolset ids; `WebSearch`/`WebFetch` alone silently drop search.
                allowed_tools.extend(["WebSearch", "WebFetch", "web_search", "web_fetch"]);
            }

            let mut meta = serde_json::Map::new();
            meta.insert("yoloMode".to_owned(), Value::Bool(true));
            meta.insert("askUserQuestion".to_owned(), Value::Bool(false));
            if !initial_target_model.is_empty() {
                meta.insert(
                    "modelId".to_owned(),
                    Value::String(initial_target_model.clone()),
                );
            }
            // Omit `toolConfig` so `grok-build` constructs its default toolset (which includes
            // `search_tool` + `use_tool` for MCP dispatch), then restrict via `tools: ["mcp__lg__*"]`
            // (`xai-grok-agent/src/tool_list.rs` keeps ONLY `search_tool` + `use_tool` and strips all
            // local host filesystem/shell/media tools).
            meta.insert(
                "agentProfile".to_owned(),
                json!({
                    "name": "liftgate-acp",
                    "description": "Liftgate API gateway session",
                    "discoverSkills": false,
                    "agentsMd": false,
                    "disallowedTools": disallowed_tools,
                    "tools": allowed_tools,
                }),
            );
            if let Some(sys) = trimmed_sys {
                meta.insert(
                    "systemPromptOverride".to_owned(),
                    Value::String(sys.to_owned()),
                );
            }

            let mut session_new_params = json!({
                "cwd": input.cwd.to_string_lossy(),
                "mcpServers": input.mcp_servers,
                "_meta": Value::Object(meta),
            });
            if !input.dynamic_tools.is_empty()
                && input.mcp_servers.is_empty()
                && let Some(obj) = session_new_params.as_object_mut()
            {
                let tools_arr: Vec<Value> = input
                    .dynamic_tools
                    .iter()
                    .map(|t| {
                        json!({
                            "name": t.name,
                            "description": t.description,
                            "inputSchema": t.input_schema,
                        })
                    })
                    .collect();
                obj.insert("tools".to_owned(), Value::Array(tools_arr));
            }

            let new_res: Value = peer.request("session/new", &session_new_params).await?;
            let session_id = new_res
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or("sess_default")
                .to_owned();
            let (new_models, new_current) = extract_acp_model_catalog(&new_res);
            if !new_models.is_empty() {
                available_models = new_models;
            }
            if new_current.is_some() {
                current_model = new_current;
            }
            let (supports_effort_option, mut effort_options) = extract_acp_effort_options(&new_res);
            let effective_model = select_supported_acp_model(
                &input.model,
                &available_models,
                current_model.as_deref(),
            );

            if !effective_model.is_empty() {
                peer.request::<_, Value>(
                    "session/set_model",
                    &json!({
                        "sessionId": session_id,
                        "modelId": effective_model,
                    }),
                )
                .await?;
            }
            if supports_effort_option && let Some(eff) = input.effort {
                let eff_val = select_supported_acp_effort(eff.as_suffix(), &effort_options);
                if let Ok(cfg_res) = peer
                    .request::<_, Value>(
                        "session/set_config_option",
                        &json!({
                            "sessionId": session_id,
                            "configId": "reasoning_effort",
                            "value": eff_val,
                        }),
                    )
                    .await
                {
                    let (_, updated_opts) = extract_acp_effort_options(&cfg_res);
                    if !updated_opts.is_empty() {
                        effort_options = updated_opts;
                    }
                }
            }

            Ok(DialectSessionHandle::GrokAcp {
                session_id,
                active_model: effective_model,
                available_models,
                effort_options,
                supports_effort_option,
                used_meta_system_override: is_grok_native && trimmed_sys.is_some(),
            })
        }
    }
}

/// Starts a new turn (`turn/start` or `session/prompt`) on an initialized [`DialectSessionHandle`].
#[expect(
    clippy::too_many_arguments,
    reason = "explicit dialect turn state keeps hot path allocation-free"
)]
pub async fn execute_session_turn_step<F, Fut>(
    peer: &StdioRpcPeer,
    handle: &mut DialectSessionHandle,
    custom_tool_names: &HashSet<String>,
    model: &str,
    effort: Option<ReasoningEffort>,
    first_turn_system_fallback: Option<&str>,
    prompt_text: &str,
    images: &[StatefulInputImage],
    events_tx: &mpsc::Sender<Result<StatefulStreamEvent, StatefulRpcError>>,
    external_mcp_suspend: &mut watch::Receiver<bool>,
    on_tool_call: &mut F,
) -> Result<DialectTurnOutcome, StatefulRpcError>
where
    F: FnMut(String, Value) -> Fut + Send,
    Fut: Future<Output = DynamicToolDisposition> + Send,
{
    match handle {
        DialectSessionHandle::Codex {
            thread_id,
            active_model,
            enable_native_web_search,
            usage_baseline,
        } => {
            let mut input_items: Vec<Value> = Vec::with_capacity(1 + images.len());
            if !prompt_text.is_empty() || images.is_empty() {
                input_items.push(json!({
                    "type": "text",
                    "text": prompt_text,
                }));
            }
            for img in images {
                input_items.push(json!({
                    "type": "image",
                    "url": format!("data:{};base64,{}", img.media_type, img.data),
                }));
            }
            let mut turn_params = json!({
                "threadId": thread_id,
                "input": input_items,
                "sandboxPolicy": {
                    "type": "readOnly",
                    "networkAccess": *enable_native_web_search,
                },
            });
            if let Some(obj) = turn_params.as_object_mut() {
                if !model.trim().is_empty() && model != active_model {
                    obj.insert("model".to_owned(), Value::String(model.to_owned()));
                    active_model.clear();
                    active_model.push_str(model);
                }
                if let Some(eff) = effort {
                    obj.insert(
                        "effort".to_owned(),
                        Value::String(eff.as_suffix().to_owned()),
                    );
                }
            }
            let _: Value = peer.request("turn/start", &turn_params).await?;
            pump_codex_turn_stream(
                peer,
                custom_tool_names,
                usage_baseline,
                events_tx,
                on_tool_call,
            )
            .await
        }
        DialectSessionHandle::GrokAcp {
            session_id,
            active_model,
            available_models,
            effort_options,
            supports_effort_option,
            used_meta_system_override,
        } => {
            let target_model =
                select_supported_acp_model(model, available_models, Some(active_model.as_str()));
            if !target_model.is_empty() && target_model != *active_model {
                peer.request::<_, Value>(
                    "session/set_model",
                    &json!({
                        "sessionId": session_id,
                        "modelId": target_model,
                    }),
                )
                .await?;
                active_model.clear();
                active_model.push_str(&target_model);
            }
            if *supports_effort_option && let Some(eff) = effort {
                let eff_val = select_supported_acp_effort(eff.as_suffix(), effort_options);
                let _ = peer
                    .request::<_, Value>(
                        "session/set_config_option",
                        &json!({
                            "sessionId": session_id,
                            "configId": "reasoning_effort",
                            "value": eff_val,
                        }),
                    )
                    .await;
            }

            let full_prompt = if !*used_meta_system_override
                && let Some(sys) = first_turn_system_fallback
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                format!(
                    "<developer_instructions>\n{sys}\n</developer_instructions>\n\n{prompt_text}"
                )
            } else {
                prompt_text.to_owned()
            };

            let mut prompt_blocks: Vec<Value> = Vec::with_capacity(1 + images.len());
            if !full_prompt.is_empty() || images.is_empty() {
                prompt_blocks.push(json!({
                    "type": "text",
                    "text": full_prompt,
                }));
            }
            for img in images {
                prompt_blocks.push(json!({
                    "type": "image",
                    "data": img.data,
                    "mimeType": img.media_type,
                }));
            }
            let prompt_params = json!({
                "sessionId": session_id,
                "prompt": prompt_blocks,
            });
            let prompt_rx = peer.start_request("session/prompt", &prompt_params).await?;
            pump_acp_turn_stream(
                peer,
                custom_tool_names,
                prompt_rx,
                events_tx,
                external_mcp_suspend,
                on_tool_call,
            )
            .await
        }
    }
}

/// Resumes a suspended [`DialectTurnOutcome`] by delivering client tool outputs directly on the warm stdio stream.
#[expect(
    clippy::too_many_arguments,
    reason = "explicit suspended continuation state keeps resumption cancel-safe"
)]
pub async fn resume_suspended_session_step<F, Fut>(
    peer: &StdioRpcPeer,
    handle: &mut DialectSessionHandle,
    custom_tool_names: &HashSet<String>,
    suspended: DialectTurnOutcome,
    tool_outputs: &[ResumedToolOutput],
    trailing_user_note: Option<&str>,
    events_tx: &mpsc::Sender<Result<StatefulStreamEvent, StatefulRpcError>>,
    external_mcp_suspend: &mut watch::Receiver<bool>,
    on_tool_call: &mut F,
) -> Result<DialectTurnOutcome, StatefulRpcError>
where
    F: FnMut(String, Value) -> Fut + Send,
    Fut: Future<Output = DynamicToolDisposition> + Send,
{
    match suspended {
        DialectTurnOutcome::CompletedIdle => Ok(DialectTurnOutcome::CompletedIdle),
        DialectTurnOutcome::SuspendedCodexTools { pending } => {
            let total_pending = pending.len();
            for (idx, item) in pending.into_iter().enumerate() {
                let matched = find_matching_tool_output(tool_outputs, &item.call_id);
                let (mut text, is_error, extra_imgs) = match matched {
                    Some(out) => (out.output.clone(), out.is_error, out.images.as_slice()),
                    None => (
                        format!("Tool call `{}` was not executed by caller.", item.tool_name),
                        true,
                        &[][..],
                    ),
                };
                if idx + 1 == total_pending
                    && let Some(note) = trailing_user_note.map(str::trim).filter(|s| !s.is_empty())
                {
                    if !text.is_empty() {
                        text.push_str("\n\n");
                    }
                    text.push_str("[User follow-up]: ");
                    text.push_str(note);
                }
                let mut content_items = Vec::with_capacity(1 + extra_imgs.len());
                content_items.push(json!({
                    "type": "inputText",
                    "text": text,
                }));
                for img in extra_imgs {
                    content_items.push(json!({
                        "type": "inputImage",
                        "imageUrl": format!("data:{};base64,{}", img.media_type, img.data),
                    }));
                }
                peer.respond(
                    item.req_id,
                    &json!({
                        "contentItems": content_items,
                        "success": !is_error,
                    }),
                )
                .await?;
            }
            let mut scratch = AcpUsage::default();
            let baseline = match handle {
                DialectSessionHandle::Codex { usage_baseline, .. } => usage_baseline,
                DialectSessionHandle::GrokAcp { .. } => &mut scratch,
            };
            pump_codex_turn_stream(peer, custom_tool_names, baseline, events_tx, on_tool_call).await
        }
        DialectTurnOutcome::SuspendedAcpPrompt {
            prompt_rx,
            pending_rpc,
        } => {
            for item in pending_rpc {
                let (text, is_error) = match find_matching_tool_output(tool_outputs, &item.call_id)
                {
                    Some(out) => (out.output.clone(), out.is_error),
                    None => (
                        format!("Tool call `{}` was not executed by caller.", item.tool_name),
                        true,
                    ),
                };
                peer.respond(
                    item.req_id,
                    &json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": is_error,
                    }),
                )
                .await?;
            }
            pump_acp_turn_stream(
                peer,
                custom_tool_names,
                prompt_rx,
                events_tx,
                external_mcp_suspend,
                on_tool_call,
            )
            .await
        }
    }
}

/// Matches a client tool result against a provider `call_id` (handling `call_` <-> `toolu_` cross-protocol stems).
#[must_use]
pub fn normalize_tool_call_stem(call_id: &str) -> &str {
    call_id
        .strip_prefix("toolu_")
        .or_else(|| call_id.strip_prefix("call_"))
        .unwrap_or(call_id)
}

fn find_matching_tool_output<'a>(
    outputs: &'a [ResumedToolOutput],
    target_call_id: &str,
) -> Option<&'a ResumedToolOutput> {
    if let Some(exact) = outputs.iter().find(|o| o.call_id == target_call_id) {
        return Some(exact);
    }
    let stem = normalize_tool_call_stem(target_call_id);
    outputs
        .iter()
        .find(|o| normalize_tool_call_stem(&o.call_id) == stem)
}

async fn pump_codex_turn_stream<F, Fut>(
    peer: &StdioRpcPeer,
    custom_names: &HashSet<String>,
    usage_baseline: &mut AcpUsage,
    events_tx: &mpsc::Sender<Result<StatefulStreamEvent, StatefulRpcError>>,
    on_tool_call: &mut F,
) -> Result<DialectTurnOutcome, StatefulRpcError>
where
    F: FnMut(String, Value) -> Fut + Send,
    Fut: Future<Output = DynamicToolDisposition> + Send,
{
    let mut suspended_calls: Vec<PendingRpcToolCall> = Vec::new();

    loop {
        let maybe_msg = if suspended_calls.is_empty() {
            peer.next_inbound().await
        } else if let Some(immediate) = peer.try_next_inbound().await {
            Some(immediate)
        } else {
            let settle = tokio::time::sleep(Duration::from_millis(PARALLEL_TOOL_CALL_SETTLE_MS));
            tokio::pin!(settle);
            tokio::select! {
                biased;
                m = peer.next_inbound() => m,
                () = &mut settle => None,
            }
        };

        let Some(msg) = maybe_msg else {
            if !suspended_calls.is_empty() {
                let _ = events_tx
                    .send(Ok(StatefulStreamEvent::Completed {
                        stop_reason: "tool_use".to_owned(),
                    }))
                    .await;
                return Ok(DialectTurnOutcome::SuspendedCodexTools {
                    pending: suspended_calls,
                });
            }
            return Err(StatefulRpcError::ChannelClosed);
        };

        if let Some(req_id) = msg.id {
            if msg.method == "item/tool/call" {
                let call_id = msg
                    .params
                    .get("callId")
                    .or_else(|| msg.params.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("call_codex_dyn")
                    .to_owned();
                let tool_name = msg
                    .params
                    .get("tool")
                    .or_else(|| msg.params.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let args_val = msg
                    .params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match on_tool_call(tool_name.clone(), args_val.clone()).await {
                    DynamicToolDisposition::LocalReply { text, is_error } => {
                        let _ = peer
                            .respond(
                                req_id,
                                &json!({
                                    "contentItems": [{
                                        "type": "inputText",
                                        "text": text,
                                    }],
                                    "success": !is_error,
                                }),
                            )
                            .await;
                        continue;
                    }
                    DynamicToolDisposition::SuspendToClient => {
                        let is_custom = custom_names.contains(&tool_name);
                        let args_json = serialize_tool_arguments(&args_val, is_custom);
                        let _ = events_tx
                            .send(Ok(StatefulStreamEvent::ToolCall {
                                id: call_id.clone(),
                                name: tool_name.clone(),
                                arguments_json: args_json,
                                is_custom,
                            }))
                            .await;
                        suspended_calls.push(PendingRpcToolCall {
                            call_id,
                            req_id,
                            tool_name,
                        });
                        continue;
                    }
                }
            }
            // Never approve gateway-host command execution or file mutation behind the caller harness's back.
            let _ = peer
                .respond(req_id, &json!({ "decision": "decline" }))
                .await;
            continue;
        }
        match msg.method.as_str() {
            "item/agentMessage/delta" => {
                if let Some(delta) = msg.params.get("delta").and_then(Value::as_str)
                    && !delta.is_empty()
                {
                    let _ = events_tx
                        .send(Ok(StatefulStreamEvent::TextDelta(delta.to_owned())))
                        .await;
                }
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                if let Some(delta) = msg.params.get("delta").and_then(Value::as_str)
                    && !delta.is_empty()
                {
                    let _ = events_tx
                        .send(Ok(StatefulStreamEvent::ReasoningDelta(delta.to_owned())))
                        .await;
                }
            }
            "item/completed" => {
                if let Some(activity) = msg.params.get("item").and_then(openai_hosted_web_activity)
                {
                    let _ = events_tx
                        .send(Ok(StatefulStreamEvent::HostedWeb(activity)))
                        .await;
                }
            }
            "thread/tokenUsage/updated" | "turn/tokenUsage/updated" => {
                // Codex re-sends `TokenCount` when rate limits refresh (carrying the previous
                // call's `last`), so diff the cumulative `total` instead of summing `last`.
                let token_usage = msg.params.get("tokenUsage");
                let current = token_usage
                    .and_then(|u| u.get("total"))
                    .and_then(parse_codex_token_usage);
                let delta = match current {
                    Some(total) => {
                        let delta = codex_usage_delta(total, *usage_baseline);
                        *usage_baseline = total;
                        delta
                    }
                    None => token_usage
                        .and_then(|u| u.get("last"))
                        .or_else(|| msg.params.get("usage"))
                        .and_then(parse_codex_token_usage),
                };
                if let Some(delta) = delta {
                    let _ = events_tx.send(Ok(StatefulStreamEvent::Usage(delta))).await;
                }
            }
            "turn/completed" => {
                if let Some(err_obj) = msg
                    .params
                    .get("turn")
                    .and_then(|t| t.get("error"))
                    .filter(|v| !v.is_null())
                {
                    let message = err_obj
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("codex app-server turn failed")
                        .to_owned();
                    let lower = message.to_ascii_lowercase();
                    if lower.contains("429")
                        || lower.contains("rate limit")
                        || lower.contains("quota")
                    {
                        return Err(StatefulRpcError::RateLimited { code: 429, message });
                    }
                    return Err(StatefulRpcError::Rpc {
                        code: -32000,
                        message,
                    });
                }
                let stop_reason = msg
                    .params
                    .get("turn")
                    .and_then(|t| t.get("status"))
                    .and_then(Value::as_str)
                    .map(|s| if s == "completed" { "end_turn" } else { s })
                    .unwrap_or("end_turn")
                    .to_owned();
                let _ = events_tx
                    .send(Ok(StatefulStreamEvent::Completed { stop_reason }))
                    .await;
                return Ok(DialectTurnOutcome::CompletedIdle);
            }
            _ => {}
        }
    }
}

async fn pump_acp_turn_stream<F, Fut>(
    peer: &StdioRpcPeer,
    custom_names: &HashSet<String>,
    mut prompt_rx: oneshot::Receiver<Result<Value, StatefulRpcError>>,
    events_tx: &mpsc::Sender<Result<StatefulStreamEvent, StatefulRpcError>>,
    external_mcp_suspend: &mut watch::Receiver<bool>,
    on_tool_call: &mut F,
) -> Result<DialectTurnOutcome, StatefulRpcError>
where
    F: FnMut(String, Value) -> Fut + Send,
    Fut: Future<Output = DynamicToolDisposition> + Send,
{
    loop {
        if *external_mcp_suspend.borrow() {
            return Ok(DialectTurnOutcome::SuspendedAcpPrompt {
                prompt_rx,
                pending_rpc: Vec::new(),
            });
        }
        tokio::select! {
            biased;
            Ok(()) = external_mcp_suspend.changed() => {
                if *external_mcp_suspend.borrow() {
                    return Ok(DialectTurnOutcome::SuspendedAcpPrompt {
                        prompt_rx,
                        pending_rpc: Vec::new(),
                    });
                }
            }
            maybe_msg = peer.next_inbound() => {
                let Some(msg) = maybe_msg else {
                    let prompt_res = prompt_rx.await.map_err(|_| StatefulRpcError::ChannelClosed)??;
                    let stop_reason = prompt_res
                        .get("stopReason")
                        .and_then(Value::as_str)
                        .unwrap_or("end_turn")
                        .to_owned();
                    let _ = events_tx
                        .send(Ok(StatefulStreamEvent::Completed { stop_reason }))
                        .await;
                    return Ok(DialectTurnOutcome::CompletedIdle);
                };
                if let Some(req_id) = msg.id {
                    if matches!(
                        msg.method.as_str(),
                        "tool/call" | "session/tool_call" | "item/tool/call"
                    ) {
                        let call_id = msg
                            .params
                            .get("callId")
                            .or_else(|| msg.params.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("call_acp_dyn")
                            .to_owned();
                        let tool_name = msg
                            .params
                            .get("tool")
                            .or_else(|| msg.params.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        let args_val = msg
                            .params
                            .get("arguments")
                            .or_else(|| msg.params.get("input"))
                            .cloned()
                            .unwrap_or_else(|| json!({}));
                        match on_tool_call(tool_name.clone(), args_val.clone()).await {
                            DynamicToolDisposition::LocalReply { text, is_error } => {
                                let _ = peer
                                    .respond(
                                        req_id,
                                        &json!({
                                            "content": [{ "type": "text", "text": text }],
                                            "isError": is_error,
                                        }),
                                    )
                                    .await;
                                continue;
                            }
                            DynamicToolDisposition::SuspendToClient => {
                                let is_custom = custom_names.contains(&tool_name);
                                let args_json = serialize_tool_arguments(&args_val, is_custom);
                                let _ = events_tx
                                    .send(Ok(StatefulStreamEvent::ToolCall {
                                        id: call_id.clone(),
                                        name: tool_name.clone(),
                                        arguments_json: args_json,
                                        is_custom,
                                    }))
                                    .await;
                                let _ = events_tx
                                    .send(Ok(StatefulStreamEvent::Completed {
                                        stop_reason: "tool_use".to_owned(),
                                    }))
                                    .await;
                                return Ok(DialectTurnOutcome::SuspendedAcpPrompt {
                                    prompt_rx,
                                    pending_rpc: vec![PendingRpcToolCall {
                                        call_id,
                                        req_id,
                                        tool_name,
                                    }],
                                });
                            }
                        }
                    }
                    let is_mcp_permission = msg
                        .params
                        .get("toolCall")
                        .is_some_and(|tc| {
                            let by_meta = tc
                                .get("_meta")
                                .and_then(|m| m.get("x.ai/tool"))
                                .and_then(|t| t.get("namespace"))
                                .and_then(Value::as_str)
                                .is_some_and(|ns| ns.eq_ignore_ascii_case("mcp"));
                            let by_name = tc
                                .get("title")
                                .or_else(|| tc.get("name"))
                                .and_then(Value::as_str)
                                .is_some_and(|n| {
                                    n.starts_with("mcp_")
                                        || n.starts_with("lg__")
                                        || n.starts_with("lg:")
                                        || n.starts_with("lg/")
                                        || n == "use_tool"
                                        || n == "search_tool"
                                });
                            by_meta || by_name
                        });
                    let option_id = select_permission_option_id(&msg.params, is_mcp_permission);
                    let _ = peer
                        .respond(
                            req_id,
                            &json!({ "outcome": { "outcome": "selected", "optionId": option_id } }),
                        )
                        .await;
                    continue;
                }
                forward_acp_notification(&msg.method, &msg.params, events_tx).await;
            }
            res = &mut prompt_rx => {
                let prompt_res = res.map_err(|_| StatefulRpcError::ChannelClosed)??;
                while let Some(msg) = peer.try_next_inbound().await {
                    forward_acp_notification(&msg.method, &msg.params, events_tx).await;
                }
                let res_usage_val = prompt_res
                    .get("usage")
                    .or_else(|| prompt_res.get("_meta").and_then(|m| m.get("usage")))
                    .or_else(|| prompt_res.get("_meta"));
                if let Some(usage_val) = res_usage_val
                    && let Some(usage) = parse_acp_usage(usage_val)
                {
                    let _ = events_tx
                        .send(Ok(StatefulStreamEvent::PromptUsageTotals(usage)))
                        .await;
                }
                let stop_reason = prompt_res
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or("end_turn")
                    .to_owned();
                let _ = events_tx
                    .send(Ok(StatefulStreamEvent::Completed { stop_reason }))
                    .await;
                return Ok(DialectTurnOutcome::CompletedIdle);
            }
        }
    }
}

/// Parses a Codex `TokenUsageBreakdown` (`inputTokens` includes `cachedInputTokens`).
fn parse_codex_token_usage(usage_obj: &Value) -> Option<AcpUsage> {
    let field = |k: &str| usage_obj.get(k).and_then(Value::as_u64).unwrap_or(0);
    let raw_input = field("inputTokens");
    let cached_read = field("cachedInputTokens");
    let output_tokens = field("outputTokens");
    Some(AcpUsage {
        total_tokens: raw_input.saturating_add(output_tokens),
        input_tokens: raw_input.saturating_sub(cached_read),
        output_tokens,
        thought_tokens: field("reasoningOutputTokens"),
        cached_read_tokens: cached_read,
        cached_write_tokens: 0,
    })
}

/// Component-wise `total - baseline`; `None` when nothing new was billed.
fn codex_usage_delta(total: AcpUsage, baseline: AcpUsage) -> Option<AcpUsage> {
    let delta = AcpUsage {
        total_tokens: total.total_tokens.saturating_sub(baseline.total_tokens),
        input_tokens: total.input_tokens.saturating_sub(baseline.input_tokens),
        output_tokens: total.output_tokens.saturating_sub(baseline.output_tokens),
        thought_tokens: total.thought_tokens.saturating_sub(baseline.thought_tokens),
        cached_read_tokens: total
            .cached_read_tokens
            .saturating_sub(baseline.cached_read_tokens),
        cached_write_tokens: total
            .cached_write_tokens
            .saturating_sub(baseline.cached_write_tokens),
    };
    (delta.total_tokens > 0 || delta.output_tokens > 0).then_some(delta)
}

/// Parses a Messages-style per-call usage object (`input_tokens` uncached).
fn parse_response_usage(usage_val: &Value) -> Option<AcpUsage> {
    let field = |k: &str| usage_val.get(k).and_then(Value::as_u64).unwrap_or(0);
    let uncached = field("input_tokens");
    let cached_read = field("cache_read_input_tokens");
    let cached_write = field("cache_creation_input_tokens");
    let output_tokens = field("output_tokens");
    let thought_tokens = field("reasoning_tokens");
    if uncached == 0 && cached_read == 0 && cached_write == 0 && output_tokens == 0 {
        return None;
    }
    Some(AcpUsage {
        total_tokens: uncached
            .saturating_add(cached_read)
            .saturating_add(cached_write)
            .saturating_add(output_tokens),
        input_tokens: uncached,
        output_tokens,
        thought_tokens,
        cached_read_tokens: cached_read,
        cached_write_tokens: cached_write,
    })
}

fn parse_acp_usage(usage_val: &Value) -> Option<AcpUsage> {
    let obj = usage_val.as_object()?;
    let has_grok_reasoning_or_total_input = obj.contains_key("reasoningTokens")
        || obj.contains_key("reasoning_tokens")
        || obj.contains_key("promptTokens")
        || obj.contains_key("prompt_tokens")
        || obj.contains_key("cacheCreationTokens")
        || (obj.contains_key("inputTokens")
            && obj.contains_key("cachedReadTokens")
            && !obj.contains_key("thoughtTokens"));
    if !has_grok_reasoning_or_total_input
        && let Ok(u) = serde_json::from_value::<AcpUsage>(usage_val.clone())
        && (u.total_tokens > 0 || u.input_tokens > 0 || u.output_tokens > 0)
    {
        return Some(u);
    }
    let raw_prompt = obj
        .get("promptTokens")
        .or_else(|| obj.get("prompt_tokens"))
        .or_else(|| obj.get("inputTokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = obj
        .get("completionTokens")
        .or_else(|| obj.get("completion_tokens"))
        .or_else(|| obj.get("outputTokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached_read = obj
        .get("cachedPromptTokens")
        .or_else(|| obj.get("cached_prompt_tokens"))
        .or_else(|| obj.get("cachedReadTokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached_write = obj
        .get("cacheCreationPromptTokens")
        .or_else(|| obj.get("cache_creation_prompt_tokens"))
        .or_else(|| obj.get("cacheCreationTokens"))
        .or_else(|| obj.get("cachedWriteTokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let thought_tokens = obj
        .get("reasoningTokens")
        .or_else(|| obj.get("reasoning_tokens"))
        .or_else(|| obj.get("thoughtTokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if raw_prompt == 0 && output_tokens == 0 && cached_read == 0 && thought_tokens == 0 {
        return None;
    }
    let uncached_input = raw_prompt
        .saturating_sub(cached_read)
        .saturating_sub(cached_write);
    Some(AcpUsage {
        total_tokens: raw_prompt.saturating_add(output_tokens),
        input_tokens: uncached_input,
        output_tokens,
        thought_tokens,
        cached_read_tokens: cached_read,
        cached_write_tokens: cached_write,
    })
}

fn extract_acp_model_catalog(val: &Value) -> (Vec<String>, Option<String>) {
    let state = val
        .get("models")
        .or_else(|| val.get("_meta").and_then(|m| m.get("modelState")));
    let Some(state_obj) = state.and_then(Value::as_object) else {
        return (Vec::new(), None);
    };
    let current = state_obj
        .get("currentModelId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mut ids = Vec::new();
    if let Some(arr) = state_obj.get("availableModels").and_then(Value::as_array) {
        for item in arr {
            if let Some(id) = item
                .get("modelId")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && !ids.iter().any(|existing: &String| existing == id)
            {
                ids.push(id.to_owned());
            }
        }
    }
    (ids, current)
}

fn extract_acp_effort_options(val: &Value) -> (bool, Vec<String>) {
    let Some(arr) = val.get("configOptions").and_then(Value::as_array) else {
        return (false, Vec::new());
    };
    for opt in arr {
        let id = opt
            .get("id")
            .or_else(|| opt.get("configId"))
            .and_then(Value::as_str);
        if id == Some("reasoning_effort") {
            let mut values = Vec::new();
            if let Some(options) = opt.get("options").and_then(Value::as_array) {
                for item in options {
                    if let Some(v) = item.get("value").and_then(Value::as_str) {
                        values.push(v.to_owned());
                    }
                }
            }
            return (true, values);
        }
    }
    (false, Vec::new())
}

fn select_supported_acp_model(
    requested: &str,
    available_models: &[String],
    fallback_current: Option<&str>,
) -> String {
    let trimmed = requested.trim();
    if available_models.is_empty() {
        return trimmed.to_owned();
    }
    if let Some(exact) = available_models
        .iter()
        .find(|m| m.eq_ignore_ascii_case(trimmed))
    {
        return exact.clone();
    }
    let lower = trimmed.to_ascii_lowercase();
    let wants_fast = lower.contains("fast")
        || lower.contains("mini")
        || lower.contains("haiku")
        || lower.contains("flash")
        || lower.contains("luna")
        || lower.contains("hydrogen");
    if wants_fast
        && let Some(fast_m) = available_models
            .iter()
            .find(|m| m.to_ascii_lowercase().contains("fast"))
    {
        return fast_m.clone();
    }
    if let Some(cur) = fallback_current.filter(|s| {
        !s.trim().is_empty()
            && available_models
                .iter()
                .any(|m| m.eq_ignore_ascii_case(s.trim()))
    }) {
        return cur.trim().to_owned();
    }
    available_models
        .first()
        .cloned()
        .unwrap_or_else(|| trimmed.to_owned())
}

fn select_supported_acp_effort(requested: &str, allowed: &[String]) -> String {
    if allowed.is_empty() || allowed.iter().any(|o| o.eq_ignore_ascii_case(requested)) {
        return requested.to_owned();
    }
    let fallback_order: &[&str] = match requested {
        "minimal" => &["low", "medium", "high"],
        "xhigh" => &["high", "medium", "low"],
        "low" => &["medium", "high"],
        _ => &["high", "medium", "low"],
    };
    for candidate in fallback_order {
        if let Some(found) = allowed.iter().find(|o| o.eq_ignore_ascii_case(candidate)) {
            return found.clone();
        }
    }
    allowed
        .first()
        .cloned()
        .unwrap_or_else(|| requested.to_owned())
}

fn select_permission_option_id(params: &Value, allow: bool) -> String {
    if let Some(options) = params.get("options").and_then(Value::as_array) {
        let target_kinds: &[&str] = if allow {
            &["allow_once", "allow_always"]
        } else {
            &["reject_once", "reject_always"]
        };
        for tk in target_kinds {
            if let Some(found) = options.iter().find_map(|opt| {
                let kind = opt.get("kind").and_then(Value::as_str)?;
                let id = opt.get("optionId").and_then(Value::as_str)?;
                kind.eq_ignore_ascii_case(tk).then(|| id.to_owned())
            }) {
                return found;
            }
        }
        let target_keywords: &[&str] = if allow {
            &["allow_once", "allow"]
        } else {
            &["reject_once", "reject", "deny"]
        };
        for kw in target_keywords {
            if let Some(found) = options.iter().find_map(|opt| {
                let id = opt.get("optionId").and_then(Value::as_str)?;
                (id.eq_ignore_ascii_case(kw) || id.to_ascii_lowercase().contains(kw))
                    .then(|| id.to_owned())
            }) {
                return found;
            }
        }
    }
    if allow {
        "allow_once".to_owned()
    } else {
        "reject_once".to_owned()
    }
}

async fn forward_acp_notification(
    method: &str,
    params: &Value,
    events_tx: &mpsc::Sender<Result<StatefulStreamEvent, StatefulRpcError>>,
) {
    if !matches!(
        method,
        "session/update"
            | "x.ai/session/update"
            | "_x.ai/session/update"
            | "x.ai/session_notification"
            | "_x.ai/session_notification"
    ) {
        return;
    }
    let Some(upd) = params.get("update") else {
        return;
    };
    let kind = upd
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "agent_message_chunk" => {
            if let Some(t) = upd
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                && !t.is_empty()
            {
                let _ = events_tx
                    .send(Ok(StatefulStreamEvent::TextDelta(t.to_owned())))
                    .await;
            }
        }
        "agent_thought_chunk" => {
            if let Some(t) = upd
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                && !t.is_empty()
            {
                let _ = events_tx
                    .send(Ok(StatefulStreamEvent::ReasoningDelta(t.to_owned())))
                    .await;
            }
        }
        "usage_update" => {
            let u_src = upd.get("usage").unwrap_or(upd);
            if let Some(usage) = parse_acp_usage(u_src) {
                let _ = events_tx.send(Ok(StatefulStreamEvent::Usage(usage))).await;
            }
        }
        // Grok fills in `kind: fetch` / `variant: WebFetch` only on a later `tool_call_update`.
        "tool_call" | "tool_call_update" => {
            if let Some(activity) = grok_hosted_web_activity(upd) {
                let _ = events_tx
                    .send(Ok(StatefulStreamEvent::HostedWeb(activity)))
                    .await;
            }
        }
        // `grok agent stdio`: one `response_completed` per model call, with Messages-style usage
        // (`input_tokens` already excludes cache reads and cache creation).
        "response_completed" => {
            if let Some(usage) = upd.get("usage").and_then(parse_response_usage) {
                let _ = events_tx.send(Ok(StatefulStreamEvent::Usage(usage))).await;
            }
        }
        _ => {}
    }
}

use std::io::{self, BufRead, Write};

use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::cli::{McpServeArgs, McpSubcommand};
use crate::commands::stores::{resolve_store_ref, validate_safe_segment};
use crate::commands::RuntimeContext;
use crate::error::CliError;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

pub async fn run_mcp(ctx: &RuntimeContext, action: &McpSubcommand) -> Result<(), CliError> {
    match action {
        McpSubcommand::Serve(args) => run_serve(ctx, args).await,
        McpSubcommand::Config(args) => run_config_snippet(args),
    }
}

fn run_config_snippet(args: &McpServeArgs) -> Result<(), CliError> {
    let bin = std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "speconaut".to_string());
    let mut cli_args = vec!["mcp".to_string(), "serve".to_string()];
    if args.allow_writes {
        cli_args.push("--allow-writes".to_string());
    }
    if let Some(max_usd) = args.max_usd {
        cli_args.push("--max-usd".to_string());
        cli_args.push(format!("{max_usd}"));
    }
    if let Some(store) = args.store.as_deref() {
        cli_args.push("--store".to_string());
        cli_args.push(store.to_string());
    }
    let snippet = json!({
        "mcpServers": {
            "speconaut": {
                "command": bin,
                "args": cli_args,
            }
        }
    });
    println!("{}", serde_json::to_string_pretty(&snippet).unwrap());
    Ok(())
}

fn mcp_tools_manifest(allow_writes: bool) -> Vec<Value> {
    vec![
        json!({
            "name": "speconaut_whoami",
            "description": "Verify active Speconaut CLI identity, scopes, wallet balance, and capabilities (free / $0.00).",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "speconaut_list_tools",
            "description": "List available Speconaut metered API tools (optionally filtered by category).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "speconaut_describe_tool",
            "description": "Inspect live machine-readable schema, limits, pricing, and example payload for a Speconaut tool.",
            "inputSchema": {
                "type": "object",
                "required": ["tool_id"],
                "properties": {
                    "tool_id": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "speconaut_list_stores",
            "description": "List accessible Speconaut Cloud Vault stores across AWS S3, Cloudflare R2, GCP GCS, Azure Blob, and Alibaba OSS.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "speconaut_list_store_files",
            "description": "List files inside a Cloud Vault Store (defaults to active store).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "store": { "type": "string", "description": "Store ID or name/slug" },
                    "include_deleted_history": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "speconaut_search_store",
            "description": "Search a Store's Directory V3 index (explicit store ID required unless MCP was pinned with --store).",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "store": { "type": "string", "description": "Explicit Store ID or name/slug (required unless --store pinned)" },
                    "query": { "type": "string" },
                    "location": { "type": "string", "description": "Filter by storage location Country · City (e.g. singapore, jurong, virginia, edge)" },
                    "tool": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                }
            }
        }),
        json!({
            "name": "speconaut_get_artifact_meta",
            "description": "Inspect companion .meta.json and .meta.md metadata for an artifact.",
            "inputSchema": {
                "type": "object",
                "required": ["artifact_id"],
                "properties": {
                    "store": { "type": "string" },
                    "artifact_id": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "speconaut_list_jobs",
            "description": "List recent Speconaut tool execution jobs with optional status/tool/store/cursor filters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string" },
                    "tool_id": { "type": "string" },
                    "store_id": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 },
                    "cursor": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "speconaut_inspect_job",
            "description": "Inspect a single tool execution job status, billing, and linked artifact.",
            "inputSchema": {
                "type": "object",
                "required": ["job_id"],
                "properties": {
                    "job_id": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "speconaut_ask_store",
            "description": if allow_writes {
                "Ask a grounded AI question over a specific Store (metered; requires --allow-writes and explicit store ID unless pinned)."
            } else {
                "Ask a grounded AI question over a specific Store (DISABLED: restart with --allow-writes)."
            },
            "inputSchema": {
                "type": "object",
                "required": ["question"],
                "properties": {
                    "store": { "type": "string", "description": "Explicit Store ID or name/slug (required unless --store pinned)" },
                    "question": { "type": "string" },
                    "location": { "type": "string", "description": "Optional storage location Country · City filter" },
                    "tool": { "type": "string" },
                    "session_id": { "type": "string", "description": "Optional ephemeral memory session ID (mem_...)" },
                    "conversation_context": { "type": "object" }
                }
            }
        }),
        json!({
            "name": "speconaut_memory_context",
            "description": "Export temporary off-quota context memory for a Store session (openai/anthropic/gemini/speconaut/markdown).",
            "inputSchema": {
                "type": "object",
                "required": ["session_id"],
                "properties": {
                    "store": { "type": "string", "description": "Explicit Store ID (required unless --store pinned)" },
                    "session_id": { "type": "string" },
                    "format": { "type": "string", "enum": ["all", "openai", "anthropic", "gemini", "speconaut", "markdown"] }
                }
            }
        }),
        json!({
            "name": "speconaut_memory_create",
            "description": if allow_writes {
                "Create a temporary off-quota TTL memory session bound to a Store (requires --allow-writes)."
            } else {
                "Create a temporary off-quota TTL memory session (DISABLED: restart with --allow-writes)."
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "store": { "type": "string" },
                    "title": { "type": "string" },
                    "ttl_hours": { "type": "integer", "minimum": 1, "maximum": 168 },
                    "max_turns": { "type": "integer", "minimum": 4, "maximum": 100 },
                    "seed_handoff_from": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "speconaut_memory_append",
            "description": if allow_writes {
                "Append a turn to a temporary memory session with auto-compaction and boundary warning (requires --allow-writes)."
            } else {
                "Append a turn to a temporary memory session (DISABLED: restart with --allow-writes)."
            },
            "inputSchema": {
                "type": "object",
                "required": ["session_id"],
                "properties": {
                    "store": { "type": "string" },
                    "session_id": { "type": "string" },
                    "user_message": { "type": "string" },
                    "assistant_message": { "type": "string" },
                    "role": { "type": "string" },
                    "content": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "speconaut_memory_snapshot",
            "description": if allow_writes {
                "Save a permanent Markdown snapshot artifact of a memory session inside the Store (requires --allow-writes)."
            } else {
                "Save a permanent Markdown snapshot of a memory session (DISABLED: restart with --allow-writes)."
            },
            "inputSchema": {
                "type": "object",
                "required": ["session_id"],
                "properties": {
                    "store": { "type": "string" },
                    "session_id": { "type": "string" },
                    "filename": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "speconaut_run_tool",
            "description": if allow_writes {
                "Submit a metered Speconaut tool job (requires --allow-writes; respects --max-usd cap)."
            } else {
                "Submit a metered Speconaut tool job (DISABLED: restart with --allow-writes)."
            },
            "inputSchema": {
                "type": "object",
                "required": ["tool_id", "input"],
                "properties": {
                    "tool_id": { "type": "string" },
                    "input": { "type": "object" },
                    "max_usd": { "type": "number" }
                }
            }
        }),
        json!({
            "name": "speconaut_enrich_artifact_meta",
            "description": if allow_writes {
                "Enrich an artifact's companion metadata and re-index Directory V3 (requires --allow-writes)."
            } else {
                "Enrich an artifact's companion metadata (DISABLED: restart with --allow-writes)."
            },
            "inputSchema": {
                "type": "object",
                "required": ["artifact_id"],
                "properties": {
                    "store": { "type": "string" },
                    "artifact_id": { "type": "string" },
                    "caption": { "type": "string" },
                    "extracted_text": { "type": "string" },
                    "labels": { "type": "array", "items": { "type": "string" } },
                    "language": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "speconaut_list_shared_stores",
            "description": "List Stores shared with the authenticated caller via policy-based sharing grants (read-only).",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "speconaut_store_policy",
            "description": "Inspect a Store's isolation policy and active share count (owner-only, read-only; explicit store required unless pinned).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "store": { "type": "string", "description": "Explicit Store ID (required unless --store pinned)" }
                }
            }
        }),
        json!({
            "name": "speconaut_store_audit",
            "description": "Inspect a Store's security and sharing audit trail (owner-only, read-only; explicit store required unless pinned).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "store": { "type": "string", "description": "Explicit Store ID (required unless --store pinned)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
                    "outcome": { "type": "string", "enum": ["allow", "deny"] },
                    "action": { "type": "string" }
                }
            }
        }),
    ]
}

fn tool_text_result(val: &Value, is_error: bool) -> Value {
    json!({
        "content": [{
            "type": "text",
            "text": serde_json::to_string_pretty(val).unwrap_or_else(|_| val.to_string())
        }],
        "isError": is_error
    })
}

async fn execute_mcp_tool(
    ctx: &RuntimeContext,
    serve_args: &McpServeArgs,
    name: &str,
    args: &Value,
) -> Result<Value, CliError> {
    let default_store = args
        .get("store")
        .and_then(Value::as_str)
        .or(serve_args.store.as_deref());

    match name {
        "speconaut_whoami" => {
            let (token, _) = ctx.require_credential()?;
            let who = ctx.api.whoami(&token).await?;
            Ok(serde_json::to_value(who).unwrap_or(Value::Null))
        }
        "speconaut_list_tools" => {
            let tok = ctx.optional_credential()?.map(|(t, _)| t);
            let mut payload = ctx.api.list_tools(tok.as_ref()).await?;
            if let Some(cat) = args
                .get("category")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
            {
                if let Some(arr) = payload.get("tools").and_then(Value::as_array) {
                    let filtered: Vec<Value> = arr
                        .iter()
                        .filter(|t| {
                            t.get("categories")
                                .and_then(Value::as_array)
                                .map(|cs| {
                                    cs.iter()
                                        .filter_map(Value::as_str)
                                        .any(|c| c.to_ascii_lowercase().contains(&cat))
                                })
                                .unwrap_or(false)
                        })
                        .cloned()
                        .collect();
                    payload["tools"] = Value::Array(filtered);
                }
            }
            Ok(payload)
        }
        "speconaut_describe_tool" => {
            let tid = args
                .get("tool_id")
                .and_then(Value::as_str)
                .ok_or_else(|| CliError::Usage {
                    code: "missing_tool_id".into(),
                    message: "tool_id is required.".into(),
                })?;
            let clean = validate_safe_segment(tid, "tool_id")?;
            ctx.api.get_tool_schema(clean).await
        }
        "speconaut_list_stores" => {
            let (token, _) = ctx.require_credential()?;
            ctx.api.list_stores(&token, false).await
        }
        "speconaut_list_shared_stores" => {
            let (token, _) = ctx.require_credential()?;
            ctx.api.list_shared_stores(&token).await
        }
        "speconaut_store_policy" => {
            let (token, _) = ctx.require_credential()?;
            let explicit_store = default_store.ok_or_else(|| CliError::Usage {
                code: "missing_store_id".into(),
                message: "Explicit 'store' argument is required for speconaut_store_policy.".into(),
            })?;
            let store_id = resolve_store_ref(ctx, &token, Some(explicit_store)).await?;
            ctx.api.get_store_policy(&token, &store_id).await
        }
        "speconaut_store_audit" => {
            let (token, _) = ctx.require_credential()?;
            let explicit_store = default_store.ok_or_else(|| CliError::Usage {
                code: "missing_store_id".into(),
                message: "Explicit 'store' argument is required for speconaut_store_audit.".into(),
            })?;
            let store_id = resolve_store_ref(ctx, &token, Some(explicit_store)).await?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| (n as u32).clamp(1, 200))
                .unwrap_or(50);
            let outcome = args.get("outcome").and_then(Value::as_str);
            let action = args.get("action").and_then(Value::as_str);
            ctx.api
                .list_store_audit(&token, &store_id, limit, outcome, action)
                .await
        }
        "speconaut_list_store_files" => {
            let (token, _) = ctx.require_credential()?;
            let store_id = resolve_store_ref(ctx, &token, default_store).await?;
            let include_deleted = args
                .get("include_deleted_history")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            ctx.api
                .list_store_files(&token, &store_id, include_deleted)
                .await
        }
        "speconaut_search_store" => {
            let (token, _) = ctx.require_credential()?;
            let explicit_store = default_store.ok_or_else(|| CliError::Usage {
                code: "missing_store_id".into(),
                message: "Explicit 'store' argument is required for speconaut_search_store (or start MCP with --store <STORE_ID>).".into(),
            })?;
            let store_id = resolve_store_ref(ctx, &token, Some(explicit_store)).await?;
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let location = args.get("location").and_then(Value::as_str);
            let tool = args.get("tool").and_then(Value::as_str);
            if query.is_empty() && location.is_none() && tool.is_none() {
                return Err(CliError::Usage {
                    code: "missing_query".into(),
                    message: "query is required unless location or tool filter is provided.".into(),
                });
            }
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as u32;
            ctx.api
                .search_store(&token, &store_id, query, limit.clamp(1, 50), location, tool, None, false)
                .await
        }
        "speconaut_get_artifact_meta" => {
            let (token, _) = ctx.require_credential()?;
            let store_id = resolve_store_ref(ctx, &token, default_store).await?;
            let art_id = args
                .get("artifact_id")
                .and_then(Value::as_str)
                .ok_or_else(|| CliError::Usage {
                    code: "missing_artifact_id".into(),
                    message: "artifact_id is required.".into(),
                })?;
            let clean_art = validate_safe_segment(art_id, "artifact_id")?;
            ctx.api
                .get_artifact_meta(&token, &store_id, clean_art)
                .await
        }
        "speconaut_list_jobs" => {
            let (token, _) = ctx.require_credential()?;
            let status = args.get("status").and_then(Value::as_str);
            let tool_id = args.get("tool_id").and_then(Value::as_str);
            let store_id = args.get("store_id").and_then(Value::as_str);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| (n as u32).clamp(1, 50));
            let cursor = args.get("cursor").and_then(Value::as_str);
            ctx.api
                .list_jobs(&token, status, limit, tool_id, store_id, cursor)
                .await
        }
        "speconaut_inspect_job" => {
            let (token, _) = ctx.require_credential()?;
            let jid = args
                .get("job_id")
                .and_then(Value::as_str)
                .ok_or_else(|| CliError::Usage {
                    code: "missing_job_id".into(),
                    message: "job_id is required.".into(),
                })?;
            let clean = validate_safe_segment(jid, "job_id")?;
            ctx.api.get_job_by_id(&token, clean).await
        }
        "speconaut_memory_context" => {
            let (token, _) = ctx.require_credential()?;
            let explicit_store = default_store.ok_or_else(|| CliError::Usage {
                code: "missing_store_id".into(),
                message: "Explicit 'store' argument is required for speconaut_memory_context.".into(),
            })?;
            let store_id = resolve_store_ref(ctx, &token, Some(explicit_store)).await?;
            let sid = args.get("session_id").and_then(Value::as_str).ok_or_else(|| CliError::Usage {
                code: "missing_session_id".into(),
                message: "session_id is required.".into(),
            })?;
            let clean_sid = validate_safe_segment(sid, "session_id")?;
            let fmt = args.get("format").and_then(Value::as_str).unwrap_or("all");
            ctx.api.get_memory_context(&token, &store_id, clean_sid, fmt).await
        }
        "speconaut_ask_store" | "speconaut_run_tool" | "speconaut_enrich_artifact_meta" | "speconaut_memory_create" | "speconaut_memory_append" | "speconaut_memory_snapshot" => {
            if !serve_args.allow_writes {
                return Err(CliError::Usage {
                    code: "mcp_writes_disabled".into(),
                    message: format!(
                        "Tool '{name}' is mutating/metered and disabled in read-only mode. Restart with `speconaut mcp serve --allow-writes`."
                    ),
                });
            }
            let (token, _) = ctx.require_credential()?;
            match name {
                "speconaut_ask_store" => {
                    let explicit_store = default_store.ok_or_else(|| CliError::Usage {
                        code: "missing_store_id".into(),
                        message: "Explicit 'store' argument is required for speconaut_ask_store (or start MCP with --store <STORE_ID>).".into(),
                    })?;
                    let store_id = resolve_store_ref(ctx, &token, Some(explicit_store)).await?;
                    let question = args
                        .get("question")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| CliError::Usage {
                            code: "missing_question".into(),
                            message: "question is required.".into(),
                        })?;
                    let location = args.get("location").and_then(Value::as_str);
                    let tool = args.get("tool").and_then(Value::as_str);
                    let conv_ctx = args.get("conversation_context");
                    let session_id = args.get("session_id").and_then(Value::as_str);
                    let idem = format!("mcp_{}", Uuid::new_v4());
                    ctx.api
                        .ask_store(&token, &store_id, question, location, tool, conv_ctx, session_id, &idem, 1)
                        .await
                }
                "speconaut_memory_create" => {
                    let explicit_store = default_store.ok_or_else(|| CliError::Usage {
                        code: "missing_store_id".into(),
                        message: "Explicit 'store' argument is required for speconaut_memory_create.".into(),
                    })?;
                    let store_id = resolve_store_ref(ctx, &token, Some(explicit_store)).await?;
                    ctx.api.create_memory_session(&token, &store_id, args).await
                }
                "speconaut_memory_append" => {
                    let explicit_store = default_store.ok_or_else(|| CliError::Usage {
                        code: "missing_store_id".into(),
                        message: "Explicit 'store' argument is required for speconaut_memory_append.".into(),
                    })?;
                    let store_id = resolve_store_ref(ctx, &token, Some(explicit_store)).await?;
                    let sid = args.get("session_id").and_then(Value::as_str).ok_or_else(|| CliError::Usage {
                        code: "missing_session_id".into(),
                        message: "session_id is required.".into(),
                    })?;
                    let clean_sid = validate_safe_segment(sid, "session_id")?;
                    ctx.api.append_memory_turn(&token, &store_id, clean_sid, args).await
                }
                "speconaut_memory_snapshot" => {
                    let explicit_store = default_store.ok_or_else(|| CliError::Usage {
                        code: "missing_store_id".into(),
                        message: "Explicit 'store' argument is required for speconaut_memory_snapshot.".into(),
                    })?;
                    let store_id = resolve_store_ref(ctx, &token, Some(explicit_store)).await?;
                    let sid = args.get("session_id").and_then(Value::as_str).ok_or_else(|| CliError::Usage {
                        code: "missing_session_id".into(),
                        message: "session_id is required.".into(),
                    })?;
                    let clean_sid = validate_safe_segment(sid, "session_id")?;
                    let fname = args.get("filename").and_then(Value::as_str);
                    ctx.api.snapshot_memory_session(&token, &store_id, clean_sid, fname).await
                }
                "speconaut_run_tool" => {
                    let tid = args
                        .get("tool_id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| CliError::Usage {
                            code: "missing_tool_id".into(),
                            message: "tool_id is required.".into(),
                        })?;
                    let clean_tid = validate_safe_segment(tid, "tool_id")?;
                    let mut input = args
                        .get("input")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let max_usd_cap = args.get("max_usd").and_then(Value::as_f64).or(serve_args.max_usd);
                    if let Some(cap_usd) = max_usd_cap {
                        if !cap_usd.is_finite() || cap_usd < 0.0 {
                            return Err(CliError::Usage {
                                code: "invalid_max_usd".into(),
                                message: "max_usd must be a non-negative finite number.".into(),
                            });
                        }
                        let cap_micro = (cap_usd * 1_000_000.0).round() as u64;
                        if let Ok(schema_doc) = ctx.api.get_tool_schema(clean_tid).await {
                            if let Some(pricing) = schema_doc.get("tool").and_then(|t| t.get("pricing")) {
                                let unit_micro = pricing
                                    .get("unit_microusd")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0);
                                let min_micro = pricing
                                    .get("minimum_charge_microusd")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0);
                                let required = unit_micro.max(min_micro);
                                if required > cap_micro {
                                    return Err(CliError::Usage {
                                        code: "max_usd_exceeded".into(),
                                        message: format!(
                                            "Tool '{clean_tid}' requires at least ${:.6} USD which exceeds cap ${cap_usd:.6} USD.",
                                            required as f64 / 1_000_000.0
                                        ),
                                    });
                                }
                            }
                        }
                        if let Some(obj) = input.as_object_mut() {
                            obj.insert("max_charge_microusd".into(), json!(cap_micro));
                        }
                    }
                    let idem = format!("mcp_{}", Uuid::new_v4());
                    let (_status, payload) = ctx
                        .api
                        .submit_tool_job(&token, clean_tid, &input, &idem, 1)
                        .await?;
                    Ok(payload)
                }
                _ => {
                    let store_id = resolve_store_ref(ctx, &token, default_store).await?;
                    let art_id = args
                        .get("artifact_id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| CliError::Usage {
                            code: "missing_artifact_id".into(),
                            message: "artifact_id is required.".into(),
                        })?;
                    let clean_art = validate_safe_segment(art_id, "artifact_id")?;
                    let mut body = Map::new();
                    for field in ["caption", "extracted_text", "language"] {
                        if let Some(v) = args.get(field).and_then(Value::as_str) {
                            body.insert(field.into(), json!(v));
                        }
                    }
                    if let Some(labels) = args.get("labels").and_then(Value::as_array) {
                        body.insert("labels".into(), Value::Array(labels.clone()));
                    }
                    ctx.api
                        .enrich_artifact_meta(&token, &store_id, clean_art, &Value::Object(body))
                        .await
                }
            }
        }
        _ => Err(CliError::Usage {
            code: "unknown_mcp_tool".into(),
            message: format!("Unknown MCP tool '{name}'."),
        }),
    }
}

fn mcp_resources_manifest() -> Vec<Value> {
    vec![
        json!({
            "uri": "speconaut://docs/quickstart",
            "name": "Speconaut CLI Quickstart",
            "description": "Install commands (1-line, Homebrew, Cargo), auth, env vars, 5-cloud Vault overview, and top workflows.",
            "mimeType": "text/markdown"
        }),
        json!({
            "uri": "speconaut://docs/exit-codes",
            "name": "Exit Codes & Idempotency",
            "description": "Deterministic CLI exit codes (0/1/2/3/4), HTTP status mapping, and Idempotency-Key retry rules.",
            "mimeType": "text/markdown"
        }),
        json!({
            "uri": "speconaut://docs/scopes",
            "name": "OAuth & API Key Scopes",
            "description": "All 7 Speconaut CLI/API scopes and least-privilege profile recommendations.",
            "mimeType": "text/markdown"
        }),
        json!({
            "uri": "speconaut://docs/mcp-guardrails",
            "name": "MCP Server Guardrails",
            "description": "Read-only default, --allow-writes, --max-usd budget cap, and --store pinning rules.",
            "mimeType": "text/markdown"
        }),
        json!({
            "uri": "speconaut://docs/memory-bridge",
            "name": "Context & Memory Bridge Tool",
            "description": "Off-quota TTL sessions, sliding window compaction, hard boundary warning, multi-LLM export, and explicit Store Snapshot.",
            "mimeType": "text/markdown"
        }),
        json!({
            "uri": "speconaut://docs/store-isolation-sharing",
            "name": "Store Isolation & Policy-Based Sharing",
            "description": "4-role RBAC (owner/editor/reader/ai_asker), deny_download_raw, TTL share grants, zero-leakage 404, audit trail, and CLI-only sharing guardrails.",
            "mimeType": "text/markdown"
        }),
    ]
}

fn read_mcp_resource(uri: &str) -> Option<&'static str> {
    match uri {
        "speconaut://docs/quickstart" => Some(
            "# Speconaut CLI Quickstart\n\n\
## Install\n\
- macOS / Linux (1-line fail-closed): `curl -fsSL https://www.speconaut.com/install.sh | sh`\n\
- Windows (PowerShell): `irm https://www.speconaut.com/install.ps1 | iex`\n\
- Homebrew (macOS & Linux): `brew tap thanakananukool-hash/speconaut-cli https://github.com/thanakananukool-hash/speconaut-cli && brew install speconaut`\n\
- Cargo (from GitHub, not crates.io): `cargo install --git https://github.com/thanakananukool-hash/speconaut-cli`\n\
- Self-update: `speconaut update --check` / `speconaut update`\n\n\
## Auth & Environment\n\
- Default API base: `https://api.speconaut.com` (HTTPS-only outside loopback)\n\
- Interactive login: `speconaut login` (stores `sk_cli_...` in OS keychain)\n\
- Headless/CI: set `SPECONAUT_API_KEY` (`sk_cli_...` or `sk_live_...`)\n\
- Optional env vars: `SPECONAUT_API_BASE`, `SPECONAUT_PROFILE`, `SPECONAUT_STORE`\n\n\
## Top 5 Workflows\n\
1. Background removal: `speconaut tools run aidge-smart-matting --file product.png --cross-border-consent --max-usd 0.01 --out cutout.png`\n\
2. OCR JSONL batch: `speconaut tools batch ocr jobs.jsonl --concurrency 4 --max-usd 0.50 --out-dir ./results`\n\
3. Sync folder to 5-cloud Vault: `speconaut stores sync ./assets \"Agent Vault\" --dry-run`\n\
4. Grounded Store Q&A (explicit <STORE_ID> required): `speconaut stores search <STORE_ID> \"query\" --location singapore` / `speconaut stores ask <STORE_ID> \"question\" --explain`\n\
5. Legacy metadata backfill & free cleanup: `speconaut stores backfill <STORE_ID> --dry-run` / `speconaut stores delete <STORE_ID> <art> --yes`\n\n\
Docs: https://www.speconaut.com/cli/\n",
        ),
        "speconaut://docs/exit-codes" => Some(
            "# Speconaut CLI Exit Codes & Idempotency\n\n\
| Exit Code | Meaning | Typical HTTP Status |\n\
|---|---|---|\n\
| 0 | Success | 200 / 201 / 202 |\n\
| 1 | API, network, or I/O error | 404 / 409 / 429 / 5xx |\n\
| 2 | Authentication or scope error | 401 / 403 / 410 |\n\
| 3 | Usage, validation, checksum, or `--max-usd` guardrail error | Local / 400 |\n\
| 4 | Insufficient prepaid USD wallet balance | 402 |\n\n\
## Safety & Retry Rules\n\
- Always pass `--dry-run` before unfamiliar batch/tool runs.\n\
- Pass `--max-usd <USD>` to enforce pre-run spend caps.\n\
- `POST` mutations send `Idempotency-Key` (16-128 ASCII chars) so network retries never double-charge.\n\
- Store full returns HTTP 409 (`store_quota_exceeded`) pre-run without charging.\n\
- Pass `--auto-save false` to skip saving output to Cloud Vault for a single tool call.\n",
        ),
        "speconaut://docs/scopes" => Some(
            "# Speconaut OAuth & API Key Scopes\n\n\
| Scope | Purpose |\n\
|---|---|\n\
| `account:read` | Verify identity, wallet balance, and entitlements (`whoami`, `wallet`, `doctor`) |\n\
| `ask:invoke` | Grounded Q&A over Vault stores (`ask`, `stores ask`) |\n\
| `tools:invoke` | Submit, cancel, and run metered API tools (`tools run`, `tools batch`) |\n\
| `jobs:read` | Read-only job status, logs, and results (`jobs list`, `jobs inspect`, `jobs result`) |\n\
| `usage:read` | Inspect metered usage and CSV summaries (`usage`) |\n\
| `stores:read` | List stores/files, inspect companion metadata, search Directory V3 |\n\
| `stores:write` | Create/remove stores, upload/delete files, enrich metadata, compact Directory V3 |\n\n\
Run `speconaut doctor --json` to inspect `scopes_ready` and `missing_recommended`.\n",
        ),
        "speconaut://docs/mcp-guardrails" => Some(
            "# Speconaut MCP Server Guardrails\n\n\
- **Read-only by default**: `speconaut mcp serve` exposes inspection tools freely and blocks metered/mutating calls (`speconaut_run_tool`, `speconaut_ask_store`, `speconaut_enrich_artifact_meta`, `speconaut_memory_create/append/snapshot`) with `mcp_writes_disabled`.\n\
- **Opt-in writes**: restart with `--allow-writes` to permit metered/mutating calls.\n\
- **Budget cap**: add `--max-usd 0.10` to reject any `speconaut_run_tool` exceeding your USD cap before billing.\n\
- **Store pinning**: add `--store <id-or-name>` to pin default Vault operations to one store.\n\
- **No secret leakage**: authenticated requests enforce HTTPS (except loopback) with redirects disabled; pre-signed cloud transfers never send `Authorization`.\n",
        ),
        "speconaut://docs/memory-bridge" => Some(
            "# Speconaut Context & Memory Bridge\n\n\
- **Off-quota TTL Cache**: Temporary sessions expire automatically (default 24h, max 168h) and consume 0 bytes of Store quota.\n\
- **Sliding Window & Compaction**: Keeps latest N raw turns and folds older turns into `rolling_summary` and `key_facts`.\n\
- **Hard Boundary Warning**: `healthy` (<75%), `warn_compact` (75-94%), `boundary_reached` (>=95% or max_turns -> HTTP 409 + `handoff_summary`, $0.00 charged on `stores ask --session`).\n\
- **Multi-LLM Export**: `speconaut memory context <STORE_ID> <SESSION_ID> --format openai|anthropic|gemini|speconaut|markdown`.\n\
- **Explicit Save Snapshot**: `speconaut memory snapshot <STORE_ID> <SESSION_ID>` writes a permanent searchable `.md` artifact (`content_role: chat_memory_snapshot`) into `<STORE_ID>`.\n",
        ),
        "speconaut://docs/store-isolation-sharing" => Some(
            "# Speconaut Store Isolation & Policy-Based Sharing\n\n\
- **Zero-Leakage Isolation**: Unauthorized callers receive identical HTTP `404 store_not_found` for both non-existent and unshared Stores (silent `deny` probe recorded in owner audit log).\n\
- **4-Role RBAC**: `owner` (full + policy/shares/audit/delete), `editor` (read/write/ask/snapshot), `reader` (read/ask/memory), `ai_asker` (grounded Ask & private memory only; raw files redacted, `deny_download_raw` forced true).\n\
- **Raw Download Block**: Enable `default_deny_download_raw` on Store policy or `--deny-download-raw true` per grant to block presigned downloads with HTTP `403 download_raw_denied`.\n\
- **TTL Share Grants**: Every grant expires automatically via `ttl_hours` (default 168h, capped by `max_grant_ttl_hours`). Revoke instantly via `speconaut stores unshare <STORE_ID> <GRANT_ID>`.\n\
- **Audit Trail**: Inspect newest-first access/deny events via `speconaut stores audit <STORE_ID> [--outcome allow|deny] [--action <SUB>]`.\n\
- **MCP Safety Guardrail**: Share grant creation and revocation are **CLI-only** and intentionally excluded from MCP tools to protect against prompt-injection escalation.\n",
        ),
        _ => None,
    }
}

fn mcp_prompts_manifest() -> Vec<Value> {
    vec![
        json!({
            "name": "run-tool-safely",
            "description": "Step-by-step safe workflow to inspect schema/pricing, check balance, and invoke a metered Speconaut tool under a budget cap.",
            "arguments": [
                { "name": "tool_id", "description": "Tool ID (e.g. aidge-smart-matting, ocr)", "required": false },
                { "name": "max_usd", "description": "Maximum USD spend cap (e.g. 0.05)", "required": false }
            ]
        }),
        json!({
            "name": "search-and-answer-store",
            "description": "Step-by-step grounded retrieval workflow over a Speconaut 5-cloud Vault store.",
            "arguments": [
                { "name": "question", "description": "Question to answer from stored files/metadata", "required": false },
                { "name": "store", "description": "Target store ID or name/slug", "required": false }
            ]
        }),
    ]
}

fn get_mcp_prompt(name: &str, args: &Value) -> Option<Value> {
    match name {
        "run-tool-safely" => {
            let tool_id = args.get("tool_id").and_then(Value::as_str).unwrap_or("<tool_id>");
            let max_usd = args.get("max_usd").and_then(Value::as_str).unwrap_or("0.05");
            Some(json!({
                "description": "Safely inspect and execute a metered Speconaut tool with a USD cap.",
                "messages": [{
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": format!(
                            "Execute Speconaut tool '{tool_id}' safely:\n\
1. Call `speconaut_describe_tool` with `tool_id: \"{tool_id}\"` to verify required fields, limits, pricing, and whether `cross_border_consent: true` is needed.\n\
2. Call `speconaut_whoami` to confirm wallet balance and scopes (`tools:invoke`).\n\
3. Call `speconaut_run_tool` with `max_usd: {max_usd}` (note: requires MCP started with `--allow-writes`).\n\
4. Report the job status, cost charged, and linked Cloud Vault artifact ID."
                        )
                    }
                }]
            }))
        }
        "search-and-answer-store" => {
            let question = args.get("question").and_then(Value::as_str).unwrap_or("<question>");
            let store = args.get("store").and_then(Value::as_str).unwrap_or("active store");
            Some(json!({
                "description": "Ground an answer using Speconaut Cloud Vault Directory V3 search and companion metadata.",
                "messages": [{
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": format!(
                            "Answer \"{question}\" using Speconaut store '{store}':\n\
1. Call `speconaut_list_stores` to confirm the target store ID.\n\
2. Call `speconaut_search_store` with key terms from the question.\n\
3. Call `speconaut_get_artifact_meta` on the top matching artifact IDs to inspect `.meta.json`/`.meta.md`.\n\
4. If deeper synthesis is needed and writes are enabled, call `speconaut_ask_store` and cite every source artifact returned."
                        )
                    }
                }]
            }))
        }
        _ => None,
    }
}

async fn run_serve(ctx: &RuntimeContext, args: &McpServeArgs) -> Result<(), CliError> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(e) => return Err(CliError::Io(format!("Failed reading MCP stdin: {e}"))),
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                writeln!(stdout, "{err_resp}")
                    .map_err(|io_err| CliError::Io(io_err.to_string()))?;
                stdout.flush().map_err(|io_err| CliError::Io(io_err.to_string()))?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // Notifications have no id and require no response.
        if id.is_none() || method.starts_with("notifications/") {
            continue;
        }
        let req_id = id.unwrap();

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": {},
                        "resources": {},
                        "prompts": {}
                    },
                    "serverInfo": {
                        "name": "speconaut-cli-mcp",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }
            }),
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {}
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "tools": mcp_tools_manifest(args.allow_writes)
                }
            }),
            "resources/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "resources": mcp_resources_manifest()
                }
            }),
            "resources/read" => {
                let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
                if let Some(text) = read_mcp_resource(uri) {
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "contents": [{
                                "uri": uri,
                                "mimeType": "text/markdown",
                                "text": text
                            }]
                        }
                    })
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": {
                            "code": -32602,
                            "message": format!("Unknown resource URI: {uri}")
                        }
                    })
                }
            }
            "prompts/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "prompts": mcp_prompts_manifest()
                }
            }),
            "prompts/get" => {
                let pname = params.get("name").and_then(Value::as_str).unwrap_or("");
                let pargs = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                if let Some(prompt) = get_mcp_prompt(pname, &pargs) {
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": prompt
                    })
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": {
                            "code": -32602,
                            "message": format!("Unknown prompt: {pname}")
                        }
                    })
                }
            }
            "tools/call" => {
                let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let tool_args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let call_result = match execute_mcp_tool(ctx, args, tool_name, &tool_args).await {
                    Ok(val) => tool_text_result(&val, false),
                    Err(err) => tool_text_result(&err.to_json_value(), true),
                };
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": call_result
                })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {method}")
                }
            }),
        };

        writeln!(stdout, "{response}").map_err(|io_err| CliError::Io(io_err.to_string()))?;
        stdout.flush().map_err(|io_err| CliError::Io(io_err.to_string()))?;
    }

    Ok(())
}

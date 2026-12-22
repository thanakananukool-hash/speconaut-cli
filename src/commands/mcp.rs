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
            "description": "Search a Store's Directory V3 index.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "store": { "type": "string" },
                    "query": { "type": "string" },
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
                "Ask a grounded AI question over a Store (metered; requires --allow-writes)."
            } else {
                "Ask a grounded AI question over a Store (DISABLED: restart with --allow-writes)."
            },
            "inputSchema": {
                "type": "object",
                "required": ["question"],
                "properties": {
                    "store": { "type": "string" },
                    "question": { "type": "string" }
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
            ctx.api.list_stores(&token).await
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
            let store_id = resolve_store_ref(ctx, &token, default_store).await?;
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| CliError::Usage {
                    code: "missing_query".into(),
                    message: "query is required.".into(),
                })?;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as u32;
            ctx.api
                .search_store(&token, &store_id, query, limit.clamp(1, 50))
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
        "speconaut_ask_store" | "speconaut_run_tool" | "speconaut_enrich_artifact_meta" => {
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
                    let store_id = resolve_store_ref(ctx, &token, default_store).await?;
                    let question = args
                        .get("question")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| CliError::Usage {
                            code: "missing_question".into(),
                            message: "question is required.".into(),
                        })?;
                    let idem = format!("mcp_{}", Uuid::new_v4());
                    ctx.api
                        .ask_store(&token, &store_id, question, &idem, 1)
                        .await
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
                    "capabilities": { "tools": {} },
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

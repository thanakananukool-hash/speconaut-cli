use std::env;
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::cli::{
    ToolsBatchArgs, ToolsDescribeArgs, ToolsInfoArgs, ToolsListArgs, ToolsRunArgs, ToolsSubcommand,
};
use crate::commands::stores::{resolve_store_ref, upload_file_to_store};
use crate::commands::RuntimeContext;
use crate::error::CliError;

fn poll_unit_ms() -> u64 {
    env::var("SPECONAUT_POLL_UNIT_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|ms| ms.clamp(5, 10_000))
        .unwrap_or(1000)
}

fn validate_tool_id(tool_id: &str) -> Result<&str, CliError> {
    let trimmed = tool_id.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.len() > 100
    {
        return Err(CliError::Usage {
            code: "invalid_tool_id".into(),
            message: "Invalid tool identifier.".into(),
        });
    }
    Ok(trimmed)
}

fn parse_tool_input(raw: Option<&str>) -> Result<Value, CliError> {
    let Some(spec) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(json!({}));
    };

    if spec == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| CliError::Io(format!("Failed reading JSON input from stdin: {e}")))?;
        return serde_json::from_str::<Value>(&buf).map_err(|e| CliError::Usage {
            code: "invalid_input_json".into(),
            message: format!("Invalid JSON from stdin: {e}"),
        });
    }

    if let Some(file_spec) = spec.strip_prefix('@') {
        let contents = fs::read_to_string(file_spec).map_err(|e| CliError::Usage {
            code: "input_file_unreadable".into(),
            message: format!("Unable to read input JSON file '{file_spec}': {e}"),
        })?;
        return serde_json::from_str::<Value>(&contents).map_err(|e| CliError::Usage {
            code: "invalid_input_json".into(),
            message: format!("Invalid JSON in '{file_spec}': {e}"),
        });
    }

    if let Ok(parsed) = serde_json::from_str::<Value>(spec) {
        return Ok(parsed);
    }

    if Path::new(spec).is_file() {
        let contents = fs::read_to_string(spec).map_err(|e| CliError::Usage {
            code: "input_file_unreadable".into(),
            message: format!("Unable to read input JSON file '{spec}': {e}"),
        })?;
        return serde_json::from_str::<Value>(&contents).map_err(|e| CliError::Usage {
            code: "invalid_input_json".into(),
            message: format!("Invalid JSON in '{spec}': {e}"),
        });
    }

    Err(CliError::Usage {
        code: "invalid_input_json".into(),
        message: "--input must be valid JSON or @<file_path>.".into(),
    })
}

fn validate_idempotency_key(key: &str) -> Result<String, CliError> {
    let trimmed = key.trim();
    if trimmed.len() < 16
        || trimmed.len() > 128
        || !trimmed.bytes().all(|b| (0x21..=0x7e).contains(&b))
    {
        return Err(CliError::Usage {
            code: "invalid_idempotency_key".into(),
            message: "Idempotency-Key must be 16-128 printable ASCII characters.".into(),
        });
    }
    Ok(trimmed.to_string())
}

pub async fn run_tools(
    ctx: &RuntimeContext,
    action: &ToolsSubcommand,
) -> Result<(), CliError> {
    match action {
        ToolsSubcommand::List(args) => run_list(ctx, args).await,
        ToolsSubcommand::Info(args) => run_info(ctx, args).await,
        ToolsSubcommand::Describe(args) => run_describe(ctx, args).await,
        ToolsSubcommand::Run(args) => run_execute(ctx, args).await,
        ToolsSubcommand::Batch(args) => run_batch(ctx, args).await,
    }
}

async fn run_list(ctx: &RuntimeContext, args: &ToolsListArgs) -> Result<(), CliError> {
    let maybe_token = ctx.optional_credential()?.map(|(tok, _)| tok);
    let mut payload = ctx.api.list_tools(maybe_token.as_ref()).await?;

    let category_filter = args
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    let filtered: Vec<Value> = payload
        .get("tools")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|tool| {
            if args.runnable_only
                && !tool
                    .get("can_run")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            {
                return false;
            }
            if let Some(cat) = &category_filter {
                let cats = tool
                    .get("categories")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|c| c.as_str())
                            .any(|c| c.to_lowercase().contains(cat))
                    })
                    .unwrap_or(false);
                if !cats {
                    return false;
                }
            }
            true
        })
        .collect();

    if let Some(obj) = payload.as_object_mut() {
        obj.insert("count".into(), json!(filtered.len()));
        obj.insert("tools".into(), Value::Array(filtered.clone()));
    }

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    println!(
        "{:<30} {:<16} {:<10} {:<14} {}",
        "TOOL ID", "MODE", "CAN RUN", "RATE USD", "CATEGORIES"
    );
    for tool in &filtered {
        let id = tool.get("id").and_then(|v| v.as_str()).unwrap_or("-");
        let mode = tool
            .get("execution_type")
            .and_then(|v| v.as_str())
            .map(|s| if s.starts_with("async") { "async" } else { "sync" })
            .unwrap_or("-");
        let can_run = tool
            .get("can_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let rate = tool
            .get("pricing")
            .and_then(|p| p.get("rate_usd"))
            .and_then(|v| v.as_str())
            .unwrap_or("-");
        let cats = tool
            .get("categories")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| c.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        println!(
            "{:<30} {:<16} {:<10} {:<14} {}",
            id, mode, can_run, rate, cats
        );
    }
    println!("\nTotal: {} tools", filtered.len());
    Ok(())
}

async fn run_info(ctx: &RuntimeContext, args: &ToolsInfoArgs) -> Result<(), CliError> {
    let tool_id = validate_tool_id(&args.tool_id)?;
    let maybe_token = ctx.optional_credential()?.map(|(tok, _)| tok);
    let payload = ctx
        .api
        .get_tool(tool_id, args.capabilities, maybe_token.as_ref())
        .await?;
    println!("{}", serde_json::to_string_pretty(&payload).unwrap());
    Ok(())
}

async fn run_describe(ctx: &RuntimeContext, args: &ToolsDescribeArgs) -> Result<(), CliError> {
    let tool_id = validate_tool_id(&args.tool_id)?;
    let payload = ctx.api.get_tool_schema(tool_id).await?;
    let tool = payload.get("tool").unwrap_or(&payload);

    if args.curl {
        if let Some(curl) = tool.get("example_curl").and_then(Value::as_str) {
            println!("{curl}");
            return Ok(());
        }
    }

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    println!(
        "{} ({})",
        tool.get("name").and_then(Value::as_str).unwrap_or(tool_id),
        tool.get("id").and_then(Value::as_str).unwrap_or(tool_id)
    );
    if let Some(desc) = tool.get("description").and_then(Value::as_str) {
        println!("{desc}");
    }
    println!(
        "Endpoint: POST {}",
        tool.get("endpoint").and_then(Value::as_str).unwrap_or("-")
    );
    println!(
        "Pricing:  {}",
        tool.get("pricing_text")
            .and_then(Value::as_str)
            .unwrap_or("-")
    );
    if let Some(formats) = tool.get("formats").and_then(Value::as_array) {
        let joined = formats
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        println!("Formats:  {joined}");
    }
    if let Some(req) = tool.get("required_fields").and_then(Value::as_array) {
        let joined = req
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        println!("Required: {joined}");
    }
    if tool
        .get("requires_cross_border_consent")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        println!("Consent:  Requires --cross-border-consent (cross_border_consent: true)");
    }
    println!(
        "Docs URL: {}",
        tool.get("docs_url").and_then(Value::as_str).unwrap_or("-")
    );
    if let Some(cli_ex) = tool.get("example_cli").and_then(Value::as_str) {
        println!("\nExample CLI:\n  {cli_ex}");
    }
    Ok(())
}

fn parse_param_value(raw: &str) -> Value {
    let trimmed = raw.trim();
    if matches!(trimmed, "true" | "false" | "null")
        || trimmed.starts_with('{')
        || trimmed.starts_with('[')
        || trimmed.parse::<i64>().is_ok()
        || trimmed.parse::<f64>().is_ok()
    {
        if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
            return parsed;
        }
    }
    Value::String(raw.to_string())
}

fn set_json_dot_path(
    root: &mut Map<String, Value>,
    dot_path: &str,
    val: Value,
) -> Result<(), CliError> {
    let parts: Vec<&str> = dot_path
        .split('.')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return Err(CliError::Usage {
            code: "invalid_param".into(),
            message: "--param requires KEY=VALUE syntax.".into(),
        });
    }
    let mut cursor = root;
    for key in &parts[..parts.len() - 1] {
        let entry = cursor
            .entry((*key).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        cursor = entry.as_object_mut().unwrap();
    }
    cursor.insert(parts[parts.len() - 1].to_string(), val);
    Ok(())
}

fn extract_inline_base64(payload: &Value) -> Option<&str> {
    let candidates = [
        payload.get("output_base64").and_then(Value::as_str),
        payload
            .get("result")
            .and_then(|r| r.get("image_base64").or_else(|| r.get("output_base64")))
            .and_then(Value::as_str),
        payload
            .get("job")
            .and_then(|j| j.get("result"))
            .and_then(|r| r.get("image_base64").or_else(|| r.get("output_base64")))
            .and_then(Value::as_str),
    ];
    candidates.into_iter().flatten().find(|s| !s.is_empty())
}

fn extract_download_url(payload: &Value) -> Option<&str> {
    let candidates = [
        payload
            .get("download")
            .and_then(|d| d.get("url"))
            .and_then(Value::as_str),
        payload
            .get("result")
            .and_then(|r| r.get("download_url").or_else(|| r.get("output_url")))
            .and_then(Value::as_str),
        payload
            .get("job")
            .and_then(|j| j.get("result"))
            .and_then(|r| r.get("download_url").or_else(|| r.get("output_url")))
            .and_then(Value::as_str),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|u| u.starts_with("https://") || u.starts_with("http://"))
}

async fn write_tool_output_file(
    ctx: &RuntimeContext,
    token: &crate::secret::SecretToken,
    tool_id: &str,
    payload: &Value,
    out_path: &Path,
) -> Result<usize, CliError> {
    let bytes = if let Some(b64_raw) = extract_inline_base64(payload) {
        let stripped = b64_raw
            .split_once(";base64,")
            .map(|(_, data)| data)
            .unwrap_or(b64_raw);
        BASE64_STANDARD.decode(stripped.trim()).map_err(|e| CliError::Api {
            code: "invalid_output_base64".into(),
            message: format!("Unable to decode tool output base64: {e}"),
            status: 502,
            request_id: None,
        })?
    } else if let Some(url) = extract_download_url(payload) {
        if url.starts_with(ctx.api.base_url()) && url.contains("/jobs/") && url.ends_with("/result") {
            let job_id = payload
                .get("job")
                .and_then(|j| j.get("job_id"))
                .and_then(Value::as_str)
                .or_else(|| payload.get("job_id").and_then(Value::as_str))
                .unwrap_or("");
            if !job_id.is_empty() {
                ctx.api.download_tool_result_bytes(token, tool_id, job_id).await?
            } else {
                ctx.api.download_presigned_bytes(url).await?
            }
        } else {
            ctx.api.download_presigned_bytes(url).await?
        }
    } else if let Some(job_id) = payload
        .get("job")
        .and_then(|j| j.get("job_id"))
        .and_then(Value::as_str)
        .or_else(|| payload.get("job_id").and_then(Value::as_str))
    {
        ctx.api.download_tool_result_bytes(token, tool_id, job_id).await?
    } else {
        serde_json::to_vec_pretty(payload).unwrap_or_default()
    };

    fs::write(out_path, &bytes)
        .map_err(|e| CliError::Io(format!("Unable to write '{}': {e}", out_path.display())))?;
    Ok(bytes.len())
}

async fn resolve_target_store_for_file(
    ctx: &RuntimeContext,
    token: &crate::secret::SecretToken,
    explicit_store: Option<&str>,
) -> Result<String, CliError> {
    if let Some(sid) = explicit_store.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(sid.to_string());
    }
    if let Some(active) = ctx
        .config
        .profiles
        .get(&ctx.profile)
        .and_then(|p| p.active_store.as_deref())
        .filter(|s| !s.is_empty())
    {
        return Ok(active.to_string());
    }
    let list = ctx.api.list_stores(token, false).await?;
    list.get("stores")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|s| s.get("status").and_then(Value::as_str) == Some("ready"))
                .or_else(|| arr.first())
        })
        .and_then(|s| s.get("id"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| CliError::Api {
            code: "no_ready_store".into(),
            message: "No Ready Cloud Vault Store found for large file upload (> 4 MiB). Pass --store <store_id>."
                .into(),
            status: 400,
            request_id: None,
        })
}

async fn run_execute(ctx: &RuntimeContext, args: &ToolsRunArgs) -> Result<(), CliError> {
    let tool_id = validate_tool_id(&args.tool_id)?;
    let (token, _source) = ctx.require_credential()?;
    let mut input_val = parse_tool_input(args.input.as_deref())?;

    let needs_schema = args.file.is_some()
        || !args.params.is_empty()
        || args.store.is_some()
        || args.cross_border_consent
        || args.auto_save.is_some()
        || args.dry_run
        || args.max_usd.is_some();

    let schema_doc = if needs_schema {
        ctx.api.get_tool_schema(tool_id).await.ok()
    } else {
        None
    };
    let tool_schema = schema_doc.as_ref().and_then(|d| d.get("tool"));

    let mut unit_micro: u64 = 0;
    let mut min_charge_micro: u64 = 0;
    if let Some(pricing) = tool_schema.and_then(|t| t.get("pricing")) {
        unit_micro = pricing
            .get("unit_microusd")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        min_charge_micro = pricing
            .get("minimum_charge_microusd")
            .and_then(Value::as_u64)
            .unwrap_or(1000)
            .max(unit_micro);
    }

    let max_usd_cap_micro: Option<u64> = match args.max_usd {
        Some(usd) => {
            if !usd.is_finite() || usd < 0.0 {
                return Err(CliError::Usage {
                    code: "invalid_max_usd".into(),
                    message: "--max-usd must be a non-negative finite USD amount.".into(),
                });
            }
            let cap = (usd * 1_000_000.0).round() as u64;
            if min_charge_micro > cap {
                return Err(CliError::Usage {
                    code: "max_usd_exceeded".into(),
                    message: format!(
                        "Tool '{tool_id}' estimated minimum ${:.6} USD exceeds --max-usd ${usd:.6} USD.",
                        min_charge_micro as f64 / 1_000_000.0
                    ),
                });
            }
            Some(cap)
        }
        None => None,
    };

    if needs_schema {
        let obj = input_val.as_object_mut().ok_or_else(|| CliError::Usage {
            code: "invalid_input_json".into(),
            message: "--input must be a JSON object when combining with --file, --param, --auto-save, --dry-run, --max-usd, or --cross-border-consent.".into(),
        })?;

        if let Some(file_path) = args.file.as_ref() {
            let is_stdin = file_path.as_os_str() == "-";
            if !args.dry_run {
                let bytes = if is_stdin {
                    let mut buf = Vec::new();
                    io::stdin()
                        .read_to_end(&mut buf)
                        .map_err(|e| CliError::Io(format!("Unable to read --file stdin: {e}")))?;
                    buf
                } else {
                    fs::read(file_path).map_err(|e| {
                        CliError::Io(format!("Unable to read '{}': {e}", file_path.display()))
                    })?
                };
                let filename = if is_stdin {
                    args.filename
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("stdin.bin")
                        .to_string()
                } else {
                    file_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("input.bin")
                        .to_string()
                };
                let file_field = tool_schema
                    .and_then(|t| t.get("primary_file_field"))
                    .and_then(Value::as_str)
                    .unwrap_or("file_base64");
                let fname_field = tool_schema
                    .and_then(|t| t.get("filename_field"))
                    .and_then(Value::as_str)
                    .unwrap_or("filename");

                const MAX_INLINE_BYTES: usize = 4 * 1024 * 1024;
                if bytes.len() <= MAX_INLINE_BYTES || is_stdin {
                    if is_stdin && bytes.len() > MAX_INLINE_BYTES {
                        return Err(CliError::Usage {
                            code: "stdin_file_too_large".into(),
                            message: "Stdin input exceeds the 4 MiB inline limit; save to a file to auto-upload via Cloud Vault.".into(),
                        });
                    }
                    obj.insert(
                        file_field.to_string(),
                        Value::String(BASE64_STANDARD.encode(&bytes)),
                    );
                    obj.entry(fname_field.to_string())
                        .or_insert_with(|| json!(filename));
                } else {
                    let target_store =
                        resolve_target_store_for_file(ctx, &token, args.store.as_deref()).await?;
                    let committed =
                        upload_file_to_store(ctx, &token, &target_store, file_path, None, None).await?;
                    let art_id = committed
                        .get("artifact")
                        .and_then(|a| a.get("artifact_id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| CliError::Api {
                            code: "upload_commit_missing_artifact".into(),
                            message: "Presigned upload did not return an artifact_id.".into(),
                            status: 502,
                            request_id: None,
                        })?;
                    obj.insert("input_artifact_id".into(), json!(art_id));
                    obj.insert("store_id".into(), json!(target_store));
                    obj.entry(fname_field.to_string())
                        .or_insert_with(|| json!(filename));
                }
            }
        }

        for raw_param in &args.params {
            let Some((k, v)) = raw_param.split_once('=') else {
                return Err(CliError::Usage {
                    code: "invalid_param".into(),
                    message: format!("Invalid --param '{raw_param}'. Expected KEY=VALUE."),
                });
            };
            set_json_dot_path(obj, k, parse_param_value(v))?;
        }

        if let Some(store_ref) = args.store.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let resolved = if args.dry_run {
                store_ref.to_string()
            } else {
                resolve_store_ref(ctx, &token, Some(store_ref)).await?
            };
            obj.entry("store_id".to_string())
                .or_insert_with(|| json!(resolved));
        }
        if let Some(auto_save) = args.auto_save {
            obj.insert("auto_save".into(), json!(auto_save));
        }
        if args.cross_border_consent {
            obj.insert("cross_border_consent".into(), json!(true));
        }
        if let Some(pricing) = tool_schema.and_then(|t| t.get("pricing")) {
            if !obj.contains_key("pricing_version") {
                if let Some(ver) = pricing.get("version").and_then(Value::as_str) {
                    obj.insert("pricing_version".into(), json!(ver));
                }
            }
            if let Some(cap) = max_usd_cap_micro {
                obj.insert("max_charge_microusd".into(), json!(cap));
            } else if !obj.contains_key("max_charge_microusd") && min_charge_micro > 0 {
                obj.insert("max_charge_microusd".into(), json!(min_charge_micro));
            }
        } else if let Some(cap) = max_usd_cap_micro {
            obj.insert("max_charge_microusd".into(), json!(cap));
        }
    }

    if args.dry_run {
        let who = ctx.api.whoami(&token).await.ok();
        let wallet_avail = who.as_ref().map(|w| w.wallet.available_microusd);
        let within_budget = wallet_avail
            .map(|avail| avail >= min_charge_micro as i64)
            .unwrap_or(true);
        let effective_cap = max_usd_cap_micro.unwrap_or(min_charge_micro);
        let report = json!({
            "ok": within_budget,
            "dry_run": true,
            "tool_id": tool_id,
            "estimated_unit_microusd": unit_micro,
            "estimated_min_usd": format!("{:.6}", min_charge_micro as f64 / 1_000_000.0),
            "max_charge_microusd": effective_cap,
            "wallet_available_microusd": wallet_avail,
            "within_budget": within_budget,
            "requires_cross_border_consent": tool_schema
                .and_then(|t| t.get("requires_cross_border_consent"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            "payload_preview": input_val,
        });
        if ctx.json {
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
        } else {
            println!(
                "Dry-run estimate for '{tool_id}': min=${:.6} USD | cap=${:.6} USD | wallet={} | within_budget={within_budget}",
                min_charge_micro as f64 / 1_000_000.0,
                effective_cap as f64 / 1_000_000.0,
                wallet_avail
                    .map(|m| format!("${:.6}", m as f64 / 1_000_000.0))
                    .unwrap_or_else(|| "unknown".into())
            );
        }
        if !within_budget {
            return Err(CliError::InsufficientBalance {
                code: "insufficient_wallet_balance".into(),
                message: format!(
                    "Wallet balance is below estimated minimum ${:.6} USD for '{tool_id}'.",
                    min_charge_micro as f64 / 1_000_000.0
                ),
            });
        }
        return Ok(());
    }

    let input = input_val;
    let idempotency_key = match args.idempotency_key.as_deref() {
        Some(k) => validate_idempotency_key(k)?,
        None => format!("cli_{}", Uuid::new_v4()),
    };

    let (status, initial_payload) = ctx
        .api
        .submit_tool_job(&token, tool_id, &input, &idempotency_key, args.retries)
        .await?;

    if status != 202 || args.no_wait {
        if status != 202 {
            if let Some(out_path) = args.out.as_ref() {
                let written = write_tool_output_file(ctx, &token, tool_id, &initial_payload, out_path).await?;
                if !ctx.quiet && !ctx.json {
                    eprintln!("Saved output ({written} bytes) -> {}", out_path.display());
                }
            }
        }
        if ctx.json {
            println!("{}", serde_json::to_string_pretty(&initial_payload).unwrap());
        } else {
            let job_id = initial_payload
                .get("job")
                .and_then(|j| j.get("job_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("-");
            let job_status = initial_payload
                .get("job")
                .and_then(|j| j.get("status"))
                .and_then(|v| v.as_str())
                .unwrap_or(if status == 202 { "queued" } else { "succeeded" });
            println!("Tool: {tool_id} | job_id={job_id} | status={job_status}");
            println!("{}", serde_json::to_string_pretty(&initial_payload).unwrap());
        }
        return Ok(());
    }

    let job_id = initial_payload
        .get("job")
        .and_then(|j| j.get("job_id"))
        .and_then(|v| v.as_str())
        .or_else(|| initial_payload.get("job_id").and_then(|v| v.as_str()))
        .ok_or_else(|| CliError::Api {
            code: "missing_job_id".into(),
            message: "Server returned 202 without job_id.".into(),
            status: 202,
            request_id: None,
        })?
        .to_string();

    if !ctx.quiet {
        eprintln!("Submitted async job {job_id} for tool '{tool_id}'. Waiting for completion...");
    }

    let unit_ms = poll_unit_ms();
    let interval_secs = args.poll_interval.max(1);
    let deadline = if unit_ms < 1000 {
        Instant::now() + Duration::from_millis((args.timeout.max(1) * unit_ms).max(10_000))
    } else {
        Instant::now() + Duration::from_secs(args.timeout.max(1))
    };

    let terminal_job = loop {
        if Instant::now() >= deadline {
            return Err(CliError::Api {
                code: "job_poll_timeout".into(),
                message: format!(
                    "Timed out waiting for job '{job_id}' on tool '{tool_id}'. Re-check with API GET /v1/tools/{tool_id}/jobs/{job_id}."
                ),
                status: 504,
                request_id: None,
            });
        }
        tokio::time::sleep(Duration::from_millis(interval_secs * unit_ms)).await;

        let job = ctx.api.get_tool_job(&token, tool_id, &job_id).await?;
        let state = job
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();

        match state.as_str() {
            "succeeded" | "completed" => break job,
            "failed" | "cancelled" | "canceled" | "error" => {
                let err_msg = job
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Tool job failed.");
                let err_code = job
                    .get("error_code")
                    .and_then(|v| v.as_str())
                    .unwrap_or("tool_job_failed");
                return Err(CliError::Api {
                    code: err_code.to_string(),
                    message: err_msg.to_string(),
                    status: 500,
                    request_id: None,
                });
            }
            _ => continue,
        }
    };

    let has_result = terminal_job
        .get("result")
        .map(|v| !v.is_null())
        .unwrap_or(false);

    let final_payload = if has_result {
        terminal_job
    } else {
        match ctx.api.get_tool_job_result(&token, tool_id, &job_id).await {
            Ok(result_payload) => result_payload,
            Err(_) => terminal_job,
        }
    };

    if let Some(out_path) = args.out.as_ref() {
        let written =
            write_tool_output_file(ctx, &token, tool_id, &final_payload, out_path).await?;
        if !ctx.quiet && !ctx.json {
            eprintln!("Saved output ({written} bytes) -> {}", out_path.display());
        }
    }

    println!("{}", serde_json::to_string_pretty(&final_payload).unwrap());
    Ok(())
}

async fn run_batch(ctx: &RuntimeContext, args: &ToolsBatchArgs) -> Result<(), CliError> {
    let tool_id = validate_tool_id(&args.tool_id)?;
    let (token, _) = ctx.require_credential()?;
    let concurrency = args.concurrency.clamp(1, 8);

    let raw_jsonl = if args.jsonl.trim() == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| CliError::Io(format!("Failed reading JSONL from stdin: {e}")))?;
        buf
    } else {
        fs::read_to_string(&args.jsonl)
            .map_err(|e| CliError::Io(format!("Unable to read JSONL '{}': {e}", args.jsonl)))?
    };

    let mut items: Vec<Value> = Vec::new();
    for (idx, line) in raw_jsonl.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: Value = serde_json::from_str(trimmed).map_err(|e| CliError::Usage {
            code: "invalid_jsonl_line".into(),
            message: format!("Invalid JSON on line {}: {e}", idx + 1),
        })?;
        if !parsed.is_object() {
            return Err(CliError::Usage {
                code: "invalid_jsonl_line".into(),
                message: format!("JSONL line {} must be a JSON object.", idx + 1),
            });
        }
        items.push(parsed);
    }

    if items.is_empty() {
        return Err(CliError::Usage {
            code: "empty_batch".into(),
            message: "JSONL input contained 0 runnable items.".into(),
        });
    }

    let schema_doc = ctx.api.get_tool_schema(tool_id).await.ok();
    let pricing = schema_doc
        .as_ref()
        .and_then(|d| d.get("tool"))
        .and_then(|t| t.get("pricing"));
    let unit_micro = pricing
        .and_then(|p| p.get("unit_microusd"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let min_micro = pricing
        .and_then(|p| p.get("minimum_charge_microusd"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .max(unit_micro);
    let estimated_total_micro = min_micro.saturating_mul(items.len() as u64);

    if let Some(max_usd) = args.max_usd {
        if !max_usd.is_finite() || max_usd < 0.0 {
            return Err(CliError::Usage {
                code: "invalid_max_usd".into(),
                message: "--max-usd must be a non-negative finite USD amount.".into(),
            });
        }
        let cap_micro = (max_usd * 1_000_000.0).round() as u64;
        if estimated_total_micro > cap_micro {
            return Err(CliError::Usage {
                code: "batch_max_usd_exceeded".into(),
                message: format!(
                    "Batch of {} item(s) estimates ${:.6} USD which exceeds --max-usd ${max_usd:.6} USD.",
                    items.len(),
                    estimated_total_micro as f64 / 1_000_000.0
                ),
            });
        }
    }

    if args.dry_run {
        let report = json!({
            "ok": true,
            "dry_run": true,
            "tool_id": tool_id,
            "total_items": items.len(),
            "concurrency": concurrency,
            "estimated_total_microusd": estimated_total_micro,
            "estimated_total_usd": format!("{:.6}", estimated_total_micro as f64 / 1_000_000.0),
            "within_budget": true,
        });
        if ctx.json {
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
        } else {
            println!(
                "Dry-run batch '{tool_id}': items={} | concurrency={concurrency} | estimated_total=${:.6} USD",
                items.len(),
                estimated_total_micro as f64 / 1_000_000.0
            );
        }
        return Ok(());
    }

    let resolved_store = match args.store.as_deref() {
        Some(raw) => Some(resolve_store_ref(ctx, &token, Some(raw)).await?),
        None => None,
    };
    if let Some(out_dir) = args.out_dir.as_ref() {
        fs::create_dir_all(out_dir).map_err(|e| {
            CliError::Io(format!("Unable to create out-dir '{}': {e}", out_dir.display()))
        })?;
    }

    let sem = Arc::new(Semaphore::new(concurrency));
    let mut set = JoinSet::new();
    let api_c = ctx.api.clone();
    let tok_arc = Arc::new(token);
    let tool_str = tool_id.to_string();
    let pricing_ver = pricing
        .and_then(|p| p.get("version"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let out_dir_opt = args.out_dir.clone();
    let unit_ms = poll_unit_ms();
    let poll_interval = args.poll_interval.max(1);
    let timeout_secs = args.timeout.max(1);
    let auto_save_opt = args.auto_save;
    let consent = args.cross_border_consent;

    let mut aborted = false;
    let mut results: Vec<Value> = Vec::with_capacity(items.len());
    let mut succeeded: usize = 0;
    let mut failed: usize = 0;
    let mut total_charge_micro: i64 = 0;

    for (idx, mut payload) in items.into_iter().enumerate() {
        if aborted {
            break;
        }
        if let Some(obj) = payload.as_object_mut() {
            if let Some(sid) = resolved_store.as_deref() {
                obj.entry("store_id".to_string()).or_insert_with(|| json!(sid));
            }
            if let Some(a_save) = auto_save_opt {
                obj.insert("auto_save".into(), json!(a_save));
            }
            if consent {
                obj.insert("cross_border_consent".into(), json!(true));
            }
            if let Some(ver) = pricing_ver.as_deref() {
                obj.entry("pricing_version".to_string())
                    .or_insert_with(|| json!(ver));
            }
            if min_micro > 0 {
                obj.entry("max_charge_microusd".to_string())
                    .or_insert_with(|| json!(min_micro));
            }
        }

        let sem_ref = Arc::clone(&sem);
        let api_ref = api_c.clone();
        let tok_ref = Arc::clone(&tok_arc);
        let tid_ref = tool_str.clone();
        let out_ref = out_dir_opt.clone();

        set.spawn(async move {
            let _permit = sem_ref.acquire().await.ok();
            let idem = format!("cli_batch_{}", Uuid::new_v4());
            let submit = api_ref
                .submit_tool_job(&tok_ref, &tid_ref, &payload, &idem, 1)
                .await;
            let (status, body) = match submit {
                Ok(v) => v,
                Err(e) => return (idx, Err(e)),
            };
            let final_val = if status == 202 {
                let job_id = body
                    .get("job")
                    .and_then(|j| j.get("job_id"))
                    .and_then(Value::as_str)
                    .or_else(|| body.get("job_id").and_then(Value::as_str))
                    .unwrap_or("")
                    .to_string();
                let deadline = if unit_ms < 1000 {
                    Instant::now() + Duration::from_millis((timeout_secs * unit_ms).max(10_000))
                } else {
                    Instant::now() + Duration::from_secs(timeout_secs)
                };
                loop {
                    tokio::time::sleep(Duration::from_millis(poll_interval * unit_ms)).await;
                    match api_ref.get_tool_job(&tok_ref, &tid_ref, &job_id).await {
                        Ok(j) => {
                            let st = j
                                .get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            if matches!(st.as_str(), "succeeded" | "completed") {
                                break Ok(j);
                            }
                            if matches!(st.as_str(), "failed" | "cancelled" | "canceled") {
                                break Err(CliError::Api {
                                    code: "tool_job_failed".into(),
                                    message: j
                                        .get("error")
                                        .and_then(Value::as_str)
                                        .unwrap_or("Batch job failed.")
                                        .into(),
                                    status: 500,
                                    request_id: None,
                                });
                            }
                            if Instant::now() >= deadline {
                                break Err(CliError::Api {
                                    code: "job_poll_timeout".into(),
                                    message: format!("Timed out waiting for batch job {job_id}."),
                                    status: 504,
                                    request_id: None,
                                });
                            }
                        }
                        Err(e) => break Err(e),
                    }
                }
            } else {
                Ok(body)
            };

            if let (Ok(ref val), Some(ref dir)) = (&final_val, &out_ref) {
                let target = dir.join(format!("item_{:04}.json", idx + 1));
                let _ = fs::write(
                    target,
                    serde_json::to_vec_pretty(val).unwrap_or_default(),
                );
            }
            (idx, final_val)
        });

        if args.fail_fast {
            if let Some(Ok((i, res))) = set.join_next().await {
                match res {
                    Ok(v) => {
                        succeeded += 1;
                        total_charge_micro += v
                            .get("usage")
                            .and_then(|u| u.get("charge_microusd"))
                            .or_else(|| v.get("charge_microusd"))
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        results.push(json!({ "index": i, "ok": true, "job_id": v.get("job_id").or_else(|| v.get("job").and_then(|j| j.get("job_id"))) }));
                    }
                    Err(e) => {
                        failed += 1;
                        aborted = true;
                        results.push(json!({ "index": i, "ok": false, "code": e.code(), "error": e.to_string() }));
                    }
                }
            }
        }
    }

    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((i, Ok(v))) => {
                succeeded += 1;
                total_charge_micro += v
                    .get("usage")
                    .and_then(|u| u.get("charge_microusd"))
                    .or_else(|| v.get("charge_microusd"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                results.push(json!({
                    "index": i,
                    "ok": true,
                    "job_id": v.get("job_id").or_else(|| v.get("job").and_then(|j| j.get("job_id")))
                }));
            }
            Ok((i, Err(e))) => {
                failed += 1;
                results.push(json!({
                    "index": i,
                    "ok": false,
                    "code": e.code(),
                    "error": e.to_string()
                }));
            }
            Err(join_err) => {
                failed += 1;
                results.push(json!({ "ok": false, "error": join_err.to_string() }));
            }
        }
    }

    let summary = json!({
        "ok": failed == 0,
        "tool_id": tool_id,
        "total": succeeded + failed,
        "succeeded": succeeded,
        "failed": failed,
        "total_charge_microusd": total_charge_micro,
        "total_charge_usd": format!("{:.6}", total_charge_micro as f64 / 1_000_000.0),
        "results": results,
    });
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&summary).unwrap());
    } else {
        println!(
            "Batch '{tool_id}' complete: total={} | succeeded={succeeded} | failed={failed} | total_charge=${:.6} USD",
            succeeded + failed,
            total_charge_micro as f64 / 1_000_000.0
        );
    }
    if failed > 0 {
        return Err(CliError::Api {
            code: "batch_partial_failure".into(),
            message: format!("{failed} batch item(s) failed."),
            status: 500,
            request_id: None,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_tool_id_and_idempotency_key() {
        assert_eq!(validate_tool_id("ocr").unwrap(), "ocr");
        assert!(validate_tool_id("../admin").is_err());
        assert!(validate_tool_id("a/b").is_err());
        assert!(validate_idempotency_key("short").is_err());
        assert_eq!(
            validate_idempotency_key("cli_1234567890abcdef").unwrap(),
            "cli_1234567890abcdef"
        );
    }
}

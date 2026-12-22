use std::fs;
use std::io::{self, Read};
use std::path::Path;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::AskRequest;
use crate::cli::AskArgs;
use crate::commands::RuntimeContext;
use crate::error::CliError;

const MAX_CONTEXT_BYTES: usize = 48_000;

fn load_context_file(path: &Path) -> Result<Value, CliError> {
    let raw = fs::read_to_string(path).map_err(|e| {
        CliError::Usage {
            code: "context_file_unreadable".into(),
            message: format!("Unable to read context file {}: {e}", path.display()),
        }
    })?;

    let context_val = match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(map)) => Value::Object(map),
        _ => {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("context.txt");
            json!({
                "file": name,
                "content": raw,
            })
        }
    };

    let bytes = serde_json::to_vec(&context_val)
        .map_err(|e| CliError::Usage {
            code: "invalid_context".into(),
            message: format!("Unable to serialize context: {e}"),
        })?
        .len();
    if bytes > MAX_CONTEXT_BYTES {
        return Err(CliError::Usage {
            code: "context_too_large".into(),
            message: format!(
                "Context payload ({bytes} bytes) exceeds the {MAX_CONTEXT_BYTES}-byte limit."
            ),
        });
    }
    Ok(context_val)
}

fn resolve_question(parts: &[String]) -> Result<String, CliError> {
    let joined = parts.join(" ");
    let question = if joined.trim() == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| CliError::Io(format!("Failed to read question from stdin: {e}")))?;
        buf
    } else {
        joined
    };

    let trimmed = question.trim().to_string();
    if trimmed.is_empty() {
        return Err(CliError::Usage {
            code: "missing_question".into(),
            message: "Question text cannot be empty.".into(),
        });
    }
    if trimmed.chars().count() > 8000 {
        return Err(CliError::Usage {
            code: "question_too_large".into(),
            message: "Question exceeds the 8,000 character limit.".into(),
        });
    }
    Ok(trimmed)
}

pub async fn run_ask(ctx: &RuntimeContext, args: &AskArgs) -> Result<(), CliError> {
    let (token, _source) = ctx.require_credential()?;
    let question = resolve_question(&args.question)?;
    let context = match args.context_file.as_deref() {
        Some(path) => Some(load_context_file(path)?),
        None => None,
    };

    let idempotency_key = args
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("cli_{}", Uuid::new_v4()));

    let req = AskRequest {
        question,
        store: args.store.clone(),
        context,
    };

    let payload = ctx
        .api
        .ask(&token, &req, &idempotency_key, args.retries)
        .await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    let answer = payload
        .get("answer")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    println!("{answer}");

    if let Some(sources) = payload.get("sources").and_then(|v| v.as_array()) {
        if !sources.is_empty() {
            println!("\nSources:");
            for (idx, src) in sources.iter().enumerate() {
                let title = src
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Source");
                let code = src
                    .get("product_code")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let s3_key = src.get("s3_key").and_then(|v| v.as_str()).unwrap_or("");
                if !code.is_empty() {
                    println!("  [{}] {} ({}) {}", idx + 1, title, code, s3_key);
                } else {
                    println!("  [{}] {} {}", idx + 1, title, s3_key);
                }
            }
        }
    }

    if let Some(usage) = payload.get("usage").and_then(|v| v.as_object()) {
        let charge_usd = usage
            .get("charge_usd")
            .and_then(|v| v.as_str())
            .unwrap_or("0.000000");
        let input_tokens = usage
            .get("input_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let output_tokens = usage
            .get("output_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let total_tokens = usage
            .get("total_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(input_tokens + output_tokens);
        let request_id = payload
            .get("request_id")
            .and_then(|v| v.as_str())
            .unwrap_or("-");
        println!(
            "\nUsage: charge=${charge_usd} USD | tokens={total_tokens} (in={input_tokens}, out={output_tokens}) | request_id={request_id}"
        );
    }

    Ok(())
}

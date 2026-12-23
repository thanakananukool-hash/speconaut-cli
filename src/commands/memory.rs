use std::io::{self, Read};

use serde_json::{json, Map, Value};

use crate::cli::MemorySubcommand;
use crate::commands::stores::{resolve_store_ref, validate_safe_segment};
use crate::commands::RuntimeContext;
use crate::error::CliError;

fn read_maybe_stdin(val: &str) -> Result<String, CliError> {
    if val.trim() == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| CliError::Io(format!("Failed reading message from stdin: {e}")))?;
        Ok(buf)
    } else {
        Ok(val.to_string())
    }
}

pub async fn run_memory(ctx: &RuntimeContext, action: &MemorySubcommand) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    match action {
        MemorySubcommand::Create(args) => {
            let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
            let mut body = Map::new();
            if let Some(t) = args.title.as_deref() {
                body.insert("title".into(), json!(t));
            }
            body.insert("ttl_hours".into(), json!(args.ttl_hours.clamp(1, 168)));
            body.insert("max_turns".into(), json!(args.max_turns.clamp(4, 100)));
            body.insert(
                "max_context_tokens".into(),
                json!(args.max_tokens.clamp(1000, 64000)),
            );
            body.insert(
                "window_turns".into(),
                json!(args.window_turns.clamp(2, 20)),
            );
            if let Some(src) = args.from_handoff.as_deref() {
                let clean_src = validate_safe_segment(src, "session_id")?;
                body.insert("seed_handoff_from".into(), json!(clean_src));
            }
            let payload = ctx
                .api
                .create_memory_session(&token, &store_id, &Value::Object(body))
                .await?;
            if ctx.json {
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                return Ok(());
            }
            let s = payload.get("session").unwrap_or(&payload);
            let sid = s.get("session_id").and_then(Value::as_str).unwrap_or("-");
            let exp = s.get("expires_at").and_then(Value::as_str).unwrap_or("-");
            let max_turns = s
                .get("limits")
                .and_then(|l| l.get("max_turns"))
                .and_then(Value::as_u64)
                .unwrap_or(20);
            println!("Created off-quota memory session: {sid} (store={store_id}, max_turns={max_turns}, expires={exp})");
            Ok(())
        }
        MemorySubcommand::List(args) => {
            let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
            let payload = ctx.api.list_memory_sessions(&token, &store_id).await?;
            if ctx.json {
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                return Ok(());
            }
            let sessions = payload
                .get("sessions")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if sessions.is_empty() {
                println!("No active memory sessions in store '{store_id}'.");
                return Ok(());
            }
            println!(
                "{:<26} {:<24} {:<10} {:<18} {}",
                "SESSION ID", "TITLE", "TURNS", "STATUS", "EXPIRES AT"
            );
            for s in sessions {
                let sid = s.get("session_id").and_then(Value::as_str).unwrap_or("-");
                let title = s.get("title").and_then(Value::as_str).unwrap_or("-");
                let b = s.get("boundary").unwrap_or(&Value::Null);
                let tc = b.get("turn_count").and_then(Value::as_u64).unwrap_or(0);
                let mt = b.get("max_turns").and_then(Value::as_u64).unwrap_or(0);
                let st = b.get("status").and_then(Value::as_str).unwrap_or("-");
                let exp = s.get("expires_at").and_then(Value::as_str).unwrap_or("-");
                println!("{:<26} {:<24} {:<10} {:<18} {}", sid, title, format!("{tc}/{mt}"), st, exp);
            }
            Ok(())
        }
        MemorySubcommand::Inspect(args) => {
            let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
            let sid = validate_safe_segment(&args.session_id, "session_id")?;
            let payload = ctx.api.inspect_memory_session(&token, &store_id, sid).await?;
            println!("{}", serde_json::to_string_pretty(&payload).unwrap());
            Ok(())
        }
        MemorySubcommand::Append(args) => {
            let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
            let sid = validate_safe_segment(&args.session_id, "session_id")?;
            let mut body = Map::new();
            if let Some(u) = args.user.as_deref() {
                body.insert("user_message".into(), json!(read_maybe_stdin(u)?));
            }
            if let Some(a) = args.assistant.as_deref() {
                body.insert("assistant_message".into(), json!(read_maybe_stdin(a)?));
            }
            if let Some(r) = args.role.as_deref() {
                body.insert("role".into(), json!(r));
            }
            if let Some(c) = args.content.as_deref() {
                body.insert("content".into(), json!(read_maybe_stdin(c)?));
            }
            if let Some(m) = args.model.as_deref() {
                body.insert("model".into(), json!(m));
            }
            let payload = ctx
                .api
                .append_memory_turn(&token, &store_id, sid, &Value::Object(body))
                .await?;
            if ctx.json {
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                return Ok(());
            }
            let b = payload.get("boundary").unwrap_or(&Value::Null);
            let tc = b.get("turn_count").and_then(Value::as_u64).unwrap_or(0);
            let mt = b.get("max_turns").and_then(Value::as_u64).unwrap_or(0);
            let st = b.get("status").and_then(Value::as_str).unwrap_or("-");
            let compacted = payload.get("compacted").and_then(Value::as_bool).unwrap_or(false);
            println!("Appended turn to {sid} ({tc}/{mt} turns, status={st}, compacted={compacted})");
            if let Some(w) = b.get("warning").and_then(Value::as_str) {
                eprintln!("Warning: {w}");
            }
            if let Some(rec) = b.get("recommendation").and_then(Value::as_str) {
                eprintln!("Next step: {rec}");
            }
            Ok(())
        }
        MemorySubcommand::Context(args) => {
            let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
            let sid = validate_safe_segment(&args.session_id, "session_id")?;
            let fmt = args.format.trim().to_ascii_lowercase();
            let payload = ctx
                .api
                .get_memory_context(&token, &store_id, sid, &fmt)
                .await?;
            if !ctx.json && fmt == "markdown" {
                if let Some(md) = payload.get("markdown").and_then(Value::as_str) {
                    println!("{md}");
                    return Ok(());
                }
            }
            println!("{}", serde_json::to_string_pretty(&payload).unwrap());
            Ok(())
        }
        MemorySubcommand::Compact(args) => {
            let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
            let sid = validate_safe_segment(&args.session_id, "session_id")?;
            let payload = ctx
                .api
                .compact_memory_session(&token, &store_id, sid, true)
                .await?;
            if ctx.json {
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                return Ok(());
            }
            let folded = payload.get("folded_messages").and_then(Value::as_u64).unwrap_or(0);
            let method = payload.get("method").and_then(Value::as_str).unwrap_or("-");
            println!("Compacted {sid}: folded_messages={folded}, method={method}");
            Ok(())
        }
        MemorySubcommand::Handoff(args) => {
            let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
            let sid = validate_safe_segment(&args.session_id, "session_id")?;
            let mut body = Map::new();
            body.insert("create_next".into(), json!(args.create_next));
            if let Some(t) = args.title.as_deref() {
                body.insert("title".into(), json!(t));
            }
            let payload = ctx
                .api
                .handoff_memory_session(&token, &store_id, sid, &Value::Object(body))
                .await?;
            if ctx.json {
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                return Ok(());
            }
            if let Some(starter) = payload
                .get("handoff")
                .and_then(|h| h.get("recommended_starter_prompt"))
                .and_then(Value::as_str)
            {
                println!("{starter}");
            }
            if let Some(next_id) = payload
                .get("next_session")
                .and_then(|n| n.get("session_id"))
                .and_then(Value::as_str)
            {
                println!("\nCreated continuation session: {next_id}");
            }
            Ok(())
        }
        MemorySubcommand::Snapshot(args) => {
            let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
            let sid = validate_safe_segment(&args.session_id, "session_id")?;
            let payload = ctx
                .api
                .snapshot_memory_session(&token, &store_id, sid, args.filename.as_deref())
                .await?;
            if ctx.json {
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                return Ok(());
            }
            let fname = payload.get("filename").and_then(Value::as_str).unwrap_or("-");
            let art_id = payload.get("artifact_id").and_then(Value::as_str).unwrap_or("-");
            println!("Saved snapshot '{fname}' to store {store_id} (artifact_id={art_id}, content_role=chat_memory_snapshot)");
            Ok(())
        }
        MemorySubcommand::Delete(args) => {
            if !args.yes {
                return Err(CliError::Usage {
                    code: "confirmation_required".into(),
                    message: "Pass --yes to delete a temporary memory session.".into(),
                });
            }
            let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
            let sid = validate_safe_segment(&args.session_id, "session_id")?;
            let payload = ctx.api.delete_memory_session(&token, &store_id, sid).await?;
            if ctx.json {
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
            } else {
                println!("Deleted memory session {sid} from store {store_id}.");
            }
            Ok(())
        }
    }
}

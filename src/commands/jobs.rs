use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde_json::{json, Value};

use crate::cli::{
    JobCancelArgs, JobResultArgs, JobWaitArgs, JobsListArgs, JobsSeenArgs, JobsSubcommand,
};
use crate::commands::stores::validate_safe_segment;
use crate::commands::RuntimeContext;
use crate::error::CliError;

fn poll_unit_ms() -> u64 {
    env::var("SPECONAUT_POLL_UNIT_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|ms| ms.clamp(5, 10_000))
        .unwrap_or(1000)
}

fn is_terminal_status(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "succeeded" | "completed" | "failed" | "cancelled" | "canceled"
    )
}

async fn save_job_result_to_path(
    ctx: &RuntimeContext,
    payload: &Value,
    out_path: &Path,
) -> Result<usize, CliError> {
    let bytes = if let Some(dl_url) = payload
        .get("download")
        .and_then(|d| d.get("url"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        ctx.api.download_presigned_bytes(dl_url).await?
    } else if let Some(b64) = payload
        .get("output_base64")
        .and_then(Value::as_str)
        .or_else(|| {
            payload.get("result").and_then(|r| {
                r.get("image_base64")
                    .or_else(|| r.get("file_base64"))
                    .or_else(|| r.get("pdf_base64"))
                    .or_else(|| r.get("audio_base64"))
                    .and_then(Value::as_str)
            })
        })
        .filter(|s| !s.is_empty())
    {
        BASE64_STANDARD.decode(b64).map_err(|e| CliError::Api {
            code: "invalid_output_base64".into(),
            message: format!("Failed decoding job output_base64: {e}"),
            status: 502,
            request_id: None,
        })?
    } else {
        serde_json::to_vec_pretty(payload).unwrap_or_default()
    };

    fs::write(out_path, &bytes)
        .map_err(|e| CliError::Io(format!("Unable to write '{}': {e}", out_path.display())))?;
    Ok(bytes.len())
}

pub async fn run_jobs(ctx: &RuntimeContext, action: &JobsSubcommand) -> Result<(), CliError> {
    match action {
        JobsSubcommand::List(args) => run_list(ctx, args).await,
        JobsSubcommand::Inspect(arg) => run_inspect(ctx, &arg.job_id).await,
        JobsSubcommand::Wait(args) => run_wait(ctx, args).await,
        JobsSubcommand::Result(args) => run_result(ctx, args).await,
        JobsSubcommand::Cancel(args) => run_cancel(ctx, args).await,
        JobsSubcommand::Seen(args) => run_seen(ctx, args).await,
    }
}

async fn run_list(ctx: &RuntimeContext, args: &JobsListArgs) -> Result<(), CliError> {
    if !(1..=50).contains(&args.limit) {
        return Err(CliError::Usage {
            code: "invalid_jobs_limit".into(),
            message: "--limit must be between 1 and 50.".into(),
        });
    }
    let tool_filter = match args.tool.as_deref() {
        Some(raw) => Some(validate_safe_segment(raw, "tool_id")?),
        None => None,
    };
    let store_filter = match args.store.as_deref() {
        Some(raw) => Some(validate_safe_segment(raw, "store_id")?),
        None => None,
    };

    let (token, _) = ctx.require_credential()?;
    let payload = ctx
        .api
        .list_jobs(
            &token,
            Some(args.status.as_str()),
            Some(args.limit),
            tool_filter,
            store_filter,
            args.cursor.as_deref(),
        )
        .await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    let jobs = payload
        .get("jobs")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if jobs.is_empty() {
        println!("No jobs found matching filter '{}'.", args.status);
        return Ok(());
    }

    println!(
        "{:<28} {:<26} {:<12} {:<22} {:<12} {}",
        "JOB ID", "TOOL", "STATUS", "ARTIFACT", "CHARGE", "UPDATED AT"
    );
    for job in jobs {
        let id = job.get("job_id").and_then(Value::as_str).unwrap_or("-");
        let tool = job.get("tool_id").and_then(Value::as_str).unwrap_or("-");
        let status = job.get("status").and_then(Value::as_str).unwrap_or("-");
        let art = job
            .get("saved_artifact_id")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let charge = job
            .get("charge_usd")
            .and_then(Value::as_str)
            .map(|s| format!("${s}"))
            .unwrap_or_else(|| {
                job.get("charge_microusd")
                    .and_then(Value::as_i64)
                    .map(|m| format!("${:.6}", m as f64 / 1_000_000.0))
                    .unwrap_or_else(|| "-".into())
            });
        let updated = job.get("updated_at").and_then(Value::as_str).unwrap_or("-");
        println!("{id:<28} {tool:<26} {status:<12} {art:<22} {charge:<12} {updated}");
    }
    let active = payload
        .get("active_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let unseen = payload
        .get("unseen_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    println!("\nShowing {} job(s) | active={active} | unseen={unseen}", jobs.len());
    if let Some(next_cursor) = payload.get("next_cursor").and_then(Value::as_str) {
        println!("Next cursor: {next_cursor}");
    }
    Ok(())
}

async fn run_inspect(ctx: &RuntimeContext, raw_job_id: &str) -> Result<(), CliError> {
    let job_id = validate_safe_segment(raw_job_id, "job_id")?;
    let (token, _) = ctx.require_credential()?;
    let payload = ctx.api.get_job_by_id(&token, job_id).await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    let tool = payload.get("tool_id").and_then(Value::as_str).unwrap_or("-");
    let status = payload.get("status").and_then(Value::as_str).unwrap_or("-");
    let stage = payload.get("stage").and_then(Value::as_str).unwrap_or(status);
    let progress = payload
        .get("progress_percent")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    println!("Job: {job_id} | tool={tool} | status={status} ({stage}, {progress}%)");
    if let Some(sid) = payload.get("store_id").and_then(Value::as_str) {
        println!("  store_id: {sid}");
    }
    if let Some(aid) = payload.get("saved_artifact_id").and_then(Value::as_str) {
        println!("  saved_artifact_id: {aid}");
    }
    if let Some(charge) = payload.get("charge_usd").and_then(Value::as_str) {
        println!("  charge: ${charge} USD");
    } else if let Some(micro) = payload.get("charge_microusd").and_then(Value::as_i64) {
        println!("  charge: ${:.6} USD", micro as f64 / 1_000_000.0);
    }
    if let Some(err) = payload.get("error").and_then(Value::as_str) {
        println!("  error: {err}");
    }
    if let Some(err_code) = payload.get("error_code").and_then(Value::as_str) {
        println!("  error_code: {err_code}");
    }
    if let Some(created) = payload.get("created_at").and_then(Value::as_str) {
        println!("  created_at: {created}");
    }
    if let Some(updated) = payload.get("updated_at").and_then(Value::as_str) {
        println!("  updated_at: {updated}");
    }
    Ok(())
}

async fn run_wait(ctx: &RuntimeContext, args: &JobWaitArgs) -> Result<(), CliError> {
    let job_id = validate_safe_segment(&args.job_id, "job_id")?;
    let (token, _) = ctx.require_credential()?;

    let unit_ms = poll_unit_ms();
    let interval_secs = args.poll_interval.max(1);
    let deadline = if unit_ms < 1000 {
        Instant::now() + Duration::from_millis((args.timeout.max(1) * unit_ms).max(10_000))
    } else {
        Instant::now() + Duration::from_secs(args.timeout.max(1))
    };

    let terminal = loop {
        let current = ctx.api.get_job_by_id(&token, job_id).await?;
        let status = current
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        if is_terminal_status(status) {
            break current;
        }
        if Instant::now() >= deadline {
            return Err(CliError::Api {
                code: "job_poll_timeout".into(),
                message: format!(
                    "Timed out waiting for job '{job_id}' (last status='{status}'). Re-check with `speconaut jobs inspect {job_id}`."
                ),
                status: 504,
                request_id: None,
            });
        }
        tokio::time::sleep(Duration::from_millis(interval_secs * unit_ms)).await;
    };

    let final_status = terminal
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_ascii_lowercase();

    if final_status == "failed" {
        if ctx.json {
            println!("{}", serde_json::to_string_pretty(&terminal).unwrap());
        }
        let msg = terminal
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Job execution failed.");
        return Err(CliError::Api {
            code: terminal
                .get("error_code")
                .and_then(Value::as_str)
                .unwrap_or("job_failed")
                .into(),
            message: format!("Job '{job_id}' failed: {msg}"),
            status: 500,
            request_id: None,
        });
    }

    if let Some(out_path) = args.out.as_ref() {
        let tool_id = terminal.get("tool_id").and_then(Value::as_str);
        let result_payload = ctx.api.get_job_result(&token, job_id, tool_id).await?;
        let written = save_job_result_to_path(ctx, &result_payload, out_path).await?;
        if ctx.json {
            let mut enriched = result_payload;
            if let Some(obj) = enriched.as_object_mut() {
                obj.insert("saved_out_path".into(), json!(out_path.display().to_string()));
                obj.insert("saved_out_bytes".into(), json!(written));
            }
            println!("{}", serde_json::to_string_pretty(&enriched).unwrap());
            return Ok(());
        }
        println!(
            "Job {job_id} completed ({final_status}). Saved output ({written} bytes) -> {}",
            out_path.display()
        );
        return Ok(());
    }

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&terminal).unwrap());
    } else {
        println!(
            "Job {job_id} reached terminal status '{final_status}' (artifact={}).",
            terminal
                .get("saved_artifact_id")
                .and_then(Value::as_str)
                .unwrap_or("-")
        );
    }
    Ok(())
}

async fn run_result(ctx: &RuntimeContext, args: &JobResultArgs) -> Result<(), CliError> {
    let job_id = validate_safe_segment(&args.job_id, "job_id")?;
    let tool_id = match args.tool.as_deref() {
        Some(raw) => Some(validate_safe_segment(raw, "tool_id")?),
        None => None,
    };
    let (token, _) = ctx.require_credential()?;
    let payload = ctx.api.get_job_result(&token, job_id, tool_id).await?;

    if let Some(out_path) = args.out.as_ref() {
        let written = save_job_result_to_path(ctx, &payload, out_path).await?;
        if ctx.json {
            let mut out = payload;
            if let Some(obj) = out.as_object_mut() {
                obj.insert("saved_out_path".into(), json!(out_path.display().to_string()));
                obj.insert("saved_out_bytes".into(), json!(written));
            }
            println!("{}", serde_json::to_string_pretty(&out).unwrap());
            return Ok(());
        }
        println!(
            "Saved result for job {job_id} ({written} bytes) -> {}",
            out_path.display()
        );
        return Ok(());
    }

    println!("{}", serde_json::to_string_pretty(&payload).unwrap());
    Ok(())
}

async fn run_cancel(ctx: &RuntimeContext, args: &JobCancelArgs) -> Result<(), CliError> {
    let job_id = validate_safe_segment(&args.job_id, "job_id")?;
    if !args.yes {
        if !io::stdin().is_terminal() {
            return Err(CliError::Usage {
                code: "confirmation_required".into(),
                message: "Pass --yes to confirm job cancellation in non-interactive mode.".into(),
            });
        }
        eprint!("Cancel active job {job_id}? [y/N]: ");
        let _ = io::stderr().flush();
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|e| CliError::Io(format!("Failed reading confirmation: {e}")))?;
        let ans = line.trim().to_ascii_lowercase();
        if ans != "y" && ans != "yes" {
            return Err(CliError::Usage {
                code: "aborted".into(),
                message: "Job cancellation aborted by user.".into(),
            });
        }
    }

    let (token, _) = ctx.require_credential()?;
    let payload = ctx.api.cancel_job(&token, job_id).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    let status = payload
        .get("job")
        .and_then(|j| j.get("status"))
        .and_then(Value::as_str)
        .unwrap_or("cancelled");
    println!("Job {job_id} status updated to '{status}'.");
    Ok(())
}

async fn run_seen(ctx: &RuntimeContext, args: &JobsSeenArgs) -> Result<(), CliError> {
    let mut ids = Vec::new();
    for raw in &args.job_ids {
        ids.push(validate_safe_segment(raw, "job_id")?.to_string());
    }
    let (token, _) = ctx.require_credential()?;
    let payload = ctx.api.mark_jobs_seen(&token, &ids).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    let count = payload
        .get("updated_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    println!("Marked {count} job notification(s) as seen.");
    Ok(())
}

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::cli::UsageArgs;
use crate::commands::RuntimeContext;
use crate::error::CliError;

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

pub async fn run_usage(ctx: &RuntimeContext, args: &UsageArgs) -> Result<(), CliError> {
    if let Some(d) = args.days {
        if !(1..=90).contains(&d) {
            return Err(CliError::Usage {
                code: "invalid_usage_days".into(),
                message: "--days must be between 1 and 90.".into(),
            });
        }
    }
    if let Some(l) = args.limit {
        if !(1..=200).contains(&l) {
            return Err(CliError::Usage {
                code: "invalid_usage_limit".into(),
                message: "--limit must be between 1 and 200.".into(),
            });
        }
    }

    let (token, _source) = ctx.require_credential()?;
    let payload = ctx.api.get_usage(&token, args.days, args.limit).await?;

    let rows = payload
        .get("usage")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    if args.summary {
        let mut by_endpoint: BTreeMap<String, (u64, u64, i64)> = BTreeMap::new();
        let mut by_day: BTreeMap<String, (u64, u64, i64)> = BTreeMap::new();
        let mut total_reqs: u64 = 0;
        let mut total_tokens: u64 = 0;
        let mut total_micro: i64 = 0;

        for row in rows {
            let endpoint = row
                .get("endpoint")
                .and_then(Value::as_str)
                .unwrap_or("-")
                .to_string();
            let day = row
                .get("created_at")
                .and_then(Value::as_str)
                .map(|s| s.chars().take(10).collect::<String>())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "unknown".into());
            let tokens = row.get("tokens").and_then(Value::as_u64).unwrap_or(0);
            let micro = row
                .get("charge_microusd")
                .and_then(Value::as_i64)
                .unwrap_or(0);

            total_reqs += 1;
            total_tokens = total_tokens.saturating_add(tokens);
            total_micro = total_micro.saturating_add(micro);

            let ep = by_endpoint.entry(endpoint).or_insert((0, 0, 0));
            ep.0 += 1;
            ep.1 = ep.1.saturating_add(tokens);
            ep.2 = ep.2.saturating_add(micro);

            let d = by_day.entry(day).or_insert((0, 0, 0));
            d.0 += 1;
            d.1 = d.1.saturating_add(tokens);
            d.2 = d.2.saturating_add(micro);
        }

        if args.csv {
            println!("group_type,group_key,requests,tokens,charge_microusd,charge_usd");
            for (ep, (reqs, toks, micro)) in &by_endpoint {
                println!(
                    "endpoint,{},{reqs},{toks},{micro},{:.6}",
                    csv_escape(ep),
                    (*micro as f64) / 1_000_000.0
                );
            }
            for (day, (reqs, toks, micro)) in &by_day {
                println!(
                    "day,{},{reqs},{toks},{micro},{:.6}",
                    csv_escape(day),
                    (*micro as f64) / 1_000_000.0
                );
            }
            return Ok(());
        }

        if ctx.json {
            let endpoints_json: Vec<Value> = by_endpoint
                .iter()
                .map(|(k, (r, t, m))| {
                    json!({
                        "endpoint": k,
                        "requests": r,
                        "tokens": t,
                        "charge_microusd": m,
                        "charge_usd": format!("{:.6}", (*m as f64) / 1_000_000.0),
                    })
                })
                .collect();
            let days_json: Vec<Value> = by_day
                .iter()
                .map(|(k, (r, t, m))| {
                    json!({
                        "day": k,
                        "requests": r,
                        "tokens": t,
                        "charge_microusd": m,
                        "charge_usd": format!("{:.6}", (*m as f64) / 1_000_000.0),
                    })
                })
                .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "total_requests": total_reqs,
                    "total_tokens": total_tokens,
                    "total_charge_microusd": total_micro,
                    "total_charge_usd": format!("{:.6}", (total_micro as f64) / 1_000_000.0),
                    "by_endpoint": endpoints_json,
                    "by_day": days_json,
                }))
                .unwrap()
            );
            return Ok(());
        }

        println!("Usage Summary by Endpoint:");
        println!("{:<34} {:<10} {:<12} {}", "ENDPOINT", "REQUESTS", "TOKENS", "CHARGE USD");
        for (ep, (reqs, toks, micro)) in &by_endpoint {
            println!(
                "{ep:<34} {reqs:<10} {toks:<12} ${:.6}",
                (*micro as f64) / 1_000_000.0
            );
        }
        println!("\nUsage Summary by UTC Day:");
        println!("{:<14} {:<10} {:<12} {}", "DAY", "REQUESTS", "TOKENS", "CHARGE USD");
        for (day, (reqs, toks, micro)) in &by_day {
            println!(
                "{day:<14} {reqs:<10} {toks:<12} ${:.6}",
                (*micro as f64) / 1_000_000.0
            );
        }
        println!(
            "\nTotal: {total_reqs} requests | {total_tokens} tokens | ${:.6} USD",
            (total_micro as f64) / 1_000_000.0
        );
        return Ok(());
    }

    if args.csv {
        println!("created_at,endpoint,status,tokens,charge_microusd,charge_usd");
        for row in rows {
            let ts = row.get("created_at").and_then(Value::as_str).unwrap_or("");
            let ep = row.get("endpoint").and_then(Value::as_str).unwrap_or("");
            let status = row.get("status").and_then(Value::as_u64).unwrap_or(200);
            let tokens = row.get("tokens").and_then(Value::as_u64).unwrap_or(0);
            let micro = row
                .get("charge_microusd")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            println!(
                "{},{},{status},{tokens},{micro},{:.6}",
                csv_escape(ts),
                csv_escape(ep),
                (micro as f64) / 1_000_000.0
            );
        }
        return Ok(());
    }

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    if rows.is_empty() {
        println!("No usage events recorded in this window.");
        return Ok(());
    }

    let mut total_tokens: u64 = 0;
    let mut total_microusd: i64 = 0;
    println!(
        "{:<24} {:<30} {:<10} {:<12} {}",
        "TIMESTAMP", "ENDPOINT", "STATUS", "TOKENS", "CHARGE USD"
    );
    for row in rows {
        let ts = row.get("created_at").and_then(Value::as_str).unwrap_or("-");
        let endpoint = row.get("endpoint").and_then(Value::as_str).unwrap_or("-");
        let status = row.get("status").and_then(Value::as_u64).unwrap_or(200);
        let tokens = row.get("tokens").and_then(Value::as_u64).unwrap_or(0);
        let microusd = row
            .get("charge_microusd")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        total_tokens = total_tokens.saturating_add(tokens);
        total_microusd = total_microusd.saturating_add(microusd);
        println!(
            "{:<24} {:<30} {:<10} {:<12} ${:.6}",
            ts,
            endpoint,
            status,
            tokens,
            (microusd as f64) / 1_000_000.0
        );
    }

    println!(
        "\nTotal: {} requests | {} tokens | ${:.6} USD",
        rows.len(),
        total_tokens,
        (total_microusd as f64) / 1_000_000.0
    );
    Ok(())
}

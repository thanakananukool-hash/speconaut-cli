use std::cmp::Ordering;
use std::time::Instant;

use serde_json::{json, Map, Value};

use crate::cli::DoctorArgs;
use crate::commands::update::{compare_semver, fetch_latest_release_tag};
use crate::commands::RuntimeContext;
use crate::error::CliError;

const ALL_SCOPES: &[&str] = &[
    "account:read",
    "ask:invoke",
    "tools:invoke",
    "jobs:read",
    "usage:read",
    "stores:read",
    "stores:write",
];

pub async fn run_doctor(ctx: &RuntimeContext, args: &DoctorArgs) -> Result<(), CliError> {
    let mut checks: Vec<Value> = Vec::new();
    let mut all_ok = true;
    let cli_version = env!("CARGO_PKG_VERSION");
    let mut scopes_ready: Option<Map<String, Value>> = None;
    let mut missing_recommended: Vec<String> = Vec::new();

    // 1. API Reachability & 56 Tools Catalog
    let t0 = Instant::now();
    let maybe_cred = ctx.optional_credential()?;
    let maybe_tok = maybe_cred.as_ref().map(|(tok, _)| tok);
    match ctx.api.list_tools(maybe_tok).await {
        Ok(payload) => {
            let count = payload
                .get("tools")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            let elapsed_ms = t0.elapsed().as_millis() as u64;
            checks.push(json!({
                "name": "api_connectivity",
                "status": "ok",
                "api_base": ctx.api.base_url(),
                "latency_ms": elapsed_ms,
                "tools_count": count,
            }));
        }
        Err(err) => {
            all_ok = false;
            checks.push(json!({
                "name": "api_connectivity",
                "status": "fail",
                "api_base": ctx.api.base_url(),
                "error_code": err.code(),
                "message": err.to_string(),
            }));
        }
    }

    // 2. Credential Verification via /v1/auth/whoami (0 charge)
    match maybe_cred {
        Some((token, source)) => {
            checks.push(json!({
                "name": "local_credential",
                "status": "ok",
                "profile": ctx.profile,
                "source": source.as_str(),
            }));

            match ctx.api.whoami(&token).await {
                Ok(who) => {
                    let mut ready_map = Map::new();
                    for scope in ALL_SCOPES {
                        let present = who.scopes.iter().any(|s| s == scope);
                        ready_map.insert((*scope).to_string(), json!(present));
                        if !present {
                            missing_recommended.push((*scope).to_string());
                        }
                    }
                    scopes_ready = Some(ready_map);

                    let has_stores_read = who.scopes.iter().any(|s| s == "stores:read")
                        || who.capabilities.stores_key_access;
                    checks.push(json!({
                        "name": "auth_whoami",
                        "status": "ok",
                        "email": who.user.email,
                        "auth_type": who.auth_type,
                        "kind": who.kind,
                        "scopes": who.scopes,
                        "balance_usd": who.wallet.balance_usd,
                        "available_microusd": who.wallet.available_microusd,
                    }));

                    // 3. Stores & Store Preferences if authorized
                    if has_stores_read {
                        match ctx.api.list_stores(&token, false).await {
                            Ok(stores_payload) => {
                                let stores = stores_payload
                                    .get("stores")
                                    .and_then(Value::as_array)
                                    .map(Vec::as_slice)
                                    .unwrap_or(&[]);
                                let ready_count = stores
                                    .iter()
                                    .filter(|s| {
                                        s.get("status").and_then(Value::as_str) == Some("ready")
                                    })
                                    .count();
                                checks.push(json!({
                                    "name": "stores_access",
                                    "status": "ok",
                                    "store_count": stores.len(),
                                    "ready_count": ready_count,
                                }));
                            }
                            Err(err) => {
                                all_ok = false;
                                checks.push(json!({
                                    "name": "stores_access",
                                    "status": "fail",
                                    "error_code": err.code(),
                                    "message": err.to_string(),
                                }));
                            }
                        }

                        match ctx.api.get_store_preferences(&token).await {
                            Ok(prefs) => {
                                let p = prefs.get("preferences").unwrap_or(&prefs);
                                checks.push(json!({
                                    "name": "store_preferences",
                                    "status": "ok",
                                    "auto_save_default": p.get("auto_save_default").and_then(Value::as_bool),
                                    "active_store_id": p.get("active_store_id").and_then(Value::as_str),
                                    "cross_border_consent": p.get("cross_border_consent").and_then(Value::as_bool),
                                }));
                            }
                            Err(err) => {
                                checks.push(json!({
                                    "name": "store_preferences",
                                    "status": "warn",
                                    "error_code": err.code(),
                                    "message": err.to_string(),
                                }));
                            }
                        }
                    } else {
                        checks.push(json!({
                            "name": "stores_access",
                            "status": "warn",
                            "message": "Credential lacks 'stores:read' scope. Re-run `speconaut login --scopes account:read,ask:invoke,tools:invoke,usage:read,stores:read,stores:write` to manage stores.",
                        }));
                    }
                }
                Err(err) => {
                    all_ok = false;
                    checks.push(json!({
                        "name": "auth_whoami",
                        "status": "fail",
                        "error_code": err.code(),
                        "message": err.to_string(),
                    }));
                }
            }
        }
        None => {
            all_ok = false;
            checks.push(json!({
                "name": "local_credential",
                "status": "warn",
                "profile": ctx.profile,
                "message": "Not signed in. Run `speconaut login` or set SPECONAUT_API_KEY.",
            }));
        }
    }

    let should_check_update = args.check_update
        || std::env::var("SPECONAUT_CHECK_UPDATES").ok().as_deref() == Some("1")
        || std::env::var("SPECONAUT_UPDATE_API_BASE").is_ok();
    let mut latest_version: Option<String> = None;
    let mut update_available: Option<bool> = None;
    if should_check_update {
        match fetch_latest_release_tag().await {
            Ok(tag) => {
                let latest = tag.strip_prefix('v').unwrap_or(&tag).to_string();
                let avail = compare_semver(cli_version, &latest) == Ordering::Less;
                latest_version = Some(latest.clone());
                update_available = Some(avail);
                checks.push(json!({
                    "name": "cli_version",
                    "status": if avail { "warn" } else { "ok" },
                    "current_version": cli_version,
                    "latest_version": latest,
                    "update_available": avail,
                }));
            }
            Err(err) => {
                checks.push(json!({
                    "name": "cli_version",
                    "status": "warn",
                    "current_version": cli_version,
                    "error_code": err.code(),
                    "message": err.to_string(),
                }));
            }
        }
    }

    let mut summary_obj = Map::new();
    summary_obj.insert("ok".into(), json!(all_ok));
    summary_obj.insert("cli_version".into(), json!(cli_version));
    summary_obj.insert("mcp_ready".into(), json!(true));
    summary_obj.insert("api_base".into(), json!(ctx.api.base_url()));
    summary_obj.insert("profile".into(), json!(ctx.profile));
    if let Some(sr) = scopes_ready {
        summary_obj.insert("scopes_ready".into(), Value::Object(sr));
        summary_obj.insert("missing_recommended".into(), json!(missing_recommended));
    } else {
        summary_obj.insert("scopes_ready".into(), Value::Null);
    }
    if let Some(lv) = latest_version {
        summary_obj.insert("latest_version".into(), json!(lv));
    }
    if let Some(ua) = update_available {
        summary_obj.insert("update_available".into(), json!(ua));
    }
    summary_obj.insert("checks".into(), Value::Array(checks));
    let summary = Value::Object(summary_obj);

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&summary).unwrap());
        return Ok(());
    }

    println!("Speconaut CLI v{cli_version} Doctor ({})", ctx.api.base_url());
    for item in summary.get("checks").and_then(Value::as_array).unwrap_or(&vec![]) {
        let name = item.get("name").and_then(Value::as_str).unwrap_or("check");
        let st = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("info")
            .to_ascii_uppercase();
        match name {
            "api_connectivity" => {
                if st == "OK" {
                    println!(
                        "[{st}] API reachable ({} ms) — {} tools available",
                        item.get("latency_ms").and_then(Value::as_u64).unwrap_or(0),
                        item.get("tools_count").and_then(Value::as_u64).unwrap_or(0)
                    );
                } else {
                    println!(
                        "[{st}] API check failed: {}",
                        item.get("message").and_then(Value::as_str).unwrap_or("-")
                    );
                }
            }
            "local_credential" => println!(
                "[{st}] Credential profile '{}' ({})",
                ctx.profile,
                item.get("source")
                    .and_then(Value::as_str)
                    .or_else(|| item.get("message").and_then(Value::as_str))
                    .unwrap_or("-")
            ),
            "auth_whoami" => {
                if st == "OK" {
                    println!(
                        "[{st}] Signed in as {} ({}) | Wallet: ${} USD | Scopes: {}",
                        item.get("email").and_then(Value::as_str).unwrap_or("-"),
                        item.get("kind").and_then(Value::as_str).unwrap_or("-"),
                        item.get("balance_usd").and_then(Value::as_str).unwrap_or("0.00"),
                        item.get("scopes")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                            .unwrap_or_default()
                    );
                } else {
                    println!(
                        "[{st}] Token rejected: {}",
                        item.get("message").and_then(Value::as_str).unwrap_or("-")
                    );
                }
            }
            "stores_access" => {
                if st == "OK" {
                    println!(
                        "[{st}] Stores: {} total ({} ready)",
                        item.get("store_count").and_then(Value::as_u64).unwrap_or(0),
                        item.get("ready_count").and_then(Value::as_u64).unwrap_or(0)
                    );
                } else {
                    println!(
                        "[{st}] Stores: {}",
                        item.get("message").and_then(Value::as_str).unwrap_or("-")
                    );
                }
            }
            "store_preferences" => println!(
                "[{st}] Cross-device Auto-Save: {:?} | Active store: {}",
                item.get("auto_save_default").and_then(Value::as_bool),
                item.get("active_store_id")
                    .and_then(Value::as_str)
                    .unwrap_or("auto (nearest)")
            ),
            "cli_version" => {
                if let Some(lv) = item.get("latest_version").and_then(Value::as_str) {
                    if item.get("update_available").and_then(Value::as_bool) == Some(true) {
                        println!("[{st}] CLI v{cli_version} — update available: v{lv} (run `speconaut update`)");
                    } else {
                        println!("[{st}] CLI v{cli_version} (up to date)");
                    }
                } else {
                    println!(
                        "[{st}] CLI v{cli_version} — update check skipped: {}",
                        item.get("message").and_then(Value::as_str).unwrap_or("-")
                    );
                }
            }
            _ => {}
        }
    }
    Ok(())
}

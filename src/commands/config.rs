use serde_json::{json, Value};

use crate::cli::{ConfigSubcommand, ConfigUnsetArgs, ConfigSetArgs};
use crate::commands::stores::validate_safe_segment;
use crate::commands::RuntimeContext;
use crate::error::CliError;
use crate::storage::{save_config, validate_profile};

pub async fn run_config(ctx: &mut RuntimeContext, action: &ConfigSubcommand) -> Result<(), CliError> {
    match action {
        ConfigSubcommand::Show => run_show(ctx),
        ConfigSubcommand::Set(args) => run_set(ctx, args),
        ConfigSubcommand::Unset(args) => run_unset(ctx, args),
        ConfigSubcommand::Profiles => run_profiles(ctx),
        ConfigSubcommand::UseProfile(arg) => run_use_profile(ctx, &arg.name),
    }
}

fn run_show(ctx: &RuntimeContext) -> Result<(), CliError> {
    let prof = ctx.config.profiles.get(&ctx.profile);
    let payload = json!({
        "ok": true,
        "config_dir": ctx.config_dir.display().to_string(),
        "default_profile": ctx.config.default_profile,
        "active_profile": ctx.profile,
        "api_base": ctx.api.base_url(),
        "profile_api_base": prof.and_then(|p| p.api_base.as_deref()),
        "active_store": prof.and_then(|p| p.active_store.as_deref()),
        "email": prof.and_then(|p| p.email.as_deref()),
        "auth_type": prof.and_then(|p| p.auth_type.as_deref()),
        "scopes": prof.map(|p| p.scopes.clone()).unwrap_or_default(),
    });
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    println!("Config dir:      {}", payload["config_dir"].as_str().unwrap_or("-"));
    println!("Default profile: {}", ctx.config.default_profile);
    println!("Active profile:  {}", ctx.profile);
    println!("API base:        {}", ctx.api.base_url());
    println!(
        "Active store:    {}",
        prof.and_then(|p| p.active_store.as_deref()).unwrap_or("(unset)")
    );
    Ok(())
}

fn run_set(ctx: &mut RuntimeContext, args: &ConfigSetArgs) -> Result<(), CliError> {
    let key = args.key.trim().to_ascii_lowercase();
    let val = args.value.trim();
    if val.is_empty() {
        return Err(CliError::Usage {
            code: "invalid_config_value".into(),
            message: format!("Value for '{key}' cannot be empty."),
        });
    }

    match key.as_str() {
        "active_store" | "active-store" | "store" => {
            let clean = validate_safe_segment(val, "active_store")?;
            let entry = ctx.config.profiles.entry(ctx.profile.clone()).or_default();
            entry.active_store = Some(clean.to_string());
        }
        "api_base" | "api-base" => {
            let clean_url = crate::api::validate_api_base_url(val)?;
            let entry = ctx.config.profiles.entry(ctx.profile.clone()).or_default();
            entry.api_base = Some(clean_url);
        }
        "default_profile" | "default-profile" => {
            let clean = validate_profile(val)?;
            ctx.config.profiles.entry(clean.clone()).or_default();
            ctx.config.default_profile = clean;
        }
        _ => {
            return Err(CliError::Usage {
                code: "unsupported_config_key".into(),
                message: format!(
                    "Unsupported config key '{key}'. Supported keys: active_store, api_base, default_profile."
                ),
            });
        }
    }

    save_config(&ctx.config_dir, &ctx.config)?;
    let out = json!({
        "ok": true,
        "profile": ctx.profile,
        "key": key,
        "value": val,
        "default_profile": ctx.config.default_profile,
    });
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        println!("Saved {key} = '{val}' (profile={}).", ctx.profile);
    }
    Ok(())
}

fn run_unset(ctx: &mut RuntimeContext, args: &ConfigUnsetArgs) -> Result<(), CliError> {
    let key = args.key.trim().to_ascii_lowercase();
    let entry = ctx.config.profiles.entry(ctx.profile.clone()).or_default();
    match key.as_str() {
        "active_store" | "active-store" | "store" => entry.active_store = None,
        "api_base" | "api-base" => entry.api_base = None,
        _ => {
            return Err(CliError::Usage {
                code: "unsupported_config_key".into(),
                message: format!(
                    "Unsupported config key '{key}'. Supported keys: active_store, api_base."
                ),
            });
        }
    }
    save_config(&ctx.config_dir, &ctx.config)?;
    let out = json!({ "ok": true, "profile": ctx.profile, "unset": key });
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        println!("Cleared {key} on profile '{}'.", ctx.profile);
    }
    Ok(())
}

fn run_profiles(ctx: &RuntimeContext) -> Result<(), CliError> {
    let mut names: Vec<String> = ctx.config.profiles.keys().cloned().collect();
    if !names.iter().any(|n| n == "default") {
        names.insert(0, "default".to_string());
    }
    let rows: Vec<Value> = names
        .iter()
        .map(|name| {
            let p = ctx.config.profiles.get(name);
            json!({
                "name": name,
                "is_default": name == &ctx.config.default_profile,
                "is_active": name == &ctx.profile,
                "email": p.and_then(|v| v.email.as_deref()),
                "api_base": p.and_then(|v| v.api_base.as_deref()),
                "active_store": p.and_then(|v| v.active_store.as_deref()),
            })
        })
        .collect();

    if ctx.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "default_profile": ctx.config.default_profile,
                "active_profile": ctx.profile,
                "profiles": rows,
            }))
            .unwrap()
        );
        return Ok(());
    }

    println!(
        "{:<18} {:<10} {:<28} {}",
        "PROFILE", "DEFAULT", "ACTIVE STORE", "EMAIL"
    );
    for row in rows {
        let name = row["name"].as_str().unwrap_or("-");
        let mark = if row["is_default"].as_bool().unwrap_or(false) {
            "yes"
        } else {
            ""
        };
        let store = row["active_store"].as_str().unwrap_or("-");
        let email = row["email"].as_str().unwrap_or("-");
        println!("{name:<18} {mark:<10} {store:<28} {email}");
    }
    Ok(())
}

fn run_use_profile(ctx: &mut RuntimeContext, raw_name: &str) -> Result<(), CliError> {
    let clean = validate_profile(raw_name)?;
    ctx.config.profiles.entry(clean.clone()).or_default();
    ctx.config.default_profile = clean.clone();
    save_config(&ctx.config_dir, &ctx.config)?;
    if ctx.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "default_profile": clean,
            }))
            .unwrap()
        );
    } else {
        println!("Default profile switched to '{clean}'.");
    }
    Ok(())
}

pub async fn run_wallet(ctx: &RuntimeContext) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let who = ctx.api.whoami(&token).await?;
    let entitlements = ctx.api.get_entitlements(&token).await.ok();
    let slots = entitlements.as_ref().and_then(|e| e.get("slots"));
    let unallocated_bytes = entitlements
        .as_ref()
        .and_then(|e| e.get("unallocated_capacity_bytes"))
        .and_then(Value::as_u64);
    let can_pay_5 = entitlements
        .as_ref()
        .and_then(|e| e.get("wallet"))
        .and_then(|w| w.get("can_pay_5usd"))
        .and_then(Value::as_bool)
        .unwrap_or(who.wallet.available_microusd >= 5_000_000 && !who.wallet.billing_hold);

    let payload = json!({
        "ok": true,
        "wallet": {
            "currency": who.wallet.currency,
            "balance_usd": who.wallet.balance_usd,
            "available_microusd": who.wallet.available_microusd,
            "reserved_microusd": who.wallet.reserved_microusd,
            "billing_hold": who.wallet.billing_hold,
            "can_pay_5usd": can_pay_5,
        },
        "slots": slots,
        "unallocated_capacity_bytes": unallocated_bytes,
        "top_up_url": "https://www.speconaut.com/account/#billing",
    });

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    println!(
        "Wallet Balance: ${} {} ({} microusd) | reserved={} microusd | $5 instant-pay={}",
        who.wallet.balance_usd,
        who.wallet.currency,
        who.wallet.available_microusd,
        who.wallet.reserved_microusd,
        if can_pay_5 { "ready" } else { "unavailable" }
    );
    if who.wallet.billing_hold {
        println!("Billing hold: ACTIVE (top up or review at https://www.speconaut.com/account/#billing)");
    }
    if let Some(sl) = slots {
        println!(
            "Store Slots: {}/{} | Unallocated Capacity: {} bytes",
            sl.get("used_slots").and_then(Value::as_u64).unwrap_or(0),
            sl.get("total_slots").and_then(Value::as_u64).unwrap_or(5),
            unallocated_bytes.unwrap_or(0)
        );
    }
    println!("Top up: https://www.speconaut.com/account/#billing");
    Ok(())
}

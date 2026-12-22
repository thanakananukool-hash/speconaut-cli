use std::env;
use std::io::{self, IsTerminal, Read};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::api::{
    DevicePollOutcome, DeviceStartRequest, WhoamiResponse, DEFAULT_CLI_SCOPES,
};
use crate::cli::{LoginArgs, LogoutArgs};
use crate::commands::RuntimeContext;
use crate::error::CliError;
use crate::secret::SecretToken;
use crate::storage::{
    delete_credential, resolve_stored_credential, save_config, save_credential, CredentialSource,
    ProfileConfig,
};

fn poll_unit_ms() -> u64 {
    env::var("SPECONAUT_POLL_UNIT_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|ms| ms.clamp(5, 10_000))
        .unwrap_or(1000)
}

fn no_browser_env() -> bool {
    env::var("SPECONAUT_NO_BROWSER")
        .map(|v| v.trim() == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn default_device_name() -> String {
    hostname::get()
        .ok()
        .and_then(|h| h.into_string().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Speconaut CLI".to_string())
}

fn default_os_arch() -> String {
    format!("{}/{}", env::consts::OS, env::consts::ARCH)
}

pub fn parse_scopes(raw: Option<&str>) -> Result<Vec<String>, CliError> {
    let Some(s) = raw else {
        return Ok(DEFAULT_CLI_SCOPES.iter().map(|v| (*v).to_string()).collect());
    };
    let scopes: Vec<String> = s
        .split(',')
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .map(|part| part.to_string())
        .collect();
    if scopes.is_empty() {
        return Err(CliError::Usage {
            code: "invalid_scopes".into(),
            message: "--scopes must include at least one scope (e.g. account:read,ask:invoke,tools:invoke).".into(),
        });
    }
    Ok(scopes)
}

fn read_token_from_stdin_or_prompt() -> Result<SecretToken, CliError> {
    if io::stdin().is_terminal() {
        let entered = rpassword::prompt_password("Speconaut token (sk_cli_ or sk_live_): ")
            .map_err(|e| CliError::Io(format!("Failed to read masked token prompt: {e}")))?;
        return SecretToken::new(entered);
    }

    let mut buf = String::new();
    io::stdin()
        .read_to_string(&mut buf)
        .map_err(|e| CliError::Io(format!("Failed to read token from stdin: {e}")))?;
    SecretToken::new(buf)
}

fn persist_profile_session(
    ctx: &mut RuntimeContext,
    token: &SecretToken,
    whoami: &WhoamiResponse,
) -> Result<CredentialSource, CliError> {
    let source = save_credential(&ctx.config_dir, &ctx.profile, token, ctx.quiet)?;

    let mut profile_cfg = ctx
        .config
        .profiles
        .get(&ctx.profile)
        .cloned()
        .unwrap_or_default();
    profile_cfg.api_base = Some(ctx.api.base_url().to_string());
    profile_cfg.email = Some(whoami.user.email.clone());
    profile_cfg.user_id = Some(whoami.user.id.clone());
    profile_cfg.user_name = Some(whoami.user.name.clone());
    profile_cfg.key_id = whoami.key_id.clone();
    profile_cfg.key_prefix = whoami
        .key_prefix
        .clone()
        .or_else(|| Some(token.masked_prefix()));
    profile_cfg.auth_type = Some(whoami.auth_type.clone());
    profile_cfg.scopes = whoami.scopes.clone();
    profile_cfg.expires_at = whoami.expires_at.clone();
    profile_cfg.storage_backend = Some(source.as_str().to_string());

    ctx.config.default_profile = ctx.profile.clone();
    ctx.config
        .profiles
        .insert(ctx.profile.clone(), profile_cfg);
    save_config(&ctx.config_dir, &ctx.config)?;

    Ok(source)
}

fn print_login_success(
    ctx: &RuntimeContext,
    source: CredentialSource,
    whoami: &WhoamiResponse,
) -> Result<(), CliError> {
    if ctx.json {
        let out = json!({
            "ok": true,
            "profile": ctx.profile,
            "credential_source": source.as_str(),
            "api_base": ctx.api.base_url(),
            "auth_type": whoami.auth_type,
            "kind": whoami.kind,
            "key_id": whoami.key_id,
            "key_prefix": whoami.key_prefix,
            "scopes": whoami.scopes,
            "expires_at": whoami.expires_at,
            "user": whoami.user,
            "wallet": whoami.wallet,
            "capabilities": whoami.capabilities,
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
        return Ok(());
    }

    println!(
        "Authenticated profile '{}' as {} ({})",
        ctx.profile,
        if whoami.user.email.is_empty() {
            whoami.user.id.as_str()
        } else {
            whoami.user.email.as_str()
        },
        whoami.auth_type
    );
    if let Some(prefix) = &whoami.key_prefix {
        println!("Key prefix : {prefix}");
    }
    println!("Storage    : {}", source.as_str());
    println!("Scopes     : {}", whoami.scopes.join(", "));
    println!("Balance    : ${} {}", whoami.wallet.balance_usd, whoami.wallet.currency.to_uppercase());
    if let Some(exp) = &whoami.expires_at {
        println!("Expires    : {exp}");
    }
    Ok(())
}

pub async fn run_login(ctx: &mut RuntimeContext, args: &LoginArgs) -> Result<(), CliError> {
    if args.with_token {
        let token = read_token_from_stdin_or_prompt()?;
        let whoami = ctx.api.whoami(&token).await?;
        let source = persist_profile_session(ctx, &token, &whoami)?;
        return print_login_success(ctx, source, &whoami);
    }

    let scopes = parse_scopes(args.scopes.as_deref())?;
    let device_name = args
        .device_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(default_device_name);

    let start_req = DeviceStartRequest {
        device_name,
        os_arch: default_os_arch(),
        cli_version: env!("CARGO_PKG_VERSION").to_string(),
        scopes,
    };
    let start = ctx.api.start_device_flow(&start_req).await?;

    let skip_browser = args.no_browser || no_browser_env();
    let mut browser_opened = false;
    if !skip_browser {
        browser_opened = open::that(&start.verification_uri_complete).is_ok();
    }

    if !ctx.quiet {
        eprintln!("Speconaut CLI login initiated");
        eprintln!("Verification code : {}", start.user_code);
        eprintln!("Approval URL      : {}", start.verification_uri_complete);
        if browser_opened {
            eprintln!("Browser opened. Approve the request and complete 2FA if prompted...");
        } else {
            eprintln!(
                "Open the URL above (or visit {} and enter {}) to approve.",
                start.verification_url, start.user_code
            );
        }
    }

    let unit_ms = poll_unit_ms();
    let mut interval_secs = start.interval.max(1);
    let max_wait_secs = args.timeout.unwrap_or(start.expires_in.max(1));
    // Scale deadline alongside SPECONAUT_POLL_UNIT_MS so fast mock tests behave consistently,
    // while giving at least 10s wall time when unit_ms is shrunk.
    let deadline = if unit_ms < 1000 {
        Instant::now() + Duration::from_millis((max_wait_secs * unit_ms).max(10_000))
    } else {
        Instant::now() + Duration::from_secs(max_wait_secs)
    };

    loop {
        if Instant::now() >= deadline {
            return Err(CliError::Auth {
                code: "login_timeout".into(),
                message: "Timed out waiting for browser approval. Run `speconaut login` again."
                    .into(),
                status: None,
            });
        }

        tokio::time::sleep(Duration::from_millis(interval_secs * unit_ms)).await;

        match ctx.api.poll_device_flow(&start.device_code).await? {
            DevicePollOutcome::Approved(approved) => {
                let whoami = ctx.api.whoami(&approved.access_token).await?;
                let source = persist_profile_session(ctx, &approved.access_token, &whoami)?;
                return print_login_success(ctx, source, &whoami);
            }
            DevicePollOutcome::Pending { interval } => {
                if let Some(next_iv) = interval {
                    interval_secs = next_iv.max(1);
                }
            }
            DevicePollOutcome::SlowDown { interval } => {
                interval_secs = interval.unwrap_or(interval_secs + 2).max(interval_secs + 1);
            }
            DevicePollOutcome::Denied(msg) => {
                return Err(CliError::Auth {
                    code: "access_denied".into(),
                    message: msg,
                    status: Some(403),
                });
            }
            DevicePollOutcome::Expired(msg) => {
                return Err(CliError::Auth {
                    code: "expired_token".into(),
                    message: msg,
                    status: Some(410),
                });
            }
        }
    }
}

pub async fn run_logout(ctx: &mut RuntimeContext, args: &LogoutArgs) -> Result<(), CliError> {
    if let Ok(env_key) = env::var("SPECONAUT_API_KEY") {
        if !env_key.trim().is_empty() {
            let msg = "SPECONAUT_API_KEY is active in your environment and was not revoked or modified. Unset SPECONAUT_API_KEY to clear it.";
            if ctx.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "profile": ctx.profile,
                        "source": "env",
                        "revoked": false,
                        "removed_from_storage": false,
                        "message": msg,
                    }))
                    .unwrap()
                );
            } else if !ctx.quiet {
                println!("{msg}");
            }
            return Ok(());
        }
    }

    let stored = resolve_stored_credential(&ctx.config_dir, &ctx.profile)?;
    let mut revoked = false;
    let mut revoke_skipped_reason: Option<&'static str> = None;

    if let Some((token, _source)) = stored {
        if !args.no_revoke && token.is_cli_key() {
            match ctx.api.revoke_cli_token(&token).await {
                Ok(_) => {
                    revoked = true;
                }
                Err(CliError::Auth {
                    status: Some(401), ..
                }) => {
                    // Already revoked or expired server-side; still clean local storage.
                    revoke_skipped_reason = Some("already_revoked");
                }
                Err(err) => return Err(err),
            }
        } else if args.no_revoke {
            revoke_skipped_reason = Some("no_revoke_flag");
        } else {
            revoke_skipped_reason = Some("non_cli_key");
        }
    }

    let removed = delete_credential(&ctx.config_dir, &ctx.profile)?;
    let _ = ProfileConfig::default();

    if ctx.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "profile": ctx.profile,
                "revoked": revoked,
                "revoke_skipped_reason": revoke_skipped_reason,
                "removed_from_storage": removed,
            }))
            .unwrap()
        );
    } else {
        println!(
            "Logged out profile '{}' (revoked_remote={}, removed_local={}).",
            ctx.profile, revoked, removed
        );
    }
    Ok(())
}

pub async fn run_whoami(ctx: &RuntimeContext) -> Result<(), CliError> {
    let (token, source) = ctx.require_credential()?;
    let whoami = ctx.api.whoami(&token).await?;

    if ctx.json {
        let mut out = serde_json::to_value(&whoami).map_err(|e| CliError::Io(e.to_string()))?;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("profile".into(), json!(ctx.profile));
            obj.insert("credential_source".into(), json!(source.as_str()));
            obj.insert("api_base".into(), json!(ctx.api.base_url()));
        }
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
        return Ok(());
    }

    println!("Profile    : {} ({})", ctx.profile, source.as_str());
    println!(
        "User       : {} <{}> [{}]",
        whoami.user.name, whoami.user.email, whoami.user.id
    );
    println!("Auth       : {} ({})", whoami.auth_type, whoami.kind);
    if let Some(prefix) = &whoami.key_prefix {
        println!("Key prefix : {prefix}");
    }
    if let Some(exp) = &whoami.expires_at {
        println!("Expires    : {exp}");
    }
    println!("Scopes     : {}", whoami.scopes.join(", "));
    println!(
        "Wallet     : ${} {} (reserved: {} microUSD)",
        whoami.wallet.balance_usd,
        whoami.wallet.currency.to_uppercase(),
        whoami.wallet.reserved_microusd
    );
    println!(
        "Capabilities: ask={}, tools={}, stores_key_access={}",
        whoami.capabilities.ask,
        whoami.capabilities.tools,
        whoami.capabilities.stores_key_access
    );
    if let Some(count) = whoami.stores_count {
        println!("Stores     : {count}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scopes_with_defaults_and_rejects_empty() {
        assert_eq!(
            parse_scopes(None).unwrap(),
            vec![
                "account:read".to_string(),
                "ask:invoke".to_string(),
                "tools:invoke".to_string()
            ]
        );
        assert_eq!(
            parse_scopes(Some(" account:read , stores:read ")).unwrap(),
            vec!["account:read".to_string(), "stores:read".to_string()]
        );
        assert!(parse_scopes(Some(" , ")).is_err());
    }
}

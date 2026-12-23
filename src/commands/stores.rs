use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::api::ApiClient;
use crate::cli::{
    StoreAskArgs, StoreAuditArgs, StoreBackfillArgs, StoreCatArgs, StoreCreateArgs, StoreDeleteArgs,
    StoreDirArgs, StoreDirCatalogArgs, StoreDirSubcommand, StoreDownloadArgs, StoreEnrichArgs,
    StoreExpandArgs, StoreFilesArgs, StoreHistoryArgs, StoreHistorySubcommand, StoreListArgs,
    StoreMetaArgs, StorePolicyArgs, StorePrefsArgs, StoreRemoveArgs, StoreSearchArgs,
    StoreShareArgs, StoreSharesArgs, StoreSyncArgs, StoreUnshareArgs, StoreUploadArgs,
    StoresSubcommand,
};
use crate::commands::RuntimeContext;
use crate::error::CliError;
use crate::secret::SecretToken;

pub(crate) fn validate_safe_segment<'a>(raw: &'a str, label: &str) -> Result<&'a str, CliError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(CliError::Usage {
            code: format!("invalid_{label}"),
            message: format!("Invalid {label}: '{trimmed}'."),
        });
    }
    Ok(trimmed)
}

pub(crate) fn infer_media_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("txt") | Some("log") => "text/plain",
        Some("md") | Some("markdown") => "text/markdown",
        Some("json") => "application/json",
        Some("csv") => "text/csv",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("mp4") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("zip") => "application/zip",
        Some("xml") => "application/xml",
        Some("html") | Some("htm") => "text/html",
        _ => "application/octet-stream",
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) async fn resolve_store_ref(
    ctx: &RuntimeContext,
    token: &SecretToken,
    raw: Option<&str>,
) -> Result<String, CliError> {
    let explicit = raw
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("@default"));

    if let Some(val) = explicit {
        if val.starts_with("store_") {
            return Ok(validate_safe_segment(val, "store_id")?.to_string());
        }
        let target_lc = val.to_ascii_lowercase();
        let list = ctx.api.list_stores(token, false).await?;
        let matches: Vec<(String, String)> = list
            .get("stores")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| {
                        let id = s.get("id").and_then(Value::as_str)?;
                        let name = s.get("name").and_then(Value::as_str).unwrap_or("");
                        let slug = s.get("slug").and_then(Value::as_str).unwrap_or("");
                        if name.trim().to_ascii_lowercase() == target_lc
                            || slug.trim().to_ascii_lowercase() == target_lc
                        {
                            Some((id.to_string(), name.to_string()))
                        } else {
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        return match matches.len() {
            1 => Ok(matches[0].0.clone()),
            n if n > 1 => Err(CliError::Usage {
                code: "ambiguous_store_name".into(),
                message: format!(
                    "Multiple stores match '{val}'. Pass an explicit store_id (e.g. {}).",
                    matches
                        .iter()
                        .map(|(id, _)| id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }),
            _ => Err(CliError::Api {
                code: "store_not_found".into(),
                message: format!("No store found matching '{val}'."),
                status: 404,
                request_id: None,
            }),
        };
    }

    if let Some(active) = ctx
        .config
        .profiles
        .get(&ctx.profile)
        .and_then(|p| p.active_store.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if active.starts_with("store_") {
            return Ok(validate_safe_segment(active, "active_store")?.to_string());
        }
        return Box::pin(resolve_store_ref(ctx, token, Some(active))).await;
    }

    if let Ok(prefs) = ctx.api.get_store_preferences(token).await {
        if let Some(pref_id) = prefs
            .get("preferences")
            .unwrap_or(&prefs)
            .get("active_store_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Ok(pref_id.to_string());
        }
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
        .ok_or_else(|| CliError::Usage {
            code: "missing_store_id".into(),
            message: "No active Store configured. Pass <store_id> or run `speconaut config set active_store <store_id>`.".into(),
        })
}

pub async fn run_stores(ctx: &RuntimeContext, action: &StoresSubcommand) -> Result<(), CliError> {
    match action {
        StoresSubcommand::List(args) => run_list(ctx, args).await,
        StoresSubcommand::Shared => run_shared(ctx).await,
        StoresSubcommand::Policy(args) => run_policy(ctx, args).await,
        StoresSubcommand::Share(args) => run_share(ctx, args).await,
        StoresSubcommand::Shares(args) => run_shares(ctx, args).await,
        StoresSubcommand::Unshare(args) => run_unshare(ctx, args).await,
        StoresSubcommand::Audit(args) => run_audit(ctx, args).await,
        StoresSubcommand::Create(args) => run_create(ctx, args).await,
        StoresSubcommand::Remove(args) => run_remove(ctx, args).await,
        StoresSubcommand::Inspect(arg) => run_inspect(ctx, arg.store_id.as_deref()).await,
        StoresSubcommand::Files(args) => run_files(ctx, args).await,
        StoresSubcommand::Upload(args) => run_upload(ctx, args).await,
        StoresSubcommand::Meta(args) => run_meta(ctx, args).await,
        StoresSubcommand::Enrich(args) => run_enrich(ctx, args).await,
        StoresSubcommand::Cat(args) => run_cat(ctx, args).await,
        StoresSubcommand::Search(args) => run_search(ctx, args).await,
        StoresSubcommand::Ask(args) => run_ask(ctx, args).await,
        StoresSubcommand::Download(args) => run_download(ctx, args).await,
        StoresSubcommand::Delete(args) => run_delete(ctx, args).await,
        StoresSubcommand::Prefs(args) => run_prefs(ctx, args).await,
        StoresSubcommand::Quota => run_quota(ctx).await,
        StoresSubcommand::Expand(args) => run_expand(ctx, args).await,
        StoresSubcommand::ApplyCapacity(arg) => {
            run_apply_capacity(ctx, arg.store_id.as_deref()).await
        }
        StoresSubcommand::Dir(args) => run_dir(ctx, args).await,
        StoresSubcommand::Backfill(args) => run_backfill(ctx, args).await,
        StoresSubcommand::Reconcile(arg) => run_reconcile(ctx, arg.store_id.as_deref()).await,
        StoresSubcommand::Sync(args) => run_sync(ctx, args).await,
        StoresSubcommand::History(args) => run_history(ctx, args).await,
    }
}

async fn run_list(ctx: &RuntimeContext, args: &StoreListArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let payload = ctx.api.list_stores(&token, args.include_shared).await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    let stores = payload
        .get("stores")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let shared = payload
        .get("shared_stores")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if stores.is_empty() && shared.is_empty() {
        println!("No stores found.");
        return Ok(());
    }

    if !stores.is_empty() {
        println!(
            "{:<32} {:<24} {:<14} {:<12} {}",
            "STORE ID", "NAME", "STATUS", "FILES", "USED BYTES"
        );
        for store in stores {
            let id = store.get("id").and_then(Value::as_str).unwrap_or("-");
            let name = store.get("name").and_then(Value::as_str).unwrap_or("-");
            let status = store.get("status").and_then(Value::as_str).unwrap_or("-");
            let count = store.get("object_count").and_then(Value::as_u64).unwrap_or(0);
            let used = store.get("used_bytes").and_then(Value::as_u64).unwrap_or(0);
            println!("{:<32} {:<24} {:<14} {:<12} {}", id, name, status, count, used);
        }
    }

    if !shared.is_empty() {
        println!("\nShared with you:");
        print_shared_stores_table(shared);
    }
    Ok(())
}

fn print_shared_stores_table(shared: &[Value]) {
    println!(
        "{:<32} {:<22} {:<10} {:<10} {}",
        "STORE ID", "NAME", "ROLE", "DENY RAW", "EXPIRES AT"
    );
    for s in shared {
        let id = s.get("id").and_then(Value::as_str).unwrap_or("-");
        let name = s.get("name").and_then(Value::as_str).unwrap_or("-");
        let role = s.get("access_role").and_then(Value::as_str).unwrap_or("-");
        let deny_raw = s
            .get("deny_download_raw")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let exp = s.get("expires_at").and_then(Value::as_str).unwrap_or("-");
        println!("{:<32} {:<22} {:<10} {:<10} {}", id, name, role, deny_raw, exp);
    }
}

async fn run_shared(ctx: &RuntimeContext) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let payload = ctx.api.list_shared_stores(&token).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    let shared = payload
        .get("shared_stores")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if shared.is_empty() {
        println!("No stores are currently shared with you.");
        return Ok(());
    }
    print_shared_stores_table(shared);
    Ok(())
}

async fn run_policy(ctx: &RuntimeContext, args: &StorePolicyArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = validate_safe_segment(&args.store_id, "store_id")?;
    let mut patch = Map::new();
    if let Some(v) = args.allow_external_shares {
        patch.insert("allow_external_shares".into(), json!(v));
    }
    if let Some(v) = args.default_deny_download_raw {
        patch.insert("default_deny_download_raw".into(), json!(v));
    }
    if let Some(v) = args.max_grant_ttl_hours {
        patch.insert("max_grant_ttl_hours".into(), json!(v));
    }
    if let Some(v) = args.audit_retention_days {
        patch.insert("audit_retention_days".into(), json!(v));
    }

    let payload = if patch.is_empty() {
        ctx.api.get_store_policy(&token, store_id).await?
    } else {
        ctx.api
            .update_store_policy(&token, store_id, &Value::Object(patch))
            .await?
    };

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    let p = payload.get("policy").unwrap_or(&payload);
    println!("Store Policy: {}", store_id);
    println!(
        "  isolation_mode:            {}",
        p.get("isolation_mode").and_then(Value::as_str).unwrap_or("-")
    );
    println!(
        "  allow_external_shares:     {}",
        p.get("allow_external_shares").and_then(Value::as_bool).unwrap_or(true)
    );
    println!(
        "  default_deny_download_raw: {}",
        p.get("default_deny_download_raw").and_then(Value::as_bool).unwrap_or(false)
    );
    println!(
        "  max_grant_ttl_hours:       {}",
        p.get("max_grant_ttl_hours").and_then(Value::as_u64).unwrap_or(720)
    );
    println!(
        "  audit_retention_days:      {}",
        p.get("audit_retention_days").and_then(Value::as_u64).unwrap_or(90)
    );
    if let Some(count) = payload.get("active_shares_count").and_then(Value::as_u64) {
        println!("  active_shares_count:       {}", count);
    }
    Ok(())
}

async fn run_share(ctx: &RuntimeContext, args: &StoreShareArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = validate_safe_segment(&args.store_id, "store_id")?;
    let target = args.to.trim();
    if target.is_empty() {
        return Err(CliError::Usage {
            code: "missing_grantee".into(),
            message: "--to <EMAIL_OR_USER_ID> is required.".into(),
        });
    }
    let mut body = Map::new();
    if target.contains('@') {
        body.insert("grantee_email".into(), json!(target));
    } else {
        body.insert("grantee_id".into(), json!(target));
    }
    body.insert("role".into(), json!(args.role.trim().to_ascii_lowercase()));
    if let Some(ttl) = args.ttl_hours {
        body.insert("ttl_hours".into(), json!(ttl));
    }
    if let Some(deny) = args.deny_download_raw {
        body.insert("deny_download_raw".into(), json!(deny));
    }
    if let Some(mem) = args.allow_memory_bridge {
        body.insert("allow_memory_bridge".into(), json!(mem));
    }
    if let Some(snap) = args.allow_snapshot {
        body.insert("allow_snapshot".into(), json!(snap));
    }
    if let Some(label) = args.label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        body.insert("label".into(), json!(label));
    }

    let payload = ctx
        .api
        .create_store_share(&token, store_id, &Value::Object(body))
        .await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    let g = payload.get("grant").unwrap_or(&payload);
    println!(
        "Granted {} access on {} -> {} (grant: {}, deny_download_raw: {}, expires: {})",
        g.get("role").and_then(Value::as_str).unwrap_or("-"),
        store_id,
        g.get("grantee_email")
            .and_then(Value::as_str)
            .or_else(|| g.get("grantee_id").and_then(Value::as_str))
            .unwrap_or("-"),
        g.get("grant_id").and_then(Value::as_str).unwrap_or("-"),
        g.get("deny_download_raw").and_then(Value::as_bool).unwrap_or(false),
        g.get("expires_at").and_then(Value::as_str).unwrap_or("-"),
    );
    Ok(())
}

async fn run_shares(ctx: &RuntimeContext, args: &StoreSharesArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = validate_safe_segment(&args.store_id, "store_id")?;
    let payload = ctx
        .api
        .list_store_shares(&token, store_id, args.include_revoked)
        .await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    let shares = payload
        .get("shares")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if shares.is_empty() {
        println!("No share grants found for {}.", store_id);
        return Ok(());
    }
    println!(
        "{:<26} {:<10} {:<10} {:<26} {:<9} {}",
        "GRANT ID", "ROLE", "STATUS", "GRANTEE", "DENY RAW", "EXPIRES AT"
    );
    for g in shares {
        let gid = g.get("grant_id").and_then(Value::as_str).unwrap_or("-");
        let role = g.get("role").and_then(Value::as_str).unwrap_or("-");
        let status = g.get("status").and_then(Value::as_str).unwrap_or("-");
        let grantee = g
            .get("grantee_email")
            .and_then(Value::as_str)
            .or_else(|| g.get("grantee_id").and_then(Value::as_str))
            .unwrap_or("-");
        let deny = g
            .get("deny_download_raw")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let exp = g.get("expires_at").and_then(Value::as_str).unwrap_or("-");
        println!("{:<26} {:<10} {:<10} {:<26} {:<9} {}", gid, role, status, grantee, deny, exp);
    }
    Ok(())
}

async fn run_unshare(ctx: &RuntimeContext, args: &StoreUnshareArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = validate_safe_segment(&args.store_id, "store_id")?;
    let grant_id = validate_safe_segment(&args.grant_id, "grant_id")?;
    let payload = ctx.api.revoke_store_share(&token, store_id, grant_id).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    println!("Revoked share grant {} on {}.", grant_id, store_id);
    Ok(())
}

async fn run_audit(ctx: &RuntimeContext, args: &StoreAuditArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = validate_safe_segment(&args.store_id, "store_id")?;
    let payload = ctx
        .api
        .list_store_audit(
            &token,
            store_id,
            args.limit,
            args.outcome.as_deref(),
            args.action.as_deref(),
        )
        .await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    let events = payload
        .get("events")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if events.is_empty() {
        println!("No audit events found for {}.", store_id);
        return Ok(());
    }
    println!(
        "{:<24} {:<8} {:<10} {:<22} {:<20} {}",
        "TIMESTAMP", "OUTCOME", "ROLE", "ACTION", "ACTOR", "REASON"
    );
    for e in events {
        let ts = e.get("created_at").and_then(Value::as_str).unwrap_or("-");
        let outcome = e.get("outcome").and_then(Value::as_str).unwrap_or("-");
        let role = e.get("role").and_then(Value::as_str).unwrap_or("-");
        let action = e.get("action").and_then(Value::as_str).unwrap_or("-");
        let actor = e
            .get("actor_email")
            .and_then(Value::as_str)
            .or_else(|| e.get("actor_id").and_then(Value::as_str))
            .unwrap_or("-");
        let reason = e.get("reason").and_then(Value::as_str).unwrap_or("-");
        println!("{:<24} {:<8} {:<10} {:<22} {:<20} {}", ts, outcome, role, action, actor, reason);
    }
    Ok(())
}

async fn run_inspect(ctx: &RuntimeContext, raw_store_id: Option<&str>) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, raw_store_id).await?;
    let payload = ctx.api.inspect_store(&token, &store_id).await?;
    println!("{}", serde_json::to_string_pretty(&payload).unwrap());
    Ok(())
}

async fn run_files(ctx: &RuntimeContext, args: &StoreFilesArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, args.store_id.as_deref()).await?;
    let payload = ctx
        .api
        .list_store_files(&token, &store_id, args.include_deleted_history)
        .await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    let files = payload
        .get("files")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if files.is_empty() {
        println!("Store '{}' has 0 files.", store_id);
        return Ok(());
    }

    println!(
        "{:<36} {:<28} {:<14} {:<12} {}",
        "ARTIFACT ID", "FILENAME", "PROVIDER", "BYTES", "STATE"
    );
    for file in files {
        let id = file
            .get("artifact_id")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let name = file.get("filename").and_then(Value::as_str).unwrap_or("-");
        let provider = file
            .get("primary_provider")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let bytes = file.get("size_bytes").and_then(Value::as_u64).unwrap_or(0);
        let state = file.get("state").and_then(Value::as_str).unwrap_or("-");
        println!("{:<36} {:<28} {:<14} {:<12} {}", id, name, provider, bytes, state);
    }
    Ok(())
}

async fn upload_file_with_client(
    api: &ApiClient,
    quiet: bool,
    token: &SecretToken,
    store_id: &str,
    file_path: &Path,
    provider: Option<&str>,
    media_type_override: Option<&str>,
) -> Result<Value, CliError> {
    let store_id = validate_safe_segment(store_id, "store_id")?;
    let bytes = fs::read(file_path).map_err(|e| {
        CliError::Io(format!("Unable to read file '{}': {e}", file_path.display()))
    })?;
    let size_bytes = bytes.len() as u64;
    let sha256 = sha256_hex(&bytes);
    let filename = file_path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("upload.bin")
        .to_string();
    let media_type = media_type_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| infer_media_type(file_path))
        .to_string();

    let mut presign_req = Map::new();
    presign_req.insert("filename".into(), json!(filename));
    presign_req.insert("media_type".into(), json!(media_type));
    presign_req.insert("size_bytes".into(), json!(size_bytes));
    presign_req.insert("kind".into(), json!("input"));
    if let Some(prov) = provider.map(str::trim).filter(|s| !s.is_empty()) {
        presign_req.insert("preferred_provider".into(), json!(prov));
    }

    let presigned = api
        .presign_store_upload(token, store_id, &Value::Object(presign_req))
        .await?;

    let upload_url = presigned
        .get("upload")
        .and_then(|u| u.get("url"))
        .and_then(Value::as_str)
        .ok_or_else(|| CliError::Api {
            code: "missing_upload_url".into(),
            message: "Server presign response did not include upload.url.".into(),
            status: 502,
            request_id: None,
        })?;
    let upload_method = presigned
        .get("upload")
        .and_then(|u| u.get("method"))
        .and_then(Value::as_str)
        .unwrap_or("PUT");

    let mut signed_headers = BTreeMap::new();
    if let Some(hdrs) = presigned
        .get("upload")
        .and_then(|u| u.get("headers"))
        .and_then(Value::as_object)
    {
        for (k, v) in hdrs {
            if let Some(s) = v.as_str() {
                signed_headers.insert(k.clone(), s.to_string());
            }
        }
    }

    if !quiet {
        eprintln!(
            "Uploading {} ({} bytes, sha256={}) to cloud storage...",
            filename,
            size_bytes,
            &sha256[..12]
        );
    }

    api.put_presigned_upload(upload_url, upload_method, &signed_headers, &media_type, bytes)
        .await?;

    let mut commit_req = Map::new();
    commit_req.insert("filename".into(), json!(filename));
    commit_req.insert("media_type".into(), json!(media_type));
    commit_req.insert("size_bytes".into(), json!(size_bytes));
    commit_req.insert("sha256".into(), json!(sha256));
    commit_req.insert("kind".into(), json!("input"));
    commit_req.insert("verify_upload".into(), json!(true));
    if let Some(art_id) = presigned.get("artifact_id").and_then(Value::as_str) {
        commit_req.insert("artifact_id".into(), json!(art_id));
    }
    if let Some(res_id) = presigned.get("reservation_id").and_then(Value::as_str) {
        commit_req.insert("reservation_id".into(), json!(res_id));
    }
    if let Some(obj_key) = presigned.get("object_key").and_then(Value::as_str) {
        commit_req.insert("object_key".into(), json!(obj_key));
    }
    if let Some(prov) = presigned
        .get("storage_placement")
        .and_then(|p| p.get("provider"))
        .and_then(Value::as_str)
    {
        commit_req.insert("provider".into(), json!(prov));
    }
    if let Some(bucket) = presigned
        .get("storage_placement")
        .and_then(|p| p.get("bucket"))
        .and_then(Value::as_str)
    {
        commit_req.insert("bucket".into(), json!(bucket));
    }

    api.commit_store_upload(token, store_id, &Value::Object(commit_req))
        .await
}

pub(crate) async fn upload_file_to_store(
    ctx: &RuntimeContext,
    token: &SecretToken,
    store_id: &str,
    file_path: &Path,
    provider: Option<&str>,
    media_type_override: Option<&str>,
) -> Result<Value, CliError> {
    upload_file_with_client(
        &ctx.api,
        ctx.quiet,
        token,
        store_id,
        file_path,
        provider,
        media_type_override,
    )
    .await
}

async fn run_upload(ctx: &RuntimeContext, args: &StoreUploadArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
    let committed = upload_file_to_store(
        ctx,
        &token,
        &store_id,
        &args.file_path,
        args.provider.as_deref(),
        args.media_type.as_deref(),
    )
    .await?;
    let filename = args
        .file_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("upload.bin");

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&committed).unwrap());
        return Ok(());
    }

    let art_id = committed
        .get("artifact")
        .and_then(|a| a.get("artifact_id"))
        .and_then(Value::as_str)
        .unwrap_or("-");
    let provider = committed
        .get("storage_placement")
        .and_then(|p| p.get("provider"))
        .and_then(Value::as_str)
        .unwrap_or("-");
    println!(
        "Uploaded & committed {} -> store={} | artifact_id={} | provider={}",
        filename, store_id, art_id, provider
    );
    Ok(())
}

async fn run_search(ctx: &RuntimeContext, args: &StoreSearchArgs) -> Result<(), CliError> {
    let query = args.query.join(" ");
    let clean_query = query.trim();
    let has_filter = args.location.is_some() || args.tool.is_some() || args.category.is_some();
    if clean_query.is_empty() && !has_filter {
        return Err(CliError::Usage {
            code: "missing_query".into(),
            message: "Search query cannot be empty unless --location, --tool, or --category is supplied.".into(),
        });
    }

    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
    let payload = ctx
        .api
        .search_store(
            &token,
            &store_id,
            clean_query,
            args.limit,
            args.location.as_deref(),
            args.tool.as_deref(),
            args.category.as_deref(),
            args.include_deleted,
        )
        .await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    let hits = payload
        .get("hits")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if hits.is_empty() {
        println!("No matches in store '{}' for '{}'.", store_id, clean_query);
        return Ok(());
    }

    println!(
        "{:<30} {:<28} {:<26} {}",
        "ARTIFACT ID", "TITLE / FILENAME", "LOCATION", "SCORE"
    );
    for hit in hits {
        let id = hit
            .get("artifact_id")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let title = hit
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| hit.get("filename").and_then(Value::as_str))
            .unwrap_or("-");
        let location = hit
            .get("storage_location")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let score = hit.get("score").and_then(Value::as_f64).unwrap_or(0.0);
        println!("{:<30} {:<28} {:<26} {:.1}", id, title, location, score);
    }
    Ok(())
}

fn load_store_context_file(path: &Path) -> Result<Value, CliError> {
    let raw = fs::read_to_string(path).map_err(|e| CliError::Usage {
        code: "context_file_unreadable".into(),
        message: format!("Unable to read context file {}: {e}", path.display()),
    })?;
    if raw.len() > 48_000 {
        return Err(CliError::Usage {
            code: "context_too_large".into(),
            message: format!("Context file ({} bytes) exceeds 48,000-byte limit.", raw.len()),
        });
    }
    serde_json::from_str::<Value>(&raw).map_err(|e| CliError::Usage {
        code: "invalid_context_json".into(),
        message: format!("Context file must contain valid JSON: {e}"),
    })
}

async fn run_ask(ctx: &RuntimeContext, args: &StoreAskArgs) -> Result<(), CliError> {
    let joined = args.question.join(" ");
    let raw_q = if joined.trim() == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| CliError::Io(format!("Failed reading question from stdin: {e}")))?;
        buf
    } else {
        joined
    };
    let clean_q = raw_q.trim();
    if clean_q.is_empty() {
        return Err(CliError::Usage {
            code: "missing_question".into(),
            message: "Question cannot be empty.".into(),
        });
    }

    let context_val = match args.context_file.as_deref() {
        Some(path) => Some(load_store_context_file(path)?),
        None => None,
    };

    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
    let idempotency_key = args
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("cli_{}", Uuid::new_v4()));

    let payload = ctx
        .api
        .ask_store(
            &token,
            &store_id,
            clean_q,
            args.location.as_deref(),
            args.tool.as_deref(),
            context_val.as_ref(),
            args.session.as_deref(),
            &idempotency_key,
            args.retries,
        )
        .await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    let answer = payload.get("answer").and_then(Value::as_str).unwrap_or("");
    println!("{answer}");
    if let Some(citations) = payload.get("citations").and_then(Value::as_array) {
        if !citations.is_empty() {
            println!("\nCitations:");
            for (idx, c) in citations.iter().enumerate() {
                let title = c
                    .get("filename")
                    .and_then(Value::as_str)
                    .or_else(|| c.get("title").and_then(Value::as_str))
                    .unwrap_or("Source");
                let art_id = c.get("artifact_id").and_then(Value::as_str).unwrap_or("");
                let loc = c
                    .get("storage_location")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !loc.is_empty() {
                    println!("  [{}] {} ({}) [{}]", idx + 1, title, art_id, loc);
                } else {
                    println!("  [{}] {} ({})", idx + 1, title, art_id);
                }
            }
        }
    }
    if args.explain {
        let mode = payload.get("answer_mode").and_then(Value::as_str).unwrap_or("-");
        let route = payload.get("directory_route").and_then(Value::as_str).unwrap_or("-");
        let plan_applied = payload
            .get("query_plan")
            .and_then(|p| p.get("applied"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let plan_reason = payload
            .get("query_plan")
            .and_then(|p| p.get("skipped_reason"))
            .and_then(Value::as_str)
            .or_else(|| payload.get("query_plan").and_then(|p| p.get("normalized_query")).and_then(Value::as_str))
            .unwrap_or("-");
        let hits = payload
            .get("v3_directory_hits")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        println!("\nExplain:");
        println!("  mode={mode} | directory_route={route} | query_plan={plan_applied} ({plan_reason}) | hits={}", hits.len());
        for h in hits.iter().take(6) {
            let id = h.get("artifact_id").and_then(Value::as_str).unwrap_or("-");
            let loc = h.get("storage_location").and_then(Value::as_str).unwrap_or("-");
            let score = h.get("score").and_then(Value::as_f64).unwrap_or(0.0);
            println!("    - {id} [{loc}] score={score:.1}");
        }
    }
    if let Some(mem) = payload.get("memory_session").and_then(Value::as_object) {
        let sid = mem.get("session_id").and_then(Value::as_str).unwrap_or("-");
        let tc = mem.get("turn_count").and_then(Value::as_u64).unwrap_or(0);
        let mt = mem.get("max_turns").and_then(Value::as_u64).unwrap_or(0);
        let st = mem.get("status").and_then(Value::as_str).unwrap_or("-");
        println!("\nMemory: {sid} | {tc}/{mt} turns | status={st}");
        if let Some(w) = mem.get("warning").and_then(Value::as_str) {
            eprintln!("Memory warning: {w}");
        }
        if let Some(rec) = mem.get("recommendation").and_then(Value::as_str) {
            eprintln!("Memory next step: {rec}");
        }
    }
    if let Some(usage) = payload.get("usage").and_then(Value::as_object) {
        let charge_usd = usage
            .get("charge_usd")
            .and_then(Value::as_str)
            .unwrap_or("0.000000");
        let total = usage
            .get("total_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        println!("\nUsage: charge=${charge_usd} USD | tokens={total}");
    }
    Ok(())
}

async fn run_backfill(ctx: &RuntimeContext, args: &StoreBackfillArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
    let payload = ctx
        .api
        .backfill_store_meta(&token, &store_id, args.limit.clamp(1, 200), args.dry_run)
        .await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    let scanned = payload.get("scanned").and_then(Value::as_u64).unwrap_or(0);
    let already = payload.get("already_indexed").and_then(Value::as_u64).unwrap_or(0);
    let missing = payload.get("missing_count").and_then(Value::as_u64).unwrap_or(0);
    let backfilled = payload.get("backfilled_count").and_then(Value::as_u64).unwrap_or(0);
    let failed = payload.get("failed_count").and_then(Value::as_u64).unwrap_or(0);
    let gen_id = payload
        .get("directory_generation_id")
        .and_then(Value::as_str)
        .unwrap_or("-");
    println!(
        "Backfill store={} (dry_run={}): scanned={} | already_indexed={} | missing={} | backfilled={} | failed={} | generation={}",
        store_id, args.dry_run, scanned, already, missing, backfilled, failed, gen_id
    );
    Ok(())
}

fn extract_download_url(payload: &Value) -> Result<&str, CliError> {
    payload
        .get("download")
        .and_then(|d| d.get("url"))
        .and_then(Value::as_str)
        .ok_or_else(|| CliError::Api {
            code: "missing_download_url".into(),
            message: "Server response did not include download.url.".into(),
            status: 502,
            request_id: None,
        })
}

async fn run_download(ctx: &RuntimeContext, args: &StoreDownloadArgs) -> Result<(), CliError> {
    let artifact_id = validate_safe_segment(&args.artifact_id, "artifact_id")?;
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;

    let payload = ctx
        .api
        .presign_store_download(&token, &store_id, artifact_id)
        .await?;
    let download_url = extract_download_url(&payload)?;

    let default_name = payload
        .get("artifact")
        .and_then(|a| a.get("filename"))
        .and_then(Value::as_str)
        .and_then(|s| Path::new(s).file_name())
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(artifact_id);

    let dest: PathBuf = args
        .output
        .clone()
        .unwrap_or_else(|| PathBuf::from(default_name));

    let bytes = ctx.api.download_presigned_bytes(download_url).await?;
    fs::write(&dest, &bytes)
        .map_err(|e| CliError::Io(format!("Unable to write '{}': {e}", dest.display())))?;

    if ctx.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "store_id": store_id,
                "artifact_id": artifact_id,
                "output_path": dest.display().to_string(),
                "bytes": bytes.len(),
            }))
            .unwrap()
        );
    } else {
        println!(
            "Downloaded {} ({} bytes) -> {}",
            artifact_id,
            bytes.len(),
            dest.display()
        );
    }
    Ok(())
}

async fn run_delete(ctx: &RuntimeContext, args: &StoreDeleteArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
    let mut ids = Vec::with_capacity(args.artifact_ids.len());
    for raw in &args.artifact_ids {
        ids.push(validate_safe_segment(raw, "artifact_id")?.to_string());
    }

    if !args.yes {
        if !io::stdin().is_terminal() {
            return Err(CliError::Usage {
                code: "confirmation_required".into(),
                message: "Pass --yes to confirm artifact deletion in non-interactive mode."
                    .into(),
            });
        }
        eprint!(
            "Delete {} artifact(s) from store '{}' (free $0.00)? [y/N]: ",
            ids.len(),
            store_id
        );
        let _ = io::stderr().flush();
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|e| CliError::Io(format!("Failed reading confirmation: {e}")))?;
        let ans = line.trim().to_ascii_lowercase();
        if ans != "y" && ans != "yes" {
            return Err(CliError::Usage {
                code: "aborted".into(),
                message: "Deletion cancelled by user.".into(),
            });
        }
    }

    let payload = ctx
        .api
        .delete_store_artifacts(&token, &store_id, &ids)
        .await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    let deleted_count = payload
        .get("deleted_count")
        .and_then(Value::as_u64)
        .unwrap_or(ids.len() as u64);
    let freed_bytes = payload
        .get("freed_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    println!(
        "Deleted {} artifact(s) from {} (freed {} bytes, fee $0.00 USD).",
        deleted_count, store_id, freed_bytes
    );
    Ok(())
}

async fn run_prefs(ctx: &RuntimeContext, args: &StorePrefsArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let mut patch = Map::new();
    if let Some(auto_save) = args.auto_save {
        patch.insert("auto_save_default".into(), json!(auto_save));
    }
    if let Some(store_id) = args.store.as_deref() {
        let clean = validate_safe_segment(store_id, "store_id")?;
        patch.insert("active_store_id".into(), json!(clean));
    }
    if let Some(consent) = args.cross_border_consent {
        patch.insert("cross_border_consent".into(), json!(consent));
    }

    let payload = if patch.is_empty() {
        ctx.api.get_store_preferences(&token).await?
    } else {
        ctx.api
            .patch_store_preferences(&token, &Value::Object(patch))
            .await?
    };

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    let prefs = payload.get("preferences").unwrap_or(&payload);
    println!(
        "Auto-Save: {} | Active Store: {} | Cross-Border Consent: {}",
        prefs
            .get("auto_save_default")
            .and_then(Value::as_bool)
            .map(|b| if b { "enabled" } else { "disabled" })
            .unwrap_or("unknown"),
        prefs
            .get("active_store_id")
            .and_then(Value::as_str)
            .unwrap_or("auto (nearest)"),
        prefs
            .get("cross_border_consent")
            .and_then(Value::as_bool)
            .map(|b| if b { "granted" } else { "unset" })
            .unwrap_or("unset")
    );
    Ok(())
}

async fn run_expand(ctx: &RuntimeContext, args: &StoreExpandArgs) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let raw_sku = args
        .sku
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if args.store_id.is_some() {
                "store-capacity-5gb-once-v1"
            } else {
                "store-slot-5gb-once-v1"
            }
        });
    let sku = match raw_sku {
        "storage_5gb" | "store-capacity-5gb-once-v1" => "store-capacity-5gb-once-v1",
        "store_slot" | "store-slot-5gb-once-v1" => "store-slot-5gb-once-v1",
        _ => {
            return Err(CliError::Usage {
                code: "invalid_sku".into(),
                message: "--sku must be 'storage_5gb' (or 'store-capacity-5gb-once-v1') or 'store_slot' (or 'store-slot-5gb-once-v1').".into(),
            });
        }
    };

    let payment_method = if args.stripe && !args.wallet {
        "stripe"
    } else {
        "wallet"
    };

    if let Some(sid) = args.store_id.as_deref() {
        validate_safe_segment(sid, "store_id")?;
    }

    if payment_method == "wallet" && !args.yes {
        if !io::stdin().is_terminal() {
            return Err(CliError::Usage {
                code: "confirmation_required".into(),
                message: "Pass --yes to confirm instant $5.00 Prepaid Wallet purchase in non-interactive mode."
                    .into(),
            });
        }
        eprint!(
            "Purchase {} ($5.00 USD deducted from Prepaid Wallet)? [y/N]: ",
            sku
        );
        let _ = io::stderr().flush();
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|e| CliError::Io(format!("Failed reading confirmation: {e}")))?;
        let ans = line.trim().to_ascii_lowercase();
        if ans != "y" && ans != "yes" {
            return Err(CliError::Usage {
                code: "aborted".into(),
                message: "Purchase cancelled by user.".into(),
            });
        }
    }

    let idem_key = args
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("cli_buy_{}", Uuid::new_v4()));

    let mut body = Map::new();
    body.insert("sku".into(), json!(sku));
    body.insert("payment_method".into(), json!(payment_method));
    body.insert("idempotency_key".into(), json!(idem_key));
    if let Some(sid) = args.store_id.as_deref() {
        body.insert("target_store_id".into(), json!(sid.trim()));
    }

    let payload = ctx.api.create_purchase(&token, &Value::Object(body)).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    if let Some(checkout_url) = payload.get("url").and_then(Value::as_str) {
        println!("Stripe Checkout ($5.00 USD): {checkout_url}");
    } else {
        println!(
            "Purchase completed via Prepaid Wallet ($5.00 USD) — sku={} | remaining=${} USD",
            sku,
            payload
                .get("wallet_balance_microusd")
                .and_then(Value::as_i64)
                .map(|m| format!("{:.2}", m as f64 / 1_000_000.0))
                .unwrap_or_else(|| "-".into())
        );
    }
    Ok(())
}

async fn run_history(ctx: &RuntimeContext, args: &StoreHistoryArgs) -> Result<(), CliError> {
    match &args.action {
        StoreHistorySubcommand::Purge(purge) => run_history_purge(ctx, purge).await,
    }
}

async fn run_history_purge(
    ctx: &RuntimeContext,
    args: &crate::cli::StoreHistoryPurgeArgs,
) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, args.store_id.as_deref()).await?;
    let mut ids = Vec::new();
    for raw in &args.artifact_ids {
        ids.push(validate_safe_segment(raw, "artifact_id")?.to_string());
    }

    if !args.yes {
        if !io::stdin().is_terminal() {
            return Err(CliError::Usage {
                code: "confirmation_required".into(),
                message: "Pass --yes to confirm irreversible deleted-history purge in non-interactive mode.".into(),
            });
        }
        eprint!(
            "Permanently purge deleted companion history metadata (.meta.json/.meta.md) in {}? [y/N]: ",
            store_id
        );
        let _ = io::stderr().flush();
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|e| CliError::Io(format!("Failed reading confirmation: {e}")))?;
        let ans = line.trim().to_ascii_lowercase();
        if ans != "y" && ans != "yes" {
            return Err(CliError::Usage {
                code: "aborted".into(),
                message: "History purge cancelled by user.".into(),
            });
        }
    }

    let mut body = Map::new();
    body.insert("confirm".into(), json!(true));
    if !ids.is_empty() {
        body.insert("artifact_ids".into(), json!(ids));
    }
    let payload = ctx
        .api
        .purge_store_history(&token, &store_id, &Value::Object(body))
        .await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    println!(
        "Purged {} deleted companion history record(s) from {} (fee $0.00 USD).",
        payload.get("purged_count").and_then(Value::as_u64).unwrap_or(0),
        store_id
    );
    Ok(())
}

async fn run_create(ctx: &RuntimeContext, args: &StoreCreateArgs) -> Result<(), CliError> {
    let name = args.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(CliError::Usage {
            code: "invalid_store_name".into(),
            message: "Use a store name from 1 to 60 characters.".into(),
        });
    }
    let provider = args.provider.trim().to_ascii_lowercase();
    if !matches!(
        provider.as_str(),
        "aws_s3" | "cloudflare_r2" | "azure_blob" | "alibaba_oss" | "gcp_gcs"
    ) {
        return Err(CliError::Usage {
            code: "invalid_storage_provider".into(),
            message: format!(
                "Unsupported --provider '{}'. Use aws_s3, cloudflare_r2, azure_blob, alibaba_oss, or gcp_gcs.",
                args.provider
            ),
        });
    }
    let idem_key = args
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("cli_mk_{}", Uuid::new_v4().simple()));

    let (token, _) = ctx.require_credential()?;
    let created = ctx.api.create_store(&token, name, &idem_key).await?;
    let created_store = created.get("store").cloned().unwrap_or(Value::Null);
    let store_id = created_store
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let final_payload = if !args.no_provision && !store_id.is_empty() {
        let provisioned = ctx
            .api
            .provision_store(&token, &store_id, &provider)
            .await?;
        let final_store = provisioned
            .get("store")
            .cloned()
            .unwrap_or(created_store);
        json!({
            "ok": true,
            "store": final_store,
            "replayed": created.get("replayed").and_then(Value::as_bool).unwrap_or(false),
            "provisioned": true,
            "provider": provider,
        })
    } else {
        json!({
            "ok": true,
            "store": created_store,
            "replayed": created.get("replayed").and_then(Value::as_bool).unwrap_or(false),
            "provisioned": false,
        })
    };

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&final_payload).unwrap());
        return Ok(());
    }

    let st = final_payload.get("store").unwrap_or(&Value::Null);
    println!(
        "Store {} ({}) | status={} | allocated={} bytes{}",
        st.get("id").and_then(Value::as_str).unwrap_or("-"),
        st.get("name").and_then(Value::as_str).unwrap_or(name),
        st.get("status").and_then(Value::as_str).unwrap_or("-"),
        st.get("allocated_capacity_bytes")
            .and_then(Value::as_u64)
            .unwrap_or(5_000_000_000),
        if args.no_provision {
            "".into()
        } else {
            format!(" | provider={provider}")
        }
    );
    Ok(())
}

async fn run_remove(ctx: &RuntimeContext, args: &StoreRemoveArgs) -> Result<(), CliError> {
    let store_id = validate_safe_segment(&args.store_id, "store_id")?;
    if !args.yes {
        if !io::stdin().is_terminal() {
            return Err(CliError::Usage {
                code: "confirmation_required".into(),
                message: "Pass --yes to confirm irreversible store removal in non-interactive mode.".into(),
            });
        }
        eprint!(
            "Permanently delete Store {} {}? [y/N]: ",
            store_id,
            if args.force {
                "(including all active files & companion history)"
            } else {
                ""
            }
        );
        let _ = io::stderr().flush();
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|e| CliError::Io(format!("Failed reading confirmation: {e}")))?;
        let ans = line.trim().to_ascii_lowercase();
        if ans != "y" && ans != "yes" {
            return Err(CliError::Usage {
                code: "aborted".into(),
                message: "Store removal cancelled by user.".into(),
            });
        }
    }

    let (token, _) = ctx.require_credential()?;
    let payload = ctx.api.delete_store(&token, store_id, args.force).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    let refunded = payload
        .get("refunded_unallocated_capacity_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    println!(
        "Removed Store {} (freed_slot=true | refunded_unallocated_bytes={}).",
        store_id, refunded
    );
    Ok(())
}

async fn run_meta(ctx: &RuntimeContext, args: &StoreMetaArgs) -> Result<(), CliError> {
    let artifact_id = validate_safe_segment(&args.artifact_id, "artifact_id")?;
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
    let payload = ctx
        .api
        .get_artifact_meta(&token, &store_id, artifact_id)
        .await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    if args.markdown {
        println!(
            "{}",
            payload
                .get("markdown")
                .and_then(Value::as_str)
                .unwrap_or("")
        );
        return Ok(());
    }

    println!(
        "Artifact {} in {} | provider={} | verified={}",
        artifact_id,
        store_id,
        payload
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or("-"),
        payload
            .get("integrity_verified")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    );
    println!(
        "  meta.json: {} | meta.md: {}",
        payload
            .get("meta_json_key")
            .and_then(Value::as_str)
            .unwrap_or("-"),
        payload
            .get("meta_md_key")
            .and_then(Value::as_str)
            .unwrap_or("-")
    );
    if let Some(md) = payload.get("markdown").and_then(Value::as_str) {
        if !md.trim().is_empty() {
            println!("\n{md}");
        }
    }
    Ok(())
}

async fn run_enrich(ctx: &RuntimeContext, args: &StoreEnrichArgs) -> Result<(), CliError> {
    let artifact_id = validate_safe_segment(&args.artifact_id, "artifact_id")?;

    let mut body = Map::new();
    if let Some(caption) = args.caption.as_deref() {
        body.insert("caption".into(), json!(caption));
    }
    if let Some(text) = args.extracted_text.as_deref() {
        body.insert("extracted_text".into(), json!(text));
    }
    if !args.labels.is_empty() {
        body.insert("labels".into(), json!(args.labels));
    }
    if let Some(lang) = args.language.as_deref() {
        body.insert("language".into(), json!(lang));
    }
    if body.is_empty() {
        return Err(CliError::Usage {
            code: "missing_enrichment_fields".into(),
            message: "Specify at least one of --caption, --text, --label, or --language.".into(),
        });
    }

    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;
    let payload = ctx
        .api
        .enrich_artifact_meta(&token, &store_id, artifact_id, &Value::Object(body))
        .await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    println!(
        "Enriched companion metadata for {} in {} (reindexed=true).",
        artifact_id, store_id
    );
    Ok(())
}

async fn run_cat(ctx: &RuntimeContext, args: &StoreCatArgs) -> Result<(), CliError> {
    let artifact_id = validate_safe_segment(&args.artifact_id, "artifact_id")?;
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, Some(&args.store_id)).await?;

    let payload = ctx
        .api
        .presign_store_download(&token, &store_id, artifact_id)
        .await?;
    let download_url = extract_download_url(&payload)?;
    let bytes = ctx.api.download_presigned_bytes(download_url).await?;

    let slice = match args.max_bytes {
        Some(limit) if limit < bytes.len() => &bytes[..limit],
        _ => &bytes[..],
    };
    let truncated = slice.len() < bytes.len();

    if ctx.json {
        let out = match std::str::from_utf8(slice) {
            Ok(text) => json!({
                "ok": true,
                "store_id": store_id,
                "artifact_id": artifact_id,
                "total_bytes": bytes.len(),
                "output_bytes": slice.len(),
                "truncated": truncated,
                "encoding": "utf-8",
                "content": text,
            }),
            Err(_) => json!({
                "ok": true,
                "store_id": store_id,
                "artifact_id": artifact_id,
                "total_bytes": bytes.len(),
                "output_bytes": slice.len(),
                "truncated": truncated,
                "encoding": "base64",
                "content_base64": BASE64_STANDARD.encode(slice),
            }),
        };
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
        return Ok(());
    }

    let mut stdout = io::stdout().lock();
    stdout
        .write_all(slice)
        .map_err(|e| CliError::Io(format!("Failed writing artifact bytes to stdout: {e}")))?;
    stdout
        .flush()
        .map_err(|e| CliError::Io(format!("Failed flushing stdout: {e}")))?;
    Ok(())
}

async fn run_quota(ctx: &RuntimeContext) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let payload = ctx.api.get_entitlements(&token).await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    let slots = payload
        .get("slots")
        .or_else(|| payload.get("stores"))
        .unwrap_or(&Value::Null);
    let wallet = payload.get("wallet").unwrap_or(&Value::Null);
    let used_slots = slots
        .get("used_slots")
        .or_else(|| slots.get("store_count"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total_slots = slots
        .get("total_slots")
        .or_else(|| slots.get("store_limit"))
        .and_then(Value::as_u64)
        .unwrap_or(5);
    let unallocated = payload
        .get("unallocated_capacity_bytes")
        .or_else(|| slots.get("unallocated_capacity_bytes"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let wallet_micro = wallet
        .get("available_microusd")
        .or_else(|| wallet.get("balance_microusd"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    println!(
        "Store Slots: {}/{} | Unallocated Capacity: {} bytes | Wallet: ${:.2} USD",
        used_slots,
        total_slots,
        unallocated,
        wallet_micro as f64 / 1_000_000.0
    );
    Ok(())
}

async fn run_apply_capacity(ctx: &RuntimeContext, raw_store_id: Option<&str>) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, raw_store_id).await?;
    let payload = ctx
        .api
        .apply_unallocated_capacity(&token, &store_id)
        .await?;

    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }

    println!(
        "Applied unallocated +5 GB capacity block to Store {}.",
        store_id
    );
    Ok(())
}

async fn run_dir(ctx: &RuntimeContext, args: &StoreDirArgs) -> Result<(), CliError> {
    match &args.action {
        StoreDirSubcommand::Status(arg) => run_dir_status(ctx, arg.store_id.as_deref()).await,
        StoreDirSubcommand::Catalog(cat) => run_dir_catalog(ctx, cat).await,
        StoreDirSubcommand::Compact(arg) => run_dir_compact(ctx, arg.store_id.as_deref()).await,
    }
}

async fn run_dir_status(ctx: &RuntimeContext, raw_store_id: Option<&str>) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, raw_store_id).await?;
    let payload = ctx.api.get_directory_status(&token, &store_id).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    let dir = payload.get("directory").unwrap_or(&payload);
    println!(
        "Directory V3 Status for {} | generation={} | entries={} | delta_pending={} | shards={}",
        store_id,
        dir.get("generation_id").and_then(Value::as_str).unwrap_or("-"),
        dir.get("entry_count")
            .or_else(|| dir.get("total_entries"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        dir.get("delta_count")
            .or_else(|| dir.get("pending_deltas"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        dir.get("shard_count").and_then(Value::as_u64).unwrap_or(0)
    );
    Ok(())
}

async fn run_dir_catalog(ctx: &RuntimeContext, args: &StoreDirCatalogArgs) -> Result<(), CliError> {
    if !(1..=100).contains(&args.limit) {
        return Err(CliError::Usage {
            code: "invalid_catalog_limit".into(),
            message: "--limit must be between 1 and 100.".into(),
        });
    }
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, args.store_id.as_deref()).await?;
    let payload = ctx
        .api
        .get_directory_catalog(&token, &store_id, args.cursor.as_deref(), Some(args.limit))
        .await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    let entries = payload
        .get("entries")
        .or_else(|| payload.get("items"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if entries.is_empty() {
        println!("No Directory V3 catalog entries found for {store_id}.");
        return Ok(());
    }
    println!(
        "{:<24} {:<30} {:<16} {}",
        "ARTIFACT ID", "FILENAME", "PROVIDER", "TOOL"
    );
    for entry in entries {
        println!(
            "{:<24} {:<30} {:<16} {}",
            entry.get("artifact_id").and_then(Value::as_str).unwrap_or("-"),
            entry.get("filename").and_then(Value::as_str).unwrap_or("-"),
            entry
                .get("primary_provider")
                .or_else(|| entry.get("provider"))
                .and_then(Value::as_str)
                .unwrap_or("-"),
            entry.get("tool_id").and_then(Value::as_str).unwrap_or("-")
        );
    }
    if let Some(next) = payload.get("next_cursor").and_then(Value::as_str) {
        println!("\nNext cursor: {next}");
    }
    Ok(())
}

async fn run_dir_compact(ctx: &RuntimeContext, raw_store_id: Option<&str>) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, raw_store_id).await?;
    let payload = ctx.api.compact_directory(&token, &store_id).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    println!(
        "Compacted Directory V3 shards for {store_id} (generation={}).",
        payload
            .get("generation_id")
            .or_else(|| payload.get("directory").and_then(|d| d.get("generation_id")))
            .and_then(Value::as_str)
            .unwrap_or("-")
    );
    Ok(())
}

async fn run_reconcile(ctx: &RuntimeContext, raw_store_id: Option<&str>) -> Result<(), CliError> {
    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, raw_store_id).await?;
    let payload = ctx.api.reconcile_store(&token, &store_id).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(());
    }
    let st = payload.get("store").unwrap_or(&Value::Null);
    println!(
        "Reconciled Store {store_id} | used={} bytes | objects={} | reserved={} bytes",
        st.get("used_bytes").and_then(Value::as_u64).unwrap_or(0),
        st.get("object_count").and_then(Value::as_u64).unwrap_or(0),
        st.get("reserved_bytes").and_then(Value::as_u64).unwrap_or(0)
    );
    Ok(())
}

fn collect_sync_files(
    dir: &Path,
    include_hidden: bool,
    max_files: usize,
    out: &mut Vec<PathBuf>,
) -> Result<(), CliError> {
    if out.len() >= max_files {
        return Ok(());
    }
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| CliError::Io(format!("Failed reading '{}': {e}", dir.display())))?
        .filter_map(|e| e.ok())
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if out.len() >= max_files {
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".git" || name == "node_modules" || name == "target" {
            continue;
        }
        if !include_hidden && name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_sync_files(&path, include_hidden, max_files, out)?;
        } else if meta.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

async fn run_sync(ctx: &RuntimeContext, args: &StoreSyncArgs) -> Result<(), CliError> {
    if !args.local_dir.is_dir() {
        return Err(CliError::Usage {
            code: "invalid_sync_dir".into(),
            message: format!("Sync path '{}' is not a directory.", args.local_dir.display()),
        });
    }
    let concurrency = args.concurrency.clamp(1, 8);
    let max_files = args.max_files.max(1);
    let mut files = Vec::new();
    collect_sync_files(&args.local_dir, args.include_hidden, max_files, &mut files)?;

    let (token, _) = ctx.require_credential()?;
    let store_id = resolve_store_ref(ctx, &token, args.store_id.as_deref()).await?;
    let existing = ctx.api.list_store_files(&token, &store_id, false).await?;
    let remote_hashes: HashSet<(String, String)> = existing
        .get("files")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|f| {
                    let name = f.get("filename").and_then(Value::as_str)?;
                    let sha = f.get("sha256").and_then(Value::as_str)?;
                    if sha.is_empty() {
                        None
                    } else {
                        Some((name.to_string(), sha.to_ascii_lowercase()))
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let mut to_upload: Vec<(PathBuf, String, u64, String)> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();

    for path in &files {
        let bytes = fs::read(path)
            .map_err(|e| CliError::Io(format!("Unable to read '{}': {e}", path.display())))?;
        let sha = sha256_hex(&bytes);
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("upload.bin")
            .to_string();
        if remote_hashes.contains(&(fname.clone(), sha.clone())) {
            skipped.push(json!({
                "path": path.display().to_string(),
                "filename": fname,
                "sha256": sha,
                "action": "skip_unchanged"
            }));
        } else {
            to_upload.push((path.clone(), fname, bytes.len() as u64, sha));
        }
    }

    if args.dry_run {
        let plan_items: Vec<Value> = to_upload
            .iter()
            .map(|(p, n, sz, sha)| {
                json!({
                    "path": p.display().to_string(),
                    "filename": n,
                    "size_bytes": sz,
                    "sha256": sha,
                    "action": "upload"
                })
            })
            .collect();
        let report = json!({
            "ok": true,
            "dry_run": true,
            "store_id": store_id,
            "scanned": files.len(),
            "to_upload": plan_items.len(),
            "skipped_unchanged": skipped.len(),
            "uploads": plan_items,
            "skipped": skipped,
        });
        if ctx.json {
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
        } else {
            println!(
                "Dry-run sync -> store={store_id} | scanned={} | upload={} | skip_unchanged={}",
                files.len(),
                to_upload.len(),
                skipped.len()
            );
        }
        return Ok(());
    }

    let sem = Arc::new(Semaphore::new(concurrency));
    let mut set = JoinSet::new();
    let api_base = ctx.api.clone();
    let tok_arc = Arc::new(token);
    let provider_opt = args.provider.clone();
    let quiet = ctx.quiet;

    for (path, fname, size_bytes, sha) in to_upload {
        let sem_c = Arc::clone(&sem);
        let api_c = api_base.clone();
        let tok_c = Arc::clone(&tok_arc);
        let sid_c = store_id.clone();
        let prov_c = provider_opt.clone();
        set.spawn(async move {
            let _permit = sem_c.acquire().await.ok();
            let res = upload_file_with_client(
                &api_c,
                quiet,
                &tok_c,
                &sid_c,
                &path,
                prov_c.as_deref(),
                None,
            )
            .await;
            (path, fname, size_bytes, sha, res)
        });
    }

    let mut uploaded = Vec::new();
    let mut failed = Vec::new();
    let mut uploaded_bytes: u64 = 0;
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((path, fname, size_bytes, sha, Ok(payload))) => {
                uploaded_bytes += size_bytes;
                uploaded.push(json!({
                    "path": path.display().to_string(),
                    "filename": fname,
                    "size_bytes": size_bytes,
                    "sha256": sha,
                    "artifact_id": payload.get("artifact").and_then(|a| a.get("artifact_id")).and_then(Value::as_str),
                }));
            }
            Ok((path, fname, _, _, Err(err))) => {
                failed.push(json!({
                    "path": path.display().to_string(),
                    "filename": fname,
                    "error": err.to_string(),
                    "code": err.code(),
                }));
            }
            Err(join_err) => {
                failed.push(json!({ "error": join_err.to_string() }));
            }
        }
    }

    let report = json!({
        "ok": failed.is_empty(),
        "dry_run": false,
        "store_id": store_id,
        "scanned": files.len(),
        "uploaded_count": uploaded.len(),
        "skipped_unchanged": skipped.len(),
        "failed_count": failed.len(),
        "uploaded_bytes": uploaded_bytes,
        "uploaded": uploaded,
        "failed": failed,
    });
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        println!(
            "Synced {} -> store={store_id} | scanned={} | uploaded={} ({uploaded_bytes} bytes) | skipped={} | failed={}",
            args.local_dir.display(),
            files.len(),
            uploaded.len(),
            skipped.len(),
            failed.len()
        );
    }
    if !failed.is_empty() {
        return Err(CliError::Api {
            code: "sync_partial_failure".into(),
            message: format!("{} file(s) failed to upload during sync.", failed.len()),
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
    fn validates_segments_and_sha256_and_mime() {
        assert_eq!(
            validate_safe_segment("store_0123456789abcdef", "store_id").unwrap(),
            "store_0123456789abcdef"
        );
        assert!(validate_safe_segment("../other", "store_id").is_err());
        assert!(validate_safe_segment("a/b", "artifact_id").is_err());
        assert_eq!(infer_media_type(Path::new("spec.pdf")), "application/pdf");
        assert_eq!(
            infer_media_type(Path::new("photo.png")),
            "image/png"
        );
        assert_eq!(
            sha256_hex(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }
}

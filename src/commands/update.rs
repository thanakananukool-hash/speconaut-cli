use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::api::validate_api_base_url;
use crate::cli::UpdateArgs;
use crate::commands::RuntimeContext;
use crate::error::CliError;

pub const DEFAULT_GITHUB_REPO: &str = "thanakananukool-hash/speconaut-cli";
pub const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";
pub const DEFAULT_GITHUB_DOWNLOAD_BASE: &str = "https://github.com";

fn github_repo() -> String {
    std::env::var("SPECONAUT_UPDATE_REPO")
        .ok()
        .map(|s| s.trim().trim_matches('/').to_string())
        .filter(|s| !s.is_empty() && s.contains('/') && !s.contains(".."))
        .unwrap_or_else(|| DEFAULT_GITHUB_REPO.to_string())
}

fn update_api_base() -> Result<String, CliError> {
    let raw = std::env::var("SPECONAUT_UPDATE_API_BASE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_GITHUB_API_BASE.to_string());
    validate_api_base_url(&raw)
}

fn update_download_base() -> Result<String, CliError> {
    let raw = std::env::var("SPECONAUT_UPDATE_DOWNLOAD_BASE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_GITHUB_DOWNLOAD_BASE.to_string());
    validate_api_base_url(&raw)
}

fn update_http_client(timeout_secs: u64) -> Result<reqwest::Client, CliError> {
    reqwest::Client::builder()
        .user_agent(concat!("speconaut-cli/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::limited(5))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| CliError::Network(format!("Failed to initialize update HTTP client: {e}")))
}

pub fn current_platform_asset() -> Result<(&'static str, &'static str), CliError> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok(("darwin-arm64", "tar.gz")),
        ("macos", "x86_64") => Ok(("darwin-x86_64", "tar.gz")),
        ("linux", "x86_64") => Ok(("linux-x86_64", "tar.gz")),
        ("linux", "aarch64") => Ok(("linux-arm64", "tar.gz")),
        ("windows", "x86_64") => Ok(("windows-x86_64", "zip")),
        (os, arch) => Err(CliError::Usage {
            code: "unsupported_platform".into(),
            message: format!(
                "No prebuilt binary for {os}/{arch}. Install from source: cargo install --git https://github.com/{DEFAULT_GITHUB_REPO}"
            ),
        }),
    }
}

fn normalize_tag(raw: &str) -> Result<String, CliError> {
    let trimmed = raw.trim();
    let ver = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let ok = !ver.is_empty()
        && ver
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    if !ok || !ver.contains('.') {
        return Err(CliError::Usage {
            code: "invalid_version_tag".into(),
            message: format!("Invalid version tag '{raw}'. Expected format like v0.2.0 or 0.2.0."),
        });
    }
    Ok(format!("v{ver}"))
}

fn parse_semver_tuple(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let core = clean.split('-').next().unwrap_or(clean);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn compare_semver(current: &str, latest: &str) -> Ordering {
    match (parse_semver_tuple(current), parse_semver_tuple(latest)) {
        (Some(a), Some(b)) => a.cmp(&b),
        _ => current.trim_start_matches('v').cmp(latest.trim_start_matches('v')),
    }
}

pub async fn fetch_latest_release_tag() -> Result<String, CliError> {
    let api_base = update_api_base()?;
    let repo = github_repo();
    let url = format!("{api_base}/repos/{repo}/releases/latest");
    let client = update_http_client(5)?;
    let resp = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| CliError::Network(format!("Failed to check latest release at {url}: {e}")))?;
    if !resp.status().is_success() {
        return Err(CliError::Api {
            code: "update_check_failed".into(),
            message: format!("Release check returned HTTP {} from {url}.", resp.status().as_u16()),
            status: resp.status().as_u16(),
            request_id: None,
        });
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| CliError::Network(format!("Failed to parse release metadata: {e}")))?;
    let tag = body
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| CliError::Usage {
            code: "missing_tag_name".into(),
            message: "Release metadata missing 'tag_name'.".into(),
        })?;
    normalize_tag(tag)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn parse_expected_sha256(sums_text: &str, archive_name: &str) -> Result<String, CliError> {
    for line in sums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut iter = trimmed.split_whitespace();
        let Some(hash) = iter.next() else {
            continue;
        };
        let Some(file_field) = iter.next() else {
            continue;
        };
        let clean_file = file_field.trim_start_matches('*');
        if clean_file == archive_name {
            let lower = hash.to_ascii_lowercase();
            if lower.len() == 64 && lower.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Ok(lower);
            }
            return Err(CliError::Usage {
                code: "checksum_mismatch".into(),
                message: format!("Malformed SHA-256 entry for {archive_name} in SHA256SUMS.txt."),
            });
        }
    }
    Err(CliError::Usage {
        code: "checksum_mismatch".into(),
        message: format!("Missing SHA-256 entry for {archive_name} in SHA256SUMS.txt (fail-closed)."),
    })
}

fn verify_archive_checksum(bytes: &[u8], expected_hex: &str, archive_name: &str) -> Result<(), CliError> {
    let actual_hex = sha256_hex(bytes);
    if actual_hex != expected_hex.to_ascii_lowercase() {
        return Err(CliError::Usage {
            code: "checksum_mismatch".into(),
            message: format!(
                "SHA-256 mismatch for {archive_name}! Expected {expected_hex}, got {actual_hex}."
            ),
        });
    }
    Ok(())
}

fn has_unsafe_archive_entry(entry: &str) -> bool {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.contains("..")
        || (trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':')
}

fn extract_binary(archive_path: &Path, ext: &str, dest_dir: &Path) -> Result<PathBuf, CliError> {
    let bin_name = if cfg!(windows) {
        "speconaut.exe"
    } else {
        "speconaut"
    };

    if ext == "tar.gz" {
        let list_out = Command::new("tar")
            .args(["-tzf"])
            .arg(archive_path)
            .output()
            .map_err(|e| CliError::Io(format!("Failed to inspect archive with tar: {e}")))?;
        if !list_out.status.success() {
            return Err(CliError::Usage {
                code: "invalid_archive".into(),
                message: "Archive failed tar integrity listing.".into(),
            });
        }
        let listing = String::from_utf8_lossy(&list_out.stdout);
        let mut found_bin = false;
        for line in listing.lines() {
            if has_unsafe_archive_entry(line) {
                return Err(CliError::Usage {
                    code: "unsafe_archive_path".into(),
                    message: format!("Refusing to extract archive with unsafe path entry: {line}"),
                });
            }
            let clean = line.trim().strip_prefix("./").unwrap_or(line.trim());
            if clean == bin_name {
                found_bin = true;
            }
        }
        if !found_bin {
            return Err(CliError::Usage {
                code: "invalid_archive".into(),
                message: format!("Archive does not contain '{bin_name}' at root."),
            });
        }

        let ext_out = Command::new("tar")
            .args(["-xzf"])
            .arg(archive_path)
            .arg("-C")
            .arg(dest_dir)
            .arg(bin_name)
            .output()
            .map_err(|e| CliError::Io(format!("Failed to extract archive with tar: {e}")))?;
        if !ext_out.status.success() {
            return Err(CliError::Io(format!(
                "tar extraction failed: {}",
                String::from_utf8_lossy(&ext_out.stderr).trim()
            )));
        }
    } else {
        let list_out = Command::new("tar")
            .args(["-tf"])
            .arg(archive_path)
            .output()
            .map_err(|e| CliError::Io(format!("Failed to inspect zip archive: {e}")))?;
        if !list_out.status.success() {
            return Err(CliError::Usage {
                code: "invalid_archive".into(),
                message: "Zip archive failed integrity listing.".into(),
            });
        }
        let listing = String::from_utf8_lossy(&list_out.stdout);
        let mut found_bin = false;
        for line in listing.lines() {
            if has_unsafe_archive_entry(line) {
                return Err(CliError::Usage {
                    code: "unsafe_archive_path".into(),
                    message: format!("Refusing to extract zip with unsafe path entry: {line}"),
                });
            }
            let clean = line.trim().strip_prefix("./").unwrap_or(line.trim());
            if clean == bin_name {
                found_bin = true;
            }
        }
        if !found_bin {
            return Err(CliError::Usage {
                code: "invalid_archive".into(),
                message: format!("Zip archive does not contain '{bin_name}' at root."),
            });
        }
        let ext_out = Command::new("tar")
            .args(["-xf"])
            .arg(archive_path)
            .arg("-C")
            .arg(dest_dir)
            .arg(bin_name)
            .output()
            .map_err(|e| CliError::Io(format!("Failed to extract zip archive: {e}")))?;
        if !ext_out.status.success() {
            return Err(CliError::Io(format!(
                "zip extraction failed: {}",
                String::from_utf8_lossy(&ext_out.stderr).trim()
            )));
        }
    }

    let extracted = dest_dir.join(bin_name);
    if !extracted.exists() {
        return Err(CliError::Io(format!(
            "Extracted binary not found at {}",
            extracted.display()
        )));
    }
    Ok(extracted)
}

fn replace_binary_atomically(new_bin: &Path, target_bin: &Path) -> Result<(), CliError> {
    let parent = target_bin.parent().ok_or_else(|| {
        CliError::Io(format!(
            "Cannot determine parent directory of {}",
            target_bin.display()
        ))
    })?;
    let tmp_name = format!(
        ".speconaut-update-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    let staged = parent.join(tmp_name);

    let copy_res = fs::copy(new_bin, &staged);
    if let Err(err) = copy_res {
        return Err(CliError::Io(format!(
            "Cannot write updated binary to {} ({err}). If installed via Homebrew, run `brew upgrade speconaut`, or reinstall via `curl -fsSL https://www.speconaut.com/install.sh | sh`.",
            parent.display()
        )));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o755);
        if let Err(err) = fs::set_permissions(&staged, perms) {
            let _ = fs::remove_file(&staged);
            return Err(CliError::Io(format!(
                "Failed setting executable permissions on staged binary: {err}"
            )));
        }
        if let Err(err) = fs::rename(&staged, target_bin) {
            let _ = fs::remove_file(&staged);
            return Err(CliError::Io(format!(
                "Failed replacing {} ({err}). If installed via Homebrew, run `brew upgrade speconaut`.",
                target_bin.display()
            )));
        }
    }

    #[cfg(windows)]
    {
        let backup = target_bin.with_extension("exe.old");
        let _ = fs::remove_file(&backup);
        fs::rename(target_bin, &backup).map_err(|err| {
            let _ = fs::remove_file(&staged);
            CliError::Io(format!(
                "Failed moving running executable aside ({err}). Try `irm https://www.speconaut.com/install.ps1 | iex`."
            ))
        })?;
        if let Err(err) = fs::rename(&staged, target_bin) {
            let _ = fs::rename(&backup, target_bin);
            let _ = fs::remove_file(&staged);
            return Err(CliError::Io(format!(
                "Failed activating updated binary ({err})."
            )));
        }
        let _ = fs::remove_file(&backup);
    }

    Ok(())
}

pub async fn run_update(ctx: &RuntimeContext, args: &UpdateArgs) -> Result<(), CliError> {
    let current_ver = env!("CARGO_PKG_VERSION");
    let (asset, ext) = current_platform_asset()?;
    let repo = github_repo();
    let download_base = update_download_base()?;

    let target_tag = match args.version.as_deref() {
        Some(v) => normalize_tag(v)?,
        None => fetch_latest_release_tag().await?,
    };
    let target_ver = target_tag.strip_prefix('v').unwrap_or(&target_tag);
    let update_available = compare_semver(current_ver, target_ver) == Ordering::Less;
    let release_url = format!("{download_base}/{repo}/releases/tag/{target_tag}");
    let archive_name = format!("speconaut-{target_ver}-{asset}.{ext}");

    if args.check {
        let payload = json!({
            "ok": true,
            "current_version": current_ver,
            "latest_version": target_ver,
            "tag": target_tag,
            "update_available": update_available,
            "asset": archive_name,
            "release_url": release_url,
        });
        if ctx.json {
            println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        } else if update_available {
            println!(
                "Update available: {current_ver} -> {target_ver} ({archive_name}). Run `speconaut update` to install."
            );
        } else {
            println!("speconaut {current_ver} is up to date (latest: {target_ver}).");
        }
        return Ok(());
    }

    if !update_available && !args.force {
        let payload = json!({
            "ok": true,
            "updated": false,
            "current_version": current_ver,
            "target_version": target_ver,
            "tag": target_tag,
            "message": "Already up to date.",
        });
        if ctx.json {
            println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        } else {
            println!("speconaut {current_ver} is already up to date (latest: {target_ver}).");
        }
        return Ok(());
    }

    let archive_url = format!("{download_base}/{repo}/releases/download/{target_tag}/{archive_name}");
    let sums_url = format!("{download_base}/{repo}/releases/download/{target_tag}/SHA256SUMS.txt");

    let client = update_http_client(60)?;
    if !ctx.quiet && !ctx.json {
        eprintln!("Downloading {archive_url}...");
    }
    let archive_resp = client
        .get(&archive_url)
        .send()
        .await
        .map_err(|e| CliError::Network(format!("Failed downloading {archive_url}: {e}")))?;
    if !archive_resp.status().is_success() {
        return Err(CliError::Api {
            code: "update_download_failed".into(),
            message: format!(
                "Failed downloading {archive_name} (HTTP {}).",
                archive_resp.status().as_u16()
            ),
            status: archive_resp.status().as_u16(),
            request_id: None,
        });
    }
    let archive_bytes = archive_resp
        .bytes()
        .await
        .map_err(|e| CliError::Network(format!("Failed reading {archive_name} bytes: {e}")))?;

    let sums_resp = client
        .get(&sums_url)
        .send()
        .await
        .map_err(|e| CliError::Network(format!("Failed fetching SHA256SUMS.txt: {e}")))?;
    if !sums_resp.status().is_success() {
        return Err(CliError::Usage {
            code: "checksum_mismatch".into(),
            message: format!(
                "Unable to fetch SHA256SUMS.txt (HTTP {}) — refusing unverified update (fail-closed).",
                sums_resp.status().as_u16()
            ),
        });
    }
    let sums_text = sums_resp
        .text()
        .await
        .map_err(|e| CliError::Network(format!("Failed reading SHA256SUMS.txt: {e}")))?;

    let expected_sha = parse_expected_sha256(&sums_text, &archive_name)?;
    verify_archive_checksum(&archive_bytes, &expected_sha, &archive_name)?;

    let tmp_dir = std::env::temp_dir().join(format!("speconaut-update-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp_dir)
        .map_err(|e| CliError::Io(format!("Failed creating temp update directory: {e}")))?;
    let archive_path = tmp_dir.join(&archive_name);
    let write_res = fs::write(&archive_path, &archive_bytes)
        .map_err(|e| CliError::Io(format!("Failed writing temp archive: {e}")));
    if let Err(e) = write_res {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(e);
    }

    let extracted_res = extract_binary(&archive_path, ext, &tmp_dir);
    let extracted_bin = match extracted_res {
        Ok(p) => p,
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp_dir);
            return Err(e);
        }
    };

    let current_exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp_dir);
            return Err(CliError::Io(format!("Unable to locate current binary: {e}")));
        }
    };
    let replace_res = replace_binary_atomically(&extracted_bin, &current_exe);
    let _ = fs::remove_dir_all(&tmp_dir);
    replace_res?;

    let payload = json!({
        "ok": true,
        "updated": true,
        "previous_version": current_ver,
        "version": target_ver,
        "tag": target_tag,
        "sha256": expected_sha,
        "installed_path": current_exe.display().to_string(),
        "release_url": release_url,
    });
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
    } else {
        println!("Updated speconaut {current_ver} -> {target_ver} ({})", current_exe.display());
    }
    Ok(())
}

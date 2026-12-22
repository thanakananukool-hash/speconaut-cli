use std::collections::BTreeMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::CliError;
use crate::secret::SecretToken;

pub const KEYRING_SERVICE: &str = "com.speconaut.cli";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialSource {
    EnvVar,
    Keychain,
    File,
}

impl CredentialSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            CredentialSource::EnvVar => "env",
            CredentialSource::Keychain => "keychain",
            CredentialSource::File => "file",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProfileConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_type: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_store: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage_backend: Option<String>,
}

impl ProfileConfig {
    pub fn clear_credential_metadata(&mut self) {
        self.email = None;
        self.user_id = None;
        self.user_name = None;
        self.key_id = None;
        self.key_prefix = None;
        self.auth_type = None;
        self.scopes.clear();
        self.expires_at = None;
        self.storage_backend = None;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppConfig {
    #[serde(default = "default_profile_name")]
    pub default_profile: String,
    #[serde(default)]
    pub profiles: BTreeMap<String, ProfileConfig>,
}

fn default_profile_name() -> String {
    "default".to_string()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            default_profile: default_profile_name(),
            profiles: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CredentialsFile {
    #[serde(default)]
    profiles: BTreeMap<String, String>,
}

/// Validates a profile identifier (non-empty, <= 64 chars, ASCII `[a-zA-Z0-9._-]`).
pub fn validate_profile(name: &str) -> Result<String, CliError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(CliError::Usage {
            code: "invalid_profile".into(),
            message: "Profile name must be 1-64 ASCII characters [a-zA-Z0-9._-].".into(),
        });
    }
    Ok(trimmed.to_string())
}

/// Resolves the Speconaut CLI configuration directory.
pub fn resolve_config_dir() -> Result<PathBuf, CliError> {
    if let Ok(explicit) = env::var("SPECONAUT_CONFIG_DIR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }

    #[cfg(unix)]
    {
        if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return Ok(PathBuf::from(trimmed).join("speconaut"));
            }
        }
        if let Ok(home) = env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return Ok(PathBuf::from(trimmed).join(".config").join("speconaut"));
            }
        }
    }

    dirs::config_dir()
        .map(|d| d.join("speconaut"))
        .ok_or_else(|| CliError::Io("Unable to determine user config directory.".into()))
}

fn ensure_private_dir(dir: &Path) -> Result<(), CliError> {
    if !dir.exists() {
        fs::create_dir_all(dir)
            .map_err(|e| CliError::Io(format!("Failed to create {}: {e}", dir.display())))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| CliError::Io(format!("Failed to secure {}: {e}", dir.display())))?;
    }
    Ok(())
}

fn atomic_write_file(path: &Path, contents: &[u8], mode: u32) -> Result<(), CliError> {
    let parent = path
        .parent()
        .ok_or_else(|| CliError::Io(format!("Invalid file path: {}", path.display())))?;
    ensure_private_dir(parent)?;

    let tmp_path = parent.join(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("speconaut"),
        Uuid::new_v4()
    ));

    #[cfg(unix)]
    let write_res = (|| -> std::io::Result<()> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(mode)
            .open(&tmp_path)?;
        f.write_all(contents)?;
        f.sync_all()?;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(mode))?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    #[cfg(not(unix))]
    let write_res = (|| -> std::io::Result<()> {
        let _ = mode;
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)?;
        f.write_all(contents)?;
        f.sync_all()?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(CliError::Io(format!(
            "Failed to write {}: {err}",
            path.display()
        )));
    }
    Ok(())
}

fn config_path(config_dir: &Path) -> PathBuf {
    config_dir.join("config.toml")
}

fn credentials_path(config_dir: &Path) -> PathBuf {
    config_dir.join("credentials.json")
}

fn keychain_disabled() -> bool {
    env::var("SPECONAUT_DISABLE_KEYCHAIN")
        .map(|v| v.trim() == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

pub fn load_config(config_dir: &Path) -> Result<AppConfig, CliError> {
    let path = config_path(config_dir);
    if !path.exists() {
        return Ok(AppConfig::default());
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| CliError::Io(format!("Failed to read {}: {e}", path.display())))?;
    toml::from_str(&raw)
        .map_err(|e| CliError::Io(format!("Invalid config TOML in {}: {e}", path.display())))
}

pub fn save_config(config_dir: &Path, cfg: &AppConfig) -> Result<(), CliError> {
    let serialized = toml::to_string_pretty(cfg)
        .map_err(|e| CliError::Io(format!("Failed to serialize config TOML: {e}")))?;
    atomic_write_file(&config_path(config_dir), serialized.as_bytes(), 0o600)
}

fn read_credentials_file(config_dir: &Path) -> Result<CredentialsFile, CliError> {
    let path = credentials_path(config_dir);
    if !path.exists() {
        return Ok(CredentialsFile::default());
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| CliError::Io(format!("Failed to read {}: {e}", path.display())))?;
    if raw.trim().is_empty() {
        return Ok(CredentialsFile::default());
    }
    serde_json::from_str(&raw)
        .map_err(|e| CliError::Io(format!("Invalid JSON in {}: {e}", path.display())))
}

fn write_credentials_file(config_dir: &Path, data: &CredentialsFile) -> Result<(), CliError> {
    let path = credentials_path(config_dir);
    if data.profiles.is_empty() {
        if path.exists() {
            fs::remove_file(&path)
                .map_err(|e| CliError::Io(format!("Failed to remove {}: {e}", path.display())))?;
        }
        return Ok(());
    }
    let serialized = serde_json::to_vec_pretty(data)
        .map_err(|e| CliError::Io(format!("Failed to serialize credentials JSON: {e}")))?;
    atomic_write_file(&path, &serialized, 0o600)
}

fn read_keychain(profile: &str) -> Result<Option<String>, String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, profile).map_err(|e| e.to_string())?;
    match entry.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

fn write_keychain(profile: &str, secret: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, profile).map_err(|e| e.to_string())?;
    entry.set_password(secret).map_err(|e| e.to_string())
}

fn delete_keychain(profile: &str) {
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, profile) {
        let _ = entry.delete_credential();
    }
}

/// Resolves credentials following: 1) `SPECONAUT_API_KEY` env var -> 2) OS Keychain -> 3) `credentials.json`.
pub fn resolve_credential(
    config_dir: &Path,
    profile: &str,
) -> Result<Option<(SecretToken, CredentialSource)>, CliError> {
    if let Ok(env_val) = env::var("SPECONAUT_API_KEY") {
        if !env_val.trim().is_empty() {
            let token = SecretToken::new(env_val)?;
            return Ok(Some((token, CredentialSource::EnvVar)));
        }
    }

    if !keychain_disabled() {
        if let Ok(Some(secret)) = read_keychain(profile) {
            if !secret.trim().is_empty() {
                return Ok(Some((SecretToken::new(secret)?, CredentialSource::Keychain)));
            }
        }
    }

    let file_creds = read_credentials_file(config_dir)?;
    if let Some(secret) = file_creds.profiles.get(profile) {
        if !secret.trim().is_empty() {
            return Ok(Some((SecretToken::new(secret)?, CredentialSource::File)));
        }
    }

    Ok(None)
}

/// Checks only persisted storage (OS Keychain / `credentials.json`), ignoring `SPECONAUT_API_KEY`.
pub fn resolve_stored_credential(
    config_dir: &Path,
    profile: &str,
) -> Result<Option<(SecretToken, CredentialSource)>, CliError> {
    if !keychain_disabled() {
        if let Ok(Some(secret)) = read_keychain(profile) {
            if !secret.trim().is_empty() {
                return Ok(Some((SecretToken::new(secret)?, CredentialSource::Keychain)));
            }
        }
    }

    let file_creds = read_credentials_file(config_dir)?;
    if let Some(secret) = file_creds.profiles.get(profile) {
        if !secret.trim().is_empty() {
            return Ok(Some((SecretToken::new(secret)?, CredentialSource::File)));
        }
    }

    Ok(None)
}

/// Saves credential to OS Keychain first, falling back to `credentials.json` (`0600`) when Keychain is unavailable.
pub fn save_credential(
    config_dir: &Path,
    profile: &str,
    token: &SecretToken,
    quiet: bool,
) -> Result<CredentialSource, CliError> {
    let disabled = keychain_disabled();
    if !disabled {
        match write_keychain(profile, token.expose()) {
            Ok(()) => {
                // Remove any stale fallback file entry so Keychain stays authoritative.
                let mut file_creds = read_credentials_file(config_dir).unwrap_or_default();
                if file_creds.profiles.remove(profile).is_some() {
                    let _ = write_credentials_file(config_dir, &file_creds);
                }
                return Ok(CredentialSource::Keychain);
            }
            Err(err) => {
                if !quiet {
                    eprintln!(
                        "Warning: OS Keychain unavailable ({err}). Saving token to {} with 0600 permissions. For headless CI/servers, prefer setting SPECONAUT_API_KEY in the environment.",
                        credentials_path(config_dir).display()
                    );
                }
            }
        }
    }

    let mut file_creds = read_credentials_file(config_dir)?;
    file_creds
        .profiles
        .insert(profile.to_string(), token.expose().to_string());
    write_credentials_file(config_dir, &file_creds)?;
    Ok(CredentialSource::File)
}

/// Removes persisted credentials for `profile` from OS Keychain and `credentials.json` and clears auth metadata.
pub fn delete_credential(config_dir: &Path, profile: &str) -> Result<bool, CliError> {
    let mut removed = false;
    if !keychain_disabled() {
        if let Ok(Some(_)) = read_keychain(profile) {
            removed = true;
        }
        delete_keychain(profile);
    }

    let mut file_creds = read_credentials_file(config_dir)?;
    if file_creds.profiles.remove(profile).is_some() {
        removed = true;
        write_credentials_file(config_dir, &file_creds)?;
    }

    let mut cfg = load_config(config_dir)?;
    if let Some(entry) = cfg.profiles.get_mut(profile) {
        entry.clear_credential_metadata();
        save_config(config_dir, &cfg)?;
    }

    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn validates_profile_names() {
        assert_eq!(validate_profile("default").unwrap(), "default");
        assert_eq!(validate_profile("prod-ci_1.0").unwrap(), "prod-ci_1.0");
        assert!(validate_profile("").is_err());
        assert!(validate_profile("../bad").is_err());
        assert!(validate_profile("bad space").is_err());
    }

    #[test]
    fn saves_and_deletes_fallback_credentials_with_strict_permissions() {
        let dir = TempDir::new().unwrap();
        let path = dir.path();
        let token = SecretToken::new("sk_cli_test_token_1234567890abcdef").unwrap();

        // Force fallback file store in unit test to avoid mutating developer OS Keychain.
        let mut creds = CredentialsFile::default();
        creds
            .profiles
            .insert("ci".to_string(), token.expose().to_string());
        write_credentials_file(path, &creds).unwrap();

        let cred_file = credentials_path(path);
        assert!(cred_file.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(path).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(&cred_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        let loaded = read_credentials_file(path).unwrap();
        assert_eq!(loaded.profiles.get("ci").unwrap(), token.expose());

        let mut cfg = AppConfig::default();
        cfg.profiles.insert(
            "ci".to_string(),
            ProfileConfig {
                api_base: Some("https://example.test".into()),
                email: Some("owner@example.com".into()),
                key_id: Some("key_123".into()),
                ..Default::default()
            },
        );
        save_config(path, &cfg).unwrap();

        // Remove only the file entry + metadata.
        let mut updated = read_credentials_file(path).unwrap();
        assert!(updated.profiles.remove("ci").is_some());
        write_credentials_file(path, &updated).unwrap();
        assert!(!cred_file.exists());

        let mut loaded_cfg = load_config(path).unwrap();
        loaded_cfg
            .profiles
            .get_mut("ci")
            .unwrap()
            .clear_credential_metadata();
        save_config(path, &loaded_cfg).unwrap();

        let after_cfg = load_config(path).unwrap();
        let ci = after_cfg.profiles.get("ci").unwrap();
        assert_eq!(ci.api_base.as_deref(), Some("https://example.test"));
        assert!(ci.email.is_none());
        assert!(ci.key_id.is_none());
    }
}

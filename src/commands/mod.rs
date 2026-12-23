pub mod ask;
pub mod auth;
pub mod config;
pub mod doctor;
pub mod jobs;
pub mod mcp;
pub mod memory;
pub mod stores;
pub mod tools;
pub mod update;
pub mod usage;

use std::path::PathBuf;

use crate::api::{ApiClient, DEFAULT_API_BASE};
use crate::cli::Cli;
use crate::error::CliError;
use crate::secret::SecretToken;
use crate::storage::{
    load_config, resolve_config_dir, resolve_credential, validate_profile, AppConfig,
    CredentialSource,
};

pub struct RuntimeContext {
    pub profile: String,
    pub config_dir: PathBuf,
    pub config: AppConfig,
    pub api: ApiClient,
    pub json: bool,
    pub quiet: bool,
}

impl RuntimeContext {
    pub fn from_cli(cli: &Cli) -> Result<Self, CliError> {
        let config_dir = resolve_config_dir()?;
        let config = load_config(&config_dir)?;
        let raw_profile = cli
            .profile
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                let dp = config.default_profile.trim();
                if dp.is_empty() {
                    "default"
                } else {
                    dp
                }
            });
        let profile = validate_profile(raw_profile)?;
        let api_base = cli
            .api_base
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                config
                    .profiles
                    .get(&profile)
                    .and_then(|p| p.api_base.as_deref())
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or(DEFAULT_API_BASE);
        let api = ApiClient::new(api_base)?;

        Ok(Self {
            profile,
            config_dir,
            config,
            api,
            json: cli.json,
            quiet: cli.quiet,
        })
    }

    pub fn require_credential(&self) -> Result<(SecretToken, CredentialSource), CliError> {
        resolve_credential(&self.config_dir, &self.profile)?.ok_or_else(|| CliError::Auth {
            code: "not_authenticated".into(),
            message: format!(
                "No active credential found for profile '{}'. Run `speconaut login` or set SPECONAUT_API_KEY.",
                self.profile
            ),
            status: None,
        })
    }

    pub fn optional_credential(&self) -> Result<Option<(SecretToken, CredentialSource)>, CliError> {
        resolve_credential(&self.config_dir, &self.profile)
    }
}

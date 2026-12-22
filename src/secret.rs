use std::fmt;

use crate::error::CliError;

/// In-memory wrapper around a Bearer credential that redacts all Debug/Display output.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretToken(String);

impl SecretToken {
    /// Validates and wraps a credential, trimming surrounding whitespace while rejecting empty strings or control chars.
    pub fn new(raw: impl Into<String>) -> Result<Self, CliError> {
        let trimmed = raw.into().trim().to_string();
        if trimmed.is_empty() {
            return Err(CliError::Usage {
                code: "empty_token".into(),
                message: "Token cannot be empty.".into(),
            });
        }
        if trimmed.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
            return Err(CliError::Usage {
                code: "invalid_token_format".into(),
                message: "Token contains unsupported control characters.".into(),
            });
        }
        Ok(Self(trimmed))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Returns a safe non-secret prefix representation for display.
    pub fn masked_prefix(&self) -> String {
        let len = self.0.chars().count();
        if len < 16 {
            return "***".to_string();
        }
        let prefix: String = self.0.chars().take(14).collect();
        format!("{prefix}...")
    }

    pub fn is_cli_key(&self) -> bool {
        self.0.starts_with("sk_cli_")
    }
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl fmt::Display for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_debug_and_display() {
        let token = SecretToken::new("  sk_cli_secret_value_1234567890abcdef  \n").unwrap();
        assert_eq!(format!("{token:?}"), "[REDACTED]");
        assert_eq!(format!("{token}"), "[REDACTED]");
        assert_eq!(token.masked_prefix(), "sk_cli_secret_...");
        assert!(token.is_cli_key());
    }

    #[test]
    fn rejects_empty_or_control_chars() {
        assert!(SecretToken::new("   \n").is_err());
        assert!(SecretToken::new("sk_cli_abc\ndef").is_err());
        assert!(SecretToken::new("sk_cli_abc\0def").is_err());
    }
}

use serde_json::json;
use thiserror::Error;

/// Structured CLI error variants with deterministic exit codes and JSON serialization.
#[derive(Debug, Error)]
pub enum CliError {
    #[error("{message}")]
    Auth {
        code: String,
        message: String,
        status: Option<u16>,
    },

    #[error("{message}")]
    InsufficientBalance { code: String, message: String },

    #[error("{message}")]
    Usage { code: String, message: String },

    #[error("{message}")]
    Api {
        code: String,
        message: String,
        status: u16,
        request_id: Option<String>,
    },

    #[error("Network error: {0}")]
    Network(String),

    #[error("I/O error: {0}")]
    Io(String),
}

impl CliError {
    /// Returns the standardized exit code for this failure mode.
    pub fn exit_code(&self) -> i32 {
        match self {
            CliError::Auth { .. } => 2,
            CliError::InsufficientBalance { .. } => 4,
            CliError::Usage { .. } => 3,
            CliError::Api { status, .. } => match *status {
                401 | 403 | 410 => 2,
                402 => 4,
                _ => 1,
            },
            CliError::Network(_) | CliError::Io(_) => 1,
        }
    }

    pub fn code(&self) -> &str {
        match self {
            CliError::Auth { code, .. }
            | CliError::InsufficientBalance { code, .. }
            | CliError::Usage { code, .. }
            | CliError::Api { code, .. } => code.as_str(),
            CliError::Network(_) => "network_error",
            CliError::Io(_) => "io_error",
        }
    }

    pub fn to_json_value(&self) -> serde_json::Value {
        let (status, request_id) = match self {
            CliError::Auth { status, .. } => (*status, None),
            CliError::InsufficientBalance { .. } => (Some(402), None),
            CliError::Usage { .. } => (None, None),
            CliError::Api {
                status, request_id, ..
            } => (Some(*status), request_id.clone()),
            CliError::Network(_) | CliError::Io(_) => (None, None),
        };
        let mut err_obj = serde_json::Map::new();
        err_obj.insert("code".into(), json!(self.code()));
        err_obj.insert("message".into(), json!(self.to_string()));
        if let Some(s) = status {
            err_obj.insert("status".into(), json!(s));
        }
        if let Some(req_id) = request_id {
            if !req_id.is_empty() {
                err_obj.insert("request_id".into(), json!(req_id));
            }
        }
        json!({
            "ok": false,
            "error": serde_json::Value::Object(err_obj),
        })
    }
}

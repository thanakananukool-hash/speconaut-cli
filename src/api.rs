use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::CliError;
use crate::secret::SecretToken;

pub const DEFAULT_API_BASE: &str = "https://api.speconaut.com";
pub const DEFAULT_CLI_SCOPES: &[&str] = &["account:read", "ask:invoke", "tools:invoke"];

#[derive(Debug, Clone, Serialize)]
pub struct DeviceStartRequest {
    pub device_name: String,
    pub os_arch: String,
    pub cli_version: String,
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeviceStartResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_url: String,
    pub verification_uri_complete: String,
    pub expires_in: u64,
    pub interval: u64,
    #[serde(default)]
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UserSummary {
    pub id: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WalletSummary {
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub available_microusd: i64,
    #[serde(default)]
    pub reserved_microusd: i64,
    #[serde(default)]
    pub balance_usd: String,
    #[serde(default)]
    pub billing_hold: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PricingSummary {
    pub version: Option<String>,
    pub input_usd_per_million: Option<f64>,
    pub output_usd_per_million: Option<f64>,
    pub minimum_charge_microusd: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CapabilitiesSummary {
    #[serde(default)]
    pub ask: bool,
    #[serde(default)]
    pub tools: bool,
    #[serde(default)]
    pub stores_key_access: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WhoamiResponse {
    #[serde(default)]
    pub ok: bool,
    pub auth_type: String,
    pub kind: String,
    pub key_id: Option<String>,
    pub key_prefix: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    pub expires_at: Option<String>,
    pub user: UserSummary,
    pub wallet: WalletSummary,
    #[serde(default)]
    pub pricing: Option<PricingSummary>,
    pub capabilities: CapabilitiesSummary,
    pub stores_count: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct DevicePollApproved {
    pub access_token: SecretToken,
    pub key_id: Option<String>,
    pub key_prefix: Option<String>,
    pub scopes: Vec<String>,
    pub expires_at: Option<String>,
    pub user: Option<UserSummary>,
}

#[derive(Debug, Clone)]
pub enum DevicePollOutcome {
    Approved(DevicePollApproved),
    Pending { interval: Option<u64> },
    SlowDown { interval: Option<u64> },
    Denied(String),
    Expired(String),
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RevokeResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub revoked: bool,
    pub key_id: Option<String>,
    pub revoked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AskRequest {
    pub question: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ErrorEnvelope {
    error: Option<ErrorDetail>,
}

#[derive(Debug, Deserialize)]
struct ErrorDetail {
    code: Option<String>,
    message: Option<String>,
    request_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawPollResponse {
    access_token: Option<String>,
    key_id: Option<String>,
    key_prefix: Option<String>,
    #[serde(default)]
    scopes: Vec<String>,
    expires_at: Option<String>,
    user: Option<UserSummary>,
    interval: Option<u64>,
    error: Option<ErrorDetail>,
}

pub fn validate_api_base_url(raw: &str) -> Result<String, CliError> {
    let normalized = raw.trim().trim_end_matches('/').to_string();
    if normalized.is_empty() || normalized.chars().any(|c| c.is_control()) {
        return Err(CliError::Usage {
            code: "invalid_api_base".into(),
            message: "API base URL must be a valid non-empty URL.".into(),
        });
    }
    if let Some(rest) = normalized.strip_prefix("https://") {
        let host = rest.split('/').next().unwrap_or("").trim();
        if host.is_empty() {
            return Err(CliError::Usage {
                code: "invalid_api_base".into(),
                message: "API base URL must include a host.".into(),
            });
        }
        return Ok(normalized);
    }
    if let Some(rest) = normalized.strip_prefix("http://") {
        let authority = rest.split('/').next().unwrap_or("");
        let is_loopback = authority == "localhost"
            || authority.starts_with("localhost:")
            || authority == "127.0.0.1"
            || authority.starts_with("127.0.0.1:")
            || authority == "[::1]"
            || authority.starts_with("[::1]:");
        if is_loopback {
            return Ok(normalized);
        }
        return Err(CliError::Usage {
            code: "insecure_api_base".into(),
            message: "API base URL must use https:// (plaintext http:// is only allowed for localhost, 127.0.0.1, or [::1]).".into(),
        });
    }
    Err(CliError::Usage {
        code: "invalid_api_base".into(),
        message: "API base URL must start with https:// or http:// (loopback only).".into(),
    })
}

#[derive(Clone)]
pub struct ApiClient {
    base_url: String,
    http: reqwest::Client,
    transfer_http: reqwest::Client,
}

impl ApiClient {
    pub fn new(base_url: &str) -> Result<Self, CliError> {
        let normalized = validate_api_base_url(base_url)?;
        let http = reqwest::Client::builder()
            .user_agent(concat!("speconaut-cli/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| CliError::Network(format!("Failed to initialize HTTP client: {e}")))?;
        let transfer_http = reqwest::Client::builder()
            .user_agent(concat!("speconaut-cli/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::limited(5))
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|e| CliError::Network(format!("Failed to initialize transfer HTTP client: {e}")))?;
        Ok(Self {
            base_url: normalized,
            http,
            transfer_http,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    fn auth_headers(token: &SecretToken) -> Result<HeaderMap, CliError> {
        let mut headers = HeaderMap::new();
        let val = HeaderValue::from_str(&format!("Bearer {}", token.expose())).map_err(|_| {
            CliError::Usage {
                code: "invalid_token_header".into(),
                message: "Token cannot be encoded into HTTP Authorization header.".into(),
            }
        })?;
        headers.insert(AUTHORIZATION, val);
        Ok(headers)
    }

    fn parse_api_error(status: u16, body_text: &str) -> CliError {
        let parsed = serde_json::from_str::<ErrorEnvelope>(body_text).ok();
        let detail = parsed.and_then(|e| e.error);
        let code = detail
            .as_ref()
            .and_then(|d| d.code.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("http_{status}"));
        let message = detail
            .as_ref()
            .and_then(|d| d.message.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if body_text.trim().is_empty() {
                    format!("Request failed with HTTP {status}.")
                } else {
                    body_text.trim().chars().take(300).collect()
                }
            });
        let request_id = detail.and_then(|d| d.request_id);

        match status {
            401 | 403 => CliError::Auth {
                code,
                message,
                status: Some(status),
            },
            402 => CliError::InsufficientBalance { code, message },
            _ => CliError::Api {
                code,
                message,
                status,
                request_id,
            },
        }
    }

    pub async fn whoami(&self, token: &SecretToken) -> Result<WhoamiResponse, CliError> {
        let resp = self
            .http
            .get(self.url("/v1/auth/whoami"))
            .headers(Self::auth_headers(token)?)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<WhoamiResponse>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed whoami response JSON: {e}"),
            status,
            request_id: None,
        })
    }

    pub async fn start_device_flow(
        &self,
        req: &DeviceStartRequest,
    ) -> Result<DeviceStartResponse, CliError> {
        let resp = self
            .http
            .post(self.url("/v1/cli/auth/start"))
            .json(req)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<DeviceStartResponse>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed device start JSON: {e}"),
            status,
            request_id: None,
        })
    }

    pub async fn poll_device_flow(&self, device_code: &str) -> Result<DevicePollOutcome, CliError> {
        let resp = self
            .http
            .post(self.url("/v1/cli/auth/poll"))
            .json(&json!({ "device_code": device_code }))
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let raw = serde_json::from_str::<RawPollResponse>(&text).ok();

        match status {
            200 => {
                let payload = raw.ok_or_else(|| CliError::Api {
                    code: "invalid_response".into(),
                    message: "Malformed approved poll JSON.".into(),
                    status,
                    request_id: None,
                })?;
                let secret_str = payload.access_token.ok_or_else(|| CliError::Api {
                    code: "missing_access_token".into(),
                    message: "Server approved login without returning access_token.".into(),
                    status,
                    request_id: None,
                })?;
                Ok(DevicePollOutcome::Approved(DevicePollApproved {
                    access_token: SecretToken::new(secret_str)?,
                    key_id: payload.key_id,
                    key_prefix: payload.key_prefix,
                    scopes: payload.scopes,
                    expires_at: payload.expires_at,
                    user: payload.user,
                }))
            }
            202 => Ok(DevicePollOutcome::Pending {
                interval: raw.and_then(|r| r.interval),
            }),
            429 => Ok(DevicePollOutcome::SlowDown {
                interval: raw.and_then(|r| r.interval),
            }),
            403 => {
                let msg = raw
                    .and_then(|r| r.error)
                    .and_then(|e| e.message)
                    .unwrap_or_else(|| "Authorization request was denied in browser.".into());
                Ok(DevicePollOutcome::Denied(msg))
            }
            410 => {
                let msg = raw
                    .and_then(|r| r.error)
                    .and_then(|e| e.message)
                    .unwrap_or_else(|| "CLI login session expired or was already claimed.".into());
                Ok(DevicePollOutcome::Expired(msg))
            }
            _ => Err(Self::parse_api_error(status, &text)),
        }
    }

    pub async fn revoke_cli_token(&self, token: &SecretToken) -> Result<RevokeResponse, CliError> {
        let resp = self
            .http
            .post(self.url("/v1/cli/auth/revoke"))
            .headers(Self::auth_headers(token)?)
            .json(&json!({}))
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<RevokeResponse>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed revoke response JSON: {e}"),
            status,
            request_id: None,
        })
    }

    pub async fn ask(
        &self,
        token: &SecretToken,
        req: &AskRequest,
        idempotency_key: &str,
        max_retries: u32,
    ) -> Result<Value, CliError> {
        let mut attempt: u32 = 0;
        loop {
            let send_res = self
                .http
                .post(self.url("/v1/ask"))
                .timeout(Duration::from_secs(120))
                .headers(Self::auth_headers(token)?)
                .header("Idempotency-Key", idempotency_key)
                .json(req)
                .send()
                .await;

            match send_res {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let text = resp
                        .text()
                        .await
                        .map_err(|e| CliError::Network(e.to_string()))?;
                    if status < 400 {
                        return serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
                            code: "invalid_response".into(),
                            message: format!("Malformed ask response JSON: {e}"),
                            status,
                            request_id: None,
                        });
                    }
                    if matches!(status, 502 | 503 | 504) && attempt < max_retries {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(500 * u64::from(attempt))).await;
                        continue;
                    }
                    return Err(Self::parse_api_error(status, &text));
                }
                Err(err) => {
                    if attempt < max_retries {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(500 * u64::from(attempt))).await;
                        continue;
                    }
                    return Err(CliError::Network(err.to_string()));
                }
            }
        }
    }

    pub async fn list_tools(&self, token: Option<&SecretToken>) -> Result<Value, CliError> {
        let mut req = self.http.get(self.url("/v1/tools"));
        if let Some(tok) = token {
            req = req.headers(Self::auth_headers(tok)?);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed tools list JSON: {e}"),
            status,
            request_id: None,
        })
    }

    pub async fn get_tool(
        &self,
        tool_id: &str,
        capabilities: bool,
        token: Option<&SecretToken>,
    ) -> Result<Value, CliError> {
        let path = if capabilities {
            format!("/v1/tools/{tool_id}/capabilities")
        } else {
            format!("/v1/tools/{tool_id}")
        };
        let mut req = self.http.get(self.url(&path));
        if let Some(tok) = token {
            req = req.headers(Self::auth_headers(tok)?);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed tool response JSON: {e}"),
            status,
            request_id: None,
        })
    }

    pub async fn get_tool_schema(&self, tool_id: &str) -> Result<Value, CliError> {
        let resp = self
            .http
            .get(self.url(&format!("/v1/tools/{tool_id}/schema")))
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed tool schema JSON: {e}"),
            status,
            request_id: None,
        })
    }

    pub async fn download_tool_result_bytes(
        &self,
        token: &SecretToken,
        tool_id: &str,
        job_id: &str,
    ) -> Result<Vec<u8>, CliError> {
        let resp = self
            .http
            .get(self.url(&format!("/v1/tools/{tool_id}/jobs/{job_id}/result")))
            .timeout(Duration::from_secs(180))
            .headers(Self::auth_headers(token)?)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        if status >= 400 {
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::parse_api_error(status, &text));
        }
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| CliError::Network(format!("Failed reading result bytes: {e}")))
    }

    pub async fn submit_tool_job(
        &self,
        token: &SecretToken,
        tool_id: &str,
        input: &Value,
        idempotency_key: &str,
        max_retries: u32,
    ) -> Result<(u16, Value), CliError> {
        let mut attempt: u32 = 0;
        loop {
            let send_res = self
                .http
                .post(self.url(&format!("/v1/tools/{tool_id}/jobs")))
                .timeout(Duration::from_secs(120))
                .headers(Self::auth_headers(token)?)
                .header("Idempotency-Key", idempotency_key)
                .json(input)
                .send()
                .await;

            match send_res {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let text = resp
                        .text()
                        .await
                        .map_err(|e| CliError::Network(e.to_string()))?;
                    if status < 400 {
                        let json_val =
                            serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
                                code: "invalid_response".into(),
                                message: format!("Malformed tool job JSON: {e}"),
                                status,
                                request_id: None,
                            })?;
                        return Ok((status, json_val));
                    }
                    if matches!(status, 502 | 503 | 504) && attempt < max_retries {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(500 * u64::from(attempt))).await;
                        continue;
                    }
                    return Err(Self::parse_api_error(status, &text));
                }
                Err(err) => {
                    if attempt < max_retries {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(500 * u64::from(attempt))).await;
                        continue;
                    }
                    return Err(CliError::Network(err.to_string()));
                }
            }
        }
    }

    pub async fn get_tool_job(
        &self,
        token: &SecretToken,
        tool_id: &str,
        job_id: &str,
    ) -> Result<Value, CliError> {
        let resp = self
            .http
            .get(self.url(&format!("/v1/tools/{tool_id}/jobs/{job_id}")))
            .headers(Self::auth_headers(token)?)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed job status JSON: {e}"),
            status,
            request_id: None,
        })
    }

    pub async fn get_tool_job_result(
        &self,
        token: &SecretToken,
        tool_id: &str,
        job_id: &str,
    ) -> Result<Value, CliError> {
        let resp = self
            .http
            .get(self.url(&format!("/v1/tools/{tool_id}/jobs/{job_id}/result")))
            .headers(Self::auth_headers(token)?)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed job result JSON: {e}"),
            status,
            request_id: None,
        })
    }

    async fn get_json_authed(&self, token: &SecretToken, path: &str) -> Result<Value, CliError> {
        let resp = self
            .http
            .get(self.url(path))
            .headers(Self::auth_headers(token)?)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed JSON response from {path}: {e}"),
            status,
            request_id: None,
        })
    }

    async fn send_json_authed(
        &self,
        method: Method,
        token: &SecretToken,
        path: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        let resp = self
            .http
            .request(method, self.url(path))
            .headers(Self::auth_headers(token)?)
            .json(body)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed JSON response from {path}: {e}"),
            status,
            request_id: None,
        })
    }

    async fn post_json_authed(
        &self,
        token: &SecretToken,
        path: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.send_json_authed(Method::POST, token, path, body).await
    }

    async fn patch_json_authed(
        &self,
        token: &SecretToken,
        path: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.send_json_authed(Method::PATCH, token, path, body).await
    }

    pub async fn get_usage(
        &self,
        token: &SecretToken,
        days: Option<u32>,
        limit: Option<u32>,
    ) -> Result<Value, CliError> {
        let mut params: Vec<String> = Vec::new();
        if let Some(d) = days {
            params.push(format!("days={d}"));
        }
        if let Some(l) = limit {
            params.push(format!("limit={l}"));
        }
        let path = if params.is_empty() {
            "/v1/usage".to_string()
        } else {
            format!("/v1/usage?{}", params.join("&"))
        };
        self.get_json_authed(token, &path).await
    }

    pub async fn list_stores(
        &self,
        token: &SecretToken,
        include_shared: bool,
    ) -> Result<Value, CliError> {
        let path = if include_shared {
            "/v1/stores?include_shared=true"
        } else {
            "/v1/stores"
        };
        self.get_json_authed(token, path).await
    }

    pub async fn list_shared_stores(&self, token: &SecretToken) -> Result<Value, CliError> {
        self.get_json_authed(token, "/v1/stores/shared").await
    }

    pub async fn get_store_policy(
        &self,
        token: &SecretToken,
        store_id: &str,
    ) -> Result<Value, CliError> {
        self.get_json_authed(token, &format!("/v1/stores/{store_id}/policy"))
            .await
    }

    pub async fn update_store_policy(
        &self,
        token: &SecretToken,
        store_id: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.patch_json_authed(token, &format!("/v1/stores/{store_id}/policy"), body)
            .await
    }

    pub async fn create_store_share(
        &self,
        token: &SecretToken,
        store_id: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.post_json_authed(token, &format!("/v1/stores/{store_id}/shares"), body)
            .await
    }

    pub async fn list_store_shares(
        &self,
        token: &SecretToken,
        store_id: &str,
        include_revoked: bool,
    ) -> Result<Value, CliError> {
        let path = if include_revoked {
            format!("/v1/stores/{store_id}/shares?include_revoked=true")
        } else {
            format!("/v1/stores/{store_id}/shares")
        };
        self.get_json_authed(token, &path).await
    }

    pub async fn revoke_store_share(
        &self,
        token: &SecretToken,
        store_id: &str,
        grant_id: &str,
    ) -> Result<Value, CliError> {
        let resp = self
            .http
            .delete(self.url(&format!("/v1/stores/{store_id}/shares/{grant_id}")))
            .headers(Self::auth_headers(token)?)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed revoke share response: {e}"),
            status,
            request_id: None,
        })
    }

    pub async fn list_store_audit(
        &self,
        token: &SecretToken,
        store_id: &str,
        limit: u32,
        outcome: Option<&str>,
        action: Option<&str>,
    ) -> Result<Value, CliError> {
        let mut params = vec![format!("limit={}", limit.clamp(1, 200))];
        if let Some(o) = outcome.filter(|s| !s.trim().is_empty()) {
            params.push(format!("outcome={}", o.trim()));
        }
        if let Some(a) = action.filter(|s| !s.trim().is_empty()) {
            params.push(format!("action={}", a.trim()));
        }
        self.get_json_authed(
            token,
            &format!("/v1/stores/{store_id}/audit?{}", params.join("&")),
        )
        .await
    }

    pub async fn inspect_store(
        &self,
        token: &SecretToken,
        store_id: &str,
    ) -> Result<Value, CliError> {
        self.get_json_authed(token, &format!("/v1/stores/{store_id}"))
            .await
    }

    pub async fn list_store_files(
        &self,
        token: &SecretToken,
        store_id: &str,
        include_deleted_history: bool,
    ) -> Result<Value, CliError> {
        let path = if include_deleted_history {
            format!("/v1/stores/{store_id}/files?include_deleted_history=true")
        } else {
            format!("/v1/stores/{store_id}/files")
        };
        self.get_json_authed(token, &path).await
    }

    pub async fn presign_store_upload(
        &self,
        token: &SecretToken,
        store_id: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.post_json_authed(token, &format!("/v1/stores/{store_id}/uploads/presign"), body)
            .await
    }

    /// Uploads raw bytes directly to a pre-signed cloud URL without attaching Speconaut credentials.
    pub async fn put_presigned_upload(
        &self,
        url: &str,
        method: &str,
        signed_headers: &BTreeMap<String, String>,
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Result<(), CliError> {
        let http_method = Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
            .unwrap_or(Method::PUT);
        let mut header_map = HeaderMap::new();
        for (k, v) in signed_headers {
            if k.eq_ignore_ascii_case("authorization") {
                continue;
            }
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                header_map.insert(name, val);
            }
        }
        if !header_map.contains_key(CONTENT_TYPE) {
            if let Ok(val) = HeaderValue::from_str(content_type) {
                header_map.insert(CONTENT_TYPE, val);
            }
        }

        validate_api_base_url(url)?;
        let resp = self
            .transfer_http
            .request(http_method, url)
            .timeout(Duration::from_secs(180))
            .headers(header_map)
            .body(bytes)
            .send()
            .await
            .map_err(|e| CliError::Network(format!("Direct upload failed: {e}")))?;

        let status = resp.status().as_u16();
        if status >= 400 {
            let text = resp.text().await.unwrap_or_default();
            return Err(CliError::Api {
                code: "presigned_upload_failed".into(),
                message: format!(
                    "Cloud storage PUT failed with HTTP {status}: {}",
                    text.trim().chars().take(200).collect::<String>()
                ),
                status,
                request_id: None,
            });
        }
        Ok(())
    }

    pub async fn commit_store_upload(
        &self,
        token: &SecretToken,
        store_id: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.post_json_authed(token, &format!("/v1/stores/{store_id}/files"), body)
            .await
    }

    pub async fn presign_store_download(
        &self,
        token: &SecretToken,
        store_id: &str,
        artifact_id: &str,
    ) -> Result<Value, CliError> {
        self.get_json_authed(
            token,
            &format!("/v1/stores/{store_id}/files/{artifact_id}/download"),
        )
        .await
    }

    /// Downloads bytes directly from a pre-signed cloud URL without attaching Speconaut credentials.
    pub async fn download_presigned_bytes(&self, url: &str) -> Result<Vec<u8>, CliError> {
        validate_api_base_url(url)?;
        let resp = self
            .transfer_http
            .get(url)
            .timeout(Duration::from_secs(180))
            .send()
            .await
            .map_err(|e| CliError::Network(format!("Signed download failed: {e}")))?;
        let status = resp.status().as_u16();
        if status >= 400 {
            return Err(CliError::Api {
                code: "presigned_download_failed".into(),
                message: format!("Signed storage download failed with HTTP {status}."),
                status,
                request_id: None,
            });
        }
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| CliError::Network(format!("Failed reading downloaded bytes: {e}")))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn search_store(
        &self,
        token: &SecretToken,
        store_id: &str,
        query: &str,
        limit: u32,
        location: Option<&str>,
        tool: Option<&str>,
        category: Option<&str>,
        include_deleted: bool,
    ) -> Result<Value, CliError> {
        let mut body = serde_json::Map::new();
        body.insert("query".into(), json!(query));
        body.insert("limit".into(), json!(limit));
        if let Some(loc) = location.filter(|s| !s.trim().is_empty()) {
            body.insert("location".into(), json!(loc.trim()));
        }
        if let Some(t) = tool.filter(|s| !s.trim().is_empty()) {
            body.insert("tool".into(), json!(t.trim()));
        }
        if let Some(c) = category.filter(|s| !s.trim().is_empty()) {
            body.insert("category".into(), json!(c.trim()));
        }
        if include_deleted {
            body.insert("include_deleted".into(), json!(true));
        }
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/directory/search"),
            &Value::Object(body),
        )
        .await
    }

    pub async fn backfill_store_meta(
        &self,
        token: &SecretToken,
        store_id: &str,
        limit: u32,
        dry_run: bool,
    ) -> Result<Value, CliError> {
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/backfill-meta"),
            &json!({ "limit": limit, "dry_run": dry_run }),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn ask_store(
        &self,
        token: &SecretToken,
        store_id: &str,
        question: &str,
        location: Option<&str>,
        tool: Option<&str>,
        conversation_context: Option<&Value>,
        session_id: Option<&str>,
        idempotency_key: &str,
        max_retries: u32,
    ) -> Result<Value, CliError> {
        let mut attempt: u32 = 0;
        let path = format!("/v1/stores/{store_id}/ask");
        let mut body_map = serde_json::Map::new();
        body_map.insert("question".into(), json!(question));
        if let Some(loc) = location.filter(|s| !s.trim().is_empty()) {
            body_map.insert("location".into(), json!(loc.trim()));
        }
        if let Some(t) = tool.filter(|s| !s.trim().is_empty()) {
            body_map.insert("tool".into(), json!(t.trim()));
        }
        if let Some(ctx_val) = conversation_context {
            body_map.insert("conversation_context".into(), ctx_val.clone());
        }
        if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
            body_map.insert("session_id".into(), json!(sid.trim()));
        }
        let body = Value::Object(body_map);
        loop {
            let send_res = self
                .http
                .post(self.url(&path))
                .timeout(Duration::from_secs(120))
                .headers(Self::auth_headers(token)?)
                .header("Idempotency-Key", idempotency_key)
                .json(&body)
                .send()
                .await;

            match send_res {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let text = resp
                        .text()
                        .await
                        .map_err(|e| CliError::Network(e.to_string()))?;
                    if status < 400 {
                        return serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
                            code: "invalid_response".into(),
                            message: format!("Malformed store ask JSON: {e}"),
                            status,
                            request_id: None,
                        });
                    }
                    if matches!(status, 502 | 503 | 504) && attempt < max_retries {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(500 * u64::from(attempt))).await;
                        continue;
                    }
                    return Err(Self::parse_api_error(status, &text));
                }
                Err(err) => {
                    if attempt < max_retries {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(500 * u64::from(attempt))).await;
                        continue;
                    }
                    return Err(CliError::Network(err.to_string()));
                }
            }
        }
    }

    pub async fn delete_store_artifacts(
        &self,
        token: &SecretToken,
        store_id: &str,
        artifact_ids: &[String],
    ) -> Result<Value, CliError> {
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/deletions/batch"),
            &json!({ "artifact_ids": artifact_ids }),
        )
        .await
    }

    pub async fn get_store_preferences(&self, token: &SecretToken) -> Result<Value, CliError> {
        self.get_json_authed(token, "/v1/account/store-preferences")
            .await
    }

    pub async fn patch_store_preferences(
        &self,
        token: &SecretToken,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.patch_json_authed(token, "/v1/account/store-preferences", body)
            .await
    }

    pub async fn get_entitlements(&self, token: &SecretToken) -> Result<Value, CliError> {
        self.get_json_authed(token, "/v1/entitlements").await
    }

    pub async fn create_purchase(
        &self,
        token: &SecretToken,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.post_json_authed(token, "/v1/purchases", body).await
    }

    pub async fn purge_store_history(
        &self,
        token: &SecretToken,
        store_id: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.post_json_authed(token, &format!("/v1/stores/{store_id}/history/purge"), body)
            .await
    }

    pub async fn create_store(
        &self,
        token: &SecretToken,
        name: &str,
        idempotency_key: &str,
    ) -> Result<Value, CliError> {
        let body = json!({ "name": name });
        let resp = self
            .http
            .post(self.url("/v1/stores"))
            .headers(Self::auth_headers(token)?)
            .header("Idempotency-Key", idempotency_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed JSON response from /v1/stores: {e}"),
            status,
            request_id: None,
        })
    }

    pub async fn provision_store(
        &self,
        token: &SecretToken,
        store_id: &str,
        provider: &str,
    ) -> Result<Value, CliError> {
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/provision"),
            &json!({ "provider": provider }),
        )
        .await
    }

    pub async fn delete_store(
        &self,
        token: &SecretToken,
        store_id: &str,
        force: bool,
    ) -> Result<Value, CliError> {
        self.send_json_authed(
            Method::DELETE,
            token,
            &format!("/v1/stores/{store_id}"),
            &json!({ "confirm": true, "force": force }),
        )
        .await
    }

    pub async fn get_artifact_meta(
        &self,
        token: &SecretToken,
        store_id: &str,
        artifact_id: &str,
    ) -> Result<Value, CliError> {
        self.get_json_authed(
            token,
            &format!("/v1/stores/{store_id}/files/{artifact_id}/meta"),
        )
        .await
    }

    pub async fn enrich_artifact_meta(
        &self,
        token: &SecretToken,
        store_id: &str,
        artifact_id: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/files/{artifact_id}/enrich"),
            body,
        )
        .await
    }

    pub async fn apply_unallocated_capacity(
        &self,
        token: &SecretToken,
        store_id: &str,
    ) -> Result<Value, CliError> {
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/apply-unallocated"),
            &json!({}),
        )
        .await
    }

    pub async fn list_jobs(
        &self,
        token: &SecretToken,
        status: Option<&str>,
        limit: Option<u32>,
        tool_id: Option<&str>,
        store_id: Option<&str>,
        cursor: Option<&str>,
    ) -> Result<Value, CliError> {
        let mut params: Vec<(&str, String)> = Vec::new();
        if let Some(s) = status.map(str::trim).filter(|s| !s.is_empty()) {
            params.push(("status", s.to_string()));
        }
        if let Some(l) = limit {
            params.push(("limit", l.to_string()));
        }
        if let Some(t) = tool_id.map(str::trim).filter(|s| !s.is_empty()) {
            params.push(("tool_id", t.to_string()));
        }
        if let Some(st) = store_id.map(str::trim).filter(|s| !s.is_empty()) {
            params.push(("store_id", st.to_string()));
        }
        if let Some(c) = cursor.map(str::trim).filter(|s| !s.is_empty()) {
            params.push(("cursor", c.to_string()));
        }
        let resp = self
            .http
            .get(self.url("/v1/tools/jobs"))
            .headers(Self::auth_headers(token)?)
            .query(&params)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status_code = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status_code >= 400 {
            return Err(Self::parse_api_error(status_code, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed JSON response from /v1/tools/jobs: {e}"),
            status: status_code,
            request_id: None,
        })
    }

    pub async fn get_job_by_id(
        &self,
        token: &SecretToken,
        job_id: &str,
    ) -> Result<Value, CliError> {
        self.get_json_authed(token, &format!("/v1/tools/jobs/{job_id}"))
            .await
    }

    pub async fn get_job_result(
        &self,
        token: &SecretToken,
        job_id: &str,
        tool_id: Option<&str>,
    ) -> Result<Value, CliError> {
        let path = match tool_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(tid) => format!("/v1/tools/{tid}/jobs/{job_id}/result"),
            None => format!("/v1/tools/jobs/{job_id}/result"),
        };
        self.get_json_authed(token, &path).await
    }

    pub async fn cancel_job(
        &self,
        token: &SecretToken,
        job_id: &str,
    ) -> Result<Value, CliError> {
        self.post_json_authed(token, &format!("/v1/tools/jobs/{job_id}/cancel"), &json!({}))
            .await
    }

    pub async fn mark_jobs_seen(
        &self,
        token: &SecretToken,
        job_ids: &[String],
    ) -> Result<Value, CliError> {
        self.post_json_authed(
            token,
            "/v1/tools/jobs/seen",
            &json!({ "job_ids": job_ids }),
        )
        .await
    }

    pub async fn get_directory_status(
        &self,
        token: &SecretToken,
        store_id: &str,
    ) -> Result<Value, CliError> {
        self.get_json_authed(token, &format!("/v1/stores/{store_id}/directory/status"))
            .await
    }

    pub async fn get_directory_catalog(
        &self,
        token: &SecretToken,
        store_id: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Value, CliError> {
        let mut params: Vec<(&str, String)> = Vec::new();
        if let Some(c) = cursor.map(str::trim).filter(|s| !s.is_empty()) {
            params.push(("cursor", c.to_string()));
        }
        if let Some(l) = limit {
            params.push(("limit", l.to_string()));
        }
        let path = format!("/v1/stores/{store_id}/directory/catalog");
        let resp = self
            .http
            .get(self.url(&path))
            .headers(Self::auth_headers(token)?)
            .query(&params)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status_code = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        if status_code >= 400 {
            return Err(Self::parse_api_error(status_code, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed JSON response from {path}: {e}"),
            status: status_code,
            request_id: None,
        })
    }

    pub async fn compact_directory(
        &self,
        token: &SecretToken,
        store_id: &str,
    ) -> Result<Value, CliError> {
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/directory/compact"),
            &json!({}),
        )
        .await
    }

    pub async fn reconcile_store(
        &self,
        token: &SecretToken,
        store_id: &str,
    ) -> Result<Value, CliError> {
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/reconcile"),
            &json!({}),
        )
        .await
    }

    pub async fn create_memory_session(
        &self,
        token: &SecretToken,
        store_id: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.post_json_authed(token, &format!("/v1/stores/{store_id}/memory/sessions"), body)
            .await
    }

    pub async fn list_memory_sessions(
        &self,
        token: &SecretToken,
        store_id: &str,
    ) -> Result<Value, CliError> {
        self.get_json_authed(token, &format!("/v1/stores/{store_id}/memory/sessions"))
            .await
    }

    pub async fn inspect_memory_session(
        &self,
        token: &SecretToken,
        store_id: &str,
        session_id: &str,
    ) -> Result<Value, CliError> {
        self.get_json_authed(
            token,
            &format!("/v1/stores/{store_id}/memory/sessions/{session_id}"),
        )
        .await
    }

    pub async fn append_memory_turn(
        &self,
        token: &SecretToken,
        store_id: &str,
        session_id: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/memory/sessions/{session_id}/turns"),
            body,
        )
        .await
    }

    pub async fn get_memory_context(
        &self,
        token: &SecretToken,
        store_id: &str,
        session_id: &str,
        format: &str,
    ) -> Result<Value, CliError> {
        self.get_json_authed(
            token,
            &format!("/v1/stores/{store_id}/memory/sessions/{session_id}/context?format={format}"),
        )
        .await
    }

    pub async fn compact_memory_session(
        &self,
        token: &SecretToken,
        store_id: &str,
        session_id: &str,
        force: bool,
    ) -> Result<Value, CliError> {
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/memory/sessions/{session_id}/compact"),
            &json!({ "force": force }),
        )
        .await
    }

    pub async fn handoff_memory_session(
        &self,
        token: &SecretToken,
        store_id: &str,
        session_id: &str,
        body: &Value,
    ) -> Result<Value, CliError> {
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/memory/sessions/{session_id}/handoff"),
            body,
        )
        .await
    }

    pub async fn snapshot_memory_session(
        &self,
        token: &SecretToken,
        store_id: &str,
        session_id: &str,
        filename: Option<&str>,
    ) -> Result<Value, CliError> {
        let mut body = serde_json::Map::new();
        if let Some(f) = filename.filter(|s| !s.trim().is_empty()) {
            body.insert("filename".into(), json!(f.trim()));
        }
        self.post_json_authed(
            token,
            &format!("/v1/stores/{store_id}/memory/sessions/{session_id}/snapshot"),
            &Value::Object(body),
        )
        .await
    }

    pub async fn delete_memory_session(
        &self,
        token: &SecretToken,
        store_id: &str,
        session_id: &str,
    ) -> Result<Value, CliError> {
        let resp = self
            .http
            .delete(self.url(&format!("/v1/stores/{store_id}/memory/sessions/{session_id}")))
            .headers(Self::auth_headers(token)?)
            .send()
            .await
            .map_err(|e| CliError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| CliError::Network(e.to_string()))?;
        if status >= 400 {
            return Err(Self::parse_api_error(status, &text));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| CliError::Api {
            code: "invalid_response".into(),
            message: format!("Malformed delete memory session response: {e}"),
            status,
            request_id: None,
        })
    }
}

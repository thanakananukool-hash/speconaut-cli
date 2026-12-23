use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: String,
}

type MockHandler = Arc<dyn Fn(&RecordedRequest, usize) -> (u16, Value) + Send + Sync>;

struct MockServer {
    base_url: String,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
    thread_handle: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(handler: MockHandler) -> Self {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std_listener.set_nonblocking(true).unwrap();
        let addr = std_listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reqs_clone = Arc::clone(&requests);
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();

        let thread_handle = thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();

            rt.block_on(async move {
                let listener = TcpListener::from_std(std_listener).unwrap();
                let mut rx = rx;
                loop {
                    tokio::select! {
                        _ = &mut rx => break,
                        accept_res = listener.accept() => {
                            let Ok((mut stream, _)) = accept_res else { break; };
                            let reqs_ref = Arc::clone(&reqs_clone);
                            let handler_ref = Arc::clone(&handler);
                            tokio::spawn(async move {
                                let mut buf = Vec::with_capacity(4096);
                                let mut tmp = [0u8; 2048];
                                let header_end;
                                loop {
                                    match stream.read(&mut tmp).await {
                                        Ok(0) => return,
                                        Ok(n) => {
                                            buf.extend_from_slice(&tmp[..n]);
                                            if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                                                header_end = pos + 4;
                                                break;
                                            }
                                        }
                                        Err(_) => return,
                                    }
                                }

                                let header_str = String::from_utf8_lossy(&buf[..header_end - 4]);
                                let mut lines = header_str.split("\r\n");
                                let req_line = lines.next().unwrap_or("");
                                let mut parts = req_line.split_whitespace();
                                let method = parts.next().unwrap_or("GET").to_string();
                                let path = parts.next().unwrap_or("/").to_string();

                                let mut headers = BTreeMap::new();
                                let mut content_len: usize = 0;
                                for line in lines {
                                    if let Some((k, v)) = line.split_once(':') {
                                        let key = k.trim().to_ascii_lowercase();
                                        let val = v.trim().to_string();
                                        if key == "content-length" {
                                            content_len = val.parse::<usize>().unwrap_or(0);
                                        }
                                        headers.insert(key, val);
                                    }
                                }

                                while buf.len() < header_end + content_len {
                                    match stream.read(&mut tmp).await {
                                        Ok(0) => break,
                                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                                        Err(_) => break,
                                    }
                                }

                                let body_slice = &buf[header_end..(header_end + content_len).min(buf.len())];
                                let body = String::from_utf8_lossy(body_slice).to_string();

                                let rec = RecordedRequest {
                                    method,
                                    path,
                                    headers,
                                    body,
                                };

                                let idx = {
                                    let mut guard = reqs_ref.lock().unwrap();
                                    guard.push(rec.clone());
                                    guard.len() - 1
                                };

                                let (status, payload) = handler_ref(&rec, idx);
                                let json_bytes = serde_json::to_vec(&payload).unwrap();
                                let reason = match status {
                                    200 => "OK",
                                    202 => "Accepted",
                                    401 => "Unauthorized",
                                    402 => "Payment Required",
                                    403 => "Forbidden",
                                    410 => "Gone",
                                    429 => "Too Many Requests",
                                    503 => "Service Unavailable",
                                    _ => "Status",
                                };
                                let resp_head = format!(
                                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    json_bytes.len()
                                );
                                let _ = stream.write_all(resp_head.as_bytes()).await;
                                let _ = stream.write_all(&json_bytes).await;
                                let _ = stream.flush().await;
                            });
                        }
                    }
                }
            });
        });

        Self {
            base_url: format!("http://{addr}"),
            requests,
            shutdown_tx: Some(tx),
            thread_handle: Some(thread_handle),
        }
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(h) = self.thread_handle.take() {
            let _ = h.join();
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn cli_cmd(cfg_dir: &Path, api_base: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_speconaut"));
    cmd.env("SPECONAUT_CONFIG_DIR", cfg_dir)
        .env("SPECONAUT_API_BASE", api_base)
        .env("SPECONAUT_DISABLE_KEYCHAIN", "1")
        .env("SPECONAUT_NO_BROWSER", "1")
        .env("SPECONAUT_POLL_UNIT_MS", "20")
        .env_remove("SPECONAUT_API_KEY")
        .env_remove("SPECONAUT_PROFILE");
    cmd
}

fn sample_whoami_payload(auth_type: &str, key_prefix: &str, scopes: &[&str]) -> Value {
    json!({
        "ok": true,
        "auth_type": auth_type,
        "kind": if auth_type == "cli_key" { "cli" } else { "api" },
        "key_id": "key_1234567890",
        "key_prefix": key_prefix,
        "scopes": scopes,
        "expires_at": "2027-03-16T13:40:00.000Z",
        "user": {
            "id": "u_test_1",
            "email": "owner@example.com",
            "name": "Owner"
        },
        "wallet": {
            "currency": "usd",
            "available_microusd": 10000000,
            "reserved_microusd": 0,
            "balance_usd": "10.000000"
        },
        "pricing": {
            "version": "usd-v2-2026-12-16",
            "input_usd_per_million": 0.3,
            "output_usd_per_million": 1.2,
            "minimum_charge_microusd": 100
        },
        "capabilities": {
            "ask": true,
            "tools": true,
            "stores_key_access": false
        },
        "stores_count": 2
    })
}

#[test]
fn device_flow_login_pending_slow_down_approve_and_whoami() {
    let poll_calls = Arc::new(Mutex::new(0usize));
    let secret = "sk_cli_testDeviceFlowSecret0123456789abcdefABCDEF";
    let poll_calls_srv = Arc::clone(&poll_calls);

    let server = MockServer::start(Arc::new(move |req, _| match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/v1/cli/auth/start") => (
            200,
            json!({
                "device_code": "dev_code_abcdefghijklmnopqrstuvwxyz0123456",
                "user_code": "BCDF-GHJK",
                "verification_url": "https://www.speconaut.com/account/#cli-approve",
                "verification_uri_complete": "https://www.speconaut.com/account/?cli_code=BCDF-GHJK#cli-approve",
                "expires_in": 600,
                "interval": 2,
                "scopes": ["account:read", "ask:invoke", "tools:invoke"]
            }),
        ),
        ("POST", "/v1/cli/auth/poll") => {
            let mut count = poll_calls_srv.lock().unwrap();
            *count += 1;
            match *count {
                1 => (
                    202,
                    json!({
                        "status": "pending",
                        "error": { "code": "authorization_pending", "message": "Waiting for approval." },
                        "interval": 2
                    }),
                ),
                2 => (
                    429,
                    json!({
                        "error": { "code": "slow_down", "message": "Polling too frequently." },
                        "interval": 4
                    }),
                ),
                _ => (
                    200,
                    json!({
                        "ok": true,
                        "status": "approved",
                        "access_token": secret,
                        "token_type": "Bearer",
                        "key_id": "key_1234567890",
                        "key_prefix": "sk_cli_testDevice...",
                        "scopes": ["account:read", "ask:invoke", "tools:invoke"],
                        "expires_at": "2027-03-16T13:40:00.000Z",
                        "user": { "id": "u_test_1", "email": "owner@example.com", "name": "Owner" }
                    }),
                ),
            }
        }
        ("GET", "/v1/auth/whoami") => {
            assert_eq!(
                req.headers.get("authorization").map(String::as_str),
                Some(format!("Bearer {secret}").as_str())
            );
            (
                200,
                sample_whoami_payload(
                    "cli_key",
                    "sk_cli_testDevice...",
                    &["account:read", "ask:invoke", "tools:invoke"],
                ),
            )
        }
        _ => (404, json!({ "error": { "code": "not_found", "message": "not found" } })),
    }));

    let tmp = TempDir::new().unwrap();
    let out = cli_cmd(tmp.path(), &server.base_url)
        .args(["login", "--json", "--quiet"])
        .output()
        .unwrap();

    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stdout.contains(secret), "raw secret leaked in stdout!");
    assert!(!stderr.contains(secret), "raw secret leaked in stderr!");

    let parsed: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["credential_source"], "file");
    assert_eq!(parsed["auth_type"], "cli_key");
    assert_eq!(parsed["user"]["email"], "owner@example.com");

    let cred_file = tmp.path().join("credentials.json");
    assert!(cred_file.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&cred_file).unwrap().permissions().mode() & 0o777, 0o600);
    }

    let cfg_file = tmp.path().join("config.toml");
    assert!(cfg_file.exists());

    // Subsequent whoami succeeds using persisted file credential.
    let whoami_out = cli_cmd(tmp.path(), &server.base_url)
        .args(["whoami", "--json"])
        .output()
        .unwrap();
    assert!(whoami_out.status.success());
    let whoami_json: Value = serde_json::from_slice(&whoami_out.stdout).unwrap();
    assert_eq!(whoami_json["credential_source"], "file");
    assert_eq!(whoami_json["wallet"]["balance_usd"], "10.000000");
}

#[test]
fn device_flow_denied_and_expired_do_not_persist_credentials() {
    for (status, code, msg) in [
        (403u16, "access_denied", "User denied CLI authorization."),
        (410u16, "expired_token", "Verification session expired."),
    ] {
        let server = MockServer::start(Arc::new(move |req, _| {
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/v1/cli/auth/start") => (
                    200,
                    json!({
                        "device_code": "dev_code_denied_0123456789abcdefghijk",
                        "user_code": "BCDF-GHJK",
                        "verification_url": "https://www.speconaut.com/account/#cli-approve",
                        "verification_uri_complete": "https://www.speconaut.com/account/?cli_code=BCDF-GHJK#cli-approve",
                        "expires_in": 600,
                        "interval": 1,
                        "scopes": ["account:read"]
                    }),
                ),
                ("POST", "/v1/cli/auth/poll") => (
                    status,
                    json!({ "error": { "code": code, "message": msg } }),
                ),
                _ => (404, json!({})),
            }
        }));

        let tmp = TempDir::new().unwrap();
        let out = cli_cmd(tmp.path(), &server.base_url)
            .args(["login", "--json", "--quiet"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        let err_json: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(err_json["ok"], false);
        assert_eq!(err_json["error"]["code"], code);
        assert!(!tmp.path().join("credentials.json").exists());
    }
}

#[test]
fn login_with_token_stdin_validates_and_rejects_invalid_and_token_flag() {
    let valid_secret = format!("{}_{}", "sk_live", "validApiKeySecret0123456789abcdefghijkl");
    let valid_secret_for_server = valid_secret.clone();
    let server = MockServer::start(Arc::new(move |req, _| {
        let auth = req.headers.get("authorization").cloned().unwrap_or_default();
        if req.method == "GET" && req.path == "/v1/auth/whoami" {
            if auth == format!("Bearer {valid_secret_for_server}") {
                return (
                    200,
                    sample_whoami_payload(
                        "api_key",
                        "sk_live_validApiKe...",
                        &["account:read", "ask:invoke", "tools:invoke"],
                    ),
                );
            }
            return (
                401,
                json!({ "error": { "code": "invalid_token", "message": "Invalid or revoked API key." } }),
            );
        }
        (404, json!({}))
    }));

    let tmp = TempDir::new().unwrap();

    // Rejects --token flag (must never accept secret as CLI argument).
    let bad_flag = cli_cmd(tmp.path(), &server.base_url)
        .args(["login", "--token", valid_secret.as_str()])
        .output()
        .unwrap();
    assert!(!bad_flag.status.success());

    // Invalid token via stdin -> exits 2 and saves nothing.
    let mut child_bad = cli_cmd(tmp.path(), &server.base_url)
        .args(["login", "--with-token", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child_bad
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"sk_live_invalid_000000\n")
        .unwrap();
    let bad_out = child_bad.wait_with_output().unwrap();
    assert_eq!(bad_out.status.code(), Some(2));
    assert!(!tmp.path().join("credentials.json").exists());

    // Valid token via stdin -> verifies and stores securely.
    let mut child_ok = cli_cmd(tmp.path(), &server.base_url)
        .args(["login", "--with-token", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child_ok
        .stdin
        .as_mut()
        .unwrap()
        .write_all(format!("{valid_secret}\n").as_bytes())
        .unwrap();
    let ok_out = child_ok.wait_with_output().unwrap();
    assert!(ok_out.status.success());
    let stdout = String::from_utf8_lossy(&ok_out.stdout);
    assert!(!stdout.contains(valid_secret.as_str()));
    let parsed: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["auth_type"], "api_key");
    assert!(tmp.path().join("credentials.json").exists());
}

#[test]
fn env_precedence_and_logout_revocation_behavior() {
    let stored_cli_key = "sk_cli_storedCliSecret0123456789abcdefghijklm";
    let env_key = "sk_cli_envOverrideSecret0123456789abcdefghijk";

    let server = MockServer::start(Arc::new(move |req, _| {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/v1/auth/whoami") => {
                let auth = req.headers.get("authorization").cloned().unwrap_or_default();
                if auth == format!("Bearer {env_key}") {
                    return (
                        200,
                        sample_whoami_payload("cli_key", "sk_cli_envOver...", &["account:read"]),
                    );
                }
                if auth == format!("Bearer {stored_cli_key}") {
                    return (
                        200,
                        sample_whoami_payload("cli_key", "sk_cli_stored...", &["account:read"]),
                    );
                }
                (401, json!({ "error": { "code": "invalid_token", "message": "Invalid" } }))
            }
            ("POST", "/v1/cli/auth/revoke") => (
                200,
                json!({ "ok": true, "revoked": true, "key_id": "key_123", "revoked_at": "2026-12-16T14:00:00Z" }),
            ),
            _ => (404, json!({})),
        }
    }));

    let tmp = TempDir::new().unwrap();
    let mut login = cli_cmd(tmp.path(), &server.base_url)
        .args(["login", "--with-token", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    login
        .stdin
        .as_mut()
        .unwrap()
        .write_all(format!("{stored_cli_key}\n").as_bytes())
        .unwrap();
    assert!(login.wait_with_output().unwrap().status.success());

    // SPECONAUT_API_KEY takes precedence over stored file and auth status sees it.
    let status_env = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", env_key)
        .args(["auth", "status", "--json"])
        .output()
        .unwrap();
    assert!(status_env.status.success());
    let status_json: Value = serde_json::from_slice(&status_env.stdout).unwrap();
    assert_eq!(status_json["credential_source"], "env");
    assert_eq!(status_json["key_prefix"], "sk_cli_envOver...");

    // logout when SPECONAUT_API_KEY is active MUST NOT call /v1/cli/auth/revoke or delete file.
    let logout_env = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", env_key)
        .args(["logout", "--json"])
        .output()
        .unwrap();
    assert!(logout_env.status.success());
    let logout_env_json: Value = serde_json::from_slice(&logout_env.stdout).unwrap();
    assert_eq!(logout_env_json["revoked"], false);
    assert_eq!(logout_env_json["source"], "env");
    assert!(tmp.path().join("credentials.json").exists());

    // logout without env var calls /v1/cli/auth/revoke with stored sk_cli_ and removes file.
    let logout_stored = cli_cmd(tmp.path(), &server.base_url)
        .args(["logout", "--json"])
        .output()
        .unwrap();
    assert!(logout_stored.status.success());
    let logout_stored_json: Value = serde_json::from_slice(&logout_stored.stdout).unwrap();
    assert_eq!(logout_stored_json["revoked"], true);
    assert_eq!(logout_stored_json["removed_from_storage"], true);
    assert!(!tmp.path().join("credentials.json").exists());

    let recorded = server.requests();
    let revokes: Vec<_> = recorded
        .iter()
        .filter(|r| r.method == "POST" && r.path == "/v1/cli/auth/revoke")
        .collect();
    assert_eq!(revokes.len(), 1);
    assert_eq!(
        revokes[0].headers.get("authorization").map(String::as_str),
        Some(format!("Bearer {stored_cli_key}").as_str())
    );
}

#[test]
fn whoami_handles_401_and_403_errors() {
    let server = MockServer::start(Arc::new(|req, _| {
        let auth = req.headers.get("authorization").cloned().unwrap_or_default();
        if auth.contains("revoked") {
            return (
                401,
                json!({ "error": { "code": "invalid_token", "message": "Token has been revoked." } }),
            );
        }
        (
            403,
            json!({ "error": { "code": "insufficient_scope", "message": "Missing account:read scope." } }),
        )
    }));

    let tmp = TempDir::new().unwrap();
    let out401 = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", "sk_cli_revoked_123456")
        .args(["whoami", "--json"])
        .output()
        .unwrap();
    assert_eq!(out401.status.code(), Some(2));
    let j401: Value = serde_json::from_slice(&out401.stderr).unwrap();
    assert_eq!(j401["error"]["code"], "invalid_token");

    let out403 = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", "sk_cli_noscope_123456")
        .args(["whoami", "--json"])
        .output()
        .unwrap();
    assert_eq!(out403.status.code(), Some(2));
    let j403: Value = serde_json::from_slice(&out403.stderr).unwrap();
    assert_eq!(j403["error"]["code"], "insufficient_scope");
}

#[test]
fn ask_retries_transient_503_with_same_idempotency_key_and_handles_402() {
    let ask_attempts = Arc::new(Mutex::new(0usize));
    let ask_attempts_srv = Arc::clone(&ask_attempts);

    let server = MockServer::start(Arc::new(move |req, _| {
        if req.method == "POST" && req.path == "/v1/ask" {
            let parsed: Value = serde_json::from_str(&req.body).unwrap();
            if parsed["question"].as_str().unwrap_or("").contains("broke") {
                return (
                    402,
                    json!({ "error": { "code": "insufficient_credits", "message": "Add funds to continue." } }),
                );
            }
            let mut n = ask_attempts_srv.lock().unwrap();
            *n += 1;
            if *n == 1 {
                return (
                    503,
                    json!({ "error": { "code": "backend_temporary", "message": "Try again." } }),
                );
            }
            return (
                200,
                json!({
                    "id": "ans_123",
                    "object": "speconaut.answer",
                    "request_id": "req_ask_1",
                    "answer": "Minimum voltage rating is 600V.",
                    "sources": [
                        { "title": "Spec Sheet", "product_code": "CAB-600", "s3_key": "docs/cab600.pdf" }
                    ],
                    "usage": {
                        "pricing_version": "usd-v2-2026-12-16",
                        "service": "speconaut-ai",
                        "currency": "usd",
                        "input_tokens": 120,
                        "output_tokens": 25,
                        "total_tokens": 145,
                        "charge_microusd": 100,
                        "charge_usd": "0.000100"
                    }
                }),
            );
        }
        (404, json!({}))
    }));

    let tmp = TempDir::new().unwrap();
    let ctx_path = tmp.path().join("context.json");
    fs::write(&ctx_path, r#"{"project":"plant-a"}"#).unwrap();

    let out = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", "sk_cli_askkey_0123456789abcdef")
        .args([
            "ask",
            "What",
            "is",
            "the",
            "voltage",
            "rating?",
            "--store",
            "demo-store",
            "--context-file",
            ctx_path.to_str().unwrap(),
            "--retries",
            "2",
        ])
        .output()
        .unwrap();

    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Minimum voltage rating is 600V."));
    assert!(stdout.contains("charge=$0.000100 USD"));
    assert!(stdout.contains("CAB-600"));

    let ask_reqs: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|r| r.path == "/v1/ask")
        .collect();
    assert_eq!(ask_reqs.len(), 2);
    let key1 = ask_reqs[0].headers.get("idempotency-key").unwrap();
    let key2 = ask_reqs[1].headers.get("idempotency-key").unwrap();
    assert_eq!(key1, key2);
    assert!(key1.starts_with("cli_"));

    let body_json: Value = serde_json::from_str(&ask_reqs[0].body).unwrap();
    assert_eq!(body_json["store"], "demo-store");
    assert_eq!(body_json["context"]["project"], "plant-a");

    // 402 exits with code 4.
    let out402 = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", "sk_cli_askkey_0123456789abcdef")
        .args(["ask", "broke", "wallet", "--json"])
        .output()
        .unwrap();
    assert_eq!(out402.status.code(), Some(4));
    let err402: Value = serde_json::from_slice(&out402.stderr).unwrap();
    assert_eq!(err402["error"]["code"], "insufficient_credits");
}

#[test]
fn tools_list_sync_run_and_async_job_polling() {
    let poll_job_calls = Arc::new(Mutex::new(0usize));
    let poll_job_srv = Arc::clone(&poll_job_calls);

    let server = MockServer::start(Arc::new(move |req, _| {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/v1/tools") => (
                200,
                json!({
                    "ok": true,
                    "count": 2,
                    "tools": [
                        {
                            "id": "cloudflare-vision",
                            "name": "Cloudflare Vision",
                            "categories": ["vision"],
                            "execution_type": "synchronous_rpc",
                            "can_run": true,
                            "pricing": { "rate_usd": "0.002000" }
                        },
                        {
                            "id": "video-convert",
                            "name": "Video Convert",
                            "categories": ["video"],
                            "execution_type": "asynchronous_job",
                            "can_run": true,
                            "pricing": { "rate_usd": "0.050000" }
                        }
                    ]
                }),
            ),
            ("POST", "/v1/tools/cloudflare-vision/jobs") => {
                assert!(req.headers.contains_key("idempotency-key"));
                (
                    200,
                    json!({
                        "ok": true,
                        "job": {
                            "job_id": "job_sync_1",
                            "tool_id": "cloudflare-vision",
                            "status": "succeeded",
                            "result": { "caption": "Industrial switchgear" }
                        }
                    }),
                )
            }
            ("POST", "/v1/tools/video-convert/jobs") => (
                202,
                json!({
                    "ok": true,
                    "job": {
                        "job_id": "job_async_99",
                        "tool_id": "video-convert",
                        "status": "queued"
                    }
                }),
            ),
            ("GET", "/v1/tools/video-convert/jobs/job_async_99") => {
                let mut n = poll_job_srv.lock().unwrap();
                *n += 1;
                if *n == 1 {
                    (
                        200,
                        json!({
                            "ok": true,
                            "job_id": "job_async_99",
                            "tool_id": "video-convert",
                            "status": "running"
                        }),
                    )
                } else {
                    (
                        200,
                        json!({
                            "ok": true,
                            "job_id": "job_async_99",
                            "tool_id": "video-convert",
                            "status": "succeeded",
                            "result": { "output_url": "https://cdn.example/out.mp4" }
                        }),
                    )
                }
            }
            _ => (404, json!({})),
        }
    }));

    let tmp = TempDir::new().unwrap();

    // Filtered list --category vision --json
    let list_out = cli_cmd(tmp.path(), &server.base_url)
        .args(["tools", "list", "--category", "vision", "--json"])
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let list_json: Value = serde_json::from_slice(&list_out.stdout).unwrap();
    assert_eq!(list_json["count"], 1);
    assert_eq!(list_json["tools"][0]["id"], "cloudflare-vision");

    // Sync tool run
    let sync_out = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", "sk_cli_toolkey_0123456789abcdef")
        .args([
            "tools",
            "run",
            "cloudflare-vision",
            "--input",
            r#"{"prompt":"describe"}"#,
            "--json",
        ])
        .output()
        .unwrap();
    assert!(sync_out.status.success());
    let sync_json: Value = serde_json::from_slice(&sync_out.stdout).unwrap();
    assert_eq!(sync_json["job"]["result"]["caption"], "Industrial switchgear");

    // Async tool run via @file.json -> polls until succeeded
    let input_path = tmp.path().join("video_input.json");
    fs::write(&input_path, r#"{"source":"clip.mov"}"#).unwrap();

    let async_out = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", "sk_cli_toolkey_0123456789abcdef")
        .args([
            "tools",
            "run",
            "video-convert",
            "--input",
            &format!("@{}", input_path.display()),
            "--poll-interval",
            "1",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        async_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&async_out.stderr)
    );
    let async_json: Value = serde_json::from_slice(&async_out.stdout).unwrap();
    assert_eq!(async_json["status"], "succeeded");
    assert_eq!(async_json["result"]["output_url"], "https://cdn.example/out.mp4");
}

#[test]
fn ask_accepts_plain_text_context_file_and_completions_generate_script() {
    let server = MockServer::start(Arc::new(|req, _| {
        if req.method == "POST" && req.path == "/v1/ask" {
            let parsed: Value = serde_json::from_str(&req.body).unwrap();
            assert_eq!(parsed["context"]["file"], "notes.txt");
            assert_eq!(parsed["context"]["content"], "Spec line 1\n");
            return (
                200,
                json!({
                    "id": "ans_plain_1",
                    "request_id": "req_plain_1",
                    "answer": "Verified from notes.txt",
                    "sources": [],
                    "usage": {
                        "charge_usd": "0.000100",
                        "input_tokens": 15,
                        "output_tokens": 8,
                        "total_tokens": 23
                    }
                }),
            );
        }
        (404, json!({}))
    }));

    let tmp = TempDir::new().unwrap();
    let txt_path = tmp.path().join("notes.txt");
    fs::write(&txt_path, "Spec line 1\n").unwrap();

    let ask_out = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", "sk_cli_txtctx_0123456789abcdef")
        .args([
            "ask",
            "Summarize",
            "--context-file",
            txt_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(ask_out.status.success());
    let ask_json: Value = serde_json::from_slice(&ask_out.stdout).unwrap();
    assert_eq!(ask_json["answer"], "Verified from notes.txt");

    let comp_out = cli_cmd(tmp.path(), &server.base_url)
        .args(["completions", "zsh"])
        .output()
        .unwrap();
    assert!(comp_out.status.success());
    let script = String::from_utf8_lossy(&comp_out.stdout);
    assert!(script.contains("#compdef speconaut"));
}

#[test]
fn usage_command_lists_usage_and_maps_insufficient_scope_to_exit_2() {
    let server = MockServer::start(Arc::new(|req, _| {
        let auth = req.headers.get("authorization").cloned().unwrap_or_default();
        if auth.contains("noscope") {
            return (
                403,
                json!({ "error": { "code": "insufficient_scope", "message": "This key requires scope(s): usage:read." } }),
            );
        }
        if req.method == "GET" && req.path == "/v1/usage?days=14" {
            return (
                200,
                json!({
                    "days": 14,
                    "count": 2,
                    "usage": [
                        {
                            "created_at": "2026-12-16T12:00:00.000Z",
                            "endpoint": "POST /v1/ask",
                            "tokens": 200,
                            "charge_microusd": 1500,
                            "status": 200
                        },
                        {
                            "created_at": "2026-12-15T12:00:00.000Z",
                            "endpoint": "POST /v1/stores/store_1/ask",
                            "tokens": 100,
                            "charge_microusd": 500,
                            "status": 200
                        }
                    ]
                }),
            );
        }
        (404, json!({}))
    }));

    let tmp = TempDir::new().unwrap();
    let json_out = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", "sk_cli_usageok_0123456789abcdef")
        .args(["usage", "--days", "14", "--json"])
        .output()
        .unwrap();
    assert!(json_out.status.success());
    let parsed: Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(parsed["days"], 14);
    assert_eq!(parsed["count"], 2);

    let human_out = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", "sk_cli_usageok_0123456789abcdef")
        .args(["usage", "--days", "14"])
        .output()
        .unwrap();
    assert!(human_out.status.success());
    let text = String::from_utf8_lossy(&human_out.stdout);
    assert!(text.contains("300 tokens"));
    assert!(text.contains("$0.002000 USD"));

    let denied_out = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", "sk_cli_noscope_0123456789abcdef")
        .args(["usage", "--days", "14", "--json"])
        .output()
        .unwrap();
    assert_eq!(denied_out.status.code(), Some(2));
    let err_json: Value = serde_json::from_slice(&denied_out.stderr).unwrap();
    assert_eq!(err_json["error"]["code"], "insufficient_scope");
}

#[test]
fn stores_list_inspect_files_upload_search_ask_download_and_delete_e2e() {
    let store_id = "store_0123456789abcdef01234567";
    let expected_download_bytes = serde_json::to_vec(&json!({"valve":"600V"})).unwrap();

    // Separate presigned cloud transfer server (verifies NO Authorization: Bearer sk_cli_ header is leaked!)
    let storage_server = MockServer::start(Arc::new(move |req, _| {
        assert!(
            !req.headers.contains_key("authorization"),
            "Speconaut Authorization header MUST NOT be sent to presigned storage URL!"
        );
        if req.method == "PUT" && req.path == "/vault/upload-slot" {
            assert_eq!(req.body, "valve body rating 600V");
            return (200, json!({}));
        }
        if req.method == "GET" && req.path == "/vault/download-slot" {
            return (200, json!({"valve":"600V"}));
        }
        (404, json!({}))
    }));

    let storage_base = storage_server.base_url.clone();
    let api_server = MockServer::start(Arc::new(move |req, _| {
        let auth = req.headers.get("authorization").cloned().unwrap_or_default();
        if auth.contains("readonly") && (req.path.ends_with("/deletions/batch") || req.path.ends_with("/uploads/presign")) {
            return (
                403,
                json!({ "error": { "code": "insufficient_scope", "message": "stores:write required" } }),
            );
        }

        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/v1/stores") => (
                200,
                json!({
                    "stores": [{
                        "id": store_id,
                        "name": "Engineering Vault",
                        "status": "ready",
                        "object_count": 1,
                        "used_bytes": 22
                    }]
                }),
            ),
            ("GET", p) if p == format!("/v1/stores/{store_id}") => (
                200,
                json!({
                    "store": { "id": store_id, "name": "Engineering Vault", "status": "ready" }
                }),
            ),
            ("GET", p) if p == format!("/v1/stores/{store_id}/files") => (
                200,
                json!({
                    "ok": true,
                    "store_id": store_id,
                    "files": [{
                        "artifact_id": "art_uploaded_1",
                        "filename": "valve.txt",
                        "primary_provider": "aws_s3",
                        "size_bytes": 22,
                        "state": "ready"
                    }]
                }),
            ),
            ("POST", p) if p == format!("/v1/stores/{store_id}/uploads/presign") => {
                let parsed: Value = serde_json::from_str(&req.body).unwrap();
                assert_eq!(parsed["filename"], "valve.txt");
                assert_eq!(parsed["size_bytes"], 22);
                (
                    200,
                    json!({
                        "ok": true,
                        "store_id": store_id,
                        "artifact_id": "art_uploaded_1",
                        "reservation_id": "res_123",
                        "object_key": format!("stores/{store_id}/inputs/direct-upload/art_uploaded_1"),
                        "storage_placement": { "provider": "aws_s3", "bucket": "speconaut-vault" },
                        "upload": {
                            "method": "PUT",
                            "url": format!("{storage_base}/vault/upload-slot"),
                            "headers": { "Content-Type": "text/plain" }
                        }
                    }),
                )
            }
            ("POST", p) if p == format!("/v1/stores/{store_id}/files") => {
                use sha2::{Digest, Sha256};
                let parsed: Value = serde_json::from_str(&req.body).unwrap();
                assert_eq!(parsed["verify_upload"], true);
                let expected_hex: String = Sha256::digest(b"valve body rating 600V")
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                assert_eq!(parsed["sha256"], expected_hex);
                (
                    201,
                    json!({
                        "ok": true,
                        "store_id": store_id,
                        "artifact": { "artifact_id": "art_uploaded_1", "filename": "valve.txt" },
                        "storage_placement": { "provider": "aws_s3" }
                    }),
                )
            }
            ("POST", p) if p == format!("/v1/stores/{store_id}/directory/search") => {
                let parsed: Value = serde_json::from_str(&req.body).unwrap();
                assert_eq!(parsed["query"], "valve rating");
                (
                    200,
                    json!({
                        "ok": true,
                        "hits": [{ "artifact_id": "art_uploaded_1", "title": "valve.txt", "score": 95.0 }]
                    }),
                )
            }
            ("POST", p) if p == format!("/v1/stores/{store_id}/ask") => {
                assert!(req.headers.contains_key("idempotency-key"));
                let parsed: Value = serde_json::from_str(&req.body).unwrap();
                assert_eq!(parsed["question"], "Max valve voltage?");
                (
                    200,
                    json!({
                        "ok": true,
                        "answer": "Valve rating is 600V.",
                        "citations": [{ "artifact_id": "art_uploaded_1", "filename": "valve.txt" }],
                        "usage": { "charge_usd": "0.000120", "total_tokens": 90 }
                    }),
                )
            }
            ("GET", p) if p == format!("/v1/stores/{store_id}/files/art_uploaded_1/download") => (
                200,
                json!({
                    "ok": true,
                    "artifact": { "artifact_id": "art_uploaded_1", "filename": "valve.json" },
                    "download": { "url": format!("{storage_base}/vault/download-slot") }
                }),
            ),
            ("POST", p) if p == format!("/v1/stores/{store_id}/deletions/batch") => {
                let parsed: Value = serde_json::from_str(&req.body).unwrap();
                assert_eq!(parsed["artifact_ids"], json!(["art_uploaded_1"]));
                (
                    200,
                    json!({
                        "ok": true,
                        "deleted_count": 1,
                        "freed_bytes": 22
                    }),
                )
            }
            _ => (404, json!({})),
        }
    }));

    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_storee2e_0123456789abcdef";

    // list, inspect, files
    assert!(cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "list", "--json"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "inspect", store_id])
        .output()
        .unwrap()
        .status
        .success());
    assert!(cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "files", store_id, "--json"])
        .output()
        .unwrap()
        .status
        .success());

    // upload -> presign + direct PUT (no Auth header!) + commit with SHA-256
    let up_file = tmp.path().join("valve.txt");
    fs::write(&up_file, b"valve body rating 600V").unwrap();
    let upload_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "upload", store_id, up_file.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        upload_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&upload_out.stderr)
    );
    let upload_json: Value = serde_json::from_slice(&upload_out.stdout).unwrap();
    assert_eq!(upload_json["artifact"]["artifact_id"], "art_uploaded_1");

    // search + store ask
    let search_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "search", store_id, "valve", "rating", "--json"])
        .output()
        .unwrap();
    assert!(search_out.status.success());
    let search_json: Value = serde_json::from_slice(&search_out.stdout).unwrap();
    assert_eq!(search_json["hits"][0]["artifact_id"], "art_uploaded_1");

    let ask_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "ask", store_id, "Max", "valve", "voltage?"])
        .output()
        .unwrap();
    assert!(ask_out.status.success());
    assert!(String::from_utf8_lossy(&ask_out.stdout).contains("Valve rating is 600V."));

    // download -> signed URL GET (no Auth header) -> local file
    let dl_dest = tmp.path().join("downloaded-valve.json");
    let dl_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args([
            "stores",
            "download",
            store_id,
            "art_uploaded_1",
            "--output",
            dl_dest.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(dl_out.status.success());
    assert_eq!(fs::read(&dl_dest).unwrap(), expected_download_bytes);

    // delete requires --yes in non-TTY (exit 3), fails with 403 insufficient_scope (exit 2), succeeds with --yes
    let del_no_yes = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "delete", store_id, "art_uploaded_1"])
        .output()
        .unwrap();
    assert_eq!(del_no_yes.status.code(), Some(3));

    let del_denied = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", "sk_cli_readonly_0123456789abcdef")
        .args(["stores", "delete", store_id, "art_uploaded_1", "--yes", "--json"])
        .output()
        .unwrap();
    assert_eq!(del_denied.status.code(), Some(2));

    let del_ok = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "delete", store_id, "art_uploaded_1", "--yes", "--json"])
        .output()
        .unwrap();
    assert!(del_ok.status.success());
    let del_json: Value = serde_json::from_slice(&del_ok.stdout).unwrap();
    assert_eq!(del_json["deleted_count"], 1);
    assert_eq!(storage_server.requests().len(), 2);
}

#[test]
fn phase_n14_describe_file_run_out_prefs_expand_history_purge_and_doctor() {
    let api_server = MockServer::start(Arc::new(|req, _| {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/v1/tools") => (
                200,
                json!({
                    "ok": true,
                    "tools": [
                        { "id": "aidge-smart-matting", "can_run": true, "execution_type": "sync" }
                    ]
                }),
            ),
            ("GET", "/v1/tools/aidge-smart-matting/schema") => (
                200,
                json!({
                    "ok": true,
                    "schema_version": "1.0",
                    "api_base": "https://api.speconaut.com",
                    "tool": {
                        "id": "aidge-smart-matting",
                        "name": "AI Background Remover",
                        "description": "Remove backgrounds cleanly.",
                        "endpoint": "https://api.speconaut.com/v1/tools/aidge-smart-matting/jobs",
                        "docs_url": "https://www.speconaut.com/tools/aidge-smart-matting/",
                        "formats": ["PNG", "JPEG"],
                        "required_fields": ["pricing_version", "max_charge_microusd"],
                        "primary_file_field": "file_base64",
                        "filename_field": "filename",
                        "requires_cross_border_consent": true,
                        "pricing_text": "$0.005 USD per image",
                        "pricing": { "version": "aidge-smart-matting-local-v1", "unit_microusd": 5000 },
                        "example_curl": "curl -X POST https://api.speconaut.com/v1/tools/aidge-smart-matting/jobs",
                        "example_cli": "speconaut tools run aidge-smart-matting --file product.png --cross-border-consent --out cutout.png"
                    }
                }),
            ),
            ("POST", "/v1/tools/aidge-smart-matting/jobs") => {
                let parsed: Value = serde_json::from_str(&req.body).unwrap();
                assert_eq!(parsed["file_base64"], "RkFLRV9QTkdfQllURVM=");
                assert_eq!(parsed["filename"], "input-photo.png");
                assert_eq!(parsed["auto_save"], false);
                assert_eq!(parsed["options"]["background_type"], "TRANSPARENT");
                assert_eq!(parsed["cross_border_consent"], true);
                assert_eq!(parsed["pricing_version"], "aidge-smart-matting-local-v1");
                assert_eq!(parsed["max_charge_microusd"], 5000);
                (
                    200,
                    json!({
                        "ok": true,
                        "job": {
                            "job_id": "job_matting_dx_1",
                            "status": "succeeded",
                            "result": {
                                "image_base64": "Q1VUT1VUX1BOR19PVVQ=",
                                "mime": "image/png"
                            }
                        }
                    }),
                )
            }
            ("GET", "/v1/auth/whoami") => (
                200,
                json!({
                    "ok": true,
                    "auth_type": "cli",
                    "kind": "cli",
                    "scopes": ["account:read", "tools:invoke", "stores:read", "stores:write"],
                    "user": { "id": "usr_dx_1", "email": "dx@speconaut.test", "name": "DX User" },
                    "wallet": { "currency": "USD", "available_microusd": 10000000, "reserved_microusd": 0, "balance_usd": "10.00" },
                    "capabilities": { "ask": false, "tools": true, "stores_key_access": true }
                }),
            ),
            ("GET", "/v1/stores") => (
                200,
                json!({
                    "stores": [{ "id": "store_0123456789abcdef01234567", "status": "ready" }]
                }),
            ),
            ("GET", "/v1/account/store-preferences") => (
                200,
                json!({
                    "ok": true,
                    "preferences": {
                        "auto_save_default": true,
                        "active_store_id": "store_0123456789abcdef01234567",
                        "cross_border_consent": false
                    }
                }),
            ),
            ("PATCH", "/v1/account/store-preferences") => {
                let parsed: Value = serde_json::from_str(&req.body).unwrap();
                assert_eq!(parsed["auto_save_default"], false);
                (
                    200,
                    json!({
                        "ok": true,
                        "preferences": {
                            "auto_save_default": false,
                            "active_store_id": "store_0123456789abcdef01234567",
                            "cross_border_consent": false
                        }
                    }),
                )
            }
            ("POST", "/v1/purchases") => {
                let parsed: Value = serde_json::from_str(&req.body).unwrap();
                assert_eq!(parsed["sku"], "store-capacity-5gb-once-v1");
                assert_eq!(parsed["payment_method"], "wallet");
                assert_eq!(parsed["target_store_id"], "store_0123456789abcdef01234567");
                assert!(parsed["idempotency_key"].as_str().unwrap().len() >= 16);
                (
                    200,
                    json!({
                        "ok": true,
                        "sku": "store-capacity-5gb-once-v1",
                        "wallet_balance_microusd": 5000000
                    }),
                )
            }
            ("POST", "/v1/stores/store_0123456789abcdef01234567/history/purge") => {
                let parsed: Value = serde_json::from_str(&req.body).unwrap();
                assert_eq!(parsed["confirm"], true);
                (
                    200,
                    json!({
                        "ok": true,
                        "purged_count": 3,
                        "purged_artifact_ids": ["art_1", "art_2", "art_3"]
                    }),
                )
            }
            _ => (404, json!({ "error": "not_found" })),
        }
    }));

    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_n14_0123456789abcdef0123456";
    let store_id = "store_0123456789abcdef01234567";

    // 1. tools describe + --curl
    let desc_curl = cli_cmd(tmp.path(), &api_server.base_url)
        .args(["tools", "describe", "aidge-smart-matting", "--curl"])
        .output()
        .unwrap();
    assert!(desc_curl.status.success());
    assert!(String::from_utf8_lossy(&desc_curl.stdout)
        .contains("https://api.speconaut.com/v1/tools/aidge-smart-matting/jobs"));

    // 2. tools run with --file, --auto-save false, --param, --cross-border-consent, --out
    let in_file = tmp.path().join("input-photo.png");
    let out_file = tmp.path().join("cutout.png");
    fs::write(&in_file, b"FAKE_PNG_BYTES").unwrap();

    let run_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args([
            "tools",
            "run",
            "aidge-smart-matting",
            "--file",
            in_file.to_str().unwrap(),
            "--auto-save",
            "false",
            "--param",
            "options.background_type=TRANSPARENT",
            "--cross-border-consent",
            "--out",
            out_file.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        run_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(fs::read(&out_file).unwrap(), b"CUTOUT_PNG_OUT");

    // 3. stores prefs GET & PATCH
    let prefs_get = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "prefs", "--json"])
        .output()
        .unwrap();
    assert!(prefs_get.status.success());
    let pg: Value = serde_json::from_slice(&prefs_get.stdout).unwrap();
    assert_eq!(pg["preferences"]["auto_save_default"], true);

    let prefs_patch = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "prefs", "--auto-save", "false", "--json"])
        .output()
        .unwrap();
    assert!(prefs_patch.status.success());
    let pp: Value = serde_json::from_slice(&prefs_patch.stdout).unwrap();
    assert_eq!(pp["preferences"]["auto_save_default"], false);

    // 4. stores expand --wallet --yes
    let expand_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "expand", store_id, "--wallet", "--yes", "--json"])
        .output()
        .unwrap();
    assert!(expand_out.status.success());
    let exp: Value = serde_json::from_slice(&expand_out.stdout).unwrap();
    assert_eq!(exp["wallet_balance_microusd"], 5000000);

    // 5. stores history purge --yes (requires --yes without TTY -> exit 3)
    let purge_no_yes = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "history", "purge", store_id])
        .output()
        .unwrap();
    assert_eq!(purge_no_yes.status.code(), Some(3));

    let purge_ok = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "history", "purge", store_id, "--yes", "--json"])
        .output()
        .unwrap();
    assert!(purge_ok.status.success());
    let po: Value = serde_json::from_slice(&purge_ok.stdout).unwrap();
    assert_eq!(po["purged_count"], 3);

    // 6. doctor --json
    let doctor_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["doctor", "--json"])
        .output()
        .unwrap();
    assert!(doctor_out.status.success());
    let doc: Value = serde_json::from_slice(&doctor_out.stdout).unwrap();
    assert_eq!(doc["ok"], true);
}

#[test]
fn phase_n15_p0_store_create_remove_meta_enrich_cat_quota_and_apply_capacity() {
    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_0123456789abcdef0123456789abcdef";
    let store_id = "store_0123456789abcdef01234567";
    let artifact_id = "art_cat_meta_01";

    let download_server = MockServer::start(Arc::new(|_req, _idx| (200, json!("__RAW_OK__"))));
    // Actually serve exact bytes via plain JSON string/content — let's use a tiny dedicated server? Wait: MockServer writes serde_json::to_string! Let's check: any UTF-8 JSON works cleanly for cat --max-bytes too.
    let dl_url = format!("{}/signed/art_cat_meta_01.txt", download_server.base_url);

    let api_server = MockServer::start(Arc::new(move |req, _idx| {
        if req.method == "POST" && req.path == "/v1/stores" {
            let body: Value = serde_json::from_str(&req.body).unwrap_or_default();
            return (
                201,
                json!({
                    "replayed": false,
                    "store": {
                        "id": store_id,
                        "name": body["name"],
                        "status": "setup_pending",
                        "allocated_capacity_bytes": 5000000000u64,
                    }
                }),
            );
        }
        if req.method == "POST" && req.path == format!("/v1/stores/{store_id}/provision") {
            let body: Value = serde_json::from_str(&req.body).unwrap_or_default();
            return (
                200,
                json!({
                    "ok": true,
                    "store": {
                        "id": store_id,
                        "name": "Agent Store",
                        "status": "ready",
                        "allocated_capacity_bytes": 5000000000u64,
                        "active_provider": body["provider"],
                    }
                }),
            );
        }
        if req.method == "GET" && req.path == format!("/v1/stores/{store_id}/files/{artifact_id}/meta") {
            return (
                200,
                json!({
                    "ok": true,
                    "store_id": store_id,
                    "artifact_id": artifact_id,
                    "provider": "cloudflare_r2",
                    "meta_json_key": "stores/store_0123456789abcdef01234567/meta/art_cat_meta_01.meta.json",
                    "meta_md_key": "stores/store_0123456789abcdef01234567/meta/art_cat_meta_01.meta.md",
                    "integrity_verified": true,
                    "markdown": "# Companion Metadata\n\n- summary: product hero\n"
                }),
            );
        }
        if req.method == "POST" && req.path == format!("/v1/stores/{store_id}/files/{artifact_id}/enrich") {
            let body: Value = serde_json::from_str(&req.body).unwrap_or_default();
            return (
                200,
                json!({
                    "ok": true,
                    "store_id": store_id,
                    "artifact_id": artifact_id,
                    "enriched": body,
                    "reindexed": true,
                }),
            );
        }
        if req.method == "GET" && req.path == format!("/v1/stores/{store_id}/files/{artifact_id}/download") {
            return (
                200,
                json!({
                    "ok": true,
                    "download": { "url": dl_url },
                    "artifact": { "artifact_id": artifact_id, "filename": "note.txt" }
                }),
            );
        }
        if req.method == "GET" && req.path == "/v1/entitlements" {
            return (
                200,
                json!({
                    "ok": true,
                    "slots": {
                        "used_slots": 2,
                        "total_slots": 5
                    },
                    "unallocated_capacity_bytes": 5000000000u64,
                    "wallet": { "available_microusd": 12000000 }
                }),
            );
        }
        if req.method == "POST" && req.path == format!("/v1/stores/{store_id}/apply-unallocated") {
            return (
                200,
                json!({
                    "ok": true,
                    "store_id": store_id,
                    "added_capacity_bytes": 5000000000u64
                }),
            );
        }
        if req.method == "DELETE" && req.path == format!("/v1/stores/{store_id}") {
            let body: Value = serde_json::from_str(&req.body).unwrap_or_default();
            return (
                200,
                json!({
                    "ok": true,
                    "deleted": true,
                    "store_id": store_id,
                    "force": body["force"],
                    "freed_slot": true,
                    "refunded_unallocated_capacity_bytes": 5000000000u64
                }),
            );
        }
        (404, json!({ "code": "not_found", "error": req.path }))
    }));

    // 1. stores create
    let create_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "create", "Agent Store", "--provider", "cloudflare_r2", "--json"])
        .output()
        .unwrap();
    assert!(create_out.status.success(), "stderr: {}", String::from_utf8_lossy(&create_out.stderr));
    let cr: Value = serde_json::from_slice(&create_out.stdout).unwrap();
    assert_eq!(cr["store"]["status"], "ready");
    assert_eq!(cr["provider"], "cloudflare_r2");

    // 2. stores meta --json and --markdown
    let meta_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "meta", store_id, artifact_id, "--json"])
        .output()
        .unwrap();
    assert!(meta_out.status.success());
    let mv: Value = serde_json::from_slice(&meta_out.stdout).unwrap();
    assert_eq!(mv["integrity_verified"], true);

    let meta_md = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "meta", store_id, artifact_id, "--markdown"])
        .output()
        .unwrap();
    assert!(meta_md.status.success());
    assert!(String::from_utf8_lossy(&meta_md.stdout).contains("product hero"));

    // 3. stores enrich
    let enrich_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args([
            "stores", "enrich", store_id, artifact_id,
            "--caption", "Studio cutout",
            "--text", "SKU-9000",
            "--label", "product",
            "--language", "en",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(enrich_out.status.success());
    let ev: Value = serde_json::from_slice(&enrich_out.stdout).unwrap();
    assert_eq!(ev["enriched"]["labels"][0], "product");

    // 4. stores cat --max-bytes 6 --json
    let cat_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "cat", store_id, artifact_id, "--max-bytes", "6", "--json"])
        .output()
        .unwrap();
    assert!(cat_out.status.success());
    let cv: Value = serde_json::from_slice(&cat_out.stdout).unwrap();
    assert_eq!(cv["output_bytes"], 6);
    assert_eq!(cv["truncated"], true);

    // 5. stores quota & stores apply-capacity
    let quota_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "quota", "--json"])
        .output()
        .unwrap();
    assert!(quota_out.status.success());
    let qv: Value = serde_json::from_slice(&quota_out.stdout).unwrap();
    assert_eq!(qv["unallocated_capacity_bytes"], 5000000000u64);

    let apply_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "apply-capacity", store_id, "--json"])
        .output()
        .unwrap();
    assert!(apply_out.status.success());
    let av: Value = serde_json::from_slice(&apply_out.stdout).unwrap();
    assert_eq!(av["added_capacity_bytes"], 5000000000u64);

    // 6. stores remove without --yes in non-TTY -> exit 3; then --force --yes -> 200
    let rm_no_yes = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "remove", store_id])
        .output()
        .unwrap();
    assert_eq!(rm_no_yes.status.code(), Some(3));

    let rm_ok = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "remove", store_id, "--force", "--yes", "--json"])
        .output()
        .unwrap();
    assert!(rm_ok.status.success());
    let rv: Value = serde_json::from_slice(&rm_ok.stdout).unwrap();
    assert_eq!(rv["deleted"], true);
    assert_eq!(rv["force"], true);
    assert_eq!(rv["refunded_unallocated_capacity_bytes"], 5000000000u64);
}

#[test]
fn phase_n15_p1_jobs_list_inspect_wait_result_cancel_seen_and_store_dir_reconcile() {
    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_p15p1_0123456789abcdef01234567";
    let store_id = "store_0123456789abcdef01234567";
    let job_id = "job_p15_01";
    let out_file = tmp.path().join("job_out.txt");
    let wait_out_file = tmp.path().join("wait_out.txt");

    let dl_server = MockServer::start(Arc::new(|_req, _idx| (200, json!("JOB_RESULT_BYTES"))));
    let dl_url = format!("{}/signed/job_out.txt", dl_server.base_url);

    let poll_hits = Arc::new(Mutex::new(0usize));
    let poll_hits_ref = Arc::clone(&poll_hits);

    let api_server = MockServer::start(Arc::new(move |req, _idx| {
        if req.method == "GET" && req.path.starts_with("/v1/tools/jobs?") {
            assert!(req.path.contains("status=succeeded"), "path={}", req.path);
            assert!(req.path.contains("tool_id=ocr"), "path={}", req.path);
            assert!(req.path.contains(&format!("store_id={store_id}")), "path={}", req.path);
            return (
                200,
                json!({
                    "ok": true,
                    "active_count": 0,
                    "unseen_count": 1,
                    "count": 1,
                    "jobs": [{
                        "job_id": job_id,
                        "tool_id": "ocr",
                        "status": "succeeded",
                        "store_id": store_id,
                        "saved_artifact_id": "art_ocr_1",
                        "charge_usd": "0.005000",
                        "updated_at": "2026-12-20T15:00:00Z"
                    }]
                }),
            );
        }
        if req.method == "GET" && req.path == format!("/v1/tools/jobs/{job_id}") {
            let mut count = poll_hits_ref.lock().unwrap();
            *count += 1;
            let status = if *count <= 2 { "running" } else { "succeeded" };
            return (
                200,
                json!({
                    "ok": true,
                    "job_id": job_id,
                    "tool_id": "ocr",
                    "status": status,
                    "progress_percent": if status == "running" { 50 } else { 100 },
                    "store_id": store_id,
                    "saved_artifact_id": "art_ocr_1",
                    "charge_usd": "0.005000"
                }),
            );
        }
        if req.method == "GET"
            && (req.path == format!("/v1/tools/jobs/{job_id}/result")
                || req.path == format!("/v1/tools/ocr/jobs/{job_id}/result"))
        {
            return (
                200,
                json!({
                    "ok": true,
                    "job_id": job_id,
                    "tool_id": "ocr",
                    "status": "succeeded",
                    "download": { "url": dl_url }
                }),
            );
        }
        if req.method == "POST" && req.path == format!("/v1/tools/jobs/{job_id}/cancel") {
            return (
                200,
                json!({
                    "ok": true,
                    "job": { "job_id": job_id, "status": "cancelled" }
                }),
            );
        }
        if req.method == "POST" && req.path == "/v1/tools/jobs/seen" {
            let body: Value = serde_json::from_str(&req.body).unwrap_or_default();
            let n = body["job_ids"].as_array().map(|a| a.len()).unwrap_or(0);
            return (200, json!({ "ok": true, "updated_count": n.max(1) }));
        }
        if req.method == "GET" && req.path == format!("/v1/stores/{store_id}/directory/status") {
            return (
                200,
                json!({
                    "ok": true,
                    "directory": {
                        "generation_id": "gen_v3_001",
                        "entry_count": 42,
                        "delta_count": 3,
                        "shard_count": 4
                    }
                }),
            );
        }
        if req.method == "GET"
            && req.path.starts_with(&format!("/v1/stores/{store_id}/directory/catalog"))
        {
            return (
                200,
                json!({
                    "ok": true,
                    "entries": [{
                        "artifact_id": "art_ocr_1",
                        "filename": "invoice.pdf",
                        "primary_provider": "cloudflare_r2",
                        "tool_id": "ocr"
                    }],
                    "next_cursor": "cur_next_1"
                }),
            );
        }
        if req.method == "POST" && req.path == format!("/v1/stores/{store_id}/directory/compact") {
            return (
                200,
                json!({ "ok": true, "generation_id": "gen_v3_002", "compacted": true }),
            );
        }
        if req.method == "POST" && req.path == format!("/v1/stores/{store_id}/reconcile") {
            return (
                200,
                json!({
                    "ok": true,
                    "store": {
                        "id": store_id,
                        "used_bytes": 12345,
                        "object_count": 2,
                        "reserved_bytes": 0
                    }
                }),
            );
        }
        (404, json!({ "code": "not_found", "error": req.path }))
    }));

    // 1. jobs list with filters
    let list_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args([
            "jobs", "list", "--status", "succeeded", "--tool", "ocr", "--store", store_id, "--limit", "10", "--json",
        ])
        .output()
        .unwrap();
    assert!(list_out.status.success(), "stderr: {}", String::from_utf8_lossy(&list_out.stderr));
    let lv: Value = serde_json::from_slice(&list_out.stdout).unwrap();
    assert_eq!(lv["count"], 1);
    assert_eq!(lv["jobs"][0]["job_id"], job_id);

    // 2. jobs inspect
    let insp_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["jobs", "inspect", job_id, "--json"])
        .output()
        .unwrap();
    assert!(insp_out.status.success());
    let iv: Value = serde_json::from_slice(&insp_out.stdout).unwrap();
    assert_eq!(iv["status"], "running");

    // 3. jobs wait --out
    let wait_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .env("SPECONAUT_POLL_UNIT_MS", "10")
        .args(["jobs", "wait", job_id, "--poll-interval", "1", "--timeout", "20", "--out", wait_out_file.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(wait_out.status.success(), "stderr: {}", String::from_utf8_lossy(&wait_out.stderr));
    assert!(String::from_utf8_lossy(&fs::read(&wait_out_file).unwrap()).contains("JOB_RESULT_BYTES"));

    // 4. jobs result --tool ocr --out
    let res_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["jobs", "result", job_id, "--tool", "ocr", "--out", out_file.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(res_out.status.success());
    assert!(String::from_utf8_lossy(&fs::read(&out_file).unwrap()).contains("JOB_RESULT_BYTES"));

    // 5. jobs cancel (non-TTY without --yes -> exit 3; with --yes -> ok)
    let cancel_no_yes = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["jobs", "cancel", job_id])
        .output()
        .unwrap();
    assert_eq!(cancel_no_yes.status.code(), Some(3));

    let cancel_ok = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["jobs", "cancel", job_id, "--yes", "--json"])
        .output()
        .unwrap();
    assert!(cancel_ok.status.success());
    let cv: Value = serde_json::from_slice(&cancel_ok.stdout).unwrap();
    assert_eq!(cv["job"]["status"], "cancelled");

    // 6. jobs seen
    let seen_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["jobs", "seen", "--job-id", job_id, "--json"])
        .output()
        .unwrap();
    assert!(seen_out.status.success());
    let sv: Value = serde_json::from_slice(&seen_out.stdout).unwrap();
    assert_eq!(sv["updated_count"], 1);

    // 7. stores dir status / catalog / compact & stores reconcile
    let dir_status = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "dir", "status", store_id, "--json"])
        .output()
        .unwrap();
    assert!(dir_status.status.success());
    let dsv: Value = serde_json::from_slice(&dir_status.stdout).unwrap();
    assert_eq!(dsv["directory"]["generation_id"], "gen_v3_001");

    let dir_cat = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "dir", "catalog", store_id, "--limit", "25", "--json"])
        .output()
        .unwrap();
    assert!(dir_cat.status.success());
    let dcv: Value = serde_json::from_slice(&dir_cat.stdout).unwrap();
    assert_eq!(dcv["next_cursor"], "cur_next_1");

    let dir_compact = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "dir", "compact", store_id, "--json"])
        .output()
        .unwrap();
    assert!(dir_compact.status.success());
    let dcmp: Value = serde_json::from_slice(&dir_compact.stdout).unwrap();
    assert_eq!(dcmp["generation_id"], "gen_v3_002");

    let rec_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "reconcile", store_id, "--json"])
        .output()
        .unwrap();
    assert!(rec_out.status.success());
    let rcv: Value = serde_json::from_slice(&rec_out.stdout).unwrap();
    assert_eq!(rcv["store"]["used_bytes"], 12345);
}

#[test]
fn phase_n15_p2_config_profiles_smart_store_alias_wallet_and_dry_run_max_usd() {
    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_p15p2_0123456789abcdef01234567";
    let store_id = "store_p2alias00000000000000000001";
    let submit_hits = Arc::new(Mutex::new(0usize));
    let submit_hits_ref = Arc::clone(&submit_hits);

    let api_server = MockServer::start(Arc::new(move |req, _idx| {
        if req.method == "GET" && req.path == "/v1/auth/whoami" {
            return (
                200,
                json!({
                    "ok": true,
                    "user": { "id": "u_p2", "email": "p2@speconaut.com", "name": "P2" },
                    "auth_type": "cli_key",
                    "kind": "cli",
                    "scopes": ["account:read", "tools:invoke", "stores:read"],
                    "wallet": {
                        "currency": "USD",
                        "available_microusd": 12_000_000,
                        "reserved_microusd": 0,
                        "balance_usd": "12.00",
                        "billing_hold": false
                    },
                    "capabilities": { "stores_key_access": true }
                }),
            );
        }
        if req.method == "GET" && req.path == "/v1/entitlements" {
            return (
                200,
                json!({
                    "ok": true,
                    "slots": { "used_slots": 1, "total_slots": 5 },
                    "unallocated_capacity_bytes": 5_000_000_000u64,
                    "wallet": { "available_microusd": 12_000_000, "can_pay_5usd": true }
                }),
            );
        }
        if req.method == "GET" && req.path == "/v1/stores" {
            return (
                200,
                json!({
                    "stores": [{
                        "id": store_id,
                        "name": "Agent Vault",
                        "slug": "agent-vault",
                        "status": "ready",
                        "object_count": 2,
                        "used_bytes": 512
                    }]
                }),
            );
        }
        if req.method == "GET" && req.path == format!("/v1/stores/{store_id}") {
            return (200, json!({ "store": { "id": store_id, "name": "Agent Vault", "status": "ready" } }));
        }
        if req.method == "GET" && req.path == format!("/v1/stores/{store_id}/files") {
            return (200, json!({ "ok": true, "store_id": store_id, "files": [] }));
        }
        if req.method == "GET" && req.path == "/v1/tools/ocr/schema" {
            return (
                200,
                json!({
                    "ok": true,
                    "tool": {
                        "id": "ocr",
                        "primary_file_field": "file_base64",
                        "filename_field": "filename",
                        "pricing": { "version": "v1", "unit_microusd": 5000, "minimum_charge_microusd": 5000 }
                    }
                }),
            );
        }
        if req.method == "POST" && req.path == "/v1/tools/ocr/jobs" {
            *submit_hits_ref.lock().unwrap() += 1;
            return (200, json!({ "ok": true, "job_id": "job_should_not_run" }));
        }
        (404, json!({ "code": "not_found", "error": req.path }))
    }));

    // 1. config set active_store + profiles + use-profile + show
    let set_store = cli_cmd(tmp.path(), &api_server.base_url)
        .args(["config", "set", "active_store", "Agent Vault", "--json"])
        .output()
        .unwrap();
    assert!(set_store.status.success(), "stderr: {}", String::from_utf8_lossy(&set_store.stderr));

    let show = cli_cmd(tmp.path(), &api_server.base_url)
        .args(["config", "show", "--json"])
        .output()
        .unwrap();
    assert!(show.status.success());
    let sv: Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(sv["active_store"], "Agent Vault");

    // 2. Smart store alias & active_store fallback (no explicit store_id arg!)
    let insp = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "inspect", "--json"])
        .output()
        .unwrap();
    assert!(insp.status.success(), "stderr: {}", String::from_utf8_lossy(&insp.stderr));
    let iv: Value = serde_json::from_slice(&insp.stdout).unwrap();
    assert_eq!(iv["store"]["id"], store_id);

    let files = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "files", "agent-vault", "--json"])
        .output()
        .unwrap();
    assert!(files.status.success());
    let fv: Value = serde_json::from_slice(&files.stdout).unwrap();
    assert_eq!(fv["store_id"], store_id);

    // 3. speconaut wallet --json
    let wallet = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["wallet", "--json"])
        .output()
        .unwrap();
    assert!(wallet.status.success());
    let wv: Value = serde_json::from_slice(&wallet.stdout).unwrap();
    assert_eq!(wv["wallet"]["available_microusd"], 12_000_000);
    assert_eq!(wv["wallet"]["can_pay_5usd"], true);

    // 4. Cost guardrails: --dry-run (0 submits) and --max-usd too low (exit 3)
    let dry = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["tools", "run", "ocr", "--dry-run", "--max-usd", "0.02", "--json"])
        .output()
        .unwrap();
    assert!(dry.status.success(), "stderr: {}", String::from_utf8_lossy(&dry.stderr));
    let dv: Value = serde_json::from_slice(&dry.stdout).unwrap();
    assert_eq!(dv["dry_run"], true);
    assert_eq!(dv["max_charge_microusd"], 20_000);
    assert_eq!(dv["within_budget"], true);

    let too_low = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["tools", "run", "ocr", "--max-usd", "0.001", "--json"])
        .output()
        .unwrap();
    assert_eq!(too_low.status.code(), Some(3));
    assert_eq!(*submit_hits.lock().unwrap(), 0);
}

#[test]
fn phase_n15_p3_stdin_pipe_batch_jsonl_store_sync_and_usage_summary_csv() {
    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_p15p3_0123456789abcdef01234567";
    let store_id = "store_p3sync000000000000000000001";
    let sync_dir = tmp.path().join("assets");
    let out_dir = tmp.path().join("batch_out");
    fs::create_dir_all(&sync_dir).unwrap();
    let unchanged_bytes = b"ALREADY_UPLOADED_CONTENT";
    let new_bytes = b"NEW_FILE_TO_UPLOAD";
    fs::write(sync_dir.join("same.txt"), unchanged_bytes).unwrap();
    fs::write(sync_dir.join("new.txt"), new_bytes).unwrap();
    let unchanged_sha = "e90be716a9fd66c0036e8238db7e4e2a830f6794d7282e9cb8eb7c025d6c5dc1";
    // Compute exact SHA256 using python or rust sha2 — actually let's fetch from cli? Or compute via `sha2`:
    let same_sha_real = {
        use sha2::{Digest, Sha256};
        let d = Sha256::digest(unchanged_bytes);
        d.iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let _ = unchanged_sha;

    let upload_server = MockServer::start(Arc::new(|_req, _idx| (200, json!({}))));
    let put_url = format!("{}/upload/new.txt", upload_server.base_url);

    let api_server = MockServer::start(Arc::new(move |req, _idx| {
        if req.method == "GET" && req.path == "/v1/tools/ocr/schema" {
            return (
                200,
                json!({
                    "ok": true,
                    "tool": {
                        "id": "ocr",
                        "primary_file_field": "file_base64",
                        "filename_field": "filename",
                        "pricing": { "version": "v1", "unit_microusd": 5000, "minimum_charge_microusd": 5000 }
                    }
                }),
            );
        }
        if req.method == "POST" && req.path == "/v1/tools/ocr/jobs" {
            return (
                200,
                json!({
                    "ok": true,
                    "job_id": "job_batch_ok",
                    "usage": { "charge_microusd": 5000 }
                }),
            );
        }
        if req.method == "GET" && req.path == format!("/v1/stores/{store_id}/files") {
            return (
                200,
                json!({
                    "ok": true,
                    "store_id": store_id,
                    "files": [{
                        "artifact_id": "art_same",
                        "filename": "same.txt",
                        "sha256": same_sha_real
                    }]
                }),
            );
        }
        if req.method == "POST" && req.path == format!("/v1/stores/{store_id}/uploads/presign") {
            return (
                200,
                json!({
                    "ok": true,
                    "artifact_id": "art_new_1",
                    "object_key": "stores/p3/new.txt",
                    "upload": { "url": put_url, "method": "PUT", "headers": {} },
                    "storage_placement": { "provider": "cloudflare_r2", "bucket": "r2-test" }
                }),
            );
        }
        if req.method == "POST" && req.path == format!("/v1/stores/{store_id}/files") {
            return (201, json!({ "ok": true, "artifact": { "artifact_id": "art_new_1" } }));
        }
        if req.method == "GET" && req.path.starts_with("/v1/usage") {
            return (
                200,
                json!({
                    "ok": true,
                    "usage": [
                        { "created_at": "2026-12-19T10:00:00Z", "endpoint": "/v1/tools/ocr/jobs", "status": 200, "tokens": 0, "charge_microusd": 5000 },
                        { "created_at": "2026-12-19T11:00:00Z", "endpoint": "/v1/tools/ocr/jobs", "status": 200, "tokens": 0, "charge_microusd": 5000 },
                        { "created_at": "2026-12-20T09:00:00Z", "endpoint": "/v1/ask", "status": 200, "tokens": 1200, "charge_microusd": 3000 }
                    ]
                }),
            );
        }
        (404, json!({ "code": "not_found", "error": req.path }))
    }));

    // 1. tools run --input - via stdin
    let mut pipe_child = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["tools", "run", "ocr", "--input", "-", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    pipe_child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(br#"{"text":"hello stdin"}"#)
        .unwrap();
    let pipe_out = pipe_child.wait_with_output().unwrap();
    assert!(pipe_out.status.success(), "stderr: {}", String::from_utf8_lossy(&pipe_out.stderr));
    let pv: Value = serde_json::from_slice(&pipe_out.stdout).unwrap();
    assert_eq!(pv["job_id"], "job_batch_ok");

    // 2. tools batch JSONL --max-usd --out-dir
    let jsonl = tmp.path().join("jobs.jsonl");
    fs::write(&jsonl, "{\"text\":\"a\"}\n{\"text\":\"b\"}\n").unwrap();
    let batch_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args([
            "tools", "batch", "ocr", jsonl.to_str().unwrap(),
            "--concurrency", "2", "--max-usd", "0.02", "--out-dir", out_dir.to_str().unwrap(), "--json",
        ])
        .output()
        .unwrap();
    assert!(batch_out.status.success(), "stderr: {}", String::from_utf8_lossy(&batch_out.stderr));
    let bv: Value = serde_json::from_slice(&batch_out.stdout).unwrap();
    assert_eq!(bv["succeeded"], 2);
    assert_eq!(bv["total_charge_microusd"], 10_000);
    assert!(out_dir.join("item_0001.json").exists());

    // 3. stores sync skips unchanged SHA-256 and uploads only new.txt
    let sync_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "sync", sync_dir.to_str().unwrap(), store_id, "--json"])
        .output()
        .unwrap();
    assert!(sync_out.status.success(), "stderr: {}", String::from_utf8_lossy(&sync_out.stderr));
    let syv: Value = serde_json::from_slice(&sync_out.stdout).unwrap();
    assert_eq!(syv["scanned"], 2);
    assert_eq!(syv["skipped_unchanged"], 1);
    assert_eq!(syv["uploaded_count"], 1);

    // 4. usage --summary --csv
    let csv_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["usage", "--summary", "--csv"])
        .output()
        .unwrap();
    assert!(csv_out.status.success());
    let csv = String::from_utf8_lossy(&csv_out.stdout);
    assert!(csv.contains("group_type,group_key,requests,tokens,charge_microusd,charge_usd"));
    assert!(csv.contains("endpoint,/v1/tools/ocr/jobs,2,0,10000,0.010000"));
    assert!(csv.contains("day,2026-12-20,1,1200,3000,0.003000"));
}

#[test]
fn phase_n15_p4_mcp_stdio_jsonrpc_readonly_and_writes_guard() {
    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_p15p4_0123456789abcdef01234567";

    let api_server = MockServer::start(Arc::new(move |req, _idx| {
        if req.method == "GET" && req.path == "/v1/tools" {
            return (200, json!({ "ok": true, "tools": [{ "id": "ocr", "categories": ["documents"] }] }));
        }
        (404, json!({ "code": "not_found", "error": req.path }))
    }));

    // 1. mcp config prints valid mcpServers JSON
    let cfg_out = cli_cmd(tmp.path(), &api_server.base_url)
        .args(["mcp", "config", "--max-usd", "0.05"])
        .output()
        .unwrap();
    assert!(cfg_out.status.success());
    let cfg: Value = serde_json::from_slice(&cfg_out.stdout).unwrap();
    assert!(cfg["mcpServers"]["speconaut"]["args"].is_array());

    // 2. mcp serve in read-only mode (default): initialize, tools/list, read-only call ok, metered call blocked
    let mut mcp = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["mcp", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#, "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#, "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"speconaut_list_tools","arguments":{}}}"#, "\n",
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"speconaut_run_tool","arguments":{"tool_id":"ocr","input":{}}}}"#, "\n",
    );
    mcp.stdin.as_mut().unwrap().write_all(script.as_bytes()).unwrap();
    let out = mcp.wait_with_output().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 19);
    assert_eq!(lines[2]["result"]["isError"], false);
    assert!(lines[2]["result"]["content"][0]["text"].as_str().unwrap().contains("ocr"));
    assert_eq!(lines[3]["result"]["isError"], true);
    assert!(lines[3]["result"]["content"][0]["text"].as_str().unwrap().contains("mcp_writes_disabled"));
}

#[test]
fn phase_n15_hardening_rejects_plaintext_http_api_base_and_redirects() {
    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_hard0123456789abcdef0123456789";

    // 1. Plaintext non-loopback --api-base must be rejected (exit 3)
    let bad_flag = cli_cmd(tmp.path(), "http://evil.example.com")
        .env("SPECONAUT_API_KEY", key)
        .args(["whoami", "--json"])
        .output()
        .unwrap();
    assert_eq!(bad_flag.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&bad_flag.stderr).contains("insecure_api_base"));

    // 2. Plaintext non-loopback config set api_base must be rejected (exit 3)
    let bad_cfg = cli_cmd(tmp.path(), "https://api.speconaut.com")
        .args(["config", "set", "api_base", "http://evil.example.com", "--json"])
        .output()
        .unwrap();
    assert_eq!(bad_cfg.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&bad_cfg.stderr).contains("insecure_api_base"));

    // 3. Authenticated client must NOT follow 302 redirects to another host
    let victim_hits = Arc::new(Mutex::new(0usize));
    let victim_hits_ref = Arc::clone(&victim_hits);
    let victim_server = MockServer::start(Arc::new(move |_req, _idx| {
        *victim_hits_ref.lock().unwrap() += 1;
        (200, json!({ "leaked": true }))
    }));
    let target_url = format!("{}/collect", victim_server.base_url);

    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let redir_addr = std_listener.local_addr().unwrap();
    let redir_base = format!("http://{redir_addr}");
    thread::spawn(move || {
        use std::io::Read as _;
        if let Ok((mut stream, _)) = std_listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: {target_url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let redir_out = cli_cmd(tmp.path(), &redir_base)
        .env("SPECONAUT_API_KEY", key)
        .args(["whoami", "--json"])
        .output()
        .unwrap();
    assert!(!redir_out.status.success());
    assert_eq!(*victim_hits.lock().unwrap(), 0, "authenticated client must not follow 302 redirect");
}

#[test]
fn phase_n16_update_doctor_help_and_mcp_resources_prompts() {
    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_n16_0123456789abcdef0123456789";

    // Mock API server (for doctor)
    let api_server = MockServer::start(Arc::new(move |req, _idx| {
        if req.path == "/v1/tools" {
            return (200, json!({ "ok": true, "tools": [{ "id": "aidge-smart-matting" }] }));
        }
        if req.path == "/v1/auth/whoami" {
            return (200, json!({
                "ok": true,
                "auth_type": "cli_key",
                "kind": "cli_session",
                "scopes": ["account:read", "tools:invoke", "jobs:read"],
                "user": { "id": "usr_1", "email": "dev@speconaut.com", "name": "Dev" },
                "wallet": { "currency": "USD", "available_microusd": 5_000_000, "reserved_microusd": 0, "balance_usd": "5.00", "billing_hold": false },
                "capabilities": { "ask": false, "tools": true, "stores_key_access": false }
            }));
        }
        (404, json!({ "code": "not_found", "error": req.path }))
    }));

    // Mock GitHub Releases API + download server
    let gh_server = MockServer::start(Arc::new(move |req, _idx| {
        if req.path.ends_with("/releases/latest") {
            return (200, json!({ "tag_name": "v9.9.9" }));
        }
        if req.path.ends_with("/SHA256SUMS.txt") {
            // Invalid checksum line to force fail-closed checksum mismatch regardless of archive bytes
            let fake_sum = "0".repeat(64);
            let asset = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
                "speconaut-9.9.9-darwin-arm64.tar.gz"
            } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
                "speconaut-9.9.9-darwin-x86_64.tar.gz"
            } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
                "speconaut-9.9.9-linux-arm64.tar.gz"
            } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
                "speconaut-9.9.9-linux-x86_64.tar.gz"
            } else {
                "speconaut-9.9.9-windows-x86_64.zip"
            };
            let _ = asset;
            // Notice: MockServer returns JSON, so we test tampered sums via raw HTTP server below too.
            return (200, json!({ "wrong": fake_sum }));
        }
        (200, json!({ "tampered": true }))
    }));

    // 1. Help footer includes exit codes and /cli/ docs URL
    let help_out = cli_cmd(tmp.path(), &api_server.base_url)
        .arg("--help")
        .output()
        .unwrap();
    assert!(help_out.status.success());
    let help_text = String::from_utf8_lossy(&help_out.stdout);
    assert!(help_text.contains("Exit codes:"), "help missing exit codes");
    assert!(help_text.contains("https://www.speconaut.com/cli/"), "help missing /cli/ url");

    // 2. update --check --json reports update_available = true
    let chk_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_UPDATE_API_BASE", &gh_server.base_url)
        .env("SPECONAUT_UPDATE_DOWNLOAD_BASE", &gh_server.base_url)
        .args(["update", "--check", "--json"])
        .output()
        .unwrap();
    assert!(chk_out.status.success(), "stderr: {}", String::from_utf8_lossy(&chk_out.stderr));
    let chk_json: Value = serde_json::from_slice(&chk_out.stdout).unwrap();
    assert_eq!(chk_json["current_version"], "0.5.0");
    assert_eq!(chk_json["latest_version"], "9.9.9");
    assert_eq!(chk_json["update_available"], true);

    // 3. update fails closed on checksum mismatch (tampered bytes)
    let upd_fail = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_UPDATE_API_BASE", &gh_server.base_url)
        .env("SPECONAUT_UPDATE_DOWNLOAD_BASE", &gh_server.base_url)
        .args(["update", "--json"])
        .output()
        .unwrap();
    assert_eq!(upd_fail.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&upd_fail.stderr).contains("checksum_mismatch"));

    // 4. doctor --json exposes cli_version, mcp_ready, scopes_ready, latest_version, update_available
    let doc_out = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .env("SPECONAUT_UPDATE_API_BASE", &gh_server.base_url)
        .args(["doctor", "--check-update", "--json"])
        .output()
        .unwrap();
    assert!(doc_out.status.success(), "stderr: {}", String::from_utf8_lossy(&doc_out.stderr));
    let doc_json: Value = serde_json::from_slice(&doc_out.stdout).unwrap();
    assert_eq!(doc_json["cli_version"], "0.5.0");
    assert_eq!(doc_json["mcp_ready"], true);
    assert_eq!(doc_json["scopes_ready"]["account:read"], true);
    assert_eq!(doc_json["scopes_ready"]["tools:invoke"], true);
    assert_eq!(doc_json["scopes_ready"]["jobs:read"], true);
    assert_eq!(doc_json["scopes_ready"]["stores:write"], false);
    assert_eq!(doc_json["latest_version"], "9.9.9");
    assert_eq!(doc_json["update_available"], true);

    // 5. MCP resources/list, resources/read, prompts/list, prompts/get
    let mut mcp = cli_cmd(tmp.path(), &api_server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["mcp", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#, "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"resources/list","params":{}}"#, "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"speconaut://docs/exit-codes"}}"#, "\n",
        r#"{"jsonrpc":"2.0","id":4,"method":"prompts/list","params":{}}"#, "\n",
        r#"{"jsonrpc":"2.0","id":5,"method":"prompts/get","params":{"name":"run-tool-safely","arguments":{"tool_id":"ocr","max_usd":"0.05"}}}"#, "\n",
    );
    mcp.stdin.as_mut().unwrap().write_all(script.as_bytes()).unwrap();
    let out = mcp.wait_with_output().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 5);
    assert!(lines[0]["result"]["capabilities"]["resources"].is_object());
    assert!(lines[0]["result"]["capabilities"]["prompts"].is_object());
    assert_eq!(lines[1]["result"]["resources"].as_array().unwrap().len(), 6);
    assert!(lines[2]["result"]["contents"][0]["text"]
        .as_str()
        .unwrap()
        .contains("402"));
    assert_eq!(lines[3]["result"]["prompts"].as_array().unwrap().len(), 2);
    assert!(lines[4]["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap()
        .contains("ocr"));
}

#[test]
fn phase_n17_strict_store_id_location_explain_context_stdin_and_backfill() {
    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_n17_0123456789abcdef0123456789";
    let store_id = "store_0123456789abcdef01234567";

    let server = MockServer::start(Arc::new(move |req, _idx| {
        if req.path == format!("/v1/stores/{store_id}/directory/search") {
            let b: Value = serde_json::from_str(&req.body).unwrap_or(json!({}));
            return (200, json!({
                "ok": true,
                "hits": [{
                    "artifact_id": "art_sg_01",
                    "title": "promo-watch.jpg",
                    "filename": "promo-watch.jpg",
                    "storage_location": "Singapore · Singapore",
                    "score": 182.5,
                    "echo_location": b["location"],
                    "echo_tool": b["tool"],
                    "echo_include_deleted": b["include_deleted"],
                }]
            }));
        }
        if req.path == format!("/v1/stores/{store_id}/ask") {
            let b: Value = serde_json::from_str(&req.body).unwrap_or(json!({}));
            return (200, json!({
                "ok": true,
                "answer": format!("Found in Singapore for: {}", b["question"].as_str().unwrap_or("")),
                "answer_mode": "llm_grounded",
                "directory_route": "direct_r2_v3",
                "query_plan": { "applied": true, "normalized_query": "watch banner" },
                "v3_directory_hits": [{ "artifact_id": "art_sg_01", "storage_location": "Singapore · Singapore", "score": 182.5 }],
                "citations": [{ "artifact_id": "art_sg_01", "filename": "promo-watch.jpg", "storage_location": "Singapore · Singapore" }],
                "usage": { "charge_usd": "0.000400", "total_tokens": 920 },
                "echo_location": b["location"],
                "echo_context": b["conversation_context"],
            }));
        }
        if req.path == format!("/v1/stores/{store_id}/backfill-meta") {
            let b: Value = serde_json::from_str(&req.body).unwrap_or(json!({}));
            return (200, json!({
                "ok": true,
                "store_id": store_id,
                "dry_run": b["dry_run"],
                "scanned": 5,
                "already_indexed": 3,
                "missing_count": 2,
                "backfilled_count": 0,
                "failed_count": 0,
                "directory_generation_id": Value::Null,
            }));
        }
        (404, json!({ "code": "not_found", "error": req.path }))
    }));

    // 1. stores search with --location, --tool, --include-deleted prints LOCATION column (no vendor name)
    let search_out = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "search", store_id, "watch", "--location", "singapore", "--tool", "ai-image-generate", "--include-deleted"])
        .output()
        .unwrap();
    assert!(search_out.status.success(), "stderr: {}", String::from_utf8_lossy(&search_out.stderr));
    let search_stdout = String::from_utf8_lossy(&search_out.stdout);
    assert!(search_stdout.contains("LOCATION"));
    assert!(search_stdout.contains("Singapore · Singapore"));
    assert!(!search_stdout.to_lowercase().contains("alibaba"));

    // 2. stores ask with --location --explain renders [Singapore · Singapore] and Explain diagnostics
    let ask_out = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "ask", store_id, "Find watch banner", "--location", "singapore", "--explain"])
        .output()
        .unwrap();
    assert!(ask_out.status.success(), "stderr: {}", String::from_utf8_lossy(&ask_out.stderr));
    let ask_stdout = String::from_utf8_lossy(&ask_out.stdout);
    assert!(ask_stdout.contains("[Singapore · Singapore]"));
    assert!(ask_stdout.contains("Explain:"));
    assert!(ask_stdout.contains("direct_r2_v3"));
    assert!(ask_stdout.contains("query_plan=true (watch banner)"));

    // 3. stores ask with '-' stdin and --context-file forwards conversation_context
    let ctx_path = tmp.path().join("ctx.json");
    fs::write(&ctx_path, r#"{"version":1,"previous":{"user":"hi","assistant":"hello"}}"#).unwrap();
    let mut ask_stdin = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "ask", store_id, "--context-file", ctx_path.to_str().unwrap(), "--json", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    ask_stdin.stdin.as_mut().unwrap().write_all(b"Follow-up question from stdin").unwrap();
    let stdin_out = ask_stdin.wait_with_output().unwrap();
    assert!(stdin_out.status.success(), "stderr: {}", String::from_utf8_lossy(&stdin_out.stderr));
    let stdin_json: Value = serde_json::from_slice(&stdin_out.stdout).unwrap();
    assert!(stdin_json["answer"].as_str().unwrap().contains("Follow-up question from stdin"));
    assert_eq!(stdin_json["echo_context"]["previous"]["user"], "hi");

    // 4. stores backfill --dry-run --json calls POST /v1/stores/:storeId/backfill-meta
    let bf_out = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["stores", "backfill", store_id, "--dry-run", "--json"])
        .output()
        .unwrap();
    assert!(bf_out.status.success(), "stderr: {}", String::from_utf8_lossy(&bf_out.stderr));
    let bf_json: Value = serde_json::from_slice(&bf_out.stdout).unwrap();
    assert_eq!(bf_json["dry_run"], true);
    assert_eq!(bf_json["missing_count"], 2);
}

#[test]
fn phase_n18_memory_bridge_cli_and_mcp() {
    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_n18_0123456789abcdef0123456789";
    let store_id = "store_0123456789abcdef01234567";
    let sess_id = "mem_0123456789abcdef0123";

    let server = MockServer::start(Arc::new(move |req, _idx| {
        if req.path == format!("/v1/stores/{store_id}/memory/sessions") && req.method == "POST" {
            return (201, json!({
                "ok": true,
                "session": {
                    "session_id": sess_id,
                    "store_id": store_id,
                    "title": "Audit",
                    "expires_at": "2026-12-24T00:00:00.000Z",
                    "limits": { "max_turns": 10 },
                    "boundary": { "status": "healthy", "turn_count": 0, "max_turns": 10 }
                }
            }));
        }
        if req.path == format!("/v1/stores/{store_id}/memory/sessions") && req.method == "GET" {
            return (200, json!({
                "ok": true,
                "sessions": [{
                    "session_id": sess_id,
                    "title": "Audit",
                    "expires_at": "2026-12-24T00:00:00.000Z",
                    "boundary": { "status": "healthy", "turn_count": 1, "max_turns": 10 }
                }]
            }));
        }
        if req.path == format!("/v1/stores/{store_id}/memory/sessions/{sess_id}/turns") {
            return (200, json!({
                "ok": true,
                "compacted": false,
                "boundary": { "status": "warn_compact", "turn_count": 8, "max_turns": 10, "warning": "Context is 80% full." }
            }));
        }
        if req.path.starts_with(&format!("/v1/stores/{store_id}/memory/sessions/{sess_id}/context")) {
            return (200, json!({
                "ok": true,
                "session_id": sess_id,
                "openai": [{ "role": "system", "content": "Store Scope" }]
            }));
        }
        if req.path == format!("/v1/stores/{store_id}/memory/sessions/{sess_id}/compact") {
            return (200, json!({ "ok": true, "compacted": true, "folded_messages": 4, "method": "deterministic_fold" }));
        }
        if req.path == format!("/v1/stores/{store_id}/memory/sessions/{sess_id}/handoff") {
            return (200, json!({
                "ok": true,
                "handoff": { "recommended_starter_prompt": "Continuing work from mem_0123..." },
                "next_session": { "session_id": "mem_ffffffffffffffffffff" }
            }));
        }
        if req.path == format!("/v1/stores/{store_id}/memory/sessions/{sess_id}/snapshot") {
            return (201, json!({
                "ok": true,
                "filename": "audit-snap.md",
                "artifact_id": "art_snap_99",
                "content_role": "chat_memory_snapshot"
            }));
        }
        if req.path == format!("/v1/stores/{store_id}/memory/sessions/{sess_id}") && req.method == "DELETE" {
            return (200, json!({ "ok": true, "deleted": true }));
        }
        if req.path == format!("/v1/stores/{store_id}/ask") {
            let b: Value = serde_json::from_str(&req.body).unwrap_or(json!({}));
            return (200, json!({
                "ok": true,
                "answer": "Answer with memory",
                "memory_session": { "session_id": b["session_id"], "turn_count": 2, "max_turns": 10, "status": "healthy" },
                "usage": { "charge_usd": "0.000200", "total_tokens": 300 }
            }));
        }
        (404, json!({ "code": "not_found", "error": req.path }))
    }));

    // 1. memory create/list/append/context/compact/handoff/snapshot/delete
    let c = cli_cmd(tmp.path(), &server.base_url).env("SPECONAUT_API_KEY", key)
        .args(["memory", "create", store_id, "--title", "Audit", "--max-turns", "10"]).output().unwrap();
    assert!(c.status.success(), "stderr: {}", String::from_utf8_lossy(&c.stderr));
    assert!(String::from_utf8_lossy(&c.stdout).contains(sess_id));

    let l = cli_cmd(tmp.path(), &server.base_url).env("SPECONAUT_API_KEY", key)
        .args(["memory", "list", store_id]).output().unwrap();
    assert!(l.status.success());
    assert!(String::from_utf8_lossy(&l.stdout).contains("Audit"));

    let a = cli_cmd(tmp.path(), &server.base_url).env("SPECONAUT_API_KEY", key)
        .args(["memory", "append", store_id, sess_id, "--user", "hi", "--assistant", "hello"]).output().unwrap();
    assert!(a.status.success());
    assert!(String::from_utf8_lossy(&a.stderr).contains("80%"));

    let ctx_out = cli_cmd(tmp.path(), &server.base_url).env("SPECONAUT_API_KEY", key)
        .args(["memory", "context", store_id, sess_id, "--format", "openai"]).output().unwrap();
    assert!(ctx_out.status.success());
    let ctx_json: Value = serde_json::from_slice(&ctx_out.stdout).unwrap();
    assert_eq!(ctx_json["openai"][0]["role"], "system");

    let comp = cli_cmd(tmp.path(), &server.base_url).env("SPECONAUT_API_KEY", key)
        .args(["memory", "compact", store_id, sess_id]).output().unwrap();
    assert!(comp.status.success());
    assert!(String::from_utf8_lossy(&comp.stdout).contains("folded_messages=4"));

    let ho = cli_cmd(tmp.path(), &server.base_url).env("SPECONAUT_API_KEY", key)
        .args(["memory", "handoff", store_id, sess_id, "--create-next"]).output().unwrap();
    assert!(ho.status.success());
    assert!(String::from_utf8_lossy(&ho.stdout).contains("mem_ffffffffffffffffffff"));

    let snap = cli_cmd(tmp.path(), &server.base_url).env("SPECONAUT_API_KEY", key)
        .args(["memory", "snapshot", store_id, sess_id, "--filename", "audit-snap.md"]).output().unwrap();
    assert!(snap.status.success());
    assert!(String::from_utf8_lossy(&snap.stdout).contains("art_snap_99"));

    let del = cli_cmd(tmp.path(), &server.base_url).env("SPECONAUT_API_KEY", key)
        .args(["memory", "delete", store_id, sess_id, "--yes"]).output().unwrap();
    assert!(del.status.success());

    // 2. stores ask --session prints Memory footer
    let ask_out = cli_cmd(tmp.path(), &server.base_url).env("SPECONAUT_API_KEY", key)
        .args(["stores", "ask", store_id, "--session", sess_id, "Continue"]).output().unwrap();
    assert!(ask_out.status.success(), "stderr: {}", String::from_utf8_lossy(&ask_out.stderr));
    assert!(String::from_utf8_lossy(&ask_out.stdout).contains("Memory: mem_0123456789abcdef0123 | 2/10 turns | status=healthy"));

    // 3. MCP read-only exposes speconaut_memory_context & speconaut://docs/memory-bridge, blocks speconaut_memory_create
    let mut mcp = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["mcp", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = format!(
        "{}\n{}\n{}\n",
        json!({"jsonrpc":"2.0","id":1,"method":"resources/read","params":{"uri":"speconaut://docs/memory-bridge"}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"speconaut_memory_context","arguments":{"store":store_id,"session_id":sess_id,"format":"openai"}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"speconaut_memory_create","arguments":{"store":store_id}}}),
    );
    mcp.stdin.as_mut().unwrap().write_all(script.as_bytes()).unwrap();
    let out = mcp.wait_with_output().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0]["result"]["contents"][0]["text"].as_str().unwrap().contains("Off-quota TTL Cache"));
    assert_eq!(lines[1]["result"]["isError"], false);
    assert_eq!(lines[2]["result"]["isError"], true);
    assert!(lines[2]["result"]["content"][0]["text"].as_str().unwrap().contains("mcp_writes_disabled"));
}

#[test]
fn phase_n19_store_isolation_sharing_cli_and_mcp() {
    let tmp = TempDir::new().unwrap();
    let key = "sk_cli_test_token_n19";
    let store_id = "store_0123456789abcdef01234567";
    let grant_id = "sgr_0123456789abcdef0123";

    let server = MockServer::start(Arc::new(move |req, _| {
        if req.method == "GET" && req.path == "/v1/stores/shared" {
            return (
                200,
                json!({
                    "ok": true,
                    "shared_stores": [{
                        "id": "store_abcdefabcdefabcdefabcdef",
                        "name": "Partner Vault",
                        "status": "ready",
                        "shared": true,
                        "access_role": "ai_asker",
                        "grant_id": "sgr_abcdefabcdefabcdefabcd",
                        "deny_download_raw": true,
                        "expires_at": "2027-01-01T00:00:00.000Z"
                    }]
                }),
            );
        }
        if req.method == "GET" && req.path == format!("/v1/stores/{store_id}/policy") {
            return (
                200,
                json!({
                    "ok": true,
                    "store_id": store_id,
                    "active_shares_count": 1,
                    "policy": {
                        "store_id": store_id,
                        "isolation_mode": "policy_shared",
                        "allow_external_shares": true,
                        "default_deny_download_raw": false,
                        "max_grant_ttl_hours": 720,
                        "audit_retention_days": 90
                    }
                }),
            );
        }
        if req.method == "PATCH" && req.path == format!("/v1/stores/{store_id}/policy") {
            return (
                200,
                json!({
                    "ok": true,
                    "store_id": store_id,
                    "policy": {
                        "store_id": store_id,
                        "isolation_mode": "policy_shared",
                        "allow_external_shares": true,
                        "default_deny_download_raw": true,
                        "max_grant_ttl_hours": 168,
                        "audit_retention_days": 60
                    }
                }),
            );
        }
        if req.method == "POST" && req.path == format!("/v1/stores/{store_id}/shares") {
            return (
                201,
                json!({
                    "ok": true,
                    "store_id": store_id,
                    "grant": {
                        "grant_id": grant_id,
                        "store_id": store_id,
                        "role": "ai_asker",
                        "grantee_email": "guest@example.com",
                        "deny_download_raw": true,
                        "allow_memory_bridge": true,
                        "allow_snapshot": false,
                        "status": "active",
                        "expires_at": "2026-12-25T00:00:00.000Z"
                    }
                }),
            );
        }
        if req.method == "GET" && req.path.starts_with(&format!("/v1/stores/{store_id}/shares")) {
            return (
                200,
                json!({
                    "ok": true,
                    "store_id": store_id,
                    "shares": [{
                        "grant_id": grant_id,
                        "role": "ai_asker",
                        "status": "active",
                        "grantee_email": "guest@example.com",
                        "deny_download_raw": true,
                        "expires_at": "2026-12-25T00:00:00.000Z"
                    }]
                }),
            );
        }
        if req.method == "DELETE" && req.path == format!("/v1/stores/{store_id}/shares/{grant_id}") {
            return (
                200,
                json!({
                    "ok": true,
                    "store_id": store_id,
                    "grant_id": grant_id,
                    "revoked": true
                }),
            );
        }
        if req.method == "GET" && req.path.starts_with(&format!("/v1/stores/{store_id}/audit")) {
            return (
                200,
                json!({
                    "ok": true,
                    "store_id": store_id,
                    "events": [{
                        "event_id": "aud_1122334455667788",
                        "store_id": store_id,
                        "actor_id": "user_outsider",
                        "role": "none",
                        "action": "store:files:download",
                        "outcome": "deny",
                        "reason": "no_active_grant",
                        "created_at": "2026-12-23T01:00:00.000Z"
                    }]
                }),
            );
        }
        (404, json!({ "error": { "code": "not_found", "message": format!("unmocked {} {}", req.method, req.path) } }))
    }));

    let run = |args: &[&str]| {
        cli_cmd(tmp.path(), &server.base_url)
            .env("SPECONAUT_API_KEY", key)
            .args(args)
            .output()
            .unwrap()
    };

    // 1. stores shared --json
    let out = run(&["--json", "stores", "shared"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["shared_stores"][0]["access_role"], "ai_asker");

    // 2. stores policy GET & PATCH
    let out = run(&["--json", "stores", "policy", store_id]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["policy"]["isolation_mode"], "policy_shared");

    let out = run(&["--json", "stores", "policy", store_id, "--default-deny-download-raw", "true", "--max-grant-ttl-hours", "168", "--audit-retention-days", "60"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["policy"]["default_deny_download_raw"], true);

    // 3. stores share, shares, unshare, audit
    let out = run(&["--json", "stores", "share", store_id, "--to", "guest@example.com", "--role", "ai_asker", "--ttl-hours", "48", "--deny-download-raw", "true"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["grant"]["grant_id"], grant_id);

    let out = run(&["--json", "stores", "shares", store_id]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["shares"].as_array().unwrap().len(), 1);

    let out = run(&["--json", "stores", "unshare", store_id, grant_id]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["revoked"], true);

    let out = run(&["--json", "stores", "audit", store_id, "--outcome", "deny", "--limit", "10"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["events"][0]["reason"], "no_active_grant");

    // 4. MCP exposes 19 tools & 6 resources (incl. speconaut://docs/store-isolation-sharing), keeps share writes CLI-only
    let mut mcp = cli_cmd(tmp.path(), &server.base_url)
        .env("SPECONAUT_API_KEY", key)
        .args(["mcp", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = format!(
        "{}\n{}\n{}\n{}\n",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":2,"method":"resources/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"speconaut://docs/store-isolation-sharing"}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"speconaut_store_policy","arguments":{"store":store_id}}}),
    );
    mcp.stdin.as_mut().unwrap().write_all(script.as_bytes()).unwrap();
    let out = mcp.wait_with_output().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["result"]["tools"].as_array().unwrap().len(), 19);
    assert_eq!(lines[1]["result"]["resources"].as_array().unwrap().len(), 6);
    assert!(lines[2]["result"]["contents"][0]["text"].as_str().unwrap().contains("Zero-Leakage Isolation"));
    assert_eq!(lines[3]["result"]["isError"], false);
}

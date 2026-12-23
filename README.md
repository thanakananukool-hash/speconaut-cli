# Speconaut Customer CLI (`speconaut`)

Official Rust CLI for **Speconaut** (`v0.5.0`) — authenticate safely via browser device flow, verify wallet & scopes, run 56 metered API tools with USD spend guardrails, manage isolated Store Vaults with policy-based sharing (`owner`/`editor`/`reader`/`ai_asker`, `deny_download_raw`, TTL grants, audit logs), use the off-quota Context & Memory Bridge (multi-LLM export + Snapshot), self-update fail-closed, and expose a native stdio MCP server (19 tools, 6 resources, 2 prompts) for AI agents.

- Dedicated CLI & MCP Docs: https://www.speconaut.com/cli/
- Machine-Readable Agent Index: https://www.speconaut.com/llms.txt
- Custom API Base (default): `https://api.speconaut.com` (HTTPS-only outside loopback)

## Install

### 1-Line Installer (macOS & Linux — auto-detects OS/arch, verifies `SHA256SUMS.txt`)
```bash
curl -fsSL https://www.speconaut.com/install.sh | sh
```

### 1-Line Installer (Windows PowerShell — verifies `SHA256SUMS.txt`)
```powershell
irm https://www.speconaut.com/install.ps1 | iex
```

### Homebrew (macOS & Linux)
```bash
brew tap thanakananukool-hash/speconaut-cli https://github.com/thanakananukool-hash/speconaut-cli
brew install speconaut
```

### From Source (Cargo — GitHub, not crates.io)
```bash
cargo install --git https://github.com/thanakananukool-hash/speconaut-cli
```

### Check & Install Updates
```bash
speconaut update --check
speconaut update
```

> **macOS preview note:** Prebuilt macOS binaries are currently unsigned preview builds until Apple Developer ID signing is enabled. If Gatekeeper prompts on first run, prefer installing from source with `cargo install --git https://github.com/thanakananukool-hash/speconaut-cli` or Homebrew.

## Quickstart

```bash
speconaut login
speconaut doctor --json
speconaut wallet
speconaut tools describe aidge-smart-matting --curl
speconaut tools run aidge-smart-matting --file product.png --cross-border-consent --max-usd 0.01 --out cutout.png
speconaut tools batch ocr jobs.jsonl --concurrency 4 --max-usd 0.50 --out-dir ./results
speconaut stores sync ./assets "Agent Vault" --dry-run
speconaut stores search store_0123456789abcdef01234567 "invoice" --location singapore
speconaut stores ask store_0123456789abcdef01234567 "Summarize totals." --explain
speconaut stores backfill store_0123456789abcdef01234567 --dry-run
speconaut stores shared
speconaut stores policy store_0123456789abcdef01234567 --default-deny-download-raw true
speconaut stores share store_0123456789abcdef01234567 --to guest@example.com --role ai_asker --deny-download-raw true --ttl-hours 48
speconaut stores audit store_0123456789abcdef01234567 --outcome deny --limit 20
speconaut mcp config
speconaut mcp serve --allow-writes --max-usd 0.10
```

## Exit Codes

| Exit Code | Meaning | Typical HTTP Status |
|---|---|---|
| `0` | Success | `200` / `201` / `202` |
| `1` | API, network, or I/O error | `404` / `409` / `429` / `5xx` |
| `2` | Authentication or scope error | `401` / `403` / `410` |
| `3` | Usage, validation, checksum, or `--max-usd` guardrail error | Local / `400` |
| `4` | Insufficient prepaid USD wallet balance | `402` |

## OAuth & API Key Scopes

| Scope | Purpose |
|---|---|
| `account:read` | Verify identity, wallet balance, and entitlements (`whoami`, `wallet`, `doctor`) |
| `ask:invoke` | Grounded Q&A over Vault stores (`ask`, `stores ask`) |
| `tools:invoke` | Submit, cancel, and run metered API tools (`tools run`, `tools batch`) |
| `jobs:read` | Read-only job status, logs, and results (`jobs list`, `jobs inspect`, `jobs result`) |
| `usage:read` | Inspect API/store metering history and CSV exports (`usage`) |
| `stores:read` | List stores/files, inspect companion metadata, search Directory V3 |
| `stores:write` | Create/remove stores, upload/delete files, enrich metadata, compact Directory V3 |

## Native stdio MCP Server

- `speconaut mcp serve` starts in **read-only mode by default** (`--allow-writes` explicitly unlocks metered/mutating tools). Explicit `store` ID is required for `speconaut_search_store` and `speconaut_ask_store` unless pinned with `--store <STORE_ID>`. It exposes:

- **19 tools**: `speconaut_whoami`, `speconaut_list_tools`, `speconaut_describe_tool`, `speconaut_list_stores`, `speconaut_list_shared_stores`, `speconaut_store_policy`, `speconaut_store_audit`, `speconaut_list_store_files`, `speconaut_search_store`, `speconaut_get_artifact_meta`, `speconaut_list_jobs`, `speconaut_inspect_job`, `speconaut_memory_context`, `speconaut_ask_store`, `speconaut_run_tool`, `speconaut_enrich_artifact_meta`, `speconaut_memory_create`, `speconaut_memory_append`, `speconaut_memory_snapshot` (share grant creation/revocation remain CLI-only)
- **6 resources**: `speconaut://docs/quickstart`, `speconaut://docs/exit-codes`, `speconaut://docs/scopes`, `speconaut://docs/mcp-guardrails`, `speconaut://docs/memory-bridge`, `speconaut://docs/store-isolation-sharing`
- **2 prompts**: `run-tool-safely`, `search-and-answer-store`

## Security Design

- Credentials are stored in the OS keychain (with `0600` fallback warning advising `SPECONAUT_API_KEY` on headless CI/servers).
- Authenticated API requests enforce HTTPS (plaintext `http://` allowed only for `localhost`, `127.0.0.1`, `[::1]`) and disable HTTP redirects (`Policy::none()`).
- Pre-signed cloud upload/download transfers never include Speconaut `Authorization` headers.
- Both installers and `speconaut update` verify `SHA256SUMS.txt` fail-closed and reject unsafe archive path entries.

## Release Matrix & Optional macOS Code Signing

Pushing a tag `v*` triggers `.github/workflows/release.yml` across 5 targets:

| Platform | Rust Target | Archive |
|---|---|---|
| macOS Apple Silicon | `aarch64-apple-darwin` | `speconaut-<ver>-darwin-arm64.tar.gz` |
| macOS Intel | `x86_64-apple-darwin` | `speconaut-<ver>-darwin-x86_64.tar.gz` |
| Linux x86_64 | `x86_64-unknown-linux-gnu` | `speconaut-<ver>-linux-x86_64.tar.gz` |
| Linux arm64 | `aarch64-unknown-linux-gnu` | `speconaut-<ver>-linux-arm64.tar.gz` |
| Windows x86_64 | `x86_64-pc-windows-msvc` | `speconaut-<ver>-windows-x86_64.zip` |

To enable automatic Apple Developer ID signing and notarization on macOS releases, add these repository secrets under **Settings → Secrets and variables → Actions**:

- `APPLE_CERTIFICATE_P12` — base64-encoded Developer ID Application `.p12` certificate
- `APPLE_CERTIFICATE_PASSWORD` — password for the `.p12` archive
- `APPLE_SIGNING_IDENTITY` — e.g. `Developer ID Application: Your Name (TEAMID)`
- `APPLE_ID` — Apple Account email for `notarytool` (optional for signing-only)
- `APPLE_APP_SPECIFIC_PASSWORD` — app-specific password for `notarytool`
- `APPLE_TEAM_ID` — 10-character Apple Developer Team ID

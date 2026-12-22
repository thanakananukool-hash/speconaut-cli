# Speconaut Customer CLI (`speconaut`)

Official Rust CLI for **Speconaut** — authenticate safely via browser device flow, verify wallet & scopes, run 56 metered API tools with cost guardrails, manage 5-cloud Vault stores & Directory V3 indexes, and expose a native stdio MCP server for AI agents.

- Docs & API Reference: https://www.speconaut.com/docs/#cli
- Custom API Base (default): `https://api.speconaut.com` (HTTPS-only outside loopback)

## Install

### Homebrew (macOS & Linux)
```bash
brew tap thanakananukool-hash/speconaut-cli https://github.com/thanakananukool-hash/speconaut-cli
brew install speconaut
```

### Fail-closed installer script (verifies `SHA256SUMS.txt`)
```bash
SPECONAUT_RELEASE_URL="https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.1.0/speconaut-0.1.0-darwin-arm64.tar.gz" \
  sh scripts/install-cli.sh
```

### From source (Cargo)
```bash
cargo install --git https://github.com/thanakananukool-hash/speconaut-cli
```

## Quickstart

```bash
speconaut login
speconaut doctor
speconaut wallet
speconaut tools describe aidge-smart-matting
speconaut tools run ocr --file invoice.pdf --dry-run --max-usd 0.05
speconaut tools batch ocr jobs.jsonl --concurrency 4 --max-usd 0.50
speconaut stores sync ./assets "Agent Vault" --dry-run
speconaut jobs list --limit 20
speconaut mcp config
speconaut mcp serve --allow-writes --max-usd 0.10
```

## Security Design

- Credentials are stored in the OS keychain (with `0600` fallback warning advising `SPECONAUT_API_KEY` on headless CI/servers).
- Authenticated API requests enforce HTTPS (plaintext `http://` allowed only for `localhost`, `127.0.0.1`, `[::1]`) and disable HTTP redirects (`Policy::none()`).
- Pre-signed cloud upload/download transfers never include Speconaut `Authorization` headers.
- `speconaut mcp serve` starts in read-only mode by default (`--allow-writes` explicitly unlocks metered/mutating tools).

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

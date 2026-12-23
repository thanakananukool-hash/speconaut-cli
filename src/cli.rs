use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use clap_complete::Shell;

#[derive(Debug, Parser)]
#[command(
    name = "speconaut",
    version,
    about = "Speconaut Customer CLI — authenticate, verify wallet & scopes, ask AI, and run tools.",
    after_help = "Exit codes:\n  0  Success\n  1  API, network, or I/O error\n  2  Authentication or scope error (HTTP 401/403/410)\n  3  Usage, validation, checksum, or budget guardrail error\n  4  Insufficient prepaid USD wallet balance (HTTP 402)\n\nEnvironment:\n  SPECONAUT_API_KEY   Bearer token (sk_cli_... or sk_live_...)\n  SPECONAUT_API_BASE  API base URL (default: https://api.speconaut.com)\n  SPECONAUT_PROFILE   Default credential/config profile\n  SPECONAUT_STORE     Default Store ID or name/slug\n\nDocs & 1-line installer: https://www.speconaut.com/cli/"
)]
pub struct Cli {
    /// Output machine-readable JSON to stdout (and structured JSON errors to stderr).
    #[arg(long, global = true)]
    pub json: bool,

    /// Override Speconaut API base URL.
    #[arg(long, global = true, env = "SPECONAUT_API_BASE", value_name = "URL")]
    pub api_base: Option<String>,

    /// Named credential/config profile to use (defaults to config.default_profile or "default").
    #[arg(long, global = true, env = "SPECONAUT_PROFILE", value_name = "NAME")]
    pub profile: Option<String>,

    /// Suppress progress and informational messages on stderr.
    #[arg(short, long, global = true)]
    pub quiet: bool,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Authenticate this CLI via browser approval or --with-token stdin.
    Login(LoginArgs),
    /// Revoke stored CLI session token (if sk_cli_) and remove local credentials.
    Logout(LogoutArgs),
    /// Show verified caller identity, scopes, wallet balance, and capabilities (free / 0 charge).
    Whoami,
    /// Manage CLI authentication and inspect session status.
    Auth(AuthArgs),
    /// Ask Speconaut AI a question with idempotent billing protection.
    Ask(AskArgs),
    /// Inspect recent API and store metering usage.
    Usage(UsageArgs),
    /// Manage scoped Unified Stores and Cloud Vault artifacts.
    Stores(StoresArgs),
    /// Discover and execute Speconaut tools.
    Tools(ToolsArgs),
    /// Inspect, wait on, fetch results, cancel, or acknowledge tool execution jobs.
    Jobs(JobsArgs),
    /// Manage CLI config values (`active_store`, `api_base`, `default_profile`) and profiles.
    Config(ConfigArgs),
    /// Check prepaid USD wallet balance, $5 instant-pay status, and store slots.
    Wallet,
    /// Manage temporary off-quota Store-scoped context & memory bridge sessions.
    Memory(MemoryArgs),
    /// Run a native stdio MCP server for AI agents (Claude Code, Cursor, Antigravity).
    Mcp(McpArgs),
    /// Check API reachability, auth scopes, wallet balance, and Store readiness.
    Doctor(DoctorArgs),
    /// Check for and install CLI updates from GitHub Releases with SHA-256 verification.
    Update(UpdateArgs),
    /// Generate shell completions script.
    Completions(CompletionsArgs),
}

#[derive(Debug, Args, Default, Clone)]
pub struct LoginArgs {
    /// Read sk_cli_ or sk_live_ token from stdin (or secure masked prompt) instead of browser flow.
    #[arg(long)]
    pub with_token: bool,

    /// Comma-separated scopes to request during browser device login.
    #[arg(long, value_name = "SCOPES")]
    pub scopes: Option<String>,

    /// Friendly device label displayed in the browser approval prompt.
    #[arg(long, value_name = "NAME")]
    pub device_name: Option<String>,

    /// Do not automatically open the browser; print URL & verification code instead.
    #[arg(long)]
    pub no_browser: bool,

    /// Maximum seconds to wait for browser approval before timing out.
    #[arg(long, value_name = "SECS")]
    pub timeout: Option<u64>,
}

#[derive(Debug, Args, Default, Clone)]
pub struct LogoutArgs {
    /// Remove local credential without calling POST /v1/cli/auth/revoke.
    #[arg(long)]
    pub no_revoke: bool,
}

#[derive(Debug, Args)]
pub struct AuthArgs {
    #[command(subcommand)]
    pub action: AuthSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum AuthSubcommand {
    /// Verify active credential and print wallet, scopes, and capabilities (alias of whoami).
    Status,
    /// Authenticate this CLI via browser approval or --with-token stdin.
    Login(LoginArgs),
    /// Revoke stored CLI session token and remove local credentials.
    Logout(LogoutArgs),
    /// Verify active credential via GET /v1/auth/whoami.
    Whoami,
}

#[derive(Debug, Args)]
pub struct AskArgs {
    /// Question text (pass '-' to read the question from stdin).
    #[arg(required = true, num_args = 1..)]
    pub question: Vec<String>,

    /// Optional target store slug or ID.
    #[arg(long, value_name = "SLUG")]
    pub store: Option<String>,

    /// Optional JSON object file or plain-text file to pass as request context (<= 48 KB).
    #[arg(long, value_name = "PATH")]
    pub context_file: Option<PathBuf>,

    /// Explicit Idempotency-Key header (auto-generated UUID if omitted).
    #[arg(long, value_name = "KEY")]
    pub idempotency_key: Option<String>,

    /// Number of retries on network timeout or transient 502/503/504 using the same Idempotency-Key.
    #[arg(long, default_value_t = 1, value_name = "N")]
    pub retries: u32,
}

#[derive(Debug, Args)]
pub struct ToolsArgs {
    #[command(subcommand)]
    pub action: ToolsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum ToolsSubcommand {
    /// List available Speconaut tools and pricing.
    List(ToolsListArgs),
    /// Inspect tool metadata and optional live capabilities.
    Info(ToolsInfoArgs),
    /// Inspect live machine-readable schema, required fields, limits, and examples.
    Describe(ToolsDescribeArgs),
    /// Submit and wait for a metered tool job execution.
    Run(ToolsRunArgs),
    /// Execute a JSONL batch of tool jobs concurrently with budget guardrails.
    Batch(ToolsBatchArgs),
}

#[derive(Debug, Args)]
pub struct ToolsBatchArgs {
    /// Tool identifier to execute for every JSON line.
    pub tool_id: String,

    /// Path to JSONL file (or '-' to read JSONL from stdin).
    pub jsonl: String,

    /// Maximum concurrent requests (1-8).
    #[arg(long, default_value_t = 3, value_name = "N")]
    pub concurrency: usize,

    /// Maximum total estimated spend in USD before aborting pre-run.
    #[arg(long, value_name = "USD")]
    pub max_usd: Option<f64>,

    /// Optional directory to save each item result (`item_0001.json`, ...).
    #[arg(long, value_name = "DIR")]
    pub out_dir: Option<PathBuf>,

    /// Optional target Store ID or name/slug override.
    #[arg(long, value_name = "STORE")]
    pub store: Option<String>,

    /// Override Store Auto-Save behavior (`true` or `false`).
    #[arg(long, value_name = "BOOL")]
    pub auto_save: Option<bool>,

    /// Explicitly authorize cross-border processing (required by aidge-* tools in Production).
    #[arg(long)]
    pub cross_border_consent: bool,

    /// Validate JSONL lines and print cost estimate without running jobs.
    #[arg(long, alias = "estimate")]
    pub dry_run: bool,

    /// Stop submitting remaining lines after the first failure.
    #[arg(long)]
    pub fail_fast: bool,

    /// Seconds between async job status polls.
    #[arg(long, default_value_t = 2, value_name = "SECS")]
    pub poll_interval: u64,

    /// Maximum seconds to wait per async tool job.
    #[arg(long, default_value_t = 180, value_name = "SECS")]
    pub timeout: u64,
}

#[derive(Debug, Args)]
pub struct ToolsDescribeArgs {
    /// Tool identifier (e.g. aidge-smart-matting, ocr, ai-summarize).
    pub tool_id: String,

    /// Print a ready-to-run cURL snippet to stdout instead of schema tables.
    #[arg(long)]
    pub curl: bool,
}

#[derive(Debug, Args)]
pub struct ToolsListArgs {
    /// Filter tools by category (case-insensitive substring match).
    #[arg(long, value_name = "CAT")]
    pub category: Option<String>,

    /// Only list tools with can_run = true.
    #[arg(long)]
    pub runnable_only: bool,
}

#[derive(Debug, Args)]
pub struct ToolsInfoArgs {
    /// Tool identifier (e.g. ocr, translator, cloudflare-vision).
    pub tool_id: String,

    /// Fetch live GET /v1/tools/<tool_id>/capabilities instead of static summary.
    #[arg(long)]
    pub capabilities: bool,
}

#[derive(Debug, Args)]
pub struct ToolsRunArgs {
    /// Tool identifier to execute.
    pub tool_id: String,

    /// JSON payload string, '@path/to/payload.json', file path, or '-' to read JSON from stdin. Defaults to '{}'.
    #[arg(long, value_name = "JSON_OR_PATH")]
    pub input: Option<String>,

    /// Local media/document file input, or '-' to read raw bytes from stdin (auto base64 inline <= 4 MiB, or auto-presign Cloud Vault > 4 MiB).
    #[arg(long, value_name = "PATH")]
    pub file: Option<PathBuf>,

    /// Optional filename label when passing `--file -` via stdin.
    #[arg(long, value_name = "NAME")]
    pub filename: Option<String>,

    /// Target Cloud Vault store ID or name/slug (for >4 MiB upload or saving result).
    #[arg(long, value_name = "STORE")]
    pub store: Option<String>,

    /// Override Store Auto-Save behavior (`true` or `false`).
    #[arg(long, value_name = "BOOL")]
    pub auto_save: Option<bool>,

    /// Set JSON fields via dot paths (e.g. --param options.background_type=TRANSPARENT).
    #[arg(long = "param", value_name = "KEY=VALUE")]
    pub params: Vec<String>,

    /// Explicitly authorize cross-border processing (required by aidge-* tools in Production).
    #[arg(long)]
    pub cross_border_consent: bool,

    /// Estimate cost and validate payload/wallet without uploading or executing the job.
    #[arg(long, alias = "estimate")]
    pub dry_run: bool,

    /// Maximum allowed charge in USD (fails fast with exit code 3 if tool minimum exceeds cap).
    #[arg(long, value_name = "USD")]
    pub max_usd: Option<f64>,

    /// Write decoded binary/file output from completed tool job directly to a local file path.
    #[arg(long, value_name = "PATH")]
    pub out: Option<PathBuf>,

    /// Explicit Idempotency-Key header (16-128 printable ASCII chars; auto-generated if omitted).
    #[arg(long, value_name = "KEY")]
    pub idempotency_key: Option<String>,

    /// Return immediately after submitting async jobs (HTTP 202) without polling completion.
    #[arg(long)]
    pub no_wait: bool,

    /// Seconds between async job status polls.
    #[arg(long, default_value_t = 2, value_name = "SECS")]
    pub poll_interval: u64,

    /// Maximum seconds to wait for an async tool job to complete.
    #[arg(long, default_value_t = 180, value_name = "SECS")]
    pub timeout: u64,

    /// Number of retries on network timeout or transient 502/503/504 using the same Idempotency-Key.
    #[arg(long, default_value_t = 1, value_name = "N")]
    pub retries: u32,
}

#[derive(Debug, Args)]
pub struct UsageArgs {
    /// Filter usage events from the last N days (1-90).
    #[arg(long, value_name = "DAYS")]
    pub days: Option<u32>,

    /// Maximum number of usage records to retrieve (1-200).
    #[arg(long, value_name = "N")]
    pub limit: Option<u32>,

    /// Group usage totals by endpoint and UTC day.
    #[arg(long)]
    pub summary: bool,

    /// Output RFC-4180 CSV to stdout (works with or without --summary).
    #[arg(long)]
    pub csv: bool,
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: ConfigSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum ConfigSubcommand {
    /// Show resolved config directory, default profile, active profile, api_base, and active_store.
    Show,
    /// Set a config key (`active_store`, `api_base`, or `default_profile`).
    Set(ConfigSetArgs),
    /// Clear a profile config key (`active_store` or `api_base`).
    Unset(ConfigUnsetArgs),
    /// List configured profiles.
    Profiles,
    /// Switch the default profile used when --profile / SPECONAUT_PROFILE is omitted.
    UseProfile(ConfigProfileArg),
}

#[derive(Debug, Args)]
pub struct ConfigSetArgs {
    /// Config key (`active_store`, `api_base`, `default_profile`).
    pub key: String,
    /// Config value.
    pub value: String,
}

#[derive(Debug, Args)]
pub struct ConfigUnsetArgs {
    /// Config key (`active_store`, `api_base`).
    pub key: String,
}

#[derive(Debug, Args)]
pub struct ConfigProfileArg {
    /// Profile name to make default.
    pub name: String,
}

#[derive(Debug, Args)]
pub struct McpArgs {
    #[command(subcommand)]
    pub action: McpSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum McpSubcommand {
    /// Start an MCP JSON-RPC 2.0 server on stdio (read-only by default unless --allow-writes is set).
    Serve(McpServeArgs),
    /// Print ready-to-paste `mcpServers` JSON snippet for Claude Code / Cursor / Antigravity.
    Config(McpServeArgs),
}

#[derive(Debug, Args, Clone, Default)]
pub struct McpServeArgs {
    /// Enable metered/mutating MCP tools (`ask_store`, `run_tool`, `enrich_artifact_meta`).
    #[arg(long)]
    pub allow_writes: bool,

    /// Optional maximum USD cap enforced per metered MCP `run_tool` invocation.
    #[arg(long, value_name = "USD")]
    pub max_usd: Option<f64>,

    /// Optional default Store ID or name/slug override for this MCP session.
    #[arg(long, value_name = "STORE")]
    pub store: Option<String>,
}

#[derive(Debug, Args)]
pub struct StoresArgs {
    #[command(subcommand)]
    pub action: StoresSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum StoresSubcommand {
    /// List stores accessible to this credential (requires stores:read).
    List(StoreListArgs),
    /// List stores shared with this account by other owners (requires stores:read).
    Shared,
    /// Inspect or update a Store's isolation policy and sharing defaults (owner-only).
    Policy(StorePolicyArgs),
    /// Grant scoped, TTL-bounded sharing access to a Store (owner-only, requires stores:write).
    Share(StoreShareArgs),
    /// List active (or revoked/expired) share grants for a Store (owner-only).
    Shares(StoreSharesArgs),
    /// Revoke a share grant on a Store immediately (owner-only, requires stores:write).
    #[command(alias = "revoke")]
    Unshare(StoreUnshareArgs),
    /// Inspect a Store's security and sharing audit trail (owner-only, requires stores:read).
    Audit(StoreAuditArgs),
    /// Create a new Store and optionally provision its primary cloud provider (requires stores:write).
    Create(StoreCreateArgs),
    /// Permanently delete a Store, reclaim its slot, and refund unused +5 GB blocks (requires stores:write).
    #[command(alias = "rm")]
    Remove(StoreRemoveArgs),
    /// Inspect a single store's status, capacity, and cloud provider breakdown.
    Inspect(StoreIdArg),
    /// List uploaded and generated files inside a store.
    Files(StoreFilesArgs),
    /// Upload a local file to a store via presigned direct PUT and commit metadata.
    Upload(StoreUploadArgs),
    /// Inspect companion .meta.json and .meta.md metadata for an artifact (requires stores:read).
    Meta(StoreMetaArgs),
    /// Update companion metadata (caption, extracted text, labels, language) and re-index in Directory V3.
    Enrich(StoreEnrichArgs),
    /// Stream artifact bytes to stdout or inspect inline (requires stores:read).
    Cat(StoreCatArgs),
    /// Search a store's indexed Directory V3 catalog (requires explicit <STORE_ID>).
    Search(StoreSearchArgs),
    /// Ask questions grounded in a specific store (requires explicit <STORE_ID>, ask:invoke + stores:read).
    Ask(StoreAskArgs),
    /// Backfill companion .meta.json/.meta.md and Directory V3 entries for legacy store artifacts (requires explicit <STORE_ID>).
    Backfill(StoreBackfillArgs),
    /// Download an artifact from a store via a signed transfer URL.
    Download(StoreDownloadArgs),
    /// Permanently soft-delete artifacts from a store and reclaim storage ($0.00 free).
    Delete(StoreDeleteArgs),
    /// Read or update cross-device Store Auto-Save and provider preferences.
    Prefs(StorePrefsArgs),
    /// Show store slots, unallocated +5 GB capacity blocks, USD Wallet, and capability entitlements.
    #[command(alias = "entitlements")]
    Quota,
    /// Expand Storage capacity (+5 GB $5) or Store slots (+1 slot $5) via Wallet or Stripe.
    Expand(StoreExpandArgs),
    /// Apply an unallocated +5 GB capacity block to an existing Store (requires stores:write).
    #[command(alias = "apply-unallocated")]
    ApplyCapacity(StoreIdArg),
    /// Inspect or compact a Store's Directory V3 shard index.
    Dir(StoreDirArgs),
    /// Reconcile a Store's counters, active objects, and expired storage reservations.
    Reconcile(StoreIdArg),
    /// Upload new or changed files from a local folder to a Store (skips matching SHA-256).
    Sync(StoreSyncArgs),
    /// Manage deleted companion history records inside a Store.
    History(StoreHistoryArgs),
}

#[derive(Debug, Args)]
pub struct StoreSyncArgs {
    /// Local directory to scan recursively.
    pub local_dir: PathBuf,

    /// Target store ID or name/slug (defaults to active_store).
    pub store_id: Option<String>,

    /// Optional preferred cloud storage provider (`aws_s3`, `cloudflare_r2`, `azure_blob`, `alibaba_oss`, `gcp_gcs`).
    #[arg(long, value_name = "PROVIDER")]
    pub provider: Option<String>,

    /// Maximum concurrent uploads (1-8).
    #[arg(long, default_value_t = 3, value_name = "N")]
    pub concurrency: usize,

    /// Preview upload/skip plan without modifying the Store.
    #[arg(long)]
    pub dry_run: bool,

    /// Include dotfiles / dot-directories (`.git` is always skipped).
    #[arg(long)]
    pub include_hidden: bool,

    /// Maximum number of local files to scan.
    #[arg(long, default_value_t = 200, value_name = "N")]
    pub max_files: usize,
}

#[derive(Debug, Args)]
pub struct StoreDirArgs {
    #[command(subcommand)]
    pub action: StoreDirSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum StoreDirSubcommand {
    /// Inspect Directory V3 index status and drift against DynamoDB counters (requires stores:read).
    Status(StoreIdArg),
    /// Paginate through indexed Directory V3 catalog entries (requires stores:read).
    Catalog(StoreDirCatalogArgs),
    /// Compact Directory V3 shards and fold incremental deltas (requires stores:write).
    Compact(StoreIdArg),
}

#[derive(Debug, Args)]
pub struct StoreDirCatalogArgs {
    /// Target store ID or name/slug (defaults to active_store).
    pub store_id: Option<String>,

    /// Optional pagination cursor returned by a previous call.
    #[arg(long, value_name = "CURSOR")]
    pub cursor: Option<String>,

    /// Maximum catalog entries to return (1-100).
    #[arg(long, default_value_t = 50, value_name = "N")]
    pub limit: u32,
}

#[derive(Debug, Args)]
pub struct JobsArgs {
    #[command(subcommand)]
    pub action: JobsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum JobsSubcommand {
    /// List recent tool execution jobs (requires tools:invoke).
    List(JobsListArgs),
    /// Inspect a single job's status, stage, progress, billing, and linked artifact.
    #[command(alias = "get")]
    Inspect(JobIdArg),
    /// Poll a job until terminal status (`succeeded`, `failed`, or `cancelled`).
    Wait(JobWaitArgs),
    /// Fetch a completed job's result payload and optional signed download output.
    Result(JobResultArgs),
    /// Cancel an active queued/running job (requires confirmation or --yes).
    Cancel(JobCancelArgs),
    /// Mark finished job notifications as seen (marks all unseen if --job-id omitted).
    Seen(JobsSeenArgs),
}

#[derive(Debug, Args)]
pub struct JobsListArgs {
    /// Filter by job status (`all`, `active`, `queued`, `running`, `succeeded`, `failed`, `cancelled`).
    #[arg(long, default_value = "all", value_name = "STATUS")]
    pub status: String,

    /// Filter by tool identifier.
    #[arg(long, value_name = "TOOL_ID")]
    pub tool: Option<String>,

    /// Filter by Store identifier.
    #[arg(long, value_name = "STORE_ID")]
    pub store: Option<String>,

    /// Maximum number of jobs to return (1-50).
    #[arg(long, default_value_t = 20, value_name = "N")]
    pub limit: u32,

    /// Optional pagination cursor returned by a previous `jobs list` call.
    #[arg(long, value_name = "CURSOR")]
    pub cursor: Option<String>,
}

#[derive(Debug, Args)]
pub struct JobIdArg {
    /// Target job identifier.
    pub job_id: String,
}

#[derive(Debug, Args)]
pub struct JobWaitArgs {
    /// Target job identifier.
    pub job_id: String,

    /// Poll interval in seconds.
    #[arg(long, default_value_t = 2, value_name = "SECS")]
    pub poll_interval: u64,

    /// Maximum time to wait in seconds.
    #[arg(long, default_value_t = 300, value_name = "SECS")]
    pub timeout: u64,

    /// Optional local output path to download the finished artifact/result into.
    #[arg(long, value_name = "PATH")]
    pub out: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct JobResultArgs {
    /// Target job identifier.
    pub job_id: String,

    /// Optional tool identifier to invoke full tool-specific binary hydration.
    #[arg(long, value_name = "TOOL_ID")]
    pub tool: Option<String>,

    /// Optional local output path to save downloaded bytes or JSON result.
    #[arg(long, value_name = "PATH")]
    pub out: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct JobCancelArgs {
    /// Target job identifier.
    pub job_id: String,

    /// Confirm job cancellation non-interactively.
    #[arg(short = 'y', long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct JobsSeenArgs {
    /// Optional specific job IDs to mark seen (repeatable; marks all unseen if omitted).
    #[arg(long = "job-id", value_name = "JOB_ID")]
    pub job_ids: Vec<String>,
}

#[derive(Debug, Args)]
pub struct StoreCreateArgs {
    /// Store display name (1 to 60 characters).
    pub name: String,

    /// Initial cloud storage provider to activate (`aws_s3`, `cloudflare_r2`, `azure_blob`, `alibaba_oss`, `gcp_gcs`).
    #[arg(long, default_value = "aws_s3", value_name = "PROVIDER")]
    pub provider: String,

    /// Skip immediate cloud provider provisioning (`setup_pending`).
    #[arg(long)]
    pub no_provision: bool,

    /// Explicit idempotency key (16-128 [A-Za-z0-9_-] characters) for safe retries.
    #[arg(long, value_name = "KEY")]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Args)]
pub struct StoreRemoveArgs {
    /// Target store identifier (e.g. store_...).
    pub store_id: String,

    /// Automatically soft-delete active files and purge companion history before deleting the Store.
    #[arg(long)]
    pub force: bool,

    /// Confirm irreversible Store removal non-interactively.
    #[arg(short = 'y', long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct StoreMetaArgs {
    /// Target store identifier.
    pub store_id: String,

    /// Target artifact identifier.
    pub artifact_id: String,

    /// Print only the companion `.meta.md` Markdown narrative.
    #[arg(long)]
    pub markdown: bool,
}

#[derive(Debug, Args)]
pub struct StoreEnrichArgs {
    /// Target store identifier.
    pub store_id: String,

    /// Target artifact identifier.
    pub artifact_id: String,

    /// Short visual/semantic caption or summary.
    #[arg(long, value_name = "TEXT")]
    pub caption: Option<String>,

    /// Extracted plain text / OCR / transcript searchable in Directory V3.
    #[arg(long = "text", value_name = "TEXT")]
    pub extracted_text: Option<String>,

    /// Search label / tag (repeatable).
    #[arg(long = "label", value_name = "LABEL")]
    pub labels: Vec<String>,

    /// Primary content language tag (e.g. `en`, `th`, `ja`).
    #[arg(long, value_name = "LANG")]
    pub language: Option<String>,
}

#[derive(Debug, Args)]
pub struct StoreCatArgs {
    /// Target store identifier.
    pub store_id: String,

    /// Target artifact identifier.
    pub artifact_id: String,

    /// Truncate output after at most N bytes.
    #[arg(long, value_name = "BYTES")]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Args)]
pub struct StorePrefsArgs {
    /// Set cross-device Auto-Save default (`true` or `false`).
    #[arg(long, value_name = "BOOL")]
    pub auto_save: Option<bool>,

    /// Active default Store ID.
    #[arg(long, value_name = "STORE_ID")]
    pub store: Option<String>,

    /// Cross-device cross-border consent preference (`true` or `false`).
    #[arg(long, value_name = "BOOL")]
    pub cross_border_consent: Option<bool>,
}

#[derive(Debug, Args)]
pub struct StoreExpandArgs {
    /// Optional target Store ID (if upgrading capacity for a specific store).
    pub store_id: Option<String>,

    /// Upgrade SKU: `storage_5gb` (+5 GB for $5) or `store_slot` (+1 Store slot for $5).
    #[arg(long, value_name = "SKU")]
    pub sku: Option<String>,

    /// Pay instantly using Prepaid USD Wallet balance ($5). Default payment mode unless --stripe is passed.
    #[arg(long)]
    pub wallet: bool,

    /// Create a Stripe Checkout session instead of paying with Wallet balance.
    #[arg(long)]
    pub stripe: bool,

    /// Confirm purchase non-interactively (required when non-interactive with --wallet).
    #[arg(short = 'y', long)]
    pub yes: bool,

    /// Explicit idempotency key for safe wallet retry.
    #[arg(long, value_name = "KEY")]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Args)]
pub struct StoreHistoryArgs {
    #[command(subcommand)]
    pub action: StoreHistorySubcommand,
}

#[derive(Debug, Subcommand)]
pub enum StoreHistorySubcommand {
    /// Permanently purge soft-deleted deliverable companion metadata (.meta.json/.meta.md) & tombstones ($0.00 free).
    Purge(StoreHistoryPurgeArgs),
}

#[derive(Debug, Args)]
pub struct StoreHistoryPurgeArgs {
    /// Target Store ID or name/slug (defaults to active_store).
    pub store_id: Option<String>,

    /// Optional specific deleted artifact IDs to purge (purges up to 99 deleted items if omitted).
    #[arg(long = "artifact-id", value_name = "ARTIFACT_ID")]
    pub artifact_ids: Vec<String>,

    /// Confirm irreversible purge non-interactively.
    #[arg(short = 'y', long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct StoreIdArg {
    /// Target store ID or name/slug (defaults to active_store).
    pub store_id: Option<String>,
}

#[derive(Debug, Args)]
pub struct StoreFilesArgs {
    /// Target store ID or name/slug (defaults to active_store).
    pub store_id: Option<String>,

    /// Include previously deleted deliverable history records.
    #[arg(long)]
    pub include_deleted_history: bool,
}

#[derive(Debug, Args)]
pub struct StoreUploadArgs {
    /// Target store identifier.
    pub store_id: String,

    /// Path to local file to upload.
    pub file_path: PathBuf,

    /// Preferred cloud vault provider (aws_s3, cloudflare_r2, gcp_gcs, azure_blob, alibaba_oss).
    #[arg(long, value_name = "PROVIDER")]
    pub provider: Option<String>,

    /// Explicit MIME Content-Type (auto-inferred from extension if omitted).
    #[arg(long, value_name = "MIME")]
    pub media_type: Option<String>,
}

#[derive(Debug, Args)]
pub struct StoreSearchArgs {
    /// Target store identifier (required; no implicit active_store fallback).
    pub store_id: String,

    /// Search query terms (may be empty when using --location/--tool/--category filters).
    #[arg(num_args = 0..)]
    pub query: Vec<String>,

    /// Maximum search hits to return.
    #[arg(long, default_value_t = 24, value_name = "N")]
    pub limit: u32,

    /// Filter by storage location Country · City (e.g. singapore, jurong, virginia, edge).
    #[arg(long, value_name = "LOCATION")]
    pub location: Option<String>,

    /// Filter by tool identifier (e.g. ocr, aidge-smart-matting).
    #[arg(long, value_name = "TOOL_ID")]
    pub tool: Option<String>,

    /// Filter by media category (e.g. image, pdf, document, structured).
    #[arg(long, value_name = "CATEGORY")]
    pub category: Option<String>,

    /// Include deleted deliverable history records.
    #[arg(long)]
    pub include_deleted: bool,
}

#[derive(Debug, Args)]
pub struct StoreAskArgs {
    /// Target store identifier (required; no implicit active_store fallback).
    pub store_id: String,

    /// Question to ask about the store contents (pass '-' to read from stdin).
    #[arg(required = true, num_args = 1..)]
    pub question: Vec<String>,

    /// Filter retrieval to a storage location Country · City (e.g. singapore, jurong, virginia, edge).
    #[arg(long, value_name = "LOCATION")]
    pub location: Option<String>,

    /// Filter retrieval to a specific tool identifier.
    #[arg(long, value_name = "TOOL_ID")]
    pub tool: Option<String>,

    /// Optional JSON conversation context file (<= 48 KB).
    #[arg(long, value_name = "PATH")]
    pub context_file: Option<PathBuf>,

    /// Optional ephemeral Memory Bridge session ID to hydrate context and record this turn.
    #[arg(long, value_name = "SESSION_ID")]
    pub session: Option<String>,

    /// Print retrieval diagnostics (answer_mode, directory_route, query_plan, hit scores, latency, tokens).
    #[arg(long)]
    pub explain: bool,

    /// Explicit Idempotency-Key header (auto-generated if omitted).
    #[arg(long, value_name = "KEY")]
    pub idempotency_key: Option<String>,

    /// Number of retries on transient 502/503/504 or network error with the same Idempotency-Key.
    #[arg(long, default_value_t = 1, value_name = "N")]
    pub retries: u32,
}

#[derive(Debug, Args)]
pub struct StoreBackfillArgs {
    /// Target store identifier (required).
    pub store_id: String,

    /// Maximum artifacts to inspect in this backfill pass (1-200).
    #[arg(long, default_value_t = 100, value_name = "N")]
    pub limit: u32,

    /// Report which legacy artifacts lack companion metadata without writing changes.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct StoreDownloadArgs {
    /// Target store identifier.
    pub store_id: String,

    /// Artifact identifier to download.
    pub artifact_id: String,

    /// Local output file path (defaults to artifact's filename in current directory).
    #[arg(short, long, value_name = "PATH")]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct StoreDeleteArgs {
    /// Target store identifier.
    pub store_id: String,

    /// One or more artifact identifiers to delete.
    #[arg(required = true, num_args = 1..)]
    pub artifact_ids: Vec<String>,

    /// Skip interactive confirmation prompt (required in non-interactive shells).
    #[arg(short = 'y', long)]
    pub yes: bool,
}

#[derive(Debug, Args, Default, Clone)]
pub struct DoctorArgs {
    /// Query GitHub Releases to check whether a newer CLI version is available.
    #[arg(long)]
    pub check_update: bool,
}

#[derive(Debug, Args, Default, Clone)]
pub struct UpdateArgs {
    /// Check whether a newer GitHub Release exists without modifying the binary.
    #[arg(long)]
    pub check: bool,

    /// Install a specific release tag (e.g. v0.2.0 or 0.2.0).
    #[arg(long, value_name = "TAG")]
    pub version: Option<String>,

    /// Reinstall even when already running the target version.
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct MemoryArgs {
    #[command(subcommand)]
    pub action: MemorySubcommand,
}

#[derive(Debug, Subcommand)]
pub enum MemorySubcommand {
    /// Create a temporary off-quota TTL memory session bound strictly to <STORE_ID>.
    Create(MemoryCreateArgs),
    /// List active (non-expired) memory sessions for <STORE_ID>.
    List(MemoryStoreOnlyArgs),
    /// Inspect a memory session, boundary metrics, facts, and recent turns.
    Inspect(MemorySessionRefArgs),
    /// Append a user/assistant turn or pair into a memory session (auto-compacts near window limit).
    Append(MemoryAppendArgs),
    /// Export ready-to-paste context for OpenAI, Anthropic, Gemini, Speconaut, or Markdown.
    Context(MemoryContextArgs),
    /// Compact older raw turns into rolling summary and key facts.
    Compact(MemorySessionRefArgs),
    /// Generate a clean handoff summary (optionally spawning a fresh continuation session).
    Handoff(MemoryHandoffArgs),
    /// Save a permanent Markdown snapshot artifact inside <STORE_ID> (chat_memory_snapshot).
    Snapshot(MemorySnapshotArgs),
    /// Delete a temporary memory session immediately.
    Delete(MemoryDeleteArgs),
}

#[derive(Debug, Args)]
pub struct MemoryStoreOnlyArgs {
    /// Target store identifier (required).
    pub store_id: String,
}

#[derive(Debug, Args)]
pub struct MemorySessionRefArgs {
    /// Target store identifier (required).
    pub store_id: String,
    /// Memory session ID (mem_...).
    pub session_id: String,
}

#[derive(Debug, Args)]
pub struct MemoryCreateArgs {
    /// Target store identifier (required).
    pub store_id: String,
    /// Friendly session title.
    #[arg(long, value_name = "NAME")]
    pub title: Option<String>,
    /// Auto-expiry TTL in hours (1-168).
    #[arg(long, default_value_t = 24, value_name = "HOURS")]
    pub ttl_hours: u32,
    /// Maximum conversational turns before hard boundary stop (4-100).
    #[arg(long, default_value_t = 20, value_name = "N")]
    pub max_turns: u32,
    /// Maximum estimated context tokens before hard boundary stop (1000-64000).
    #[arg(long, default_value_t = 12000, value_name = "N")]
    pub max_tokens: u32,
    /// Recent raw turn pairs kept uncompacted (2-20).
    #[arg(long, default_value_t = 6, value_name = "N")]
    pub window_turns: u32,
    /// Seed this fresh session from an existing session's handoff summary in the same Store.
    #[arg(long, value_name = "SESSION_ID")]
    pub from_handoff: Option<String>,
}

#[derive(Debug, Args)]
pub struct MemoryAppendArgs {
    /// Target store identifier (required).
    pub store_id: String,
    /// Memory session ID (mem_...).
    pub session_id: String,
    /// User message text (for pair append).
    #[arg(long, value_name = "TEXT")]
    pub user: Option<String>,
    /// Assistant message text (for pair append).
    #[arg(long, value_name = "TEXT")]
    pub assistant: Option<String>,
    /// Single message role (`user` or `assistant`).
    #[arg(long, value_name = "ROLE")]
    pub role: Option<String>,
    /// Single message content (pass '-' to read from stdin).
    #[arg(long, value_name = "TEXT")]
    pub content: Option<String>,
    /// Optional model label recorded on assistant turn.
    #[arg(long, value_name = "MODEL")]
    pub model: Option<String>,
}

#[derive(Debug, Args)]
pub struct MemoryContextArgs {
    /// Target store identifier (required).
    pub store_id: String,
    /// Memory session ID (mem_...).
    pub session_id: String,
    /// Export format: all, openai, anthropic, gemini, speconaut, or markdown.
    #[arg(long, default_value = "all", value_name = "FMT")]
    pub format: String,
}

#[derive(Debug, Args)]
pub struct MemoryHandoffArgs {
    /// Target store identifier (required).
    pub store_id: String,
    /// Memory session ID (mem_...).
    pub session_id: String,
    /// Automatically create a fresh continuation session seeded with the handoff summary.
    #[arg(long)]
    pub create_next: bool,
    /// Optional title for the new session when --create-next is set.
    #[arg(long, value_name = "NAME")]
    pub title: Option<String>,
}

#[derive(Debug, Args)]
pub struct MemorySnapshotArgs {
    /// Target store identifier (required).
    pub store_id: String,
    /// Memory session ID (mem_...).
    pub session_id: String,
    /// Optional custom Markdown filename inside the Store.
    #[arg(long, value_name = "NAME")]
    pub filename: Option<String>,
}

#[derive(Debug, Args)]
pub struct MemoryDeleteArgs {
    /// Target store identifier (required).
    pub store_id: String,
    /// Memory session ID (mem_...).
    pub session_id: String,
    /// Skip confirmation prompt.
    #[arg(short = 'y', long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct StoreListArgs {
    /// Also include stores shared with you via policy-based sharing grants.
    #[arg(long)]
    pub include_shared: bool,
}

#[derive(Debug, Args)]
pub struct StorePolicyArgs {
    /// Target store identifier (required).
    pub store_id: String,

    /// Enable or disable external sharing (`true` or `false`).
    #[arg(long, value_name = "BOOL")]
    pub allow_external_shares: Option<bool>,

    /// Default raw-file download block for shared grantees (`true` or `false`).
    #[arg(long, value_name = "BOOL")]
    pub default_deny_download_raw: Option<bool>,

    /// Maximum allowed grant TTL in hours (1-8760).
    #[arg(long, value_name = "HOURS")]
    pub max_grant_ttl_hours: Option<u32>,

    /// Audit log retention in days (7-365).
    #[arg(long, value_name = "DAYS")]
    pub audit_retention_days: Option<u32>,
}

#[derive(Debug, Args)]
pub struct StoreShareArgs {
    /// Target store identifier (required).
    pub store_id: String,

    /// Grantee email address or user ID.
    #[arg(long, value_name = "EMAIL_OR_USER_ID")]
    pub to: String,

    /// Granted role: `editor`, `reader`, or `ai_asker` (`owner` cannot be granted).
    #[arg(long, default_value = "reader", value_name = "ROLE")]
    pub role: String,

    /// Grant expiry TTL in hours (bounded by store policy max_grant_ttl_hours).
    #[arg(long, value_name = "HOURS")]
    pub ttl_hours: Option<u32>,

    /// Block raw file downloads for this grantee (`true` or `false`; always true for ai_asker).
    #[arg(long, value_name = "BOOL")]
    pub deny_download_raw: Option<bool>,

    /// Allow grantee to use private Context Memory Bridge sessions (`true` or `false`).
    #[arg(long, value_name = "BOOL")]
    pub allow_memory_bridge: Option<bool>,

    /// Allow editor grantee to save Markdown snapshots into the Store (`true` or `false`).
    #[arg(long, value_name = "BOOL")]
    pub allow_snapshot: Option<bool>,

    /// Optional friendly label for this share grant.
    #[arg(long, value_name = "TEXT")]
    pub label: Option<String>,
}

#[derive(Debug, Args)]
pub struct StoreSharesArgs {
    /// Target store identifier (required).
    pub store_id: String,

    /// Include revoked and expired grants.
    #[arg(long)]
    pub include_revoked: bool,
}

#[derive(Debug, Args)]
pub struct StoreUnshareArgs {
    /// Target store identifier (required).
    pub store_id: String,

    /// Grant identifier to revoke (`sgr_...`).
    pub grant_id: String,
}

#[derive(Debug, Args)]
pub struct StoreAuditArgs {
    /// Target store identifier (required).
    pub store_id: String,

    /// Maximum audit events to return (1-200).
    #[arg(long, default_value_t = 50, value_name = "N")]
    pub limit: u32,

    /// Filter by outcome (`allow` or `deny`).
    #[arg(long, value_name = "OUTCOME")]
    pub outcome: Option<String>,

    /// Filter by action substring (e.g. `download`, `shares`, `ask`).
    #[arg(long, value_name = "ACTION")]
    pub action: Option<String>,
}

#[derive(Debug, Args)]
pub struct CompletionsArgs {
    /// Target shell for completion script generation.
    #[arg(value_enum)]
    pub shell: Shell,
}

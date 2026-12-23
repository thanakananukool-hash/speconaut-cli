pub mod api;
pub mod cli;
pub mod commands;
pub mod error;
pub mod secret;
pub mod storage;

use clap::CommandFactory;
use clap_complete::generate;

use cli::{AuthSubcommand, Cli, Commands};
use commands::RuntimeContext;
use error::CliError;

pub async fn dispatch(cli: Cli) -> Result<(), CliError> {
    if let Commands::Completions(args) = &cli.command {
        let mut cmd = Cli::command();
        generate(args.shell, &mut cmd, "speconaut", &mut std::io::stdout());
        return Ok(());
    }

    let mut ctx = RuntimeContext::from_cli(&cli)?;
    match &cli.command {
        Commands::Login(args) => commands::auth::run_login(&mut ctx, args).await,
        Commands::Logout(args) => commands::auth::run_logout(&mut ctx, args).await,
        Commands::Whoami => commands::auth::run_whoami(&ctx).await,
        Commands::Auth(auth_args) => match &auth_args.action {
            AuthSubcommand::Status | AuthSubcommand::Whoami => {
                commands::auth::run_whoami(&ctx).await
            }
            AuthSubcommand::Login(args) => commands::auth::run_login(&mut ctx, args).await,
            AuthSubcommand::Logout(args) => commands::auth::run_logout(&mut ctx, args).await,
        },
        Commands::Ask(args) => commands::ask::run_ask(&ctx, args).await,
        Commands::Usage(args) => commands::usage::run_usage(&ctx, args).await,
        Commands::Stores(args) => commands::stores::run_stores(&ctx, &args.action).await,
        Commands::Tools(args) => commands::tools::run_tools(&ctx, &args.action).await,
        Commands::Jobs(args) => commands::jobs::run_jobs(&ctx, &args.action).await,
        Commands::Config(args) => commands::config::run_config(&mut ctx, &args.action).await,
        Commands::Wallet => commands::config::run_wallet(&ctx).await,
        Commands::Memory(args) => commands::memory::run_memory(&ctx, &args.action).await,
        Commands::Mcp(args) => commands::mcp::run_mcp(&ctx, &args.action).await,
        Commands::Doctor(args) => commands::doctor::run_doctor(&ctx, args).await,
        Commands::Update(args) => commands::update::run_update(&ctx, args).await,
        Commands::Completions(_) => Ok(()),
    }
}

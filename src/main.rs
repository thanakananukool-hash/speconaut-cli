use std::process;

use clap::Parser;
use speconaut_cli::cli::Cli;
use speconaut_cli::dispatch;

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let json_mode = cli.json;

    if let Err(err) = dispatch(cli).await {
        if json_mode {
            eprintln!("{}", serde_json::to_string_pretty(&err.to_json_value()).unwrap());
        } else {
            eprintln!("Error [{}]: {}", err.code(), err);
        }
        process::exit(err.exit_code());
    }
}

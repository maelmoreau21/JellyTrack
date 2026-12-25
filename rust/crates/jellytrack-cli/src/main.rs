//! `jellytrack` binary entrypoint.

use std::process::ExitCode;

use clap::Parser;
use jellytrack_cli::cli::Cli;

#[tokio::main]
async fn main() -> ExitCode {
    jellytrack_cli::load_dotenv();

    let cli = Cli::parse();
    if let Err(err) = jellytrack_cli::run(cli).await {
        eprintln!("{err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

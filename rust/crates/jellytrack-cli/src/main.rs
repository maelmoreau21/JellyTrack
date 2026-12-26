//! `jellytrack` binary entrypoint.

use std::process::ExitCode;

use clap::Parser;
use jellytrack_cli::cli::Cli;

fn main() -> ExitCode {
    jellytrack_cli::load_dotenv();
    let cli = Cli::parse();

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(jellytrack_cli::run(cli));
    // Dropping the runtime would wait for the compression of an abandoned backup.
    runtime.shutdown_background();

    if let Err(err) = result {
        eprintln!("{err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

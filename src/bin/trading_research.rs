#[path = "../main/cli.rs"]
mod cli;
#[path = "../main/dispatch.rs"]
mod dispatch;
#[path = "../main/ownership.rs"]
mod ownership;

use clap::Parser;
use cli::Cli;
use tracing_subscriber::{EnvFilter, fmt::format::FmtSpan};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let arguments = std::env::args_os().collect::<Vec<_>>();
    if arguments.get(1).is_some_and(|command| {
        matches!(
            ownership::command_owner(command),
            ownership::CommandOwner::Runtime | ownership::CommandOwner::Operations
        )
    }) {
        eprintln!("error: runtime-only command; use trading_system");
        std::process::exit(2);
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_span_events(FmtSpan::CLOSE)
        .init();

    let cli = Cli::parse_from(arguments);
    dispatch::dispatch(cli.command).await
}

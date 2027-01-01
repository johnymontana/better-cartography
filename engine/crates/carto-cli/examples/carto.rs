//! Draft-only command harness while the main command registry is busy.
use clap::{Parser, Subcommand};

#[path = "../src/publish.rs"]
mod publish;

#[derive(Parser)]
#[command(name = "carto")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Verify and query published maps.
    Publish {
        #[command(subcommand)]
        action: publish::PublishAction,
    },
    /// Describe and generate field return files.
    Field {
        #[command(subcommand)]
        action: publish::FieldAction,
    },
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Publish { action } => publish::run(action),
        Command::Field { action } => publish::run_field(action),
    }
}

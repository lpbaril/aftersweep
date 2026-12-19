//! Core of the `aftersweep` command line: read-only scanning of agent leftovers.

pub mod authors;
pub mod clock;
pub mod detect;
pub mod git;
pub mod inuse;
pub mod location;
pub mod model;
pub mod paths;
pub mod protect;

use clap::{Parser, Subcommand};
use std::process::ExitCode;

/// Finds leftovers from coding agents. Stage 1 only reads; it never changes anything.
#[derive(Parser, Debug)]
#[command(name = "aftersweep", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Scan this computer for agent leftovers (read-only)
    Scan,
    /// Show or find agent conversations (read-only)
    Conversation,
}

/// Runs the command line; returns the process exit code.
pub fn run(cli: Cli) -> ExitCode {
    let name = match cli.command {
        Command::Scan => "scan",
        Command::Conversation => "conversation",
    };
    eprintln!("aftersweep {name}: not built yet");
    ExitCode::from(2)
}

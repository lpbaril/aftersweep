//! Core of the `aftersweep` command line: read-only scanning of agent leftovers.

pub mod authors;
pub mod clock;
pub mod commands;
pub mod detect;
pub mod git;
pub mod inuse;
pub mod location;
pub mod model;
pub mod output;
pub mod paths;
pub mod protect;

use clap::{Args, Parser, Subcommand};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::SystemTime;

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
    Scan(ScanArgs),
    /// Print the commands that reopen the conversation that made a leftover (read-only)
    Conversation(ConversationArgs),
}

#[derive(Args, Debug)]
pub struct ScanArgs {
    /// Write the schema 1 JSON document to stdout, and nothing else
    #[arg(long)]
    pub json: bool,
    /// An extra folder to scan, besides the home folder and the folders in it that hold projects
    /// (repeatable)
    #[arg(long = "root", value_name = "folder")]
    pub roots: Vec<PathBuf>,
}

#[derive(Args, Debug)]
pub struct ConversationArgs {
    /// The leftover (worktree, task folder, clone or build output)
    pub path: PathBuf,
    /// An extra folder to scan, as for `scan` (repeatable)
    #[arg(long = "root", value_name = "folder")]
    pub roots: Vec<PathBuf>,
}

/// Runs the command line; returns the process exit code (0 success, 1 refused or failed; the
/// argument parser exits with 2 on usage errors).
pub fn run(cli: Cli) -> ExitCode {
    let code = commands::guarded(
        || {
            let mut out = io::stdout().lock();
            let mut err = io::stderr().lock();
            match home_and_detector(&cli, &mut err) {
                None => 1,
                Some((home, detector)) => match &cli.command {
                    Command::Scan(args) => commands::scan(
                        &detector,
                        args.json,
                        &home,
                        SystemTime::now(),
                        &mut out,
                        &mut err,
                    ),
                    Command::Conversation(args) => {
                        commands::conversation(&detector, &args.path, &home, &mut out, &mut err)
                    }
                },
            }
        },
        &mut io::stderr(),
    );
    ExitCode::from(code)
}

fn home_and_detector(cli: &Cli, err: &mut dyn Write) -> Option<(PathBuf, detect::Detector)> {
    let roots = match &cli.command {
        Command::Scan(args) => args.roots.clone(),
        Command::Conversation(args) => args.roots.clone(),
    };
    let found = commands::home_folder()
        .and_then(|home| commands::live_detector(&home, roots).map(|d| (home, d)));
    match found {
        Ok(found) => Some(found),
        Err(why) => {
            let _ = writeln!(err, "aftersweep: {why}");
            None
        }
    }
}

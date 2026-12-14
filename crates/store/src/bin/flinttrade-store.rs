//! `flinttrade-store`: take, list, check and restore workspace snapshots.
//!
//! Stop FlintTrade first: every command claims the workspace the way the
//! backend does and refuses while anything else is using it. This command
//! moves into `flinttrade-cli` when that app lands.

#![allow(clippy::print_stdout)]

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use flinttrade_store::{Snapshot, Workspace, WorkspaceLease};

#[derive(Parser)]
#[command(
    name = "flinttrade-store",
    about = "Take, list, check and restore FlintTrade workspace snapshots"
)]
struct Cli {
    /// The workspace to use; by default the one the backend would use.
    #[arg(long, global = true)]
    workspace: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Snapshot the workspace.
    Snapshot {
        /// A tag for the snapshot, such as the version about to migrate.
        #[arg(long, default_value = "manual")]
        tag: String,
    },
    /// List the workspace's snapshots, oldest first.
    List,
    /// Check that a snapshot is complete and unchanged.
    Verify {
        /// The snapshot's name, as `list` shows it.
        name: String,
    },
    /// Put the workspace back as it was in a snapshot. The files it replaces
    /// are kept in the snapshots folder.
    Restore {
        /// The snapshot's name, as `list` shows it.
        name: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("flinttrade-store: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    let workspace = match cli.workspace {
        Some(path) => Workspace::at(path)?,
        None => Workspace::resolve()?,
    };
    let lease = WorkspaceLease::acquire(&workspace)?;
    match cli.command {
        Command::Snapshot { tag } => {
            let snapshot = Snapshot::take(&lease, &tag)?;
            println!("{} ({} files)", snapshot.name(), snapshot.files().len());
        }
        Command::List => {
            for snapshot in Snapshot::list(&lease)? {
                println!(
                    "{}\t{}\t{} files",
                    snapshot.name(),
                    snapshot.created_utc(),
                    snapshot.files().len()
                );
            }
        }
        Command::Verify { name } => {
            Snapshot::open(&lease, &name)?.verify()?;
            println!("{name} is complete and unchanged");
        }
        Command::Restore { name } => {
            let restored = Snapshot::open(&lease, &name)?.restore(&lease)?;
            println!("restored {} files from {name}", restored.restored.len());
            if let Some(dir) = restored.replaced_dir {
                println!(
                    "the {} files it replaced are in {}",
                    restored.replaced.len(),
                    dir.display()
                );
            }
        }
    }
    Ok(())
}

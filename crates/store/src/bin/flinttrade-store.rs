//! `flinttrade-store`: take, list, check and restore workspace snapshots,
//! check a workspace's databases, and make and restore the user's backups.
//!
//! Stop FlintTrade first: every command but the backup ones that only read
//! the workspace claims it the way the backend does, and refuses while
//! anything else is using it. This command moves into `flinttrade-cli` when
//! that app lands.

#![allow(clippy::print_stdout)]

use std::io::{IsTerminal as _, Read as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use flinttrade_store::backup::{
    self, Accounts, Backups, Choices, ExposeSecret as _, Reason, SecretString,
};
use flinttrade_store::databases::{self, Finding};
use flinttrade_store::{Snapshot, Workspace, WorkspaceLease};

const VERSION: &str = include_str!("../../../../VERSION");

#[derive(Parser)]
#[command(
    name = "flinttrade-store",
    about = "Take, list, check and restore FlintTrade workspace snapshots, and check a workspace's databases"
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
    /// Check every database in the workspace against the schemas FlintTrade
    /// writes, read-only. Best run on a copy of the workspace.
    Check,
    /// The user's backup: one encrypted file with everything but the keys.
    Backup {
        /// The folder with the desk's own files, its layouts and look; by
        /// default the one the desk uses.
        #[arg(long)]
        desk: Option<PathBuf>,
        #[command(subcommand)]
        command: BackupCommand,
    },
}

#[derive(Subcommand)]
enum BackupCommand {
    /// Choose the passphrase, and where backups go. Older backups keep the
    /// passphrase they were made with.
    Setup {
        /// Where backups go, such as another drive; by default the backups
        /// folder in the workspace.
        #[arg(long)]
        folder: Option<PathBuf>,
        /// How many daily backups to keep.
        #[arg(long, default_value_t = Choices::default().keep_daily)]
        keep: u16,
        /// Put downloaded prices and contract lists in too.
        #[arg(long)]
        prices: bool,
    },
    /// Make a backup now. FlintTrade may be running.
    Now,
    /// List the backups, oldest first.
    List,
    /// Open a backup and check every file in it. Changes nothing.
    Check {
        /// The backup file.
        file: PathBuf,
    },
    /// Put the workspace back as it was in a backup, or bring it to a new
    /// computer. Stop FlintTrade first.
    Restore {
        /// The backup file.
        file: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("flinttrade-store: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let workspace = match cli.workspace {
        Some(path) => Workspace::at(path)?,
        None => Workspace::resolve()?,
    };
    if let Command::Backup { desk, command } = cli.command {
        let backups = Backups::new(&workspace, desk.or_else(backup::desk_folder));
        run_backup(&workspace, &backups, command)?;
        return Ok(ExitCode::SUCCESS);
    }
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
        Command::Check => return Ok(check(&lease)?),
        Command::Backup { .. } => unreachable!("handled above"),
    }
    Ok(ExitCode::SUCCESS)
}

/// Print one line per database file; fail when the store would refuse any.
fn check(lease: &WorkspaceLease) -> Result<ExitCode, databases::DatabaseError> {
    let mut failed = 0;
    for (path, finding) in databases::check_workspace(lease)? {
        match finding {
            Finding::Matches { tables, rows } => {
                println!("ok       {path}\t{tables} tables, {rows} rows");
            }
            Finding::Refused { code, detail } => {
                failed += 1;
                println!("refused  {path}\t{code}: {detail}");
            }
            Finding::Vault => println!("vault    {path}\tchecked when opened with its password"),
            Finding::Unknown => println!("unknown  {path}\tnot a database FlintTrade keeps today"),
        }
    }
    Ok(if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn run_backup(
    workspace: &Workspace,
    backups: &Backups,
    command: BackupCommand,
) -> Result<(), Box<dyn std::error::Error>> {
    match command {
        BackupCommand::Setup {
            folder,
            keep,
            prices,
        } => {
            let passphrase = new_passphrase()?;
            backups.set_up(
                &passphrase,
                Choices {
                    folder,
                    keep_daily: keep,
                    include_prices: prices,
                },
            )?;
            println!("backups are set up");
            println!("keep the passphrase safe: without it nobody can open a backup");
        }
        BackupCommand::Now => {
            let made = backups.make(Reason::Asked, VERSION.trim().trim_start_matches('v'))?;
            println!("{} ({} files)", made.path.display(), made.files);
            for file in made.missing {
                println!("left out  {}\t{}", file.path, file.why);
            }
        }
        BackupCommand::List => {
            for backup in backups.list()? {
                println!("{}\t{} bytes", backup.path.display(), backup.size);
            }
        }
        BackupCommand::Check { file } => {
            let manifest = backups.check(&file, &passphrase("Passphrase: ")?)?;
            println!(
                "{} is complete: {} files, made {} by FlintTrade {}",
                file.display(),
                manifest.files.len(),
                manifest.created_utc,
                manifest.version
            );
            for file in manifest.left_out {
                println!("left out  {}\t{}", file.path, file.why);
            }
        }
        BackupCommand::Restore { file } => restore(workspace, backups, &file)?,
    }
    Ok(())
}

fn restore(
    workspace: &Workspace,
    backups: &Backups,
    file: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let lease = WorkspaceLease::acquire(workspace)?;
    let done = backups.restore(&lease, file, &passphrase("Passphrase: ")?)?;
    println!("restored {} files", done.restored);
    for path in done.kept {
        println!("kept this computer's own {path}");
    }
    if let Some(dir) = done.replaced_dir {
        println!("the files it replaced are in {}", dir.display());
    }
    match done.accounts {
        Accounts::Kept => println!("your broker accounts are as they were"),
        Accounts::ToConnect => println!("now connect your broker and services again"),
    }
    Ok(())
}

fn new_passphrase() -> Result<SecretString, Box<dyn std::error::Error>> {
    let first = passphrase("New passphrase: ")?;
    if std::io::stdin().is_terminal() {
        let again = passphrase("The same again: ")?;
        if first.expose_secret() != again.expose_secret() {
            return Err("the two passphrases differ".into());
        }
    }
    Ok(first)
}

/// Ask for a passphrase without showing it, or read it from a script's pipe.
fn passphrase(prompt: &str) -> std::io::Result<SecretString> {
    if std::io::stdin().is_terminal() {
        return Ok(rpassword::prompt_password(prompt)?.into());
    }
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    Ok(text.trim_end_matches(['\r', '\n']).to_owned().into())
}

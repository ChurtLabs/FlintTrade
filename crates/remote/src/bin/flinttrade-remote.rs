//! `flinttrade-remote`: pair, list and remove devices, on the computer
//! FlintTrade runs on.
//!
//! The desk will show the same in a window; until then this command does.
//! It works on the workspace's `remote` folder directly, so it runs only
//! where that folder is: on this computer, never from a remote device.
#![allow(
    clippy::print_stdout,
    reason = "a command that shows the user a code and a list"
)]

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use flinttrade_remote::devices::{self, DeviceId};
use flinttrade_remote::pairing;
use flinttrade_remote::store::RemoteDir;
use time::{OffsetDateTime, UtcOffset};

/// Pair, list and remove the devices that may reach FlintTrade over Tailscale.
#[derive(Debug, Parser)]
#[command(name = "flinttrade-remote", version)]
struct Args {
    /// The remote-access folder; the workspace's `remote` folder by default.
    #[arg(long, env = "FLINTTRADE_REMOTE_DIR")]
    dir: Option<std::path::PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show a new one-time pairing code (it replaces any code not yet used).
    Code,
    /// Take back the pairing code not yet used.
    Withdraw,
    /// List the paired devices.
    Devices,
    /// Remove a paired device: it can no longer reach FlintTrade.
    Revoke {
        /// The device's id, as `devices` lists it.
        id: String,
    },
}

/// India Standard Time, +05:30.
fn ist(unix: i64) -> String {
    let offset = UtcOffset::from_hms(5, 30, 0).unwrap_or(UtcOffset::UTC);
    match OffsetDateTime::from_unix_timestamp(unix) {
        Ok(at) => {
            let at = at.to_offset(offset);
            format!(
                "{:02} {} {} {:02}:{:02} IST",
                at.day(),
                month(at.month()),
                at.year(),
                at.hour(),
                at.minute()
            )
        }
        Err(_) => "an unknown time".to_owned(),
    }
}

fn month(month: time::Month) -> &'static str {
    use time::Month::{
        April, August, December, February, January, July, June, March, May, November, October,
        September,
    };
    match month {
        January => "Jan",
        February => "Feb",
        March => "Mar",
        April => "Apr",
        May => "May",
        June => "Jun",
        July => "Jul",
        August => "Aug",
        September => "Sep",
        October => "Oct",
        November => "Nov",
        December => "Dec",
    }
}

fn run(args: Args) -> anyhow::Result<()> {
    let dir = match args.dir {
        Some(dir) => RemoteDir::at(dir),
        None => RemoteDir::of_workspace()?,
    };
    let now = OffsetDateTime::now_utc().unix_timestamp();
    match args.command {
        Command::Code => {
            let code = pairing::issue(&dir, now)?;
            println!("Pairing code: {}", code.shown());
            println!(
                "Type it on the device within 5 minutes (until {}). It works once.",
                ist(code.expires_at)
            );
        }
        Command::Withdraw => {
            pairing::withdraw(&dir)?;
            println!("No pairing code is waiting now.");
        }
        Command::Devices => {
            let list = devices::list(&dir)?;
            if list.is_empty() {
                println!("No devices are paired.");
            }
            for device in list {
                println!(
                    "{}  {}  paired {}",
                    device.id,
                    device.name,
                    ist(device.paired_at)
                );
            }
        }
        Command::Revoke { id } => {
            let Some(id) = DeviceId::parse(&id) else {
                anyhow::bail!("That isn't a device id. Use the id `devices` lists.");
            };
            if devices::revoke(&dir, &id)? {
                println!("Removed. That device can no longer reach FlintTrade.");
            } else {
                println!("No paired device has that id.");
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("flinttrade-remote: {error:#}");
            ExitCode::FAILURE
        }
    }
}

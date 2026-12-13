//! `flinttrade-golden`: record and replay golden contracts. See the library docs.
#![allow(
    clippy::print_stdout,
    reason = "a command-line tool reports on standard output"
)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Result, anyhow};
use clap::{Parser, Subcommand};

use flinttrade_golden::cassette::{self, Kind};
use flinttrade_golden::normalize::Rules;
use flinttrade_golden::{record, replay};

#[derive(Parser)]
#[command(
    name = "flinttrade-golden",
    about = "Record and replay golden contracts"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Proxy a running backend and record every exchange until Ctrl-C.
    Record {
        /// Address to listen on; point the client here.
        #[arg(long, default_value = "127.0.0.1:5199")]
        listen: SocketAddr,
        /// The backend being recorded.
        #[arg(long, default_value = "http://127.0.0.1:5100")]
        upstream: String,
        /// Cassette to write.
        #[arg(long)]
        out: PathBuf,
    },
    /// Send a cassette's requests to a backend and compare the responses.
    Replay {
        /// Cassette to replay.
        cassette: PathBuf,
        /// The backend under test.
        #[arg(long, default_value = "http://127.0.0.1:5100")]
        target: String,
        /// Per-route rules for values that move (default: golden.toml beside
        /// the cassette, if there is one).
        #[arg(long)]
        rules: Option<PathBuf>,
        /// A secret the cassette needs, as name=value. Also read from
        /// FLINT_GOLDEN_SECRET_<NAME>.
        #[arg(long = "secret", value_parser = parse_secret)]
        secrets: Vec<(String, String)>,
        /// Longest wait for WebSocket messages after the last one sent, in ms.
        #[arg(long, default_value_t = 5_000)]
        websocket_wait_ms: u64,
        /// Pass even when some exchanges could not be replayed (a missing
        /// secret, a route golden.toml skips). Differences always fail.
        #[arg(long)]
        allow_skips: bool,
    },
    /// List what a cassette holds.
    Show { cassette: PathBuf },
}

fn parse_secret(text: &str) -> Result<(String, String)> {
    let (name, value) = text
        .split_once('=')
        .ok_or_else(|| anyhow!("expected name=value"))?;
    Ok((name.to_owned(), value.to_owned()))
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("flinttrade-golden: {error:#}");
            ExitCode::from(2)
        }
    }
}

async fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Command::Record {
            listen,
            upstream,
            out,
        } => {
            let recorder = record::Recorder::start(record::Options {
                listen,
                upstream: upstream.clone(),
                out: out.clone(),
            })
            .await?;
            eprintln!(
                "recording {upstream} at http://{} into {}; Ctrl-C to stop",
                recorder.addr,
                out.display()
            );
            tokio::signal::ctrl_c().await?;
            let count = recorder.stop().await;
            eprintln!("wrote {count} exchanges");
            Ok(ExitCode::SUCCESS)
        }
        Command::Replay {
            cassette: path,
            target,
            rules,
            secrets,
            websocket_wait_ms,
            allow_skips,
        } => {
            let exchanges = cassette::read(&path)?;
            let rules_path = rules.or_else(|| {
                let beside = path.with_file_name("golden.toml");
                beside.exists().then_some(beside)
            });
            let rules = match rules_path {
                Some(rules_path) => Rules::load(&rules_path)?,
                None => Rules::default(),
            };
            let report = replay::replay(
                &exchanges,
                &replay::Options {
                    target,
                    rules,
                    secrets,
                    websocket_wait: Duration::from_millis(websocket_wait_ms),
                },
            )
            .await?;
            print!("{}", report.render());
            let failed = report.differs() > 0 || (!allow_skips && report.skipped() > 0);
            Ok(if failed {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            })
        }
        Command::Show { cassette: path } => {
            for exchange in cassette::read(&path)? {
                match exchange.kind {
                    Kind::Http { request, response } => println!(
                        "#{} {:>6}ms {} {} -> {}",
                        exchange.seq, exchange.at_ms, request.method, request.path, response.status
                    ),
                    Kind::Websocket { path, frames, .. } => println!(
                        "#{} {:>6}ms WS {} ({} messages)",
                        exchange.seq,
                        exchange.at_ms,
                        path,
                        frames.len()
                    ),
                }
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

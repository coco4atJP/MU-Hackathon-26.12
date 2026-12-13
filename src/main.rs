use mu_hackathon_26_12::{board, core, feedback, http, runtime};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Parser)]
#[command(name = "factory", about = "Local Software RSI Factory")]
struct Cli {
    #[arg(long, global = true, default_value = "factory-rust.sqlite3")]
    db: PathBuf,
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    Demo,
    Collect,
    Report,
    Evaluate,
    Promote {
        #[arg(long)]
        approve: bool,
    },
    Rollback,
    Dream {
        #[arg(long, default_value_t = 3)]
        limit: usize,
    },
    Feedback {
        #[arg(long)]
        manifest: PathBuf,
    },
    Observe {
        #[arg(long)]
        manifest: PathBuf,
    },
    ObserveTester {
        #[arg(long)]
        manifest: PathBuf,
    },
    ObserveRuntime {
        #[arg(long)]
        manifest: PathBuf,
    },
    Issues {
        #[arg(long, default_value = "")]
        after: String,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    SwarmPlan {
        #[arg(long)]
        harness: PathBuf,
        #[arg(long)]
        repo: PathBuf,
        #[arg(long)]
        task: String,
    },
    SwarmImport {
        log: PathBuf,
        #[arg(long)]
        run: Option<String>,
    },
    Board {
        #[arg(long)]
        run: Option<String>,
        #[arg(long, default_value_t = 0)]
        after: u64,
        #[arg(long)]
        follow: bool,
        #[arg(long)]
        source_log: Option<PathBuf>,
    },
    Serve {
        #[arg(long)]
        runs: PathBuf,
        #[arg(long, default_value_t = 2)]
        poll_seconds: u64,
        #[arg(long, default_value_t = 0)]
        dream_interval: u64,
    },
    Dashboard {
        #[arg(long, default_value_t = 8787)]
        port: u16,
        /// Private IPv4 address on the VM; defaults to loopback with full details.
        #[arg(long, requires = "lan_cidr")]
        lan_ip: Option<std::net::Ipv4Addr>,
        /// Allowed directly connected client subnet, e.g. 192.168.1.0/24.
        #[arg(long, requires = "lan_ip")]
        lan_cidr: Option<String>,
    },
    FeedbackDemo {
        #[arg(long, default_value_t = 8790)]
        port: u16,
        /// Try the report form using your product's observation ports.
        #[arg(long)]
        manifest: Option<PathBuf>,
    },
    CheckMerge,
    CheckRelease,
}

fn show_board(
    db: &mut rusqlite::Connection,
    run: Option<&str>,
    mut after: u64,
    follow: bool,
    source_log: Option<&Path>,
) -> Result<Value> {
    const PAGE: usize = 200;
    let run = match (run, source_log) {
        (None, Some(path)) => Some(board::run_id(path)?),
        (id, _) => id,
    };
    loop {
        if let Some(path) = source_log
            && (!follow || path.exists())
        {
            board::import(db, path, run)?;
        }
        let events = board::read(db, run, after, PAGE, false)?;
        if !follow {
            return Ok(json!(events));
        }
        for event in &events {
            let mut out = io::stdout().lock();
            writeln!(out, "{event}")?;
            out.flush()?;
            after = event["seq"].as_u64().context("invalid board sequence")?;
        }
        if events.len() < PAGE {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

fn run(cli: Cli) -> Result<Option<Value>> {
    // Opening the DB may create it. Pure checks, demo and the read-only
    // dashboard must never take this path.
    let open = || core::db(&cli.db);
    let checked = match cli.command {
        Action::Demo => core::demo()?,
        Action::CheckMerge => {
            json!({"ready":core::read_json::<core::MergeCheck>(io::stdin().lock(),4096)?.ready()})
        }
        Action::CheckRelease => {
            json!({"ready":core::read_json::<core::ReleaseCheck>(io::stdin().lock(),4096)?.ready()})
        }
        Action::Dashboard {
            port,
            lan_ip,
            lan_cidr,
        } => {
            http::dashboard(&cli.db, port, lan_ip.zip(lan_cidr.as_deref()))?;
            return Ok(None);
        }
        Action::FeedbackDemo { port, manifest } => {
            http::product(&cli.db, port, manifest.as_deref())?;
            return Ok(None);
        }
        Action::Collect => core::collect(&mut open()?, io::stdin().lock())?,
        Action::Report => core::report(&open()?)?,
        Action::Evaluate => core::evaluate(&open()?)?,
        Action::Promote { approve } => core::transition(&mut open()?, true, approve)?,
        Action::Rollback => core::transition(&mut open()?, false, false)?,
        Action::Dream { limit } => core::dream(&mut open()?, limit)?,
        Action::Feedback { manifest } => feedback::accept(
            &mut open()?,
            &feedback::load(&manifest)?,
            core::read_json(io::stdin().lock(), 1024)?,
        )?,
        Action::Observe { manifest } => {
            let manifest = feedback::load(&manifest)?;
            let input = core::read_json(io::stdin().lock(), 1024)?;
            feedback::observe(&mut open()?, &manifest, input)?
        }
        Action::ObserveTester { manifest } => {
            let manifest = feedback::load(&manifest)?;
            let input = core::read_json(io::stdin().lock(), 1024)?;
            feedback::observe_tester(&mut open()?, &manifest, input)?
        }
        Action::ObserveRuntime { manifest } => {
            let manifest = feedback::load(&manifest)?;
            let input = core::read_json(io::stdin().lock(), 1024)?;
            feedback::observe_runtime(&mut open()?, &manifest, input)?
        }
        Action::Issues { after, limit } => json!(core::issues(&open()?, &after, limit)?),
        Action::SwarmPlan {
            harness,
            repo,
            task,
        } => board::plan(&mut open()?, &harness, &repo, &task)?,
        Action::SwarmImport { log, run } => board::import(&mut open()?, &log, run.as_deref())?,
        Action::Serve {
            runs,
            poll_seconds,
            dream_interval,
        } => {
            runtime::serve(&mut open()?, &runs, poll_seconds, dream_interval)?;
            return Ok(None);
        }

        Action::Board {
            run,
            after,
            follow,
            source_log,
        } => show_board(
            &mut open()?,
            run.as_deref(),
            after,
            follow,
            source_log.as_deref(),
        )?,
    };
    Ok(Some(checked))
}

fn main() -> std::process::ExitCode {
    let result = run(Cli::parse()).and_then(|v| {
        if let Some(value) = v {
            let mut out = io::stdout().lock();
            serde_json::to_writer_pretty(&mut out, &value)?;
            writeln!(out)?;
        }
        Ok(())
    });
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::ExitCode::from(2)
        }
    }
}

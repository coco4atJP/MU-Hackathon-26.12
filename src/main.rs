use mu_hackathon_26_12::{board, core, feedback, http, runtime};

use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    path::PathBuf,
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
    },
    FeedbackDemo {
        #[arg(long, default_value_t = 8790)]
        port: u16,
    },
    CheckMerge,
    CheckRelease,
}
fn demo() -> Result<Value> {
    let mut c = core::db(std::path::Path::new(":memory:"))?;
    let collection = core::collect(&mut c, core::EXAMPLE)?;
    let before = core::report(&c)?;
    let evaluation = core::evaluate(&c)?;
    let promotion = core::transition(&mut c, true, true)?;
    let after = core::report(&c)?;
    let rollback = core::transition(&mut c, false, false)?;
    Ok(
        json!({"collection":collection,"before":before,"evaluation":evaluation,"promotion":promotion,
        "after":after,"rollback":rollback,"restored":core::report(&c)?}),
    )
}
fn run(cli: Cli) -> Result<Option<Value>> {
    let checked = match cli.command {
        Action::Demo => demo()?,
        Action::CheckMerge => {
            json!({"ready":core::read_json::<core::MergeCheck>(io::stdin().lock(),4096)?.ready()})
        }
        Action::CheckRelease => {
            json!({"ready":core::read_json::<core::ReleaseCheck>(io::stdin().lock(),4096)?.ready()})
        }
        Action::Dashboard { port } => {
            http::dashboard(&cli.db, port)?;
            return Ok(None);
        }
        Action::FeedbackDemo { port } => {
            http::product(&cli.db, port)?;
            return Ok(None);
        }
        action => {
            let mut c = core::db(&cli.db)?;
            match action {
                Action::Collect => core::collect(&mut c, io::stdin().lock())?,
                Action::Report => core::report(&c)?,
                Action::Evaluate => core::evaluate(&c)?,
                Action::Promote { approve } => core::transition(&mut c, true, approve)?,
                Action::Rollback => core::transition(&mut c, false, false)?,
                Action::Dream { limit } => core::dream(&mut c, limit)?,
                Action::Feedback { manifest } => feedback::accept(
                    &mut c,
                    &feedback::load(&manifest)?,
                    core::read_json(io::stdin().lock(), 1024)?,
                )?,
                Action::Issues { after, limit } => json!(core::issues(&c, &after, limit)?),
                Action::SwarmPlan {
                    harness,
                    repo,
                    task,
                } => board::plan(&mut c, &harness, &repo, &task)?,
                Action::SwarmImport { log, run } => board::import(&mut c, &log, run.as_deref())?,
                Action::Serve {
                    runs,
                    poll_seconds,
                    dream_interval,
                } => {
                    runtime::serve(&mut c, &runs, poll_seconds, dream_interval)?;
                    return Ok(None);
                }
                Action::Board {
                    run,
                    mut after,
                    follow,
                    source_log,
                } => {
                    let run = match (run.as_deref(), source_log.as_deref()) {
                        (None, Some(p)) => Some(board::run_id(p)?),
                        (x, _) => x,
                    };
                    loop {
                        if let Some(path) = &source_log
                            && (!follow || path.exists())
                        {
                            board::import(&mut c, path, run)?;
                        }
                        let events = board::read(&c, run, after, 200, false)?;
                        if !follow {
                            break json!(events);
                        }
                        for x in &events {
                            let mut out = io::stdout().lock();
                            writeln!(out, "{x}")?;
                            out.flush()?;
                            after = x["seq"]
                                .as_u64()
                                .expect("board sequence is an unsigned integer");
                        }
                        if events.len() < 200 {
                            std::thread::sleep(Duration::from_secs(1));
                        }
                    }
                }
                _ => unreachable!("command handled at outer level"),
            }
        }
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

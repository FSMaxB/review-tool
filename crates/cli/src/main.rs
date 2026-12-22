use std::fs::{self, OpenOptions};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use clap::Parser;
use directories::BaseDirs;
use review_backend::{StartOptions, UserConfig};
use review_core::ids::RevsetText;
use review_tui::Exit;
use tracing_subscriber::EnvFilter;

/// How long the process waits for background threads after the interface closed.
const SHUTDOWN_GRACE: Duration = Duration::from_millis(100);

/// Review the commits of a jj revset in the terminal.
#[derive(Parser)]
struct Arguments {
    /// The commits to review, as a jj revset (for example `trunk()..@`).
    revset: String,
}

fn main() -> ExitCode {
    let started = Instant::now();
    let arguments = Arguments::parse();
    match run(arguments, started) {
        Ok(Exit::Quit) => ExitCode::SUCCESS,
        Ok(Exit::Failed(message)) => {
            eprintln!("review: {message}");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("review: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: Arguments, started: Instant) -> anyhow::Result<Exit> {
    let data_dir = BaseDirs::new()
        .context("cannot find the user's data directory")?
        .data_dir()
        .join("review");
    init_logging(&data_dir)?;

    let workspace_dir = std::env::current_dir().context("cannot read the current directory")?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("cannot start the async runtime")?;
    let exit = runtime.block_on(async {
        let transport = review_backend::start(StartOptions {
            workspace_dir,
            revset: RevsetText::new(arguments.revset.clone()),
            user_config: UserConfig::Load,
            data_dir,
        });
        review_tui::run(transport, started, arguments.revset).await
    });
    runtime.shutdown_timeout(SHUTDOWN_GRACE);
    Ok(exit?)
}

/// Logs go to a file because the interface owns the terminal.
fn init_logging(data_dir: &Path) -> anyhow::Result<()> {
    let logs = data_dir.join("logs");
    fs::create_dir_all(&logs).with_context(|| format!("creating {}", logs.display()))?;
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join("review.log"))
        .context("opening the log file")?;
    let filter = EnvFilter::try_from_env("REVIEW_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(Mutex::new(file))
        .with_ansi(false)
        .init();
    Ok(())
}

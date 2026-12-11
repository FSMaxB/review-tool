//! Measures the startup phases: `cargo run --release -p review-backend --example startup -- <workspace> <revset>`.

use std::path::PathBuf;
use std::time::Instant;

use review_backend::repo::load::{CurrentOperation, LoadedRepo, UserConfig};

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let started = Instant::now();
    let mut arguments = std::env::args().skip(1);
    let workspace_dir = PathBuf::from(arguments.next().expect("workspace path"));
    let revset = arguments.next().expect("revset");

    let loaded = LoadedRepo::load(&workspace_dir, UserConfig::Load).await?;
    let loaded_at = started.elapsed();

    let evaluated = loaded.evaluate(&[&revset]).await?;
    let evaluated_at = started.elapsed();

    let described = evaluated
        .iter()
        .map(|commit| {
            (
                commit
                    .description()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .len(),
                commit.author().name.len(),
            )
        })
        .count();
    let described_at = started.elapsed();

    let operation = CurrentOperation::read(loaded.workspace.repo_loader()).await?;
    let operation_read_at = started.elapsed();

    eprintln!("commits={} described={described}", evaluated.len());
    eprintln!("load_ms={}", loaded_at.as_millis());
    eprintln!("evaluate_ms={}", (evaluated_at - loaded_at).as_millis());
    eprintln!("summaries_ms={}", (described_at - evaluated_at).as_millis());
    eprintln!(
        "op_heads_reread_ms={}",
        (operation_read_at - described_at).as_millis()
    );
    eprintln!("total_ms={}", described_at.as_millis());
    drop(operation);
    Ok(())
}

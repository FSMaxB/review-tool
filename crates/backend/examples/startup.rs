//! Measures the startup phases:
//! `cargo run --release -p review-backend --example startup -- <workspace> <revset>`.

use std::path::PathBuf;
use std::time::Instant;

use review_backend::repo::load::{LoadedRepo, UserConfig};
use review_core::ids::RevsetText;

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let started = Instant::now();
    let mut arguments = std::env::args().skip(1);
    let workspace_dir = PathBuf::from(arguments.next().expect("workspace path"));
    let revset = RevsetText::new(arguments.next().expect("revset"));

    let loaded = LoadedRepo::load(&workspace_dir, UserConfig::Load).await?;
    let loaded_at = started.elapsed();

    let commits = loaded.commit_list(&[revset]).await?;
    let evaluated_at = started.elapsed();

    eprintln!("commits={}", commits.summaries().len());
    eprintln!("load_ms={}", loaded_at.as_millis());
    eprintln!("summaries_ms={}", (evaluated_at - loaded_at).as_millis());
    eprintln!("total_ms={}", evaluated_at.as_millis());
    Ok(())
}

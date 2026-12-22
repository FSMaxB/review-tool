use std::path::Path;
use std::time::Duration;

use anyhow::Context as _;
use notify::RecursiveMode;
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};
use tokio::sync::mpsc;

/// One jj operation writes and removes several op-head files; this coalesces
/// them into one notification.
const DEBOUNCE: Duration = Duration::from_millis(50);

/// Notifies about changes of the repository's operation heads.
pub struct OperationWatcher {
    /// Dropping the debouncer stops the watch.
    _debouncer: Debouncer<notify::RecommendedWatcher, RecommendedCache>,
    pub changes: mpsc::UnboundedReceiver<()>,
}

impl OperationWatcher {
    /// Watches `<repo_path>/op_heads/heads`, where jj keeps one file per operation head.
    pub fn start(repo_path: &Path) -> anyhow::Result<Self> {
        let (sender, changes) = mpsc::unbounded_channel();
        let mut debouncer = new_debouncer(DEBOUNCE, None, move |result: DebounceEventResult| {
            if result.is_ok_and(|events| !events.is_empty()) {
                let _ = sender.send(());
            }
        })
        .context("creating the file watcher")?;
        let heads = repo_path.join("op_heads").join("heads");
        debouncer
            .watch(&heads, RecursiveMode::NonRecursive)
            .with_context(|| format!("watching {}", heads.display()))?;
        Ok(Self {
            _debouncer: debouncer,
            changes,
        })
    }
}

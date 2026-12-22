#![expect(
    dead_code,
    reason = "each test binary uses a different part of the fixture"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use std::time::Duration;

use review_core::api::{Request, Transport, Update};
use review_core::ids::RevsetText;
use tempfile::TempDir;

/// A jj repository in a temporary directory, built with the installed `jj`
/// CLI. Only tests spawn `jj`; the tool itself never does.
pub struct TestRepo {
    directory: TempDir,
    config: PathBuf,
}

impl TestRepo {
    pub fn new() -> Self {
        let directory = tempfile::tempdir().expect("tempdir");
        let config = directory.path().join("jj.toml");
        fs::write(
            &config,
            "[user]\nname = \"Test User\"\nemail = \"test@example.com\"\n",
        )
        .expect("write jj config");
        let repo = Self { directory, config };
        fs::create_dir(repo.path()).expect("create workspace");
        repo.jj(&["git", "init"]);
        repo
    }

    pub fn path(&self) -> PathBuf {
        self.directory.path().join("workspace")
    }

    pub fn write(&self, path: &str, text: &str) {
        let file = self.path().join(path);
        fs::create_dir_all(file.parent().expect("file has a parent")).expect("create directories");
        fs::write(file, text).expect("write file");
    }

    pub fn remove(&self, path: &str) {
        fs::remove_file(self.path().join(path)).expect("remove file");
    }

    /// Commits the working copy and starts a new change on top.
    pub fn commit(&self, message: &str) {
        self.jj(&["commit", "-m", message]);
    }

    pub fn describe(&self, revision: &str, message: &str) {
        self.jj(&["describe", "-r", revision, "-m", message]);
    }

    pub fn edit(&self, revision: &str) {
        self.jj(&["edit", revision]);
    }

    pub fn new_change(&self, revision: &str) {
        self.jj(&["new", revision]);
    }

    pub fn squash_into(&self, revision: &str) {
        self.jj(&["squash", "--into", revision, "--use-destination-message"]);
    }

    pub fn abandon(&self, revision: &str) {
        self.jj(&["abandon", revision]);
    }

    /// The change id (in jj's display form) of a revision.
    pub fn change_id(&self, revision: &str) -> String {
        self.jj(&[
            "log",
            "-r",
            revision,
            "--no-graph",
            "-T",
            "change_id",
            "--ignore-working-copy",
        ])
        .trim()
        .to_owned()
    }

    pub fn jj(&self, arguments: &[&str]) -> String {
        let output = Command::new("jj")
            .args(arguments)
            .current_dir(self.path())
            .env("JJ_CONFIG", &self.config)
            .env("JJ_USER", "Test User")
            .env("JJ_EMAIL", "test@example.com")
            .output()
            .expect("run jj");
        assert!(
            output.status.success(),
            "jj {arguments:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    pub fn workspace_dir(&self) -> &Path {
        self.directory.path()
    }
}

/// A running backend, with helpers to wait for its updates.
pub struct Session {
    transport: review_backend::ChannelTransport,
    pub seen: Vec<Update>,
}

impl Session {
    pub fn start(repo: &TestRepo, revset: &str, data_dir: &Path) -> Self {
        let transport = review_backend::start(review_backend::StartOptions {
            workspace_dir: repo.path(),
            revset: RevsetText::new(revset.to_owned()),
            user_config: review_backend::UserConfig::Skip,
            data_dir: data_dir.to_owned(),
        });
        Self {
            transport,
            seen: Vec::new(),
        }
    }

    pub fn send(&self, request: Request) {
        self.transport.send(request);
    }

    /// Waits for an update that `select` maps to a value; every update before it is kept in `seen`.
    pub async fn wait_for<T>(&mut self, mut select: impl FnMut(&Update) -> Option<T>) -> T {
        let deadline = Duration::from_secs(10);
        let waited = tokio::time::timeout(deadline, async {
            loop {
                let update = self
                    .transport
                    .receive()
                    .await
                    .expect("the backend stopped while waiting");
                let selected = select(&update);
                self.seen.push(update);
                if let Some(selected) = selected {
                    return selected;
                }
            }
        })
        .await;
        waited.unwrap_or_else(|_| panic!("timed out; saw {:#?}", self.seen))
    }
}

#![expect(
    dead_code,
    reason = "each test binary uses a different part of the fixture"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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

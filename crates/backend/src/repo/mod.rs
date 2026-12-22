//! All jj access. jj-lib's repository types are `!Send`, so they live on one
//! dedicated thread; the rest of the backend talks to it through [`RepoHandle`].

pub mod evaluate;
pub mod load;
pub mod texts;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::thread;

use anyhow::Context as _;
use review_core::commits::CommitList;
use review_core::ids::{ChangeId, CommitId, RevsetText};
use tokio::sync::{mpsc, oneshot};

use self::load::{LoadedRepo, ReloadOutcome, UserConfig};
use self::texts::{CommitFile, RewriteFile, ViewTexts};

type Reply<T> = oneshot::Sender<anyhow::Result<T>>;

pub enum RepoCommand {
    Evaluate {
        scopes: Vec<RevsetText>,
        reply: Reply<CommitList>,
    },
    ChangeIds {
        scopes: Vec<RevsetText>,
        reply: Reply<HashSet<ChangeId>>,
    },
    VisibleCommits {
        changes: Vec<ChangeId>,
        reply: Reply<HashMap<ChangeId, Vec<CommitId>>>,
    },
    ViewTexts {
        top: CommitId,
        bottom: CommitId,
        reply: Reply<ViewTexts>,
    },
    RewriteTexts {
        old: CommitId,
        new: CommitId,
        reply: Reply<Vec<RewriteFile>>,
    },
    CommitTexts {
        commit: CommitId,
        reply: Reply<Vec<CommitFile>>,
    },
    Reload {
        reply: Reply<ReloadOutcome>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceLocation {
    pub workspace_root: PathBuf,
    /// The repository directory (usually `.jj/repo`).
    pub repo_path: PathBuf,
}

/// A cheap, cloneable, `Send` handle to the repository thread.
#[derive(Clone, Debug)]
pub struct RepoHandle {
    commands: mpsc::UnboundedSender<RepoCommand>,
}

impl RepoHandle {
    /// Loads the workspace on a new thread. Also returns where it is on disk.
    pub async fn start(
        workspace_dir: PathBuf,
        user_config: UserConfig,
    ) -> anyhow::Result<(Self, WorkspaceLocation)> {
        let (commands, receiver) = mpsc::unbounded_channel();
        let (ready_sender, ready_receiver) = oneshot::channel();
        thread::Builder::new()
            .name("repo".to_owned())
            .spawn(move || run_repo_thread(workspace_dir, user_config, ready_sender, receiver))
            .context("spawning the repository thread")?;
        let location = ready_receiver
            .await
            .context("the repository thread stopped while loading")??;
        Ok((Self { commands }, location))
    }

    pub async fn evaluate(&self, scopes: Vec<RevsetText>) -> anyhow::Result<CommitList> {
        self.request(|reply| RepoCommand::Evaluate { scopes, reply })
            .await
    }

    pub async fn change_ids(&self, scopes: Vec<RevsetText>) -> anyhow::Result<HashSet<ChangeId>> {
        self.request(|reply| RepoCommand::ChangeIds { scopes, reply })
            .await
    }

    pub async fn visible_commits(
        &self,
        changes: Vec<ChangeId>,
    ) -> anyhow::Result<HashMap<ChangeId, Vec<CommitId>>> {
        self.request(|reply| RepoCommand::VisibleCommits { changes, reply })
            .await
    }

    pub async fn view_texts(&self, top: CommitId, bottom: CommitId) -> anyhow::Result<ViewTexts> {
        self.request(|reply| RepoCommand::ViewTexts { top, bottom, reply })
            .await
    }

    pub async fn rewrite_texts(
        &self,
        old: CommitId,
        new: CommitId,
    ) -> anyhow::Result<Vec<RewriteFile>> {
        self.request(|reply| RepoCommand::RewriteTexts { old, new, reply })
            .await
    }

    pub async fn commit_texts(&self, commit: CommitId) -> anyhow::Result<Vec<CommitFile>> {
        self.request(|reply| RepoCommand::CommitTexts { commit, reply })
            .await
    }

    pub async fn reload(&self) -> anyhow::Result<ReloadOutcome> {
        self.request(|reply| RepoCommand::Reload { reply }).await
    }

    async fn request<T>(&self, command: impl FnOnce(Reply<T>) -> RepoCommand) -> anyhow::Result<T> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(command(reply))
            .map_err(|_| anyhow::anyhow!("the repository thread stopped"))?;
        response
            .await
            .context("the repository thread stopped before answering")?
    }
}

fn run_repo_thread(
    workspace_dir: PathBuf,
    user_config: UserConfig,
    ready: oneshot::Sender<anyhow::Result<WorkspaceLocation>>,
    commands: mpsc::UnboundedReceiver<RepoCommand>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = ready.send(Err(anyhow::Error::new(error)));
            return;
        }
    };
    runtime.block_on(async move {
        let loaded = match LoadedRepo::load(&workspace_dir, user_config).await {
            Ok(loaded) => loaded,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        let location = WorkspaceLocation {
            workspace_root: loaded.workspace.workspace_root().to_owned(),
            repo_path: loaded.workspace.repo_path().to_owned(),
        };
        if ready.send(Ok(location)).is_err() {
            return;
        }
        serve(loaded, commands).await;
    });
}

async fn serve(mut loaded: LoadedRepo, mut commands: mpsc::UnboundedReceiver<RepoCommand>) {
    while let Some(command) = commands.recv().await {
        match command {
            RepoCommand::Evaluate { scopes, reply } => {
                let _ = reply.send(loaded.commit_list(&scopes).await);
            }
            RepoCommand::ChangeIds { scopes, reply } => {
                let _ = reply.send(loaded.change_ids(&scopes).await);
            }
            RepoCommand::VisibleCommits { changes, reply } => {
                let _ = reply.send(loaded.visible_commits(&changes).await);
            }
            RepoCommand::ViewTexts { top, bottom, reply } => {
                let _ = reply.send(loaded.view_texts(&top, &bottom).await);
            }
            RepoCommand::RewriteTexts { old, new, reply } => {
                let _ = reply.send(loaded.rewrite_texts(&old, &new).await);
            }
            RepoCommand::CommitTexts { commit, reply } => {
                let _ = reply.send(loaded.commit_texts(&commit).await);
            }
            RepoCommand::Reload { reply } => {
                let _ = reply.send(loaded.reload().await);
            }
        }
    }
}

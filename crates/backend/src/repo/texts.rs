use anyhow::Context as _;
use futures_util::io::AsyncReadExt as _;
use futures_util::{StreamExt as _, TryStreamExt as _};
use jj_lib::backend::CommitId as JjCommitId;
use jj_lib::commit::Commit;
use jj_lib::conflicts::{
    MaterializedFileValue, MaterializedTreeDiffEntry, MaterializedTreeValue,
    materialize_tree_value, materialized_diff_stream,
};
use jj_lib::copies::CopyRecords;
use jj_lib::matchers::EverythingMatcher;
use jj_lib::merge::Diff;
use jj_lib::merged_tree::MergedTree;
use jj_lib::object_id::ObjectId as _;
use jj_lib::repo::Repo as _;
use jj_lib::repo_path::{RepoPath, RepoPathBuf};
use jj_lib::rewrite::rebase_to_dest_parent;
use review_core::api::{FileStatus, NonTextKind};
use review_core::event::VersionId;
use review_core::ids::{CommitId, RepositoryPath};
use review_core::projection::FileChange;

use super::evaluate::version_id;
use super::load::LoadedRepo;

/// Files above this size are not diffed as text: the line diff and the
/// highlighter would blow the interactive time budget.
pub const MAX_TEXT_BYTES: u64 = 8 * 1024 * 1024;

/// Git's binary heuristic looks for a NUL byte in this many leading bytes.
const BINARY_SNIFF_BYTES: usize = 8000;

/// One side of a file change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileContent {
    Absent,
    Text { text: String, executable: bool },
    NonText(NonTextKind),
}

/// What one commit (or a whole view) did to one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentChange<'a> {
    /// An absent side is empty text.
    Text {
        old: &'a str,
        new: &'a str,
    },
    NonText(NonTextKind),
}

impl<'a> ContentChange<'a> {
    pub fn as_projection(self) -> FileChange<'a> {
        match self {
            Self::Text { old, new } => FileChange::Text { old, new },
            Self::NonText(_) => FileChange::NonText,
        }
    }
}

impl FileContent {
    /// Classifies the change from `self` to `new`: files that have no text
    /// lines to mark (empty files, mode changes, binaries, ...) are non-text.
    pub fn change_to<'a>(&'a self, new: &'a Self) -> ContentChange<'a> {
        match (self, new) {
            (Self::NonText(kind), _) | (_, Self::NonText(kind)) => ContentChange::NonText(*kind),
            (Self::Absent, Self::Text { text, .. }) | (Self::Text { text, .. }, Self::Absent)
                if text.is_empty() =>
            {
                ContentChange::NonText(NonTextKind::Empty)
            }
            (
                Self::Text {
                    text: old,
                    executable: old_executable,
                },
                Self::Text {
                    text: new,
                    executable: new_executable,
                },
            ) if old == new && old_executable != new_executable => {
                ContentChange::NonText(NonTextKind::ModeOnly)
            }
            _ => ContentChange::Text {
                old: self.text(),
                new: new.text(),
            },
        }
    }

    /// `None` when a side is not text; an absent file is empty text.
    /// The outer `Option` of the result tells whether the content is text at all.
    pub fn as_optional_text(&self) -> Option<Option<&str>> {
        match self {
            Self::Absent => Some(None),
            Self::Text { text, .. } => Some(Some(text)),
            Self::NonText(_) => None,
        }
    }

    pub fn text(&self) -> &str {
        match self {
            Self::Text { text, .. } => text,
            Self::Absent | Self::NonText(_) => "",
        }
    }

    async fn read(path: &RepoPath, value: MaterializedTreeValue) -> anyhow::Result<Self> {
        Ok(match value {
            MaterializedTreeValue::Absent | MaterializedTreeValue::Tree(_) => Self::Absent,
            MaterializedTreeValue::AccessDenied(_) => Self::NonText(NonTextKind::Binary),
            MaterializedTreeValue::Symlink { .. } => Self::NonText(NonTextKind::Symlink),
            MaterializedTreeValue::GitSubmodule(_) => Self::NonText(NonTextKind::Submodule),
            MaterializedTreeValue::FileConflict(_)
            | MaterializedTreeValue::OtherConflict { .. } => Self::NonText(NonTextKind::Conflict),
            MaterializedTreeValue::File(file) => Self::read_file(path, file).await?,
        })
    }

    async fn read_file(path: &RepoPath, file: MaterializedFileValue) -> anyhow::Result<Self> {
        let MaterializedFileValue {
            executable,
            mut reader,
            ..
        } = file;
        let mut bytes = Vec::new();
        (&mut reader)
            .take(MAX_TEXT_BYTES + 1)
            .read_to_end(&mut bytes)
            .await
            .with_context(|| format!("reading {}", path.as_internal_file_string()))?;
        if u64::try_from(bytes.len()).is_ok_and(|length| length > MAX_TEXT_BYTES) {
            return Ok(Self::NonText(NonTextKind::TooLarge));
        }
        let sniffed = &bytes[..bytes.len().min(BINARY_SNIFF_BYTES)];
        if sniffed.contains(&0) {
            return Ok(Self::NonText(NonTextKind::Binary));
        }
        Ok(Self::Text {
            text: String::from_utf8_lossy(&bytes).into_owned(),
            executable,
        })
    }
}

/// The files of a linear range of commits, oldest commit first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewTexts {
    /// In path order.
    pub files: Vec<ViewFileTexts>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewFileTexts {
    pub path: RepositoryPath,
    /// The file before the oldest commit that changed it.
    pub base: FileContent,
    /// The file after the newest commit that changed it.
    pub head: FileContent,
    /// Only the commits that changed this file, oldest first.
    pub commits: Vec<CommitSides>,
}

/// One commit's version of a file, before and after the commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitSides {
    pub version: VersionId,
    pub old: FileContent,
    pub new: FileContent,
}

impl CommitSides {
    pub fn change(&self) -> ContentChange<'_> {
        self.old.change_to(&self.new)
    }
}

impl ViewFileTexts {
    pub fn status(&self) -> FileStatus {
        match (&self.base, &self.head) {
            (FileContent::Absent, FileContent::Absent) => FileStatus::NoNetChange,
            (FileContent::Absent, _) => FileStatus::Added,
            (_, FileContent::Absent) => FileStatus::Deleted,
            (base, head) if base == head => FileStatus::NoNetChange,
            _ => FileStatus::Modified,
        }
    }

    pub fn view_change(&self) -> ContentChange<'_> {
        self.base.change_to(&self.head)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitFile {
    pub path: RepositoryPath,
    pub old: FileContent,
    pub new: FileContent,
}

impl CommitFile {
    pub fn change(&self) -> ContentChange<'_> {
        self.old.change_to(&self.new)
    }
}

/// The five texts of a file around a rewrite, as `review_core::carry::RewriteTexts` takes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RewriteFile {
    pub path: RepositoryPath,
    pub old_base: FileContent,
    pub old_tip: FileContent,
    pub rebased_tip: FileContent,
    pub new_base: FileContent,
    pub new_tip: FileContent,
    /// The rebased old tree and the new tree hold the same value at the path.
    pub rebased_matches_new: bool,
}

impl LoadedRepo {
    /// The files changed by the commits from `bottom` up to `top`, which must
    /// form a linear chain.
    pub async fn view_texts(&self, top: &CommitId, bottom: &CommitId) -> anyhow::Result<ViewTexts> {
        let chain = self.linear_chain(top, bottom).await?;
        let mut files = std::collections::BTreeMap::<RepositoryPath, Vec<_>>::new();
        for commit in &chain {
            let version = version_id(commit);
            for (path, old, new) in self.commit_changes(commit).await? {
                files
                    .entry(path)
                    .or_default()
                    .push((version.clone(), old, new));
            }
        }
        let files = files
            .into_iter()
            .map(|(path, changes)| {
                let base = changes.first().map(|(_, old, _)| old.clone());
                let head = changes.last().map(|(_, _, new)| new.clone());
                let (Some(base), Some(head)) = (base, head) else {
                    unreachable!("a path is only inserted together with a change")
                };
                let commits = changes
                    .into_iter()
                    .map(|(version, old, new)| CommitSides { version, old, new })
                    .collect();
                ViewFileTexts {
                    path,
                    base,
                    head,
                    commits,
                }
            })
            .collect();
        Ok(ViewTexts { files })
    }

    /// The files of one commit, in path order.
    pub async fn commit_texts(&self, commit: &CommitId) -> anyhow::Result<Vec<CommitFile>> {
        let commit = self.load_commit(commit).await?;
        Ok(self
            .commit_changes(&commit)
            .await?
            .into_iter()
            .map(|(path, old, new)| CommitFile { path, old, new })
            .collect())
    }

    /// The five texts of every file that either version changed.
    pub async fn rewrite_texts(
        &self,
        old: &CommitId,
        new: &CommitId,
    ) -> anyhow::Result<Vec<RewriteFile>> {
        let repo = self.repo.as_ref();
        let (old, new) = (self.load_commit(old).await?, self.load_commit(new).await?);
        let rebased_tip =
            rebase_to_dest_parent(repo.index(), std::slice::from_ref(&old), &new).await?;
        let (old_base, old_tip) = (old.parent_tree(repo.index()).await?, old.tree());
        let (new_base, new_tip) = (new.parent_tree(repo.index()).await?, new.tree());

        let paths = self
            .commit_changes(&old)
            .await?
            .into_iter()
            .chain(self.commit_changes(&new).await?)
            .map(|(path, _, _)| path)
            .collect::<std::collections::BTreeSet<_>>();
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let repo_path = RepoPathBuf::from_internal_string(path.as_str())
                .with_context(|| format!("invalid path {path}"))?;
            let rebased_value = rebased_tip.path_value(&repo_path).await?;
            let new_value = new_tip.path_value(&repo_path).await?;
            files.push(RewriteFile {
                old_base: self.content_at(&old_base, &repo_path).await?,
                old_tip: self.content_at(&old_tip, &repo_path).await?,
                rebased_tip: self.content_at(&rebased_tip, &repo_path).await?,
                new_base: self.content_at(&new_base, &repo_path).await?,
                new_tip: self.content_at(&new_tip, &repo_path).await?,
                rebased_matches_new: rebased_value == new_value,
                path,
            });
        }
        Ok(files)
    }

    async fn content_at(&self, tree: &MergedTree, path: &RepoPath) -> anyhow::Result<FileContent> {
        let value = tree.path_value(path).await?;
        let materialized =
            materialize_tree_value(self.repo.store(), path, value, tree.labels()).await?;
        FileContent::read(path, materialized).await
    }

    /// `(path, content before, content after)` for every file the commit changes, in path order.
    async fn commit_changes(
        &self,
        commit: &Commit,
    ) -> anyhow::Result<Vec<(RepositoryPath, FileContent, FileContent)>> {
        let repo = self.repo.as_ref();
        let parent_tree = commit.parent_tree(repo.index()).await?;
        let tree = commit.tree();
        let copy_records = CopyRecords::default();
        let tree_diff = parent_tree.diff_with_copies(&tree, &EverythingMatcher, &copy_records);
        materialized_diff_stream(
            repo.store(),
            tree_diff,
            Diff::new(parent_tree.labels(), tree.labels()),
        )
        .then(async |MaterializedTreeDiffEntry { path, values }| {
            let Diff { before, after } = values?;
            Ok((
                RepositoryPath::new(path.target().as_internal_file_string().to_owned()),
                FileContent::read(path.source(), before).await?,
                FileContent::read(path.target(), after).await?,
            ))
        })
        .try_collect()
        .await
    }

    /// The commits from `bottom` to `top`, oldest first.
    async fn linear_chain(&self, top: &CommitId, bottom: &CommitId) -> anyhow::Result<Vec<Commit>> {
        let mut chain = vec![self.load_commit(top).await?];
        while chain.last().map(|commit| commit.id().hex()) != Some(bottom.as_str().to_owned()) {
            let Some(current) = chain.last() else {
                unreachable!("the chain starts with the top commit")
            };
            let [parent_id] = current.parent_ids() else {
                anyhow::bail!("the range from {top} to {bottom} is not linear");
            };
            let parent = self.repo.store().get_commit_async(parent_id).await?;
            chain.push(parent);
        }
        chain.reverse();
        Ok(chain)
    }

    async fn load_commit(&self, commit: &CommitId) -> anyhow::Result<Commit> {
        let id = JjCommitId::try_from_hex(commit.as_str())
            .with_context(|| format!("invalid commit id {commit}"))?;
        Ok(self.repo.store().get_commit_async(&id).await?)
    }
}

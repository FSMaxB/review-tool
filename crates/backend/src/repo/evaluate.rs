use std::collections::{HashMap, HashSet};

use anyhow::Context as _;
use futures_util::TryStreamExt as _;
use jj_lib::backend::ChangeId as JjChangeId;
use jj_lib::commit::Commit;
use jj_lib::object_id::ObjectId as _;
use jj_lib::repo::Repo as _;
use jj_lib::revset::{RevsetDiagnostics, RevsetExpression, SymbolResolver};
use review_core::commits::{CommitList, CommitSummary, Freshness};
use review_core::event::VersionId;
use review_core::ids::{ChangeId, CommitId, RevsetText};

use super::load::LoadedRepo;

impl LoadedRepo {
    /// The commits of the union of all `scopes`, in jj log order (children before parents).
    pub async fn commit_list(&self, scopes: &[RevsetText]) -> anyhow::Result<CommitList> {
        let commits = self.evaluate(scopes).await?;
        Ok(CommitList::new(
            commits.iter().map(commit_summary).collect(),
        ))
    }

    pub async fn change_ids(&self, scopes: &[RevsetText]) -> anyhow::Result<HashSet<ChangeId>> {
        Ok(self
            .evaluate(scopes)
            .await?
            .iter()
            .map(|commit| version_id(commit).change().clone())
            .collect())
    }

    /// The visible commits of each change. A change without entry has none.
    pub async fn visible_commits(
        &self,
        changes: &[ChangeId],
    ) -> anyhow::Result<HashMap<ChangeId, Vec<CommitId>>> {
        let mut visible = HashMap::new();
        for change in changes {
            let jj_change = JjChangeId::try_from_reverse_hex(change.as_str())
                .with_context(|| format!("invalid change id {change}"))?;
            let Some(targets) = self.repo.resolve_change_id(&jj_change).await? else {
                continue;
            };
            let commits = targets
                .visible_with_offsets()
                .map(|(_, id)| CommitId::new(id.hex()))
                .collect::<Vec<_>>();
            if !commits.is_empty() {
                visible.insert(change.clone(), commits);
            }
        }
        Ok(visible)
    }

    async fn evaluate(&self, scopes: &[RevsetText]) -> anyhow::Result<Vec<Commit>> {
        let repo = self.repo.as_ref();
        let context = self.environment.revset_parse_context();
        let expressions = scopes
            .iter()
            .map(|scope| {
                jj_lib::revset::parse(&mut RevsetDiagnostics::new(), scope.as_str(), &context)
                    .with_context(|| format!("invalid revset `{scope}`"))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let expression = RevsetExpression::union_all(&expressions);

        let id_prefix_context = self.environment.new_id_prefix_context();
        let resolver = SymbolResolver::new(repo, context.extensions.symbol_resolvers())
            .with_id_prefix_context(&id_prefix_context);
        let revset = expression
            .resolve_user_expression(repo, &resolver)
            .await?
            .evaluate()?;

        let store = repo.store();
        revset
            .stream()
            .map_err(anyhow::Error::from)
            .and_then(async |id| Ok(store.get_commit_async(&id).await?))
            .try_collect()
            .await
    }
}

pub fn version_id(commit: &Commit) -> VersionId {
    VersionId::JjCommit {
        change: ChangeId::new(commit.change_id().reverse_hex()),
        commit: CommitId::new(commit.id().hex()),
    }
}

fn commit_summary(commit: &Commit) -> CommitSummary {
    let author = commit.author();
    CommitSummary {
        version: version_id(commit),
        parents: commit
            .parent_ids()
            .iter()
            .map(|id| CommitId::new(id.hex()))
            .collect(),
        summary: commit
            .description()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned(),
        author: author.name.clone(),
        authored_at: jiff::Timestamp::from_millisecond(author.timestamp.timestamp.0)
            .unwrap_or(jiff::Timestamp::UNIX_EPOCH),
        freshness: Freshness::Unchanged,
    }
}

use anyhow::Context as _;
use futures_util::TryStreamExt as _;
use jj_lib::commit::Commit;
use jj_lib::repo::Repo as _;
use jj_lib::revset::{RevsetDiagnostics, RevsetExpression, SymbolResolver};

use super::load::LoadedRepo;

impl LoadedRepo {
    /// Commits of the union of all `scopes`, in jj log order (children before parents).
    pub async fn evaluate(&self, scopes: &[&str]) -> anyhow::Result<Vec<Commit>> {
        let repo = self.repo.as_ref();
        let context = self.environment.revset_parse_context();
        let expressions = scopes
            .iter()
            .map(|scope| {
                jj_lib::revset::parse(&mut RevsetDiagnostics::new(), scope, &context)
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
            .and_then(|id| async move { Ok(store.get_commit_async(&id).await?) })
            .try_collect()
            .await
    }
}

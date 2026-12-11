use std::path::Path;
use std::sync::Arc;

use anyhow::{Context as _, anyhow, ensure};
use futures_util::future::try_join_all;
use jj_cli::cli_util::{find_workspace_dir, load_fileset_aliases, load_revset_aliases};
use jj_cli::command_error::CommandError;
use jj_cli::config::{
    ConfigEnv, config_from_environment, default_config_layers, default_config_migrations,
};
use jj_cli::ui::Ui;
use jj_frontend::workspace_env::{WorkspaceEnvironment, WorkspaceEnvironmentDiagnostics};
use jj_lib::default_backend_factories::{
    default_backend_factories, default_working_copy_factories, default_workspace_loader_factory,
};
use jj_lib::operation::Operation;
use jj_lib::repo::{ReadonlyRepo, RepoLoader};
use jj_lib::revset::RevsetExtensions;
use jj_lib::settings::UserSettings;
use jj_lib::workspace::Workspace;

/// Whether to read the user's jj config files. Tests skip them so the
/// machine's aliases cannot change results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserConfig {
    Load,
    Skip,
}

/// A loaded workspace together with the repository at one operation and the
/// environment needed to evaluate revsets. Never writes to the repository.
pub struct LoadedRepo {
    pub workspace: Workspace,
    pub repo: Arc<ReadonlyRepo>,
    pub environment: WorkspaceEnvironment,
}

/// The operation to show when the repository has operation heads.
pub struct CurrentOperation {
    pub operation: Operation,
    pub heads: OperationHeads,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationHeads {
    Single,
    /// Concurrent operations that jj has not merged yet. The newest one is shown.
    Divergent,
}

impl LoadedRepo {
    pub async fn load(workspace_dir: &Path, user_config: UserConfig) -> anyhow::Result<Self> {
        let workspace_dir = find_workspace_dir(workspace_dir);
        let loader = default_workspace_loader_factory().create(workspace_dir)?;
        let ui = Ui::null();

        let mut config_env = ConfigEnv::from_environment();
        let mut raw_config = config_from_environment(default_config_layers());
        if user_config == UserConfig::Load {
            config_env.reload_system_config(&mut raw_config)?;
            config_env.reload_user_config(&mut raw_config)?;
        }
        config_env.reset_repo_path(loader.repo_path());
        config_env
            .reload_repo_config(&ui, &mut raw_config)
            .map_err(anyhow_from_command_error)?;
        config_env.reset_workspace_path(loader.workspace_root());
        config_env
            .reload_workspace_config(&ui, &mut raw_config)
            .map_err(anyhow_from_command_error)?;
        let mut config = config_env.resolve_config(&raw_config)?;
        jj_lib::config::migrate(&mut config, &default_config_migrations())?;
        let settings = UserSettings::from_config_and_home_dir(
            config,
            config_env.home_dir().map(Path::to_owned),
        )?;

        let workspace = loader.load(
            &settings,
            &default_backend_factories(),
            &default_working_copy_factories(),
        )?;
        let CurrentOperation { operation, .. } =
            CurrentOperation::read(workspace.repo_loader()).await?;
        let repo = workspace.repo_loader().load_at(&operation).await?;

        let mut diagnostics = WorkspaceEnvironmentDiagnostics::new();
        let mut environment = WorkspaceEnvironment::new(
            &mut diagnostics,
            &workspace,
            workspace.workspace_root(),
            Arc::new(RevsetExtensions::default()),
            load_fileset_aliases(&ui, settings.config()).map_err(anyhow_from_command_error)?,
            load_revset_aliases(&ui, settings.config()).map_err(anyhow_from_command_error)?,
        )?;
        let trunk_resolves = jj_frontend::revset_util::try_resolve_trunk_alias(
            repo.as_ref(),
            &environment.revset_parse_context(),
        )
        .await;
        if trunk_resolves.is_err() {
            // The fallback jj itself uses when `trunk()` names no existing commit.
            environment
                .revset_aliases_map_mut()
                .insert("trunk()", "root()", None)
                .map_err(|error| anyhow!("{error:?}"))?;
            environment.reload_revset_expressions(&mut WorkspaceEnvironmentDiagnostics::new())?;
        }

        Ok(Self {
            workspace,
            repo,
            environment,
        })
    }
}

/// What `LoadedRepo::reload` found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadOutcome {
    Unchanged,
    Changed,
    /// Several operation heads; the one with the latest end time is loaded.
    ChangedDivergent,
}

impl LoadedRepo {
    /// Moves to the repository's current operation, if it changed.
    pub async fn reload(&mut self) -> anyhow::Result<ReloadOutcome> {
        let CurrentOperation { operation, heads } =
            CurrentOperation::read(self.workspace.repo_loader()).await?;
        if operation.id() == self.repo.operation().id() {
            return Ok(ReloadOutcome::Unchanged);
        }
        self.repo = self.repo.reload_at(&operation).await?;
        Ok(match heads {
            OperationHeads::Single => ReloadOutcome::Changed,
            OperationHeads::Divergent => ReloadOutcome::ChangedDivergent,
        })
    }
}

impl CurrentOperation {
    /// Reads the operation heads without merging them: loading at head would
    /// write a merge operation, and the tool never writes.
    pub async fn read(loader: &RepoLoader) -> anyhow::Result<Self> {
        let head_ids = loader.op_heads_store().get_op_heads().await?;
        ensure!(
            !head_ids.is_empty(),
            "the repository has no operation heads"
        );
        let heads = match head_ids.len() {
            1 => OperationHeads::Single,
            _ => OperationHeads::Divergent,
        };
        let operations = try_join_all(head_ids.iter().map(|id| loader.load_operation(id)))
            .await
            .context("loading operation heads")?;
        let operation = operations
            .into_iter()
            .max_by_key(|operation| operation.metadata().time.end.timestamp)
            .unwrap_or_else(|| unreachable!("at least one operation head was checked above"));
        Ok(Self { operation, heads })
    }
}

/// `CommandError` does not implement `std::error::Error`, but wraps one.
fn anyhow_from_command_error(error: CommandError) -> anyhow::Error {
    anyhow::Error::new(error.error)
}

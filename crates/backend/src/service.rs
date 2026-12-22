//! The service actor: owns the review state and turns requests, repository
//! changes and background results into updates for the interface.

use std::collections::{HashMap, HashSet};
use std::future;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Context as _;
use review_core::api::{
    FileEntry, FileFreshness, FileHighlights, ReviewChoice, ReviewSummary, StatusMessage, Update,
    ViewId,
};
use review_core::commits::{CommitList, Progress, Selection};
use review_core::event::{Author, ChangedPart, Event, EventKind, Mark, Target};
use review_core::ids::{ChangeId, CommitId, EventId, RepositoryPath, ReviewId, RevsetText};
use review_core::projection::MarkArea;
use review_core::review::ReviewState;
use tokio::sync::mpsc;

use crate::carry::{CarryCandidate, CarryOutcome, carry_over};
use crate::highlight::highlight;
use crate::repo::RepoHandle;
use crate::repo::load::{ReloadOutcome, UserConfig};
use crate::repo::texts::{CommitFile, ViewFileTexts, ViewTexts};
use crate::store::Store;
use crate::view::ViewFile;
use crate::watch::OperationWatcher;
use review_core::api::Request;

pub struct StartOptions {
    /// The directory `review` was started in; the workspace root is found from it.
    pub workspace_dir: PathBuf,
    pub revset: RevsetText,
    pub user_config: UserConfig,
    /// `<BaseDirs::data_dir()>/review`.
    pub data_dir: PathBuf,
}

/// Results of background work, handed back to the service task.
enum Internal {
    ViewTexts {
        view: ViewId,
        texts: anyhow::Result<ViewTexts>,
    },
    FileComputed {
        view: ViewId,
        file: Box<ViewFile>,
    },
    Highlighted {
        view: ViewId,
        path: RepositoryPath,
        highlights: FileHighlights,
    },
    CommitParts {
        commit: CommitId,
        parts: Option<Arc<Vec<ChangedPart>>>,
    },
    Carried(CarryOutcome),
}

enum Phase {
    /// The review has not been chosen yet; marks are not persisted.
    Opening,
    /// Waiting for the user to choose between overlapping reviews.
    Choosing(Vec<ReviewState>),
    Active,
}

struct CurrentView {
    id: ViewId,
    selection: Selection,
    /// The files computed so far, in path order.
    files: Vec<ViewFile>,
}

pub async fn run(
    options: StartOptions,
    mut requests: mpsc::UnboundedReceiver<Request>,
    updates: mpsc::UnboundedSender<Update>,
) {
    let (internal_sender, mut internal) = mpsc::unbounded_channel();
    let started = Service::start(options, updates.clone(), internal_sender).await;
    let (mut service, mut watcher) = match started {
        Ok(started) => started,
        Err(error) => {
            let _ = updates.send(Update::Status(StatusMessage::Error(format!("{error:#}"))));
            return;
        }
    };
    loop {
        tokio::select! {
            biased;
            request = requests.recv() => {
                let Some(request) = request else { break };
                service.handle_request(request).await;
            }
            Some(message) = internal.recv() => service.handle_internal(message).await,
            Some(()) = next_change(&mut watcher) => service.refresh().await,
        }
    }
}

async fn next_change(watcher: &mut Option<OperationWatcher>) -> Option<()> {
    match watcher {
        Some(watcher) => watcher.changes.recv().await,
        None => future::pending().await,
    }
}

struct Service {
    repo: RepoHandle,
    store: Store,
    updates: mpsc::UnboundedSender<Update>,
    internal: mpsc::UnboundedSender<Internal>,
    revset: RevsetText,
    /// A placeholder that is never stored until `phase` is `Active`.
    review: ReviewState,
    phase: Phase,
    commits: CommitList,
    /// Which commit each change had when the session started.
    session_start: Option<HashMap<ChangeId, CommitId>>,
    selection: Option<Selection>,
    view: Option<CurrentView>,
    next_view: u64,
    /// Lets background tasks of older views stop early.
    latest_view: Arc<AtomicU64>,
    /// The changed parts of each commit's own diff; a commit's diff never changes.
    commit_parts: HashMap<CommitId, Arc<Vec<ChangedPart>>>,
    parts_requested: HashSet<CommitId>,
    carry_state: CarryState,
    /// Changes whose old commit could not be read, so carrying is not retried.
    unreadable_changes: HashSet<ChangeId>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CarryState {
    Idle,
    Running,
    /// A refresh arrived while carrying; run again afterwards.
    RunningAndStale,
}

impl Service {
    async fn start(
        options: StartOptions,
        updates: mpsc::UnboundedSender<Update>,
        internal: mpsc::UnboundedSender<Internal>,
    ) -> anyhow::Result<(Self, Option<OperationWatcher>)> {
        let StartOptions {
            workspace_dir,
            revset,
            user_config,
            data_dir,
        } = options;
        let (repo, location) = RepoHandle::start(workspace_dir, user_config).await?;
        let watcher = OperationWatcher::start(&location.repo_path)
            .inspect_err(|error| tracing::warn!(?error, "not watching the repository"))
            .ok();
        let store = Store::new(&data_dir, &location.workspace_root);
        let target = Target::Repository {
            workspace_root: location.workspace_root.clone(),
        };
        let mut service = Self {
            repo,
            store,
            updates,
            internal,
            revset,
            review: ReviewState::opened(ReviewId::new(), target, jiff::Timestamp::now()),
            phase: Phase::Opening,
            commits: CommitList::default(),
            session_start: None,
            selection: None,
            view: None,
            next_view: 0,
            latest_view: Arc::new(AtomicU64::new(0)),
            commit_parts: HashMap::new(),
            parts_requested: HashSet::new(),
            carry_state: CarryState::Idle,
            unreadable_changes: HashSet::new(),
        };
        service.open().await?;
        Ok((service, watcher))
    }

    async fn open(&mut self) -> anyhow::Result<()> {
        let commits = self
            .repo
            .evaluate(vec![self.revset.clone()])
            .await
            .context("evaluating the revset")?;
        self.set_commits(commits);

        self.resolve_review().await?;
        if let Some(selection) = self.initial_selection() {
            self.select(selection);
        }
        if matches!(self.phase, Phase::Active) {
            self.on_review_active().await;
        }
        Ok(())
    }

    /// Resumes the review that already has this revset, asks when other
    /// reviews overlap, and otherwise starts a new one.
    async fn resolve_review(&mut self) -> anyhow::Result<()> {
        let reviews = self.read_reviews().await?;
        let resumable = reviews
            .iter()
            .filter(|review| review.scopes.contains(&self.revset))
            .max_by_key(|review| review.last_activity)
            .cloned();
        if let Some(review) = resumable {
            self.review = review;
            self.phase = Phase::Active;
            return Ok(());
        }

        let overlapping = self.overlapping(reviews).await?;
        if overlapping.is_empty() {
            self.start_new_review().await?;
            return Ok(());
        }
        let summaries = overlapping.iter().map(ReviewSummary::from).collect();
        self.phase = Phase::Choosing(overlapping);
        self.emit(Update::OverlapFound(summaries));
        Ok(())
    }

    async fn read_reviews(&self) -> anyhow::Result<Vec<ReviewState>> {
        let store = self.store.clone();
        let logs = tokio::task::spawn_blocking(move || store.reviews())
            .await?
            .context("reading the review store")?;
        Ok(logs
            .into_iter()
            .filter_map(|(id, events)| {
                ReviewState::replay(id, &events)
                    .inspect_err(|error| tracing::warn!(%id, ?error, "skipping unreadable review"))
                    .ok()
            })
            .collect())
    }

    /// The reviews that share a visible change with this session's revset.
    async fn overlapping(&self, reviews: Vec<ReviewState>) -> anyhow::Result<Vec<ReviewState>> {
        let ours = self.repo.change_ids(vec![self.revset.clone()]).await?;
        let mut overlapping = Vec::new();
        for review in reviews {
            let theirs = self.repo.change_ids(review.scopes.clone()).await?;
            if !ours.is_disjoint(&theirs) {
                overlapping.push(review);
            }
        }
        Ok(overlapping)
    }

    async fn start_new_review(&mut self) -> anyhow::Result<()> {
        let id = ReviewId::new();
        let events = vec![
            new_event(EventKind::ReviewOpened {
                target: self.review.target.clone(),
            }),
            new_event(EventKind::ScopeAdded(self.revset.clone())),
        ];
        self.append(id, events.clone()).await?;
        self.review = ReviewState::replay(id, &events)?;
        self.phase = Phase::Active;
        Ok(())
    }

    async fn handle_request(&mut self, request: Request) {
        match request {
            Request::ChooseReview(choice) => {
                if let Err(error) = self.choose_review(choice).await {
                    self.status_error(&error);
                }
            }
            Request::Select(selection) => {
                if self.commits.bounds(&selection).is_some() {
                    self.select(selection);
                }
            }
            Request::ToggleMark { view, path, area } => {
                if let Err(error) = self.toggle_mark(view, path, area).await {
                    self.status_error(&error);
                }
            }
        }
    }

    async fn choose_review(&mut self, choice: ReviewChoice) -> anyhow::Result<()> {
        let Phase::Choosing(candidates) = std::mem::replace(&mut self.phase, Phase::Opening) else {
            return Ok(());
        };
        match choice {
            ReviewChoice::StartNew => self.start_new_review().await?,
            ReviewChoice::Attach(id) => {
                self.review = take_candidate(candidates, id)?;
                self.phase = Phase::Active;
            }
            ReviewChoice::AttachAndAddScope(id) => {
                let review = take_candidate(candidates, id)?;
                let event = new_event(EventKind::ScopeAdded(self.revset.clone()));
                self.append(id, vec![event.clone()]).await?;
                self.review = review.apply(&event);
                self.phase = Phase::Active;
            }
        }
        self.on_review_active().await;
        Ok(())
    }

    /// Shows the scopes of the chosen review and starts the work that needs its marks.
    async fn on_review_active(&mut self) {
        self.emit(Update::ReviewActive(ReviewSummary::from(&self.review)));
        if self.review.scopes != [self.revset.clone()]
            && let Err(error) = self.reevaluate().await
        {
            self.status_error(&error);
        }
        self.send_all_marks();
        self.send_all_progress();
        self.start_progress();
        self.start_carry_over();
    }

    fn scopes(&self) -> Vec<RevsetText> {
        match self.phase {
            Phase::Active => self.review.scopes.clone(),
            Phase::Opening | Phase::Choosing(_) => vec![self.revset.clone()],
        }
    }

    /// Evaluates the scopes again and keeps the selection where possible.
    async fn reevaluate(&mut self) -> anyhow::Result<()> {
        let commits = self.repo.evaluate(self.scopes()).await?;
        let previous = std::mem::take(&mut self.commits);
        self.set_commits(commits);

        let remapped = self
            .selection
            .as_ref()
            .and_then(|selection| self.commits.remap(selection, &previous));
        let Some(selection) = remapped.or_else(|| self.initial_selection()) else {
            self.selection = None;
            self.view = None;
            return Ok(());
        };
        let unchanged = self.selection.as_ref().and_then(|old| previous.bounds(old))
            == self.commits.bounds(&selection);
        if unchanged && self.view.is_some() {
            self.selection = Some(selection);
        } else {
            self.select(selection);
        }
        Ok(())
    }

    fn set_commits(&mut self, commits: CommitList) {
        let session_start = self
            .session_start
            .get_or_insert_with(|| commits.commits_by_change());
        self.commits = commits.with_freshness(session_start);
        self.emit(Update::CommitsChanged(self.commits.clone()));
    }

    fn initial_selection(&self) -> Option<Selection> {
        self.commits.select_all().ok().or_else(|| {
            let top = self.commits.summaries().first()?;
            Some(Selection::single(top.commit().clone()))
        })
    }

    async fn refresh(&mut self) {
        let outcome = match self.repo.reload().await {
            Ok(outcome) => outcome,
            Err(error) => {
                self.status_error(&error);
                return;
            }
        };
        if outcome == ReloadOutcome::Unchanged {
            return;
        }
        if let Err(error) = self.reevaluate().await {
            self.status_error(&error);
            return;
        }
        if outcome == ReloadOutcome::ChangedDivergent {
            self.emit_info("jj has divergent operations; showing the newest");
        }
        if matches!(self.phase, Phase::Active) {
            self.start_carry_over();
        }
        self.start_progress();
    }

    fn select(&mut self, selection: Selection) {
        let Some((top, bottom)) = self.commits.bounds(&selection) else {
            return;
        };
        self.next_view += 1;
        let id = ViewId(self.next_view);
        self.latest_view.store(id.0, Ordering::Relaxed);
        self.selection = Some(selection.clone());
        self.view = Some(CurrentView {
            id,
            selection,
            files: Vec::new(),
        });
        let (repo, internal) = (self.repo.clone(), self.internal.clone());
        tokio::spawn(async move {
            let texts = repo.view_texts(top, bottom).await;
            let _ = internal.send(Internal::ViewTexts { view: id, texts });
        });
    }

    async fn handle_internal(&mut self, message: Internal) {
        match message {
            Internal::ViewTexts { view, texts } => self.on_view_texts(view, texts),
            Internal::FileComputed { view, file } => self.on_file_computed(view, *file),
            Internal::Highlighted {
                view,
                path,
                highlights,
            } => {
                if self.is_current(view) {
                    self.emit(Update::HighlightReady {
                        view,
                        path,
                        highlights,
                    });
                }
            }
            Internal::CommitParts { commit, parts } => self.on_commit_parts(commit, parts),
            Internal::Carried(outcome) => {
                if let Err(error) = self.on_carried(outcome).await {
                    self.status_error(&error);
                }
            }
        }
    }

    fn is_current(&self, view: ViewId) -> bool {
        self.view.as_ref().is_some_and(|current| current.id == view)
    }

    fn on_view_texts(&mut self, view: ViewId, texts: anyhow::Result<ViewTexts>) {
        if !self.is_current(view) {
            return;
        }
        let texts = match texts {
            Ok(texts) => texts,
            Err(error) => {
                self.status_error(&error);
                return;
            }
        };
        let Some(selection) = self.view.as_ref().map(|current| current.selection.clone()) else {
            return;
        };
        let freshness = texts
            .files
            .iter()
            .map(|file| self.file_freshness(file))
            .collect::<Vec<_>>();
        let files = texts
            .files
            .iter()
            .zip(&freshness)
            .map(|(file, freshness)| FileEntry {
                path: file.path.clone(),
                status: file.status(),
                freshness: *freshness,
                progress: None,
            })
            .collect();
        self.emit(Update::ViewStarted {
            view,
            selection,
            files,
        });

        let (internal, latest_view) = (self.internal.clone(), self.latest_view.clone());
        tokio::spawn(async move {
            for (file, freshness) in texts.files.into_iter().zip(freshness) {
                if latest_view.load(Ordering::Relaxed) != view.0 {
                    return;
                }
                let computed =
                    tokio::task::spawn_blocking(move || ViewFile::compute(file, freshness)).await;
                let Ok(file) = computed.map(Box::new) else {
                    return;
                };
                if internal
                    .send(Internal::FileComputed { view, file })
                    .is_err()
                {
                    return;
                }
            }
        });
    }

    /// A file counts as changed when a commit that touches it is new or
    /// rewritten since the session started.
    fn file_freshness(&self, file: &ViewFileTexts) -> FileFreshness {
        let touched_by_fresh_commit = file.commits.iter().any(|sides| {
            self.commits
                .summary(sides.version.commit())
                .is_some_and(|summary| {
                    summary.freshness != review_core::commits::Freshness::Unchanged
                })
        });
        if touched_by_fresh_commit {
            FileFreshness::Changed
        } else {
            FileFreshness::Unchanged
        }
    }

    fn on_file_computed(&mut self, view: ViewId, file: ViewFile) {
        if !self.is_current(view) {
            return;
        }
        self.emit(Update::FileReady {
            view,
            file: file.to_view(&self.review),
        });
        if let Some(input) = file.highlight_input() {
            let internal = self.internal.clone();
            let latest_view = self.latest_view.clone();
            tokio::task::spawn_blocking(move || {
                if latest_view.load(Ordering::Relaxed) != view.0 {
                    return;
                }
                let Some(highlights) = highlight(&input.path, &input.old, &input.new, &input.rows)
                else {
                    return;
                };
                let _ = internal.send(Internal::Highlighted {
                    view,
                    path: input.path,
                    highlights,
                });
            });
        }
        if let Some(current) = self.view.as_mut() {
            current.files.push(file);
        }
    }

    async fn toggle_mark(
        &mut self,
        view: ViewId,
        path: RepositoryPath,
        area: MarkArea,
    ) -> anyhow::Result<()> {
        if !matches!(self.phase, Phase::Active) {
            self.emit_info("choose a review first");
            return Ok(());
        }
        let Some(file) = self
            .view
            .as_ref()
            .filter(|current| current.id == view)
            .and_then(|current| current.files.iter().find(|file| file.path == path))
        else {
            self.emit_info("the diff changed; try again");
            return Ok(());
        };
        let groups = file.projection.parts_in(&area);
        if groups.is_empty() {
            self.emit_info("nothing to mark here");
            return Ok(());
        }
        let all_reviewed = groups.iter().all(|(version, parts)| {
            parts
                .iter()
                .all(|part| self.review.is_reviewed(version, part))
        });
        let mark = if all_reviewed {
            Mark::Unreviewed
        } else {
            Mark::Reviewed
        };
        let versions = groups
            .iter()
            .map(|(version, _)| version.clone())
            .collect::<Vec<_>>();
        let events = groups
            .into_iter()
            .map(|(version, parts)| {
                new_event(EventKind::LinesMarked {
                    version,
                    parts,
                    mark,
                })
            })
            .collect::<Vec<_>>();
        self.append(self.review.id, events.clone()).await?;
        self.apply_events(&events);

        self.send_marks(view, &path);
        let commits = versions
            .iter()
            .map(|version| version.commit().clone())
            .collect::<Vec<_>>();
        self.send_progress(&commits);
        Ok(())
    }

    fn apply_events(&mut self, events: &[Event]) {
        let placeholder = ReviewState::opened(
            self.review.id,
            self.review.target.clone(),
            jiff::Timestamp::UNIX_EPOCH,
        );
        let review = std::mem::replace(&mut self.review, placeholder);
        self.review = events.iter().fold(review, ReviewState::apply);
    }

    async fn append(&self, review: ReviewId, events: Vec<Event>) -> anyhow::Result<()> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || store.append(review, &events))
            .await?
            .context("writing the review log")
    }

    fn send_marks(&self, view: ViewId, path: &RepositoryPath) {
        let Some(file) = self
            .view
            .as_ref()
            .filter(|current| current.id == view)
            .and_then(|current| current.files.iter().find(|file| &file.path == path))
        else {
            return;
        };
        self.emit(Update::MarksChanged {
            view,
            path: file.path.clone(),
            rows: file.row_states(&self.review),
            progress: file.progress(&self.review),
        });
    }

    fn send_all_marks(&self) {
        let Some(current) = &self.view else { return };
        for file in &current.files {
            self.send_marks(current.id, &file.path);
        }
    }

    fn progress_of(&self, commit: &CommitId) -> Option<Progress> {
        let parts = self.commit_parts.get(commit)?;
        let version = &self.commits.summary(commit)?.version;
        Some(Progress {
            reviewed: parts
                .iter()
                .filter(|part| self.review.is_reviewed(version, part))
                .count(),
            total: parts.len(),
        })
    }

    fn send_progress(&self, commits: &[CommitId]) {
        let progress = commits
            .iter()
            .filter_map(|commit| Some((commit.clone(), self.progress_of(commit)?)))
            .collect::<Vec<_>>();
        if !progress.is_empty() {
            self.emit(Update::ProgressChanged(progress));
        }
    }

    fn send_all_progress(&self) {
        let commits = self
            .commits
            .summaries()
            .iter()
            .map(|summary| summary.commit().clone())
            .collect::<Vec<_>>();
        self.send_progress(&commits);
    }

    /// Counts the changed parts of every listed commit that is not counted yet.
    fn start_progress(&mut self) {
        let wanted = self
            .commits
            .summaries()
            .iter()
            .map(|summary| summary.commit().clone())
            .filter(|commit| !self.commit_parts.contains_key(commit))
            .filter(|commit| self.parts_requested.insert(commit.clone()))
            .collect::<Vec<_>>();
        if wanted.is_empty() {
            return;
        }
        let (repo, internal) = (self.repo.clone(), self.internal.clone());
        tokio::spawn(async move {
            for commit in wanted {
                let parts = commit_parts(&repo, commit.clone()).await;
                if internal
                    .send(Internal::CommitParts { commit, parts })
                    .is_err()
                {
                    return;
                }
            }
        });
    }

    fn on_commit_parts(&mut self, commit: CommitId, parts: Option<Arc<Vec<ChangedPart>>>) {
        self.parts_requested.remove(&commit);
        let Some(parts) = parts else { return };
        self.commit_parts.insert(commit.clone(), parts);
        self.send_progress(&[commit]);
    }

    fn start_carry_over(&mut self) {
        if self.carry_state != CarryState::Idle {
            self.carry_state = CarryState::RunningAndStale;
            return;
        }
        let candidates = self
            .review
            .latest_versions
            .iter()
            .filter(|(change, _)| !self.unreadable_changes.contains(*change))
            .filter_map(|(_, latest)| {
                let marks = self.review.marks.get(latest)?;
                (!marks.is_empty()).then(|| CarryCandidate {
                    latest: latest.clone(),
                    marks: marks.clone(),
                })
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return;
        }
        self.carry_state = CarryState::Running;
        let (repo, internal) = (self.repo.clone(), self.internal.clone());
        tokio::spawn(async move {
            let outcome = carry_over(&repo, candidates).await;
            let _ = internal.send(Internal::Carried(outcome));
        });
    }

    async fn on_carried(&mut self, outcome: CarryOutcome) -> anyhow::Result<()> {
        let CarryOutcome {
            carried,
            unreadable,
            messages,
        } = outcome;
        self.unreadable_changes.extend(unreadable);
        messages
            .into_iter()
            .for_each(|message| self.emit(Update::Status(message)));

        // A mark made on a newer version while the carry ran wins over the carried marks.
        let events = carried
            .into_iter()
            .filter(|carried| {
                self.review.latest_versions.get(carried.from.change()) == Some(&carried.from)
            })
            .map(|carried| {
                new_event(EventKind::MarksCarried {
                    from: carried.from,
                    to: carried.to,
                    parts: carried.parts,
                })
            })
            .collect::<Vec<_>>();
        if !events.is_empty() {
            self.append(self.review.id, events.clone()).await?;
            self.apply_events(&events);
            self.send_all_marks();
            self.send_all_progress();
        }

        let again = self.carry_state == CarryState::RunningAndStale;
        self.carry_state = CarryState::Idle;
        if again {
            self.start_carry_over();
        }
        Ok(())
    }

    fn emit(&self, update: Update) {
        let _ = self.updates.send(update);
    }

    fn emit_info(&self, message: &str) {
        self.emit(Update::Status(StatusMessage::Info(message.to_owned())));
    }

    fn status_error(&self, error: &anyhow::Error) {
        tracing::warn!(?error, "request failed");
        self.emit(Update::Status(StatusMessage::Error(format!("{error:#}"))));
    }
}

async fn commit_parts(repo: &RepoHandle, commit: CommitId) -> Option<Arc<Vec<ChangedPart>>> {
    let files = repo
        .commit_texts(commit.clone())
        .await
        .inspect_err(|error| tracing::warn!(%commit, ?error, "could not count a commit's parts"))
        .ok()?;
    let parts = tokio::task::spawn_blocking(move || changed_parts(&files))
        .await
        .ok()?;
    Some(Arc::new(parts))
}

fn changed_parts(files: &[CommitFile]) -> Vec<ChangedPart> {
    files
        .iter()
        .flat_map(|file| file.change().as_projection().changed_parts(&file.path))
        .collect()
}

fn take_candidate(candidates: Vec<ReviewState>, id: ReviewId) -> anyhow::Result<ReviewState> {
    candidates
        .into_iter()
        .find(|review| review.id == id)
        .with_context(|| format!("review {id} is not one of the offered reviews"))
}

fn new_event(kind: EventKind) -> Event {
    Event {
        id: EventId::new(),
        at: jiff::Timestamp::now(),
        author: Author::Reviewer,
        kind,
    }
}

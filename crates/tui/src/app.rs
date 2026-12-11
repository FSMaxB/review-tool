//! The interface state machine. Pure: events and updates go in, a new state
//! and the requests for the backend come out.

use std::collections::{HashMap, HashSet};

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use review_core::api::{
    FileBody, FileEntry, Request, ReviewChoice, ReviewSummary, StatusMessage, Update, ViewId,
};
use review_core::commits::{CommitList, Direction, Progress, Selection};
use review_core::ids::{CommitId, RepositoryPath};
use review_core::projection::{MarkArea, RowMarkState};
use review_core::text_diff::RowIndex;

use crate::diff_lines::{
    DisplayLine, FileSlot, build_lines, hunk_area, hunk_needs_review, rows_area,
};
use crate::file_tree::{DirectoryPath, FileTree, TreeItem, TreeRow};
use crate::layout::{Areas, inner};

/// Lines a mouse wheel notch scrolls, like most terminals' line step.
const WHEEL_LINES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Commits,
    Files,
    Diff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLayout {
    Unified,
    SideBySide,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exit {
    Quit,
    Failed(String),
}

/// A state, the requests to send to the backend, and whether to leave.
pub type Step = (App, Vec<Request>, Option<Exit>);

#[derive(Clone, Debug)]
pub struct OverlapDialog {
    pub reviews: Vec<ReviewSummary>,
    pub selected: usize,
}

#[derive(Clone, Debug)]
pub struct ViewState {
    pub id: ViewId,
    pub files: Vec<FileSlot>,
    pub lines: Vec<DisplayLine>,
    pub cursor: usize,
    pub scroll: usize,
    /// The line where visual mode started.
    pub visual: Option<usize>,
    /// The directory the file list cursor is on; without one it is on the file of the diff cursor.
    directory_cursor: Option<DirectoryPath>,
    pub file_scroll: usize,
    /// Directories the file list hides the contents of; kept across views.
    pub collapsed: HashSet<DirectoryPath>,
    /// Where to put the cursor once the file it was on is shown again.
    restore: Option<Location>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Location {
    path: RepositoryPath,
    row: Option<RowIndex>,
    /// Lines between the top of the pane and the cursor.
    offset: usize,
}

#[derive(Clone, Debug)]
pub struct App {
    pub size: Rect,
    /// The revset the review was opened with, shown while loading.
    pub revset: String,
    pub focus: Pane,
    pub layout: DiffLayout,
    pub commits: CommitList,
    pub commits_loaded: bool,
    pub progress: HashMap<CommitId, Progress>,
    pub selection: Option<Selection>,
    /// The selection this interface asked for last; answers for older ones are ignored.
    requested_selection: Option<Selection>,
    pub commit_scroll: usize,
    pub review: Option<ReviewSummary>,
    pub dialog: Option<OverlapDialog>,
    pub help_open: bool,
    pub status: Option<StatusMessage>,
    pub view: Option<ViewState>,
    /// Set when the backend failed before showing anything.
    pub failure: Option<String>,
    /// The diff line where a mouse drag started.
    drag_anchor: Option<usize>,
}

impl App {
    pub fn new(size: Rect, revset: String) -> Self {
        Self {
            size,
            revset,
            focus: Pane::Commits,
            layout: DiffLayout::Unified,
            commits: CommitList::default(),
            commits_loaded: false,
            progress: HashMap::new(),
            selection: None,
            requested_selection: None,
            commit_scroll: 0,
            review: None,
            dialog: None,
            help_open: false,
            status: None,
            view: None,
            failure: None,
            drag_anchor: None,
        }
    }

    pub fn handle_terminal(self, event: Event) -> Step {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.handle_key(key),
            Event::Mouse(mouse) => self.handle_mouse(mouse),
            Event::Resize(width, height) => {
                let app = Self {
                    size: Rect::new(0, 0, width, height),
                    ..self
                }
                .keep_cursors_visible();
                (app, Vec::new(), None)
            }
            _ => (self, Vec::new(), None),
        }
    }

    pub fn handle_update(self, update: Update) -> Self {
        match update {
            Update::OverlapFound(reviews) => Self {
                dialog: Some(OverlapDialog {
                    reviews,
                    selected: 0,
                }),
                ..self
            },
            Update::ReviewActive(review) => Self {
                review: Some(review),
                dialog: None,
                ..self
            },
            Update::CommitsChanged(commits) => Self {
                commits,
                commits_loaded: true,
                ..self
            }
            .keep_cursors_visible(),
            Update::ProgressChanged(changes) => {
                let mut app = self;
                app.progress.extend(changes);
                app
            }
            Update::ViewStarted {
                view,
                selection,
                files,
            } => self.start_view(view, selection, files),
            Update::FileReady { view, file } => self.show_file(view, file.entry, file.body),
            Update::HighlightReady {
                view,
                path,
                highlights,
            } => self.with_file(view, &path, |slot| slot.highlights = Some(highlights)),
            Update::MarksChanged {
                view,
                path,
                rows,
                progress,
            } => self.with_file(view, &path, |slot| {
                slot.entry.progress = Some(progress);
                apply_row_marks(slot, &rows);
            }),
            Update::Status(StatusMessage::Error(message)) if !self.commits_loaded => Self {
                failure: Some(message),
                ..self
            },
            Update::Status(message) => Self {
                status: Some(message),
                ..self
            },
        }
    }

    /// The current view, once its first file has been received.
    pub fn first_file_view(&self) -> Option<ViewId> {
        let view = self.view.as_ref()?;
        view.files.first()?.body.as_ref()?;
        Some(view.id)
    }

    fn start_view(self, view: ViewId, selection: Selection, files: Vec<FileEntry>) -> Self {
        let adopt_selection = self
            .requested_selection
            .as_ref()
            .is_none_or(|requested| *requested == selection);
        let restore = self
            .view
            .as_ref()
            .filter(|_| self.selection.as_ref() == Some(&selection))
            .and_then(ViewState::location);
        let selection = if adopt_selection {
            Some(selection)
        } else {
            self.selection.clone()
        };
        let requested_selection = if adopt_selection {
            None
        } else {
            self.requested_selection.clone()
        };
        let collapsed = self
            .view
            .as_ref()
            .map(|state| state.collapsed.clone())
            .unwrap_or_default();
        let files = files.into_iter().map(FileSlot::new).collect::<Vec<_>>();
        let lines = build_lines(&files, self.layout);
        Self {
            selection,
            requested_selection,
            view: Some(ViewState {
                id: view,
                files,
                lines,
                cursor: 0,
                scroll: 0,
                visual: None,
                directory_cursor: None,
                file_scroll: 0,
                collapsed,
                restore,
            }),
            ..self
        }
        .keep_cursors_visible()
    }

    fn show_file(self, view: ViewId, entry: FileEntry, body: FileBody) -> Self {
        let layout = self.layout;
        let size = self.size;
        let app = self.with_file(view, &entry.path.clone(), |slot| {
            slot.entry = entry;
            slot.body = Some(body);
        });
        let Self {
            view: Some(state), ..
        } = app
        else {
            return app;
        };
        let state = state.rebuilt(layout, size);
        Self {
            view: Some(state),
            ..app
        }
    }

    fn with_file(
        mut self,
        view: ViewId,
        path: &RepositoryPath,
        change: impl FnOnce(&mut FileSlot),
    ) -> Self {
        let slot = self
            .view
            .as_mut()
            .filter(|state| state.id == view)
            .and_then(|state| state.files.iter_mut().find(|slot| &slot.entry.path == path));
        if let Some(slot) = slot {
            change(slot);
        }
        self
    }

    fn handle_key(mut self, key: KeyEvent) -> Step {
        self.status = None;
        if self.help_open {
            return (
                Self {
                    help_open: false,
                    ..self
                },
                Vec::new(),
                None,
            );
        }
        if key.code == KeyCode::Char('?') {
            return (
                Self {
                    help_open: true,
                    ..self
                },
                Vec::new(),
                None,
            );
        }
        if self.dialog.is_some() {
            return self.handle_dialog_key(key);
        }
        match key.code {
            KeyCode::Char('q') => return (self, Vec::new(), Some(Exit::Quit)),
            KeyCode::Tab => return (self.cycle_focus(Direction::Down), Vec::new(), None),
            KeyCode::BackTab => return (self.cycle_focus(Direction::Up), Vec::new(), None),
            KeyCode::Char('s') => return (self.toggle_layout(), Vec::new(), None),
            KeyCode::Char('a') => return self.select_all(),
            _ => {}
        }
        match self.focus {
            Pane::Commits => self.handle_commit_key(key),
            Pane::Files => self.handle_file_key(key),
            Pane::Diff => self.handle_diff_key(key),
        }
    }

    fn handle_dialog_key(mut self, key: KeyEvent) -> Step {
        let Some(dialog) = self.dialog.as_mut() else {
            return (self, Vec::new(), None);
        };
        let options = dialog.reviews.len() * 2 + 1;
        match key.code {
            KeyCode::Char('q') => return (self, Vec::new(), Some(Exit::Quit)),
            KeyCode::Char('j') | KeyCode::Down => {
                dialog.selected = (dialog.selected + 1).min(options - 1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                dialog.selected = dialog.selected.saturating_sub(1);
            }
            KeyCode::Enter => {
                let choice = dialog.choice();
                return (self, vec![Request::ChooseReview(choice)], None);
            }
            _ => {}
        }
        (self, Vec::new(), None)
    }

    fn cycle_focus(self, direction: Direction) -> Self {
        let focus = match (self.focus, direction) {
            (Pane::Commits, Direction::Down) | (Pane::Diff, Direction::Up) => Pane::Files,
            (Pane::Files, Direction::Down) | (Pane::Commits, Direction::Up) => Pane::Diff,
            (Pane::Diff, Direction::Down) | (Pane::Files, Direction::Up) => Pane::Commits,
        };
        Self { focus, ..self }
    }

    fn toggle_layout(self) -> Self {
        let layout = match self.layout {
            DiffLayout::Unified => DiffLayout::SideBySide,
            DiffLayout::SideBySide => DiffLayout::Unified,
        };
        let size = self.size;
        let view = self.view.map(|state| ViewState {
            visual: None,
            ..state.rebuilt(layout, size)
        });
        Self {
            layout,
            view,
            ..self
        }
    }

    fn select_all(self) -> Step {
        match self.commits.select_all() {
            Ok(selection) => self.select(selection),
            Err(error) => (self.with_info(error.to_string()), Vec::new(), None),
        }
    }

    fn select(mut self, selection: Selection) -> Step {
        if self.selection.as_ref() == Some(&selection) {
            return (self, Vec::new(), None);
        }
        self.selection = Some(selection.clone());
        self.requested_selection = Some(selection.clone());
        let app = self.keep_cursors_visible();
        (app, vec![Request::Select(selection)], None)
    }

    fn with_info(self, message: String) -> Self {
        Self {
            status: Some(StatusMessage::Info(message)),
            ..self
        }
    }

    fn handle_commit_key(self, key: KeyEvent) -> Step {
        let Some(selection) = self.selection.clone() else {
            return (self, Vec::new(), None);
        };
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                let moved = self.commits.move_cursor(&selection, Direction::Down);
                self.select(moved)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                let moved = self.commits.move_cursor(&selection, Direction::Up);
                self.select(moved)
            }
            KeyCode::Char('J') => self.extend(&selection, Direction::Down),
            KeyCode::Char('K') => self.extend(&selection, Direction::Up),
            KeyCode::Esc => {
                let collapsed = Selection::single(selection.cursor.clone());
                self.select(collapsed)
            }
            KeyCode::Enter => (
                Self {
                    focus: Pane::Diff,
                    ..self
                },
                Vec::new(),
                None,
            ),
            _ => (self, Vec::new(), None),
        }
    }

    fn extend(self, selection: &Selection, direction: Direction) -> Step {
        match self.commits.extend(selection, direction) {
            Ok(extended) => self.select(extended),
            Err(error) => (self.with_info(error.to_string()), Vec::new(), None),
        }
    }

    fn handle_file_key(self, key: KeyEvent) -> Step {
        let Some(state) = self.view.as_ref() else {
            return (self, Vec::new(), None);
        };
        let rows = state.tree_rows();
        let Some(current) = state.tree_cursor_row(&rows) else {
            return (self, Vec::new(), None);
        };
        let TreeRow { item, depth, .. } = rows[current].clone();
        let is_collapsed = |path: &DirectoryPath| state.collapsed.contains(path);
        let app = match (key.code, item) {
            (KeyCode::Char('j') | KeyCode::Down, _) => match rows.get(current + 1) {
                Some(next) => self.place_tree_cursor(next.item.clone()),
                None => self,
            },
            (KeyCode::Char('k') | KeyCode::Up, _) => match current.checked_sub(1) {
                Some(previous) => self.place_tree_cursor(rows[previous].item.clone()),
                None => self,
            },
            (KeyCode::Enter, TreeItem::Directory(path)) => self.toggle_directory(path),
            (KeyCode::Enter, TreeItem::File(_)) => Self {
                focus: Pane::Diff,
                ..self
            },
            (KeyCode::Char('l') | KeyCode::Right, TreeItem::Directory(path))
                if is_collapsed(&path) =>
            {
                self.toggle_directory(path)
            }
            (KeyCode::Char('h') | KeyCode::Left, TreeItem::Directory(path))
                if !is_collapsed(&path) =>
            {
                self.toggle_directory(path)
            }
            (KeyCode::Char('h') | KeyCode::Left, _) => {
                let parent = rows[..current].iter().rfind(|row| row.depth < depth);
                match parent {
                    Some(parent) => self.place_tree_cursor(parent.item.clone()),
                    None => self,
                }
            }
            _ => self,
        };
        (app, Vec::new(), None)
    }

    /// Puts the file list cursor on a row; on a file the diff jumps there too.
    fn place_tree_cursor(self, item: TreeItem) -> Self {
        match item {
            TreeItem::File(file) => self.jump_to_file(file),
            TreeItem::Directory(path) => self.with_view(|state, _| ViewState {
                directory_cursor: Some(path),
                ..state
            }),
        }
    }

    fn toggle_directory(self, path: DirectoryPath) -> Self {
        self.with_view(|state, _| {
            let mut collapsed = state.collapsed;
            if !collapsed.remove(&path) {
                collapsed.insert(path.clone());
            }
            ViewState {
                collapsed,
                directory_cursor: Some(path),
                ..state
            }
        })
    }

    fn jump_to_file(self, file: usize) -> Self {
        self.with_view(|state, height| {
            let Some(line) = state
                .lines
                .iter()
                .position(|candidate| *candidate == DisplayLine::FileHeader { file })
            else {
                return state;
            };
            ViewState {
                cursor: line,
                scroll: line,
                visual: None,
                directory_cursor: None,
                ..state
            }
            .following_cursor(height)
        })
    }

    fn handle_diff_key(self, key: KeyEvent) -> Step {
        let page = usize::from(inner(Areas::compute(self.size).diff).height).max(2);
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => (self.move_diff_cursor(1), Vec::new(), None),
            KeyCode::Char('k') | KeyCode::Up => (self.move_diff_cursor(-1), Vec::new(), None),
            KeyCode::Char('d') if control => (
                self.move_diff_cursor_by(page / 2, Direction::Down),
                Vec::new(),
                None,
            ),
            KeyCode::Char('u') if control => (
                self.move_diff_cursor_by(page / 2, Direction::Up),
                Vec::new(),
                None,
            ),
            KeyCode::Char('g') => (self.place_diff_cursor(|_, _| Some(0)), Vec::new(), None),
            KeyCode::Char('G') => (
                self.place_diff_cursor(|lines, _| lines.len().checked_sub(1)),
                Vec::new(),
                None,
            ),
            KeyCode::Char('}') => (self.place_diff_cursor(next_file), Vec::new(), None),
            KeyCode::Char('{') => (self.place_diff_cursor(previous_file), Vec::new(), None),
            KeyCode::Char(']') => (
                self.place_diff_cursor(|lines, cursor| next_hunk(lines, cursor, |_, _| true)),
                Vec::new(),
                None,
            ),
            KeyCode::Char('[') => (
                self.place_diff_cursor(|lines, cursor| previous_hunk(lines, cursor, |_, _| true)),
                Vec::new(),
                None,
            ),
            KeyCode::Char('n') => self.jump_to_unreviewed(Direction::Down),
            KeyCode::Char('N') => self.jump_to_unreviewed(Direction::Up),
            KeyCode::Char('v') | KeyCode::Char('V') => (self.start_visual(), Vec::new(), None),
            KeyCode::Char('r') => self.toggle_at_cursor(MarkScope::Hunk),
            KeyCode::Char('R') => self.toggle_at_cursor(MarkScope::File),
            KeyCode::Esc => (self.leave_visual(), Vec::new(), None),
            _ => (self, Vec::new(), None),
        }
    }

    fn move_diff_cursor(self, delta: isize) -> Self {
        let direction = if delta < 0 {
            Direction::Up
        } else {
            Direction::Down
        };
        self.move_diff_cursor_by(delta.unsigned_abs(), direction)
    }

    fn move_diff_cursor_by(self, amount: usize, direction: Direction) -> Self {
        self.place_diff_cursor(|lines, cursor| {
            let last = lines.len().checked_sub(1)?;
            Some(match direction {
                Direction::Up => cursor.saturating_sub(amount),
                Direction::Down => (cursor + amount).min(last),
            })
        })
    }

    /// Moves the cursor to the line the function picks, if it picks one.
    fn place_diff_cursor(self, pick: impl FnOnce(&[DisplayLine], usize) -> Option<usize>) -> Self {
        self.with_view(|state, height| {
            let Some(line) = pick(&state.lines, state.cursor) else {
                return state;
            };
            ViewState {
                cursor: line,
                directory_cursor: None,
                ..state
            }
            .following_cursor(height)
        })
    }

    fn jump_to_unreviewed(self, direction: Direction) -> Step {
        let Some(state) = self.view.as_ref() else {
            return (self, Vec::new(), None);
        };
        let needs_review = |file: usize, hunk: usize| hunk_needs_review(&state.files, file, hunk);
        let target = match direction {
            Direction::Down => next_hunk(&state.lines, state.cursor, needs_review),
            Direction::Up => previous_hunk(&state.lines, state.cursor, needs_review),
        };
        match target {
            Some(line) => (self.place_diff_cursor(|_, _| Some(line)), Vec::new(), None),
            None => (
                self.with_info("no more unreviewed hunks".to_owned()),
                Vec::new(),
                None,
            ),
        }
    }

    fn start_visual(self) -> Self {
        self.with_view(|state, _| ViewState {
            visual: Some(state.cursor),
            ..state
        })
    }

    fn leave_visual(self) -> Self {
        self.with_view(|state, _| ViewState {
            visual: None,
            ..state
        })
    }

    fn toggle_at_cursor(self, scope: MarkScope) -> Step {
        let Some(state) = self.view.as_ref() else {
            return (self, Vec::new(), None);
        };
        let Some((path, area)) = state.mark_area(scope) else {
            return (self, Vec::new(), None);
        };
        let request = Request::ToggleMark {
            view: state.id,
            path,
            area,
        };
        (self.leave_visual(), vec![request], None)
    }

    fn handle_mouse(self, mouse: MouseEvent) -> Step {
        let areas = Areas::compute(self.size);
        let position = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollUp => (
                self.scroll_under(areas, position, Direction::Up),
                Vec::new(),
                None,
            ),
            MouseEventKind::ScrollDown => (
                self.scroll_under(areas, position, Direction::Down),
                Vec::new(),
                None,
            ),
            MouseEventKind::Down(MouseButton::Left) => self.click(areas, position, mouse.modifiers),
            MouseEventKind::Drag(MouseButton::Left) => {
                (self.drag_to(areas, position), Vec::new(), None)
            }
            MouseEventKind::Up(MouseButton::Left) => (
                Self {
                    drag_anchor: None,
                    ..self
                },
                Vec::new(),
                None,
            ),
            _ => (self, Vec::new(), None),
        }
    }

    fn scroll_under(mut self, areas: Areas, position: Position, direction: Direction) -> Self {
        let step = |scroll: usize, length: usize| match direction {
            Direction::Up => scroll.saturating_sub(WHEEL_LINES),
            Direction::Down => (scroll + WHEEL_LINES).min(length.saturating_sub(1)),
        };
        if areas.commits.contains(position) {
            self.commit_scroll = step(self.commit_scroll, self.commits.summaries().len());
        } else if areas.files.contains(position) {
            if let Some(state) = self.view.as_mut() {
                let rows = state.tree_rows().len();
                state.file_scroll = step(state.file_scroll, rows);
            }
        } else if areas.diff.contains(position)
            && let Some(state) = self.view.as_mut()
        {
            state.scroll = step(state.scroll, state.lines.len());
        }
        self
    }

    fn click(self, areas: Areas, position: Position, modifiers: KeyModifiers) -> Step {
        if areas.commits.contains(position) {
            return self.click_commit(areas, position, modifiers);
        }
        if areas.files.contains(position) {
            return (self.click_file(areas, position), Vec::new(), None);
        }
        if areas.diff.contains(position) {
            return (self.click_diff(areas, position), Vec::new(), None);
        }
        (self, Vec::new(), None)
    }

    fn click_commit(self, areas: Areas, position: Position, modifiers: KeyModifiers) -> Step {
        let row = usize::from(position.y.saturating_sub(inner(areas.commits).y));
        let Some(clicked) = self.commits.summaries().get(row + self.commit_scroll) else {
            return (self, Vec::new(), None);
        };
        let target = clicked.commit().clone();
        let app = Self {
            focus: Pane::Commits,
            ..self
        };
        if modifiers.contains(KeyModifiers::SHIFT) {
            let Some(selection) = app.selection.clone() else {
                return app.select(Selection::single(target));
            };
            return match app.commits.extend_to(&selection, &target) {
                Ok(extended) => app.select(extended),
                Err(error) => (app.with_info(error.to_string()), Vec::new(), None),
            };
        }
        app.select(Selection::single(target))
    }

    fn click_file(self, areas: Areas, position: Position) -> Self {
        let row = usize::from(position.y.saturating_sub(inner(areas.files).y));
        let Some(state) = self.view.as_ref() else {
            return self;
        };
        let Some(clicked) = state.tree_rows().into_iter().nth(row + state.file_scroll) else {
            return self;
        };
        let app = Self {
            focus: Pane::Files,
            ..self
        };
        match clicked.item {
            TreeItem::File(file) => app.jump_to_file(file),
            TreeItem::Directory(path) => app.toggle_directory(path),
        }
    }

    fn click_diff(mut self, areas: Areas, position: Position) -> Self {
        let row = usize::from(position.y.saturating_sub(inner(areas.diff).y));
        self.focus = Pane::Diff;
        let Some(state) = self.view.as_ref() else {
            return self;
        };
        if row == 0
            && let Some(file) = state.sticky_file()
        {
            return self.jump_to_file(file);
        }
        let line = row + state.scroll;
        if line >= state.lines.len() {
            return self;
        }
        let app = self.with_view(|state, _| ViewState {
            cursor: line,
            visual: None,
            directory_cursor: None,
            ..state
        });
        Self {
            drag_anchor: Some(line),
            ..app
        }
    }

    fn drag_to(self, areas: Areas, position: Position) -> Self {
        let Some(anchor) = self.drag_anchor else {
            return self;
        };
        let row = usize::from(position.y.saturating_sub(inner(areas.diff).y));
        self.with_view(|state, height| {
            let Some(last) = state.lines.len().checked_sub(1) else {
                return state;
            };
            let line = (row + state.scroll).min(last);
            ViewState {
                cursor: line,
                visual: (line != anchor).then_some(anchor),
                directory_cursor: None,
                ..state
            }
            .following_cursor(height)
        })
    }

    /// Changes the view, given the height of the diff, and scrolls the file list to its cursor.
    fn with_view(self, change: impl FnOnce(ViewState, usize) -> ViewState) -> Self {
        let areas = Areas::compute(self.size);
        let height = usize::from(inner(areas.diff).height);
        let file_height = usize::from(inner(areas.files).height);
        Self {
            view: self
                .view
                .map(|state| change(state, height).following_tree_cursor(file_height)),
            ..self
        }
    }

    /// Scrolls the commit list and the diff so that the cursors are on screen.
    fn keep_cursors_visible(mut self) -> Self {
        let areas = Areas::compute(self.size);
        let commit_rows = usize::from(inner(areas.commits).height);
        let cursor_row = self.selection.as_ref().and_then(|selection| {
            self.commits
                .summaries()
                .iter()
                .position(|summary| *summary.commit() == selection.cursor)
        });
        if let Some(row) = cursor_row {
            self.commit_scroll = scroll_to_show(self.commit_scroll, row, commit_rows);
        }
        let height = usize::from(inner(areas.diff).height);
        self.with_view(|state, _| state.following_cursor(height))
    }
}

impl OverlapDialog {
    /// Options per review are "attach as-is" and "attach and add this revset"; the last is "start a new review".
    pub fn choice(&self) -> ReviewChoice {
        let Some(review) = self.reviews.get(self.selected / 2) else {
            return ReviewChoice::StartNew;
        };
        if self.selected.is_multiple_of(2) {
            ReviewChoice::Attach(review.id)
        } else {
            ReviewChoice::AttachAndAddScope(review.id)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarkScope {
    Hunk,
    File,
}

impl ViewState {
    /// The line the cursor is on, as a place that survives a recomputed view.
    fn location(&self) -> Option<Location> {
        let line = self.lines.get(self.cursor)?;
        let slot = self.files.get(line.file())?;
        let row = line
            .rows()
            .first()
            .map(|&(hunk, row)| slot.row(hunk, row).index);
        Some(Location {
            path: slot.entry.path.clone(),
            row,
            offset: self.cursor.saturating_sub(self.scroll),
        })
    }

    /// Rebuilds the lines for new file contents or a new layout and keeps the cursor on the same place.
    fn rebuilt(self, layout: DiffLayout, size: Rect) -> Self {
        let height = usize::from(inner(Areas::compute(size).diff).height);
        let lines = build_lines(&self.files, layout);
        let old_line = self.lines.get(self.cursor).copied();
        let old_first_row = old_line.and_then(|line| {
            let &(hunk, row) = line.rows().first()?;
            Some((
                line.file(),
                self.files.get(line.file())?.row(hunk, row).index,
            ))
        });
        let cursor = match self
            .restore
            .as_ref()
            .and_then(|place| self.find_location(&lines, place))
        {
            Some(line) => line,
            None => relocate(&self.files, &lines, old_line, old_first_row).unwrap_or(0),
        };
        let restored = self
            .restore
            .as_ref()
            .filter(|place| self.find_location(&lines, place).is_some())
            .map(|place| place.offset);
        let restore = if restored.is_some() {
            None
        } else {
            self.restore.clone()
        };
        let scroll = restored.map_or(self.scroll, |offset| cursor.saturating_sub(offset));
        Self {
            lines,
            cursor,
            scroll,
            restore,
            ..self
        }
        .following_cursor(height)
    }

    fn find_location(&self, lines: &[DisplayLine], place: &Location) -> Option<usize> {
        let file = self
            .files
            .iter()
            .position(|slot| slot.entry.path == place.path)?;
        let slot = &self.files[file];
        slot.body.as_ref()?;
        let by_row = place.row.and_then(|wanted| {
            lines.iter().position(|line| {
                line.file() == file
                    && line
                        .rows()
                        .iter()
                        .any(|&(hunk, row)| slot.row(hunk, row).index == wanted)
            })
        });
        by_row.or_else(|| {
            lines
                .iter()
                .position(|line| *line == DisplayLine::FileHeader { file })
        })
    }

    /// Scrolls so the cursor is on screen.
    fn following_cursor(self, height: usize) -> Self {
        let cursor = self.cursor.min(self.lines.len().saturating_sub(1));
        let state = Self {
            cursor,
            scroll: scroll_to_show(self.scroll, cursor, height),
            ..self
        };
        let cursor_is_covered = state.cursor == state.scroll && state.sticky_file().is_some();
        if !cursor_is_covered || height < 2 {
            return state;
        }
        Self {
            scroll: cursor.saturating_sub(1),
            ..state
        }
    }

    /// The file whose header is pinned over the top line of the pane, because
    /// its own header scrolled out of view.
    pub fn sticky_file(&self) -> Option<usize> {
        match self.lines.get(self.scroll)? {
            DisplayLine::FileHeader { .. } => None,
            line => Some(line.file()),
        }
    }

    fn following_tree_cursor(self, height: usize) -> Self {
        let Some(row) = self.tree_cursor_row(&self.tree_rows()) else {
            return self;
        };
        Self {
            file_scroll: scroll_to_show(self.file_scroll, row, height),
            ..self
        }
    }

    pub fn tree_rows(&self) -> Vec<TreeRow> {
        FileTree::new(&self.files).rows(&self.collapsed)
    }

    /// The row of `rows` the file list cursor is on; inside a collapsed
    /// directory that is the directory.
    pub fn tree_cursor_row(&self, rows: &[TreeRow]) -> Option<usize> {
        let cursor = match &self.directory_cursor {
            Some(path) => TreeItem::Directory(path.clone()),
            None => TreeItem::File(self.lines.get(self.cursor)?.file()),
        };
        if let Some(row) = rows.iter().position(|row| row.item == cursor) {
            return Some(row);
        }
        let path = match &cursor {
            TreeItem::Directory(path) => path.as_str(),
            TreeItem::File(file) => self.files.get(*file)?.entry.path.as_str(),
        };
        rows.iter().rposition(
            |row| matches!(&row.item, TreeItem::Directory(directory) if directory.contains(path)),
        )
    }

    fn mark_area(&self, scope: MarkScope) -> Option<(RepositoryPath, MarkArea)> {
        if let Some(anchor) = self.visual {
            return self.visual_area(anchor);
        }
        let line = self.lines.get(self.cursor)?;
        let file = line.file();
        let whole_file = || Some((self.files.get(file)?.entry.path.clone(), MarkArea::File));
        match (scope, line.hunk_of()) {
            (MarkScope::Hunk, Some((file, hunk))) => hunk_area(&self.files, file, hunk),
            (MarkScope::Hunk | MarkScope::File, _) => whole_file(),
        }
    }

    /// The rows of the selected lines that belong to the file visual mode started in.
    fn visual_area(&self, anchor: usize) -> Option<(RepositoryPath, MarkArea)> {
        let file = self.lines.get(anchor)?.file();
        let (first, last) = (anchor.min(self.cursor), anchor.max(self.cursor));
        let rows = self.lines[first..=last]
            .iter()
            .filter(|line| line.file() == file)
            .flat_map(DisplayLine::rows)
            .collect::<Vec<_>>();
        rows_area(&self.files, file, rows)
    }
}

fn apply_row_marks(slot: &mut FileSlot, rows: &[(RowIndex, RowMarkState)]) {
    let marks = rows.iter().copied().collect::<HashMap<_, _>>();
    let Some(FileBody::Text { hunks }) = slot.body.as_mut() else {
        return;
    };
    for row in hunks.iter_mut().flat_map(|hunk| hunk.rows.iter_mut()) {
        row.mark = marks
            .get(&row.index)
            .copied()
            .unwrap_or(RowMarkState::NoParts);
    }
}

fn scroll_to_show(scroll: usize, row: usize, height: usize) -> usize {
    if height == 0 || row < scroll {
        row
    } else if row >= scroll + height {
        row + 1 - height
    } else {
        scroll
    }
}

/// The line in `lines` that shows what `old_line` showed, or failing that the same hunk or file.
fn relocate(
    files: &[FileSlot],
    lines: &[DisplayLine],
    old_line: Option<DisplayLine>,
    old_first_row: Option<(usize, RowIndex)>,
) -> Option<usize> {
    let old_line = old_line?;
    if let Some(index) = lines.iter().position(|line| *line == old_line) {
        return Some(index);
    }
    if let Some((file, wanted)) = old_first_row {
        let slot = files.get(file)?;
        let by_row = lines.iter().position(|line| {
            line.file() == file
                && line
                    .rows()
                    .iter()
                    .any(|&(hunk, row)| slot.row(hunk, row).index == wanted)
        });
        if by_row.is_some() {
            return by_row;
        }
    }
    let file = old_line.file();
    lines
        .iter()
        .position(|line| *line == DisplayLine::FileHeader { file })
}

fn next_file(lines: &[DisplayLine], cursor: usize) -> Option<usize> {
    (cursor + 1..lines.len()).find(|&index| matches!(lines[index], DisplayLine::FileHeader { .. }))
}

fn previous_file(lines: &[DisplayLine], cursor: usize) -> Option<usize> {
    (0..cursor)
        .rev()
        .find(|&index| matches!(lines[index], DisplayLine::FileHeader { .. }))
}

fn next_hunk(
    lines: &[DisplayLine],
    cursor: usize,
    wanted: impl Fn(usize, usize) -> bool,
) -> Option<usize> {
    (cursor + 1..lines.len()).find(|&index| match lines[index] {
        DisplayLine::HunkHeader { file, hunk } => wanted(file, hunk),
        _ => false,
    })
}

fn previous_hunk(
    lines: &[DisplayLine],
    cursor: usize,
    wanted: impl Fn(usize, usize) -> bool,
) -> Option<usize> {
    (0..cursor).rev().find(|&index| match lines[index] {
        DisplayLine::HunkHeader { file, hunk } => wanted(file, hunk),
        _ => false,
    })
}

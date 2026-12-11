#![expect(
    dead_code,
    reason = "each test binary uses a different part of the fixtures"
)]

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use review_core::api::{
    FileBody, FileEntry, FileFreshness, FileStatus, FileView, HunkView, NonTextKind, Request,
    ReviewSummary, RowView, Update, ViewId,
};
use review_core::commits::{CommitList, CommitSummary, Freshness, Progress, Selection};
use review_core::event::VersionId;
use review_core::ids::{ChangeId, CommitId, LineNumber, RepositoryPath, ReviewId, RevsetText};
use review_core::projection::RowMarkState;
use review_core::text_diff::{Row, RowIndex};
use review_tui::app::{App, Exit};

pub const WIDTH: u16 = 100;
pub const HEIGHT: u16 = 30;

pub fn commit(name: &str) -> CommitId {
    CommitId::new(name.to_owned())
}

pub fn summary(name: &str, parents: &[&str], text: &str, freshness: Freshness) -> CommitSummary {
    CommitSummary {
        version: VersionId::JjCommit {
            change: ChangeId::new(format!("{name}xxxxxxxxxxxx")),
            commit: commit(name),
        },
        parents: parents.iter().map(|parent| commit(parent)).collect(),
        summary: text.to_owned(),
        author: "Test User".to_owned(),
        authored_at: jiff::Timestamp::UNIX_EPOCH,
        freshness,
    }
}

/// Three commits in one chain: `top` -> `middle` -> `bottom`.
pub fn linear_commits() -> CommitList {
    CommitList::new(vec![
        summary("top", &["middle"], "fix the parser", Freshness::Rewritten),
        summary("middle", &["bottom"], "add tests", Freshness::Unchanged),
        summary("bottom", &["root"], "new lexer", Freshness::New),
    ])
}

/// `merge` has two parents, so no range may cross it.
pub fn merge_commits() -> CommitList {
    CommitList::new(vec![
        summary(
            "merge",
            &["left", "right"],
            "merge both",
            Freshness::Unchanged,
        ),
        summary("left", &["base"], "left work", Freshness::Unchanged),
        summary("right", &["base"], "right work", Freshness::Unchanged),
        summary("base", &["root"], "base", Freshness::Unchanged),
    ])
}

pub fn line(number: usize) -> LineNumber {
    LineNumber::from_index(number - 1)
}

fn row(index: usize, row: Row, text: &str, mark: RowMarkState) -> RowView {
    RowView {
        index: RowIndex(index),
        row,
        text: text.to_owned(),
        mark,
    }
}

pub fn parser_path() -> RepositoryPath {
    RepositoryPath::new("src/parser.rs".to_owned())
}

pub fn parser_file() -> FileView {
    let rows = vec![
        row(
            0,
            Row::Context {
                old: line(10),
                new: line(10),
            },
            "fn parse(input: &str) -> Tree {",
            RowMarkState::NoParts,
        ),
        row(
            1,
            Row::Removed { old: line(11) },
            "    let tokens = lex(input);",
            RowMarkState::Reviewed,
        ),
        row(
            2,
            Row::Added { new: line(11) },
            "    let tokens = lex_all(input);",
            RowMarkState::Reviewed,
        ),
        row(
            3,
            Row::Added { new: line(12) },
            "    let tokens = tokens.collect();",
            RowMarkState::Unreviewed,
        ),
        row(
            4,
            Row::Context {
                old: line(12),
                new: line(13),
            },
            "    build(tokens)",
            RowMarkState::NoParts,
        ),
    ];
    FileView {
        entry: FileEntry {
            path: parser_path(),
            status: FileStatus::Modified,
            freshness: FileFreshness::Changed,
            progress: Some(Progress {
                reviewed: 2,
                total: 3,
            }),
        },
        body: FileBody::Text {
            hunks: vec![HunkView { rows }],
        },
    }
}

pub fn logo_file() -> FileView {
    FileView {
        entry: FileEntry {
            path: RepositoryPath::new("assets/logo.png".to_owned()),
            status: FileStatus::Added,
            freshness: FileFreshness::Unchanged,
            progress: Some(Progress {
                reviewed: 0,
                total: 1,
            }),
        },
        body: FileBody::NonText(NonTextKind::Binary),
    }
}

pub fn view_started(view: ViewId, selection: Selection) -> Update {
    Update::ViewStarted {
        view,
        selection,
        files: vec![parser_file().entry, logo_file().entry],
    }
}

/// An app that shows the linear commits with `top` selected and two files.
pub fn app_with_view() -> App {
    let app = App::new(Rect::new(0, 0, WIDTH, HEIGHT), "trunk()..@".to_owned());
    let view = ViewId(1);
    [
        Update::CommitsChanged(linear_commits()),
        Update::ProgressChanged(vec![
            (
                commit("top"),
                Progress {
                    reviewed: 2,
                    total: 3,
                },
            ),
            (
                commit("middle"),
                Progress {
                    reviewed: 4,
                    total: 4,
                },
            ),
            (
                commit("bottom"),
                Progress {
                    reviewed: 0,
                    total: 5,
                },
            ),
        ]),
        view_started(view, Selection::single(commit("top"))),
        Update::FileReady {
            view,
            file: parser_file(),
        },
        Update::FileReady {
            view,
            file: logo_file(),
        },
    ]
    .into_iter()
    .fold(app, App::handle_update)
}

pub fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: crossterm::event::KeyEventState::NONE,
    })
}

pub fn char_key(character: char) -> Event {
    key(KeyCode::Char(character))
}

pub fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

/// A column inside the diff pane, right of the left column.
pub const DIFF_COLUMN: u16 = 50;

/// The first content row of the diff pane, below its border.
pub const DIFF_TOP_ROW: u16 = 1;

pub fn wheel_down_over_diff() -> Event {
    mouse(MouseEventKind::ScrollDown, DIFF_COLUMN, DIFF_TOP_ROW + 5)
}

pub fn left_click(column: u16, row: u16) -> Event {
    mouse(MouseEventKind::Down(MouseButton::Left), column, row)
}

/// Presses the keys in order and collects the requests they produce.
pub fn press(
    app: App,
    events: impl IntoIterator<Item = Event>,
) -> (App, Vec<Request>, Option<Exit>) {
    events.into_iter().fold(
        (app, Vec::new(), None),
        |(app, mut requests, exit), event| {
            let (app, new_requests, new_exit) = app.handle_terminal(event);
            requests.extend(new_requests);
            (app, requests, new_exit.or(exit))
        },
    )
}

pub fn overlap_summary(scopes: &[&str]) -> ReviewSummary {
    ReviewSummary {
        id: ReviewId::new(),
        scopes: scopes
            .iter()
            .map(|scope| RevsetText::new((*scope).to_owned()))
            .collect(),
        last_activity: jiff::Timestamp::UNIX_EPOCH,
    }
}

/// The screen as text, one line per terminal row.
pub fn render(app: &App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("test terminal");
    terminal
        .draw(|frame| review_tui::draw(frame, app))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    (0..HEIGHT)
        .map(|y| {
            (0..WIDTH)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

mod support;

use crossterm::event::KeyCode;
use review_core::api::{Request, ReviewChoice, StatusMessage, Update, ViewId};
use review_core::commits::Selection;
use review_core::projection::MarkArea;
use review_core::text_diff::RowIndex;
use review_tui::app::{App, Exit, Pane};
use support::*;

fn focused_on_files() -> App {
    let (app, _, _) = press(app_with_view(), [key(KeyCode::Tab)]);
    assert_eq!(app.focus, Pane::Files);
    app
}

fn focused_on_diff() -> App {
    let (app, _, _) = press(app_with_view(), [key(KeyCode::Enter)]);
    assert_eq!(app.focus, Pane::Diff);
    app
}

#[test]
fn moving_the_commit_cursor_selects_that_commit_and_asks_for_its_diff() {
    // arrange
    let app = app_with_view();
    let expected = vec![Request::Select(Selection::single(commit("middle")))];

    // act
    let (app, requests, exit) = press(app, [char_key('j')]);

    // assert
    assert_eq!(requests, expected);
    assert_eq!(exit, None);
    assert_eq!(app.selection, Some(Selection::single(commit("middle"))));
}

#[test]
fn extending_the_range_keeps_the_anchor() {
    // arrange
    let app = app_with_view();
    let expected = Selection {
        anchor: commit("top"),
        cursor: commit("bottom"),
    };

    // act
    let (app, requests, _) = press(app, [char_key('J'), char_key('J')]);

    // assert
    assert_eq!(app.selection, Some(expected.clone()));
    assert_eq!(requests.last(), Some(&Request::Select(expected)));
}

#[test]
fn extending_across_a_merge_shows_a_status_message_instead_of_a_request() {
    // arrange
    let app = [
        Update::CommitsChanged(merge_commits()),
        view_started(ViewId(1), Selection::single(commit("merge"))),
    ]
    .into_iter()
    .fold(
        App::new(
            ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT),
            String::new(),
        ),
        App::handle_update,
    );
    let expected = Some(StatusMessage::Info(
        "the range would cross a merge or branch point".to_owned(),
    ));

    // act
    let (app, requests, _) = press(app, [char_key('J')]);

    // assert
    assert!(requests.is_empty());
    assert_eq!(app.status, expected);
}

#[test]
fn escape_collapses_the_range_to_the_cursor() {
    // arrange
    let (app, _, _) = press(app_with_view(), [char_key('J')]);
    let expected = Selection::single(commit("middle"));

    // act
    let (app, requests, _) = press(app, [key(KeyCode::Esc)]);

    // assert
    assert_eq!(app.selection, Some(expected.clone()));
    assert_eq!(requests, vec![Request::Select(expected)]);
}

#[test]
fn a_stale_view_start_does_not_move_the_selection_back() {
    // arrange
    let (app, _, _) = press(app_with_view(), [char_key('j'), char_key('j')]);
    let stale = view_started(ViewId(2), Selection::single(commit("middle")));
    let expected = Selection::single(commit("bottom"));

    // act
    let app = app.handle_update(stale);

    // assert
    assert_eq!(app.selection, Some(expected));
}

#[test]
fn r_toggles_the_hunk_under_the_cursor() {
    // arrange
    let app = focused_on_diff();
    let expected = vec![Request::ToggleMark {
        view: ViewId(1),
        path: parser_path(),
        area: MarkArea::Rows {
            first: RowIndex(0),
            last: RowIndex(4),
        },
    }];

    // act
    let (_, requests, _) = press(app, [char_key('j'), char_key('j'), char_key('r')]);

    // assert
    assert_eq!(requests, expected);
}

#[test]
fn capital_r_toggles_the_whole_file() {
    // arrange
    let app = focused_on_diff();
    let expected = vec![Request::ToggleMark {
        view: ViewId(1),
        path: parser_path(),
        area: MarkArea::File,
    }];

    // act
    let (_, requests, _) = press(app, [char_key('j'), char_key('R')]);

    // assert
    assert_eq!(requests, expected);
}

#[test]
fn r_on_a_non_text_placeholder_toggles_its_file() {
    // arrange
    let app = focused_on_diff();
    let expected = vec![Request::ToggleMark {
        view: ViewId(1),
        path: support::logo_file().entry.path,
        area: MarkArea::File,
    }];

    // act
    let (_, requests, _) = press(app, [char_key('G'), char_key('r')]);

    // assert
    assert_eq!(requests, expected);
}

#[test]
fn visual_mode_marks_the_selected_rows_and_then_ends() {
    // arrange
    let app = focused_on_diff();
    // lines: file header, hunk header, row 0, row 1, row 2 ...
    let expected_area = MarkArea::Rows {
        first: RowIndex(1),
        last: RowIndex(3),
    };

    // act
    let (app, requests, _) = press(
        app,
        [
            char_key('j'),
            char_key('j'),
            char_key('j'),
            char_key('v'),
            char_key('j'),
            char_key('j'),
            char_key('r'),
        ],
    );

    // assert
    assert_eq!(
        requests,
        vec![Request::ToggleMark {
            view: ViewId(1),
            path: parser_path(),
            area: expected_area,
        }]
    );
    assert!(app.view.expect("view").visual.is_none());
}

#[test]
fn escape_leaves_visual_mode_without_a_request() {
    // arrange
    let app = focused_on_diff();

    // act
    let (app, requests, _) = press(app, [char_key('v'), key(KeyCode::Esc)]);

    // assert
    assert!(requests.is_empty());
    assert!(app.view.expect("view").visual.is_none());
}

#[test]
fn the_overlap_dialog_sends_the_chosen_option() {
    // arrange
    let review = overlap_summary(&["trunk()..@"]);
    let app = App::new(
        ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT),
        String::new(),
    )
    .handle_update(Update::CommitsChanged(linear_commits()))
    .handle_update(Update::OverlapFound(vec![review.clone()]));
    let expected = vec![Request::ChooseReview(ReviewChoice::AttachAndAddScope(
        review.id,
    ))];

    // act
    let (_, requests, _) = press(app, [char_key('j'), key(KeyCode::Enter)]);

    // assert
    assert_eq!(requests, expected);
}

#[test]
fn the_last_dialog_option_starts_a_new_review() {
    // arrange
    let review = overlap_summary(&["trunk()..@"]);
    let app = App::new(
        ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT),
        String::new(),
    )
    .handle_update(Update::OverlapFound(vec![review]));

    // act
    let (_, requests, _) = press(
        app,
        [
            char_key('j'),
            char_key('j'),
            char_key('j'),
            key(KeyCode::Enter),
        ],
    );

    // assert
    assert_eq!(
        requests,
        vec![Request::ChooseReview(ReviewChoice::StartNew)]
    );
}

#[test]
fn choosing_a_review_closes_the_dialog() {
    // arrange
    let review = overlap_summary(&["@-"]);
    let summary = review.clone();
    let app = App::new(
        ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT),
        String::new(),
    )
    .handle_update(Update::OverlapFound(vec![review]));

    // act
    let app = app.handle_update(Update::ReviewActive(summary));

    // assert
    assert!(app.dialog.is_none());
}

#[test]
fn question_mark_opens_the_help_even_with_the_dialog_open() {
    // arrange
    let app = App::new(
        ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT),
        String::new(),
    )
    .handle_update(Update::OverlapFound(vec![overlap_summary(&["@-"])]));

    // act
    let (app, requests, _) = press(app, [char_key('?')]);

    // assert
    assert!(app.help_open);
    assert!(requests.is_empty());
}

#[test]
fn q_quits_even_with_the_dialog_open() {
    // arrange
    let app = App::new(
        ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT),
        String::new(),
    )
    .handle_update(Update::OverlapFound(vec![overlap_summary(&["@-"])]));

    // act
    let (_, requests, exit) = press(app, [char_key('q')]);

    // assert
    assert!(requests.is_empty());
    assert_eq!(exit, Some(Exit::Quit));
}

#[test]
fn an_error_before_the_commit_list_is_a_failure() {
    // arrange
    let app = App::new(
        ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT),
        String::new(),
    );

    // act
    let app = app.handle_update(Update::Status(StatusMessage::Error(
        "no such revset".to_owned(),
    )));

    // assert
    assert_eq!(app.failure.as_deref(), Some("no such revset"));
}

#[test]
fn an_error_after_the_commit_list_is_only_a_message() {
    // arrange
    let app = app_with_view();
    let expected = Some(StatusMessage::Error("boom".to_owned()));

    // act
    let app = app.handle_update(Update::Status(StatusMessage::Error("boom".to_owned())));

    // assert
    assert_eq!(app.failure, None);
    assert_eq!(app.status, expected);
}

#[test]
fn the_status_message_disappears_with_the_next_key() {
    // arrange
    let app =
        app_with_view().handle_update(Update::Status(StatusMessage::Info("hello".to_owned())));

    // act
    let (app, _, _) = press(app, [char_key('x')]);

    // assert
    assert_eq!(app.status, None);
}

#[test]
fn s_toggles_the_layout_and_keeps_the_cursor_on_its_row() {
    // arrange
    let app = focused_on_diff();
    let (app, _, _) = press(app, [char_key('j'), char_key('j'), char_key('j')]);

    // act
    let (app, _, _) = press(app, [char_key('s')]);

    // assert
    let view = app.view.expect("view");
    let line = view.lines[view.cursor];
    assert!(line.rows().contains(&(0, 1)), "{line:?}");
}

#[test]
fn n_jumps_to_the_next_hunk_with_unreviewed_rows() {
    // arrange
    let app = focused_on_diff();

    // act
    let (app, _, _) = press(app, [char_key('n')]);

    // assert
    let view = app.view.expect("view");
    assert_eq!(view.cursor, 1);
}

#[test]
fn n_without_a_further_unreviewed_hunk_says_so() {
    // arrange
    let (app, _, _) = press(focused_on_diff(), [char_key('n')]);

    // act
    let (app, _, _) = press(app, [char_key('n')]);

    // assert
    assert_eq!(
        app.status,
        Some(StatusMessage::Info("no more unreviewed hunks".to_owned()))
    );
}

#[test]
fn marks_changed_updates_the_rows_and_the_file_progress() {
    // arrange
    let app = app_with_view();
    let progress = review_core::commits::Progress {
        reviewed: 3,
        total: 3,
    };

    // act
    let app = app.handle_update(Update::MarksChanged {
        view: ViewId(1),
        path: parser_path(),
        rows: vec![(RowIndex(3), review_core::projection::RowMarkState::Reviewed)],
        progress,
    });

    // assert
    let view = app.view.expect("view");
    let slot = &view.files[0];
    assert_eq!(slot.entry.progress, Some(progress));
    assert_eq!(
        slot.row(0, 3).mark,
        review_core::projection::RowMarkState::Reviewed
    );
    assert_eq!(
        slot.row(0, 1).mark,
        review_core::projection::RowMarkState::NoParts
    );
}

#[test]
fn the_cursor_does_not_stay_under_the_pinned_file_header() {
    // arrange
    let (app, _, _) = press(
        focused_on_diff(),
        [
            char_key('j'),
            char_key('j'),
            char_key('j'),
            wheel_down_over_diff(),
        ],
    );
    let cursor = app.view.as_ref().expect("view").cursor;
    let expected_scroll = cursor - 1;

    // act
    let (app, _, _) = press(app, [char_key('j'), char_key('k')]);

    // assert
    let view = app.view.expect("view");
    assert_eq!(view.cursor, cursor);
    assert_eq!(view.scroll, expected_scroll);
}

#[test]
fn clicking_the_pinned_file_header_jumps_to_that_file() {
    // arrange
    let (app, _, _) = press(app_with_view(), [wheel_down_over_diff()]);
    let expected_line = 0;

    // act
    let (app, _, _) = press(app, [left_click(DIFF_COLUMN, DIFF_TOP_ROW)]);

    // assert
    let view = app.view.expect("view");
    assert_eq!(view.cursor, expected_line);
    assert_eq!(view.scroll, expected_line);
}

#[test]
fn enter_on_a_directory_hides_its_files_and_keeps_the_cursor_on_it() {
    // arrange
    let (app, _, _) = press(focused_on_files(), [char_key('k')]);
    let expected_labels = ["src", "assets", "logo.png"];

    // act
    let (app, _, _) = press(app, [key(KeyCode::Enter)]);

    // assert
    let view = app.view.expect("view");
    let rows = view.tree_rows();
    let labels = rows
        .iter()
        .map(|row| row.label.as_str())
        .collect::<Vec<_>>();
    assert_eq!(labels, expected_labels);
    assert_eq!(view.tree_cursor_row(&rows), Some(0));
}

#[test]
fn moving_through_the_tree_onto_a_file_jumps_the_diff_to_it() {
    // arrange
    let app = focused_on_files();
    let expected_line = app
        .view
        .as_ref()
        .expect("view")
        .lines
        .iter()
        .position(|line| *line == review_tui::diff_lines::DisplayLine::FileHeader { file: 1 });

    // act
    let (app, _, _) = press(app, [char_key('j'), char_key('j')]);

    // assert
    let view = app.view.expect("view");
    assert_eq!(Some(view.cursor), expected_line);
}

#[test]
fn h_on_a_file_moves_the_tree_cursor_to_its_directory() {
    // arrange
    let app = focused_on_files();

    // act
    let (app, _, _) = press(app, [char_key('h')]);

    // assert
    let view = app.view.expect("view");
    assert_eq!(view.tree_cursor_row(&view.tree_rows()), Some(0));
}

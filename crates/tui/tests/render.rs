mod support;

use crossterm::event::KeyCode;
use review_core::api::Update;
use support::*;

#[test]
fn the_commit_list_shows_progress_glyphs_freshness_and_the_selection() {
    // arrange
    let (app, _, _) = press(app_with_view(), [char_key('J')]);

    // act
    let screen = render(&app);

    // assert
    insta::assert_snapshot!(screen);
}

#[test]
fn the_unified_diff_shows_marks_numbers_and_signs() {
    // arrange
    let (app, _, _) = press(
        app_with_view(),
        [key(KeyCode::Enter), char_key('j'), char_key('j')],
    );

    // act
    let screen = render(&app);

    // assert
    insta::assert_snapshot!(screen);
}

#[test]
fn a_file_header_scrolled_out_of_view_is_pinned_to_the_top() {
    // arrange
    let (app, _, _) = press(app_with_view(), [wheel_down_over_diff()]);

    // act
    let screen = render(&app);

    // assert
    insta::assert_snapshot!(screen);
}

#[test]
fn the_side_by_side_diff_pairs_removed_and_added_rows() {
    // arrange
    let (app, _, _) = press(app_with_view(), [key(KeyCode::Enter), char_key('s')]);

    // act
    let screen = render(&app);

    // assert
    insta::assert_snapshot!(screen);
}

#[test]
fn a_collapsed_directory_shows_a_closed_arrow_and_hides_its_files() {
    // arrange
    let (app, _, _) = press(
        app_with_view(),
        [key(KeyCode::Tab), char_key('k'), key(KeyCode::Enter)],
    );

    // act
    let screen = render(&app);

    // assert
    insta::assert_snapshot!(screen);
}

#[test]
fn the_overlap_dialog_lists_every_option() {
    // arrange
    let app = app_with_view().handle_update(Update::OverlapFound(vec![
        overlap_summary(&["trunk()..@"]),
        overlap_summary(&["@-", "main..feature"]),
    ]));
    let (app, _, _) = press(app, [char_key('j')]);

    // act
    let screen = render(&app);

    // assert
    insta::assert_snapshot!(screen);
}

#[test]
fn the_help_overlay_lists_the_keys() {
    // arrange
    let (app, _, _) = press(app_with_view(), [char_key('?')]);

    // act
    let screen = render(&app);

    // assert
    insta::assert_snapshot!(screen);
}

#[test]
fn before_anything_arrives_the_screen_says_what_is_loading() {
    // arrange
    let app = review_tui::app::App::new(
        ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT),
        "trunk()..@".to_owned(),
    );

    // act
    let screen = render(&app);

    // assert
    insta::assert_snapshot!(screen);
}

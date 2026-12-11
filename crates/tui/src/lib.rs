pub mod app;
pub mod commit_pane;
pub mod dialog;
pub mod diff_lines;
pub mod diff_pane;
pub mod file_pane;
pub mod file_tree;
pub mod help;
pub mod layout;
pub mod run;
pub mod status;
pub mod style;
pub mod timings;

use ratatui::Frame;

use crate::app::App;
use crate::layout::Areas;

pub use crate::app::Exit;
pub use crate::run::run;

/// Draws the whole interface.
pub fn draw(frame: &mut Frame, app: &App) {
    let areas = Areas::compute(frame.area());
    commit_pane::render(frame, areas.commits, app);
    file_pane::render(frame, areas.files, app);
    diff_pane::render(frame, areas.diff, app);
    status::render(frame, areas.status, app);
    if let Some(dialog) = &app.dialog {
        dialog::render(frame, frame.area(), dialog);
    }
    if app.help_open {
        help::render(frame, frame.area());
    }
}

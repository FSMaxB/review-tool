use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use review_core::api::{FileFreshness, FileStatus};

use crate::app::{App, Pane};
use crate::layout::inner;
use crate::style;

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::new()
        .borders(Borders::ALL)
        .title(" Files ")
        .border_style(style::border(app.focus == Pane::Files));
    frame.render_widget(block, area);

    let Some(view) = &app.view else { return };
    let content = inner(area);
    let rows = view
        .files
        .iter()
        .enumerate()
        .skip(view.file_scroll)
        .take(usize::from(content.height));
    for (offset, (index, slot)) in rows.enumerate() {
        let entry = &slot.entry;
        let changed = match entry.freshness {
            FileFreshness::Changed => " *",
            FileFreshness::Unchanged => "",
        };
        let line = Line::from(vec![
            Span::raw(format!("{} ", status_letter(entry.status))),
            Span::raw(entry.path.to_string()),
            Span::raw(" "),
            Span::styled(
                style::progress_glyph(entry.progress).to_string(),
                style::progress_style(entry.progress),
            ),
            Span::styled(changed, Style::new().fg(style::WARNING)),
        ]);
        let row_style = if index == view.file_cursor {
            style::cursor()
        } else {
            Style::new()
        };
        let row_area = Rect::new(content.x, content.y + offset as u16, content.width, 1);
        frame.render_widget(Paragraph::new(line).style(row_style), row_area);
    }
}

pub fn status_letter(status: FileStatus) -> char {
    match status {
        FileStatus::Added => 'A',
        FileStatus::Modified => 'M',
        FileStatus::Deleted => 'D',
        FileStatus::NoNetChange => '=',
    }
}

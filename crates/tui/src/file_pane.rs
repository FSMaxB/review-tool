use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use review_core::api::{FileEntry, FileFreshness, FileStatus};

use crate::app::{App, Pane};
use crate::file_tree::{TreeItem, TreeRow};
use crate::layout::inner;
use crate::style;

/// Columns each tree level is indented by.
const INDENT_WIDTH: usize = 2;

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::new()
        .borders(Borders::ALL)
        .title(" Files ")
        .border_style(style::border(app.focus == Pane::Files));
    frame.render_widget(block, area);

    let Some(view) = &app.view else { return };
    let content = inner(area);
    let rows = view.tree_rows();
    let cursor = view.tree_cursor_row(&rows);
    let shown = rows
        .iter()
        .enumerate()
        .skip(view.file_scroll)
        .take(usize::from(content.height));
    for (offset, (index, row)) in shown.enumerate() {
        let TreeRow { item, depth, label } = row;
        let indent = Span::raw(" ".repeat(depth * INDENT_WIDTH));
        let line = match item {
            TreeItem::Directory(path) => {
                let glyph = if view.collapsed.contains(path) {
                    '▸'
                } else {
                    '▾'
                };
                Line::from(vec![
                    indent,
                    Span::styled(format!("{glyph} {label}/"), Style::new().fg(style::ACCENT)),
                ])
            }
            TreeItem::File(file) => {
                let spans = file_spans(&view.files[*file].entry, label);
                Line::from([indent].into_iter().chain(spans).collect::<Vec<_>>())
            }
        };
        let row_style = if Some(index) == cursor {
            style::cursor()
        } else {
            Style::new()
        };
        let row_area = Rect::new(content.x, content.y + offset as u16, content.width, 1);
        frame.render_widget(Paragraph::new(line).style(row_style), row_area);
    }
}

fn file_spans(entry: &FileEntry, name: &str) -> Vec<Span<'static>> {
    let changed = match entry.freshness {
        FileFreshness::Changed => " *",
        FileFreshness::Unchanged => "",
    };
    vec![
        Span::raw(format!("{} {name} ", status_letter(entry.status))),
        Span::styled(
            style::progress_glyph(entry.progress).to_string(),
            style::progress_style(entry.progress),
        ),
        Span::styled(changed, Style::new().fg(style::WARNING)),
    ]
}

pub fn status_letter(status: FileStatus) -> char {
    match status {
        FileStatus::Added => 'A',
        FileStatus::Modified => 'M',
        FileStatus::Deleted => 'D',
        FileStatus::NoNetChange => '=',
    }
}

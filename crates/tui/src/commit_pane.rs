use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use review_core::commits::Freshness;

use crate::app::{App, Pane};
use crate::layout::inner;
use crate::style;

/// How many characters of the change id are shown, like `jj log`.
const CHANGE_ID_LENGTH: usize = 8;

/// Marks every commit the diff shows, so a range stays visible even where the
/// background tint is hard to tell apart from the terminal background.
const SELECTED_MARKER: &str = "▌";

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::new()
        .borders(Borders::ALL)
        .title(" Commits ")
        .border_style(style::border(app.focus == Pane::Commits));
    frame.render_widget(block, area);

    let content = inner(area);
    let selected = selected_rows(app);
    let cursor = cursor_row(app);
    let rows = app
        .commits
        .summaries()
        .iter()
        .enumerate()
        .skip(app.commit_scroll)
        .take(usize::from(content.height));
    for (offset, (index, summary)) in rows.enumerate() {
        let progress = app.progress.get(summary.commit()).copied();
        let change = summary.version.change().as_str();
        let change = &change[..change.len().min(CHANGE_ID_LENGTH)];
        let (tag, tag_style) = match summary.freshness {
            Freshness::Unchanged => ("", Style::new()),
            Freshness::New => (" new", Style::new().fg(style::SUCCESS)),
            Freshness::Rewritten => (" rewritten", Style::new().fg(style::WARNING)),
        };
        let summary_text = if summary.summary.is_empty() {
            "(no description)"
        } else {
            &summary.summary
        };
        let is_selected = selected.as_ref().is_some_and(|rows| rows.contains(&index));
        let marker = if is_selected {
            Span::styled(SELECTED_MARKER, Style::new().fg(style::ACCENT))
        } else {
            Span::raw(" ")
        };
        let line = Line::from(vec![
            marker,
            Span::styled(
                progress_glyph_text(progress),
                style::progress_style(progress),
            ),
            Span::raw(" "),
            Span::styled(change.to_owned(), Style::new().fg(style::ACCENT)),
            Span::raw(format!(" {summary_text}")),
            Span::styled(tag, tag_style),
        ]);
        let mut row_style = Style::new();
        if is_selected {
            row_style = row_style.bg(style::SELECTED_RANGE_BACKGROUND);
        }
        if Some(index) == cursor {
            row_style = row_style.patch(style::cursor());
        }
        let row_area = Rect::new(content.x, content.y + offset as u16, content.width, 1);
        frame.render_widget(Paragraph::new(line).style(row_style), row_area);
    }
}

fn progress_glyph_text(progress: Option<review_core::commits::Progress>) -> String {
    style::progress_glyph(progress).to_string()
}

fn selected_rows(app: &App) -> Option<std::ops::RangeInclusive<usize>> {
    app.selection.as_ref().and_then(|selection| {
        let (top, bottom) = app.commits.bounds(selection)?;
        let position = |commit: &review_core::ids::CommitId| {
            app.commits
                .summaries()
                .iter()
                .position(|summary| summary.commit() == commit)
        };
        Some(position(&top)?..=position(&bottom)?)
    })
}

fn cursor_row(app: &App) -> Option<usize> {
    let selection = app.selection.as_ref()?;
    app.commits
        .summaries()
        .iter()
        .position(|summary| *summary.commit() == selection.cursor)
}

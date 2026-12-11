use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::app::OverlapDialog;
use crate::style;

/// Columns of the dialog, wide enough for a revset list.
const DIALOG_WIDTH: u16 = 70;

/// A centered box of the given size, clamped to the terminal.
pub fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [vertical] = Layout::vertical([Constraint::Length(height.min(area.height))])
        .flex(Flex::Center)
        .areas(area);
    let [centered] = Layout::horizontal([Constraint::Length(width.min(area.width))])
        .flex(Flex::Center)
        .areas(vertical);
    centered
}

pub fn render(frame: &mut Frame, area: Rect, dialog: &OverlapDialog) {
    let mut lines = vec![
        Line::raw("These reviews share changes with the revset you opened."),
        Line::raw(""),
    ];
    let mut option = 0;
    for review in &dialog.reviews {
        let scopes = review
            .scopes
            .iter()
            .map(|scope| scope.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        lines.push(Line::styled(format!("Review of {scopes}"), style::dim()));
        for label in ["  attach as-is", "  attach and add this revset"] {
            lines.push(option_line(label, option == dialog.selected));
            option += 1;
        }
    }
    lines.push(Line::raw(""));
    lines.push(option_line("start a new review", option == dialog.selected));
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "j/k move · Enter choose · ? help · q quit",
        style::dim(),
    ));

    let height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
    let popup = centered(area, DIALOG_WIDTH, height);
    frame.render_widget(Clear, popup);
    let block = Block::new()
        .borders(Borders::ALL)
        .title(" Overlapping reviews ")
        .border_style(Style::new().fg(style::ACCENT));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

fn option_line(label: &str, selected: bool) -> Line<'static> {
    if selected {
        Line::from(vec![
            Span::styled("▶ ", Style::new().fg(style::ACCENT)),
            Span::styled(label.trim_start().to_owned(), style::cursor()),
        ])
    } else {
        Line::raw(format!("  {}", label.trim_start()))
    }
}

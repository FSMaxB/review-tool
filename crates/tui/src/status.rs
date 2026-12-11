use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use review_core::api::StatusMessage;

use crate::app::App;
use crate::style;

/// How many characters of a commit id the range shows.
const SHORT_ID_LENGTH: usize = 8;

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let mut spans = vec![Span::styled(summary(app), style::dim())];
    match &app.status {
        Some(StatusMessage::Info(message)) => {
            spans.push(Span::styled(
                format!(" │ {message}"),
                Style::new().fg(style::WARNING),
            ));
        }
        Some(StatusMessage::Error(message)) => {
            spans.push(Span::styled(
                format!(" │ {message}"),
                Style::new().fg(style::ERROR),
            ));
        }
        None => {}
    }
    spans.push(Span::styled("   ? help", style::dim()));
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn summary(app: &App) -> String {
    if !app.commits_loaded {
        return format!(" loading {}", app.revset);
    }
    let scopes = app.review.as_ref().map_or_else(
        || app.revset.clone(),
        |review| {
            review
                .scopes
                .iter()
                .map(|scope| scope.as_str())
                .collect::<Vec<_>>()
                .join(" | ")
        },
    );
    let count = app.commits.summaries().len();
    let range = app.selection.as_ref().and_then(|selection| {
        let (top, bottom) = app.commits.bounds(selection)?;
        let short = |id: &review_core::ids::CommitId| {
            let id = app.commits.summary(id)?.version.change().as_str();
            Some(id[..id.len().min(SHORT_ID_LENGTH)].to_owned())
        };
        let (top, bottom) = (short(&top)?, short(&bottom)?);
        Some(if top == bottom {
            top
        } else {
            format!("{bottom}..{top}")
        })
    });
    match range {
        Some(range) => format!(" {scopes} · {count} commits · range {range}"),
        None => format!(" {scopes} · {count} commits"),
    }
}

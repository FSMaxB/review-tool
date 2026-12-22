use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::dialog::centered;
use crate::style;

const HELP_WIDTH: u16 = 62;

const KEYS: &[(&str, &str)] = &[
    ("Tab / Shift-Tab", "next / previous pane"),
    ("j k ↓ ↑", "move (commits: select that commit)"),
    ("J K", "extend the commit range down / up (linear only)"),
    ("Esc", "collapse the range / leave visual mode"),
    ("a", "select the whole review"),
    ("Enter", "focus the diff / open or close a directory"),
    ("h l ← →", "close / open a directory in the file list"),
    ("s", "toggle unified / side-by-side"),
    ("Ctrl-d Ctrl-u", "half page down / up"),
    ("g G", "top / bottom of the diff"),
    ("{ }", "previous / next file"),
    ("[ ]", "previous / next hunk"),
    ("n N", "next / previous hunk with unreviewed rows"),
    ("r", "mark or unmark the hunk (or the visual selection)"),
    ("R", "mark or unmark the file"),
    ("v V", "visual line selection; drag with the mouse too"),
    ("q", "quit"),
];

pub fn render(frame: &mut Frame, area: Rect) {
    let lines = KEYS
        .iter()
        .map(|(keys, meaning)| Line::raw(format!("{keys:<16}{meaning}")))
        .chain([
            Line::raw(""),
            Line::styled("any key closes this help", style::dim()),
        ])
        .collect::<Vec<_>>();
    let height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
    let popup = centered(area, HELP_WIDTH, height);
    frame.render_widget(Clear, popup);
    let block = Block::new()
        .borders(Borders::ALL)
        .title(" Keys ")
        .border_style(Style::new().fg(style::ACCENT));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

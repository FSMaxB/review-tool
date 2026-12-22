use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use review_core::api::{HighlightSpan, NonTextKind, Slant, Weight};
use review_core::ids::LineNumber;
use review_core::projection::RowMarkState;
use review_core::text_diff::Row;

use crate::app::{App, DiffLayout, Pane, ViewState};
use crate::diff_lines::{DisplayLine, FileSlot};
use crate::file_pane::status_letter;
use crate::layout::inner;
use crate::style;

/// Columns of a line number.
const NUMBER_WIDTH: usize = 4;

/// Columns a tab is shown as.
const TAB_WIDTH: usize = 4;

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let layout_name = match app.layout {
        DiffLayout::Unified => "unified",
        DiffLayout::SideBySide => "side-by-side",
    };
    let block = Block::new()
        .borders(Borders::ALL)
        .title(format!(" Diff ({layout_name}) "))
        .border_style(style::border(app.focus == Pane::Diff));
    frame.render_widget(block, area);

    let Some(state) = &app.view else { return };
    let content = inner(area);
    let visual = visual_range(state);
    let sticky = state.sticky_file();
    for (offset, index) in (state.scroll..state.lines.len())
        .take(usize::from(content.height))
        .enumerate()
    {
        let row_area = Rect::new(content.x, content.y + offset as u16, content.width, 1);
        if offset == 0
            && let Some(file) = sticky
        {
            render_file_header(frame, row_area, &state.files[file], Style::new());
            continue;
        }
        let line = state.lines[index];
        let mut extra = Style::new();
        if visual
            .as_ref()
            .is_some_and(|(range, file)| range.contains(&index) && line.file() == *file)
        {
            extra = extra.bg(style::VISUAL_BACKGROUND);
        }
        if index == state.cursor {
            extra = extra.patch(style::cursor());
        }
        render_line(frame, row_area, state, line, extra, app.layout);
    }
}

fn visual_range(state: &ViewState) -> Option<(std::ops::RangeInclusive<usize>, usize)> {
    let anchor = state.visual?;
    let file = state.lines.get(anchor)?.file();
    Some((anchor.min(state.cursor)..=anchor.max(state.cursor), file))
}

fn render_line(
    frame: &mut Frame,
    area: Rect,
    state: &ViewState,
    line: DisplayLine,
    extra: Style,
    layout: DiffLayout,
) {
    let slot = &state.files[line.file()];
    match line {
        DisplayLine::FileHeader { .. } => render_file_header(frame, area, slot, extra),
        DisplayLine::Loading { .. } => {
            frame.render_widget(
                Paragraph::new("  loading…").style(style::dim().patch(extra)),
                area,
            );
        }
        DisplayLine::Placeholder { kind, .. } => {
            let text = format!("  {}", placeholder_text(kind));
            frame.render_widget(Paragraph::new(text).style(style::dim().patch(extra)), area);
        }
        DisplayLine::NoChanges { .. } => {
            frame.render_widget(
                Paragraph::new("  no net change").style(style::dim().patch(extra)),
                area,
            );
        }
        DisplayLine::HunkHeader { hunk, .. } => {
            let text = hunk_header(slot, hunk);
            frame.render_widget(
                Paragraph::new(text).style(Style::new().fg(style::DIM).patch(extra)),
                area,
            );
        }
        DisplayLine::Unified { hunk, row, .. } => {
            let (line, row_style) = unified_row(slot, hunk, row);
            frame.render_widget(Paragraph::new(line).style(row_style.patch(extra)), area);
        }
        DisplayLine::Split {
            hunk, left, right, ..
        } => {
            debug_assert_eq!(layout, DiffLayout::SideBySide);
            render_split(frame, area, slot, hunk, left, right, extra);
        }
        DisplayLine::Gap { .. } => {
            frame.render_widget(Paragraph::new("").style(extra), area);
        }
    }
}

fn render_file_header(frame: &mut Frame, area: Rect, slot: &FileSlot, extra: Style) {
    let text = file_header(slot, usize::from(area.width));
    let header_style = Style::new().fg(style::ACCENT).add_modifier(Modifier::BOLD);
    frame.render_widget(Paragraph::new(text).style(header_style.patch(extra)), area);
}

fn file_header(slot: &FileSlot, width: usize) -> String {
    let entry = &slot.entry;
    let progress = entry.progress.map_or_else(String::new, |progress| {
        format!(
            "  {} {}/{}",
            style::progress_glyph(Some(progress)),
            progress.reviewed,
            progress.total
        )
    });
    let text = format!(
        "── {}  {}{progress} ",
        entry.path,
        status_letter(entry.status)
    );
    let fill = width.saturating_sub(text.chars().count());
    format!("{text}{}", "─".repeat(fill))
}

fn placeholder_text(kind: NonTextKind) -> &'static str {
    match kind {
        NonTextKind::Binary => "binary file changed",
        NonTextKind::Symlink => "symlink changed",
        NonTextKind::Submodule => "submodule changed",
        NonTextKind::Conflict => "conflicted file",
        NonTextKind::TooLarge => "file too large to show",
        NonTextKind::ModeOnly => "file mode changed",
        NonTextKind::Empty => "empty file added or removed",
    }
}

fn hunk_header(slot: &FileSlot, hunk: usize) -> String {
    let rows = &slot.hunks()[hunk].rows;
    let old = rows.iter().filter_map(|row| match row.row {
        Row::Context { old, .. } | Row::Removed { old } => Some(old),
        Row::Added { .. } => None,
    });
    let new = rows.iter().filter_map(|row| match row.row {
        Row::Context { new, .. } | Row::Added { new } => Some(new),
        Row::Removed { .. } => None,
    });
    let (old_start, old_count) = start_and_count(old);
    let (new_start, new_count) = start_and_count(new);
    format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@")
}

fn start_and_count(lines: impl Iterator<Item = LineNumber>) -> (usize, usize) {
    let lines = lines.collect::<Vec<_>>();
    let start = lines.first().map_or(0, |line| line.index() + 1);
    (start, lines.len())
}

fn unified_row(slot: &FileSlot, hunk: usize, row: usize) -> (Line<'static>, Style) {
    let view = slot.row(hunk, row);
    let (old, new) = row_numbers(view.row);
    let mut spans = vec![
        gutter(view.mark),
        Span::raw(format!(
            " {} {} {} ",
            number(old),
            number(new),
            sign(view.row)
        )),
    ];
    spans.extend(text_spans(slot, hunk, row));
    (Line::from(spans), row_style(view.row))
}

fn render_split(
    frame: &mut Frame,
    area: Rect,
    slot: &FileSlot,
    hunk: usize,
    left: Option<usize>,
    right: Option<usize>,
    extra: Style,
) {
    let left_width = area.width.saturating_sub(1) / 2;
    let left_area = Rect::new(area.x, area.y, left_width, 1);
    let separator_area = Rect::new(area.x + left_width, area.y, 1, 1);
    let right_area = Rect::new(
        area.x + left_width + 1,
        area.y,
        area.width.saturating_sub(left_width + 1),
        1,
    );
    for (half, area) in [(left, left_area), (right, right_area)] {
        let (line, half_style) = match half {
            Some(row) => split_half(slot, hunk, row, area == left_area),
            None => (Line::raw(""), Style::new()),
        };
        frame.render_widget(Paragraph::new(line).style(half_style.patch(extra)), area);
    }
    frame.render_widget(
        Paragraph::new("│").style(style::dim().patch(extra)),
        separator_area,
    );
}

fn split_half(slot: &FileSlot, hunk: usize, row: usize, is_left: bool) -> (Line<'static>, Style) {
    let view = slot.row(hunk, row);
    let (old, new) = row_numbers(view.row);
    let shown = if is_left { old } else { new };
    let mut spans = vec![
        gutter(view.mark),
        Span::raw(format!(" {} {} ", number(shown), sign(view.row))),
    ];
    spans.extend(text_spans(slot, hunk, row));
    (Line::from(spans), row_style(view.row))
}

fn row_numbers(row: Row) -> (Option<LineNumber>, Option<LineNumber>) {
    match row {
        Row::Context { old, new } => (Some(old), Some(new)),
        Row::Removed { old } => (Some(old), None),
        Row::Added { new } => (None, Some(new)),
    }
}

fn number(line: Option<LineNumber>) -> String {
    line.map_or_else(
        || " ".repeat(NUMBER_WIDTH),
        |line| format!("{:>NUMBER_WIDTH$}", line.index() + 1),
    )
}

fn sign(row: Row) -> char {
    match row {
        Row::Context { .. } => ' ',
        Row::Removed { .. } => '-',
        Row::Added { .. } => '+',
    }
}

fn row_style(row: Row) -> Style {
    match row {
        Row::Context { .. } => Style::new(),
        Row::Removed { .. } => Style::new().bg(style::REMOVED_BACKGROUND),
        Row::Added { .. } => Style::new().bg(style::ADDED_BACKGROUND),
    }
}

fn gutter(mark: RowMarkState) -> Span<'static> {
    match mark {
        RowMarkState::Reviewed => Span::styled("✓", Style::new().fg(style::SUCCESS)),
        RowMarkState::Partial => Span::styled("◐", Style::new().fg(style::WARNING)),
        RowMarkState::NoParts | RowMarkState::Unreviewed => Span::raw(" "),
    }
}

fn text_spans(slot: &FileSlot, hunk: usize, row: usize) -> Vec<Span<'static>> {
    let text = &slot.row(hunk, row).text;
    let ordinal = slot.highlight_ordinal(hunk, row);
    let highlights = slot
        .highlights
        .as_ref()
        .and_then(|highlights| highlights.rows.get(ordinal));
    let Some(highlights) = highlights else {
        return vec![Span::raw(expand_tabs(text))];
    };
    let mut spans = Vec::new();
    let mut consumed = 0;
    for HighlightSpan { bytes, style } in highlights {
        let (start, end) = (bytes.start.min(text.len()), bytes.end.min(text.len()));
        if start < consumed || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            continue;
        }
        if start > consumed {
            spans.push(Span::raw(expand_tabs(&text[consumed..start])));
        }
        let mut span_style = Style::new().fg(Color::Rgb(
            style.foreground.0,
            style.foreground.1,
            style.foreground.2,
        ));
        if style.emphasis.weight == Weight::Bold {
            span_style = span_style.add_modifier(Modifier::BOLD);
        }
        if style.emphasis.slant == Slant::Italic {
            span_style = span_style.add_modifier(Modifier::ITALIC);
        }
        spans.push(Span::styled(expand_tabs(&text[start..end]), span_style));
        consumed = end;
    }
    if consumed < text.len() {
        spans.push(Span::raw(expand_tabs(&text[consumed..])));
    }
    spans
}

fn expand_tabs(text: &str) -> String {
    text.replace('\t', &" ".repeat(TAB_WIDTH))
}

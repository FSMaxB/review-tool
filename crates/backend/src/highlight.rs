//! Syntax highlighting with syntect and bat's syntax set.

use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

use review_core::api::{Emphasis, FileHighlights, HighlightSpan, Rgb, Slant, TextStyle, Weight};
use review_core::ids::RepositoryPath;
use review_core::text_diff::Row;
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Style, Theme};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;
use two_face::theme::EmbeddedThemeName;

/// Files above this size are shown without highlighting, which bounds the
/// background work of one file.
const MAX_HIGHLIGHT_BYTES: usize = 512 * 1024;

const THEME: EmbeddedThemeName = EmbeddedThemeName::GruvboxDark;

struct Highlighter {
    syntaxes: SyntaxSet,
    theme: Theme,
}

/// Loading the syntax set takes measurable time, so it happens on first use,
/// which is after the first diff has been shown.
fn highlighter() -> &'static Highlighter {
    static HIGHLIGHTER: OnceLock<Highlighter> = OnceLock::new();
    HIGHLIGHTER.get_or_init(|| Highlighter {
        syntaxes: two_face::syntax::extra_newlines(),
        theme: two_face::theme::extra().get(THEME).clone(),
    })
}

/// Highlights the shown `rows` of one file. Added and unchanged rows take the
/// spans of the new text, removed rows those of the old text. `None` when the
/// file is too large.
pub fn highlight(
    path: &RepositoryPath,
    old: &str,
    new: &str,
    rows: &[Row],
) -> Option<FileHighlights> {
    if old.len().max(new.len()) > MAX_HIGHLIGHT_BYTES {
        return None;
    }
    let highlighter = highlighter();
    let syntax = highlighter.syntax_for(path);
    let needs_old = rows.iter().any(|row| matches!(row, Row::Removed { .. }));
    let old_spans = if needs_old {
        highlighter.line_spans(syntax, old)
    } else {
        Vec::new()
    };
    let new_spans = highlighter.line_spans(syntax, new);
    let rows = rows
        .iter()
        .map(|row| match *row {
            Row::Removed { old } => old_spans[old.index()].clone(),
            Row::Context { new, .. } | Row::Added { new } => new_spans[new.index()].clone(),
        })
        .collect();
    Some(FileHighlights { rows })
}

impl Highlighter {
    fn syntax_for(&self, path: &RepositoryPath) -> &SyntaxReference {
        let path = Path::new(path.as_str());
        let by_extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .and_then(|extension| self.syntaxes.find_syntax_by_extension(extension));
        let by_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| self.syntaxes.find_syntax_by_extension(name));
        by_extension
            .or(by_name)
            .unwrap_or_else(|| self.syntaxes.find_syntax_plain_text())
    }

    /// The spans of every line, with byte ranges relative to the line start and
    /// without the line ending.
    fn line_spans(&self, syntax: &SyntaxReference, text: &str) -> Vec<Vec<HighlightSpan>> {
        let mut lines = HighlightLines::new(syntax, &self.theme);
        LinesWithEndings::from(text)
            .map(|line| {
                let visible_length = line.trim_end_matches(['\n', '\r']).len();
                let Ok(styled) = lines.highlight_line(line, &self.syntaxes) else {
                    return Vec::new();
                };
                styled
                    .into_iter()
                    .scan(0, |start, (style, piece)| {
                        let range = *start..*start + piece.len();
                        *start = range.end;
                        Some((style, range))
                    })
                    .filter_map(|(style, range)| {
                        let bytes = range.start..range.end.min(visible_length);
                        (!bytes.is_empty()).then(|| span(style, bytes))
                    })
                    .collect()
            })
            .collect()
    }
}

fn span(style: Style, bytes: Range<usize>) -> HighlightSpan {
    HighlightSpan {
        bytes,
        style: TextStyle {
            foreground: Rgb(style.foreground.r, style.foreground.g, style.foreground.b),
            emphasis: Emphasis {
                weight: if style.font_style.contains(FontStyle::BOLD) {
                    Weight::Bold
                } else {
                    Weight::Normal
                },
                slant: if style.font_style.contains(FontStyle::ITALIC) {
                    Slant::Italic
                } else {
                    Slant::Normal
                },
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use review_core::ids::LineNumber;

    use super::*;

    fn context(line: usize) -> Row {
        Row::Context {
            old: LineNumber::from_index(line),
            new: LineNumber::from_index(line),
        }
    }

    #[test]
    fn rust_code_gets_several_spans_covering_the_visible_line() {
        // arrange
        let path = RepositoryPath::new("src/main.rs".to_owned());
        let text = "fn main() {}\n";
        let rows = [context(0)];
        let visible_bytes = 12;

        // act
        let highlights = highlight(&path, text, text, &rows).expect("small file");

        // assert
        let [spans] = highlights.rows.as_slice() else {
            panic!("expected one row");
        };
        assert!(spans.len() > 1, "expected several spans, got {spans:?}");
        assert_eq!(spans.first().map(|span| span.bytes.start), Some(0));
        assert_eq!(spans.last().map(|span| span.bytes.end), Some(visible_bytes));
    }

    #[test]
    fn removed_rows_take_their_spans_from_the_old_text() {
        // arrange
        let path = RepositoryPath::new("a.rs".to_owned());
        let rows = [Row::Removed {
            old: LineNumber::from_index(0),
        }];

        // act
        let highlights = highlight(&path, "let removed = 1;\n", "", &rows).expect("small file");

        // assert
        let end = highlights.rows[0].last().map(|span| span.bytes.end);
        assert_eq!(end, Some("let removed = 1;".len()));
    }

    #[test]
    fn oversized_files_are_not_highlighted() {
        // arrange
        let path = RepositoryPath::new("a.rs".to_owned());
        let huge = "x".repeat(MAX_HIGHLIGHT_BYTES + 1);

        // act
        let highlights = highlight(&path, &huge, &huge, &[]);

        // assert
        assert_eq!(highlights, None);
    }
}

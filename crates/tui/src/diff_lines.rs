//! The flat list of lines the diff pane shows, built from the files of a view.

use review_core::api::{FileBody, FileEntry, FileHighlights, NonTextKind, RowView};
use review_core::ids::RepositoryPath;
use review_core::projection::{MarkArea, RowMarkState};
use review_core::text_diff::{Row, RowIndex};

use crate::app::DiffLayout;

/// One file of the current view; the body arrives after the entry.
#[derive(Clone, Debug)]
pub struct FileSlot {
    pub entry: FileEntry,
    pub body: Option<FileBody>,
    pub highlights: Option<FileHighlights>,
}

impl FileSlot {
    pub fn new(entry: FileEntry) -> Self {
        Self {
            entry,
            body: None,
            highlights: None,
        }
    }

    pub fn hunks(&self) -> &[review_core::api::HunkView] {
        match &self.body {
            Some(FileBody::Text { hunks }) => hunks,
            Some(FileBody::NonText(_)) | None => &[],
        }
    }

    /// Position of a row among all rows shown for the file, which is how highlights are ordered.
    pub fn highlight_ordinal(&self, hunk: usize, row: usize) -> usize {
        let before = self.hunks()[..hunk]
            .iter()
            .map(|hunk| hunk.rows.len())
            .sum::<usize>();
        before + row
    }

    pub fn row(&self, hunk: usize, row: usize) -> &RowView {
        &self.hunks()[hunk].rows[row]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayLine {
    FileHeader {
        file: usize,
    },
    Loading {
        file: usize,
    },
    Placeholder {
        file: usize,
        kind: NonTextKind,
    },
    NoChanges {
        file: usize,
    },
    HunkHeader {
        file: usize,
        hunk: usize,
    },
    Unified {
        file: usize,
        hunk: usize,
        row: usize,
    },
    /// Side-by-side: a removed and an added row shown next to each other.
    Split {
        file: usize,
        hunk: usize,
        left: Option<usize>,
        right: Option<usize>,
    },
    /// An empty line after a file, so the next file header stands out.
    Gap {
        file: usize,
    },
}

impl DisplayLine {
    pub fn file(&self) -> usize {
        match *self {
            Self::FileHeader { file }
            | Self::Loading { file }
            | Self::Placeholder { file, .. }
            | Self::NoChanges { file }
            | Self::HunkHeader { file, .. }
            | Self::Unified { file, .. }
            | Self::Split { file, .. }
            | Self::Gap { file } => file,
        }
    }

    fn hunk(&self) -> Option<usize> {
        match *self {
            Self::HunkHeader { hunk, .. }
            | Self::Unified { hunk, .. }
            | Self::Split { hunk, .. } => Some(hunk),
            Self::FileHeader { .. }
            | Self::Loading { .. }
            | Self::Placeholder { .. }
            | Self::NoChanges { .. }
            | Self::Gap { .. } => None,
        }
    }

    /// The rows of the hunk this line belongs to, as `(file, hunk)`.
    pub fn hunk_of(&self) -> Option<(usize, usize)> {
        Some((self.file(), self.hunk()?))
    }

    /// The rows shown by this line, as `(hunk, row)` pairs.
    pub fn rows(&self) -> Vec<(usize, usize)> {
        match *self {
            Self::Unified { hunk, row, .. } => vec![(hunk, row)],
            Self::Split {
                hunk, left, right, ..
            } => [left, right]
                .into_iter()
                .flatten()
                .map(|row| (hunk, row))
                .collect(),
            Self::FileHeader { .. }
            | Self::Loading { .. }
            | Self::Placeholder { .. }
            | Self::NoChanges { .. }
            | Self::HunkHeader { .. }
            | Self::Gap { .. } => Vec::new(),
        }
    }
}

pub fn build_lines(files: &[FileSlot], layout: DiffLayout) -> Vec<DisplayLine> {
    let last_file = files.len().saturating_sub(1);
    files
        .iter()
        .enumerate()
        .flat_map(|(file, slot)| {
            let header = DisplayLine::FileHeader { file };
            let body = match &slot.body {
                None => vec![DisplayLine::Loading { file }],
                Some(FileBody::NonText(kind)) => {
                    vec![DisplayLine::Placeholder { file, kind: *kind }]
                }
                Some(FileBody::Text { hunks }) if hunks.is_empty() => {
                    vec![DisplayLine::NoChanges { file }]
                }
                Some(FileBody::Text { hunks }) => hunks
                    .iter()
                    .enumerate()
                    .flat_map(|(hunk, view)| {
                        let header = DisplayLine::HunkHeader { file, hunk };
                        let rows = match layout {
                            DiffLayout::Unified => unified_lines(file, hunk, view.rows.len()),
                            DiffLayout::SideBySide => split_lines(file, hunk, &view.rows),
                        };
                        std::iter::once(header).chain(rows)
                    })
                    .collect(),
            };
            let gap = (file != last_file).then_some(DisplayLine::Gap { file });
            std::iter::once(header).chain(body).chain(gap)
        })
        .collect()
}

fn unified_lines(file: usize, hunk: usize, count: usize) -> Vec<DisplayLine> {
    (0..count)
        .map(|row| DisplayLine::Unified { file, hunk, row })
        .collect()
}

/// A run of removed rows pairs line by line with the added rows that follow it.
fn split_lines(file: usize, hunk: usize, rows: &[RowView]) -> Vec<DisplayLine> {
    let mut lines = Vec::new();
    let mut index = 0;
    while index < rows.len() {
        if let Row::Context { .. } = rows[index].row {
            lines.push(DisplayLine::Split {
                file,
                hunk,
                left: Some(index),
                right: Some(index),
            });
            index += 1;
            continue;
        }
        let removed = (index..rows.len())
            .take_while(|&row| matches!(rows[row].row, Row::Removed { .. }))
            .collect::<Vec<_>>();
        let after_removed = index + removed.len();
        let added = (after_removed..rows.len())
            .take_while(|&row| matches!(rows[row].row, Row::Added { .. }))
            .collect::<Vec<_>>();
        let pairs = removed.len().max(added.len());
        lines.extend((0..pairs).map(|pair| DisplayLine::Split {
            file,
            hunk,
            left: removed.get(pair).copied(),
            right: added.get(pair).copied(),
        }));
        index = after_removed + added.len();
    }
    lines
}

/// The row range and file of a hunk, as the area `r` marks.
pub fn hunk_area(
    files: &[FileSlot],
    file: usize,
    hunk: usize,
) -> Option<(RepositoryPath, MarkArea)> {
    let slot = files.get(file)?;
    let rows = &slot.hunks().get(hunk)?.rows;
    Some((
        slot.entry.path.clone(),
        MarkArea::Rows {
            first: rows.first()?.index,
            last: rows.last()?.index,
        },
    ))
}

/// The area of the rows `first..=last` of one file, ignoring rows without line identity.
pub fn rows_area(
    files: &[FileSlot],
    file: usize,
    rows: impl IntoIterator<Item = (usize, usize)>,
) -> Option<(RepositoryPath, MarkArea)> {
    let slot = files.get(file)?;
    let indexes = rows
        .into_iter()
        .map(|(hunk, row)| slot.row(hunk, row).index)
        .collect::<Vec<RowIndex>>();
    Some((
        slot.entry.path.clone(),
        MarkArea::Rows {
            first: *indexes.iter().min()?,
            last: *indexes.iter().max()?,
        },
    ))
}

/// Whether the hunk still has rows that a reviewer has not fully marked.
pub fn hunk_needs_review(files: &[FileSlot], file: usize, hunk: usize) -> bool {
    files[file].hunks()[hunk]
        .rows
        .iter()
        .any(|row| matches!(row.mark, RowMarkState::Unreviewed | RowMarkState::Partial))
}

#[cfg(test)]
mod tests {
    use review_core::api::{FileFreshness, FileStatus, HunkView};
    use review_core::ids::LineNumber;

    use super::*;

    fn line(number: usize) -> LineNumber {
        LineNumber::from_index(number - 1)
    }

    fn row(index: usize, row: Row) -> RowView {
        RowView {
            index: RowIndex(index),
            row,
            text: String::new(),
            mark: RowMarkState::Unreviewed,
        }
    }

    fn slot(rows: Vec<RowView>) -> FileSlot {
        FileSlot {
            entry: FileEntry {
                path: RepositoryPath::new("a.rs".to_owned()),
                status: FileStatus::Modified,
                freshness: FileFreshness::Unchanged,
                progress: None,
            },
            body: Some(FileBody::Text {
                hunks: vec![HunkView { rows }],
            }),
            highlights: None,
        }
    }

    fn replacement_rows() -> Vec<RowView> {
        vec![
            row(
                0,
                Row::Context {
                    old: line(1),
                    new: line(1),
                },
            ),
            row(1, Row::Removed { old: line(2) }),
            row(2, Row::Removed { old: line(3) }),
            row(3, Row::Added { new: line(2) }),
            row(
                4,
                Row::Context {
                    old: line(4),
                    new: line(3),
                },
            ),
        ]
    }

    #[test]
    fn unified_layout_has_one_line_per_row_below_its_headers() {
        // arrange
        let files = [slot(replacement_rows())];

        // act
        let lines = build_lines(&files, DiffLayout::Unified);

        // assert
        assert_eq!(lines.len(), 2 + 5);
        assert_eq!(lines[0], DisplayLine::FileHeader { file: 0 });
        assert_eq!(lines[1], DisplayLine::HunkHeader { file: 0, hunk: 0 });
    }

    #[test]
    fn side_by_side_pairs_removed_rows_with_the_added_rows_that_follow() {
        // arrange
        let files = [slot(replacement_rows())];
        let expected = vec![
            DisplayLine::Split {
                file: 0,
                hunk: 0,
                left: Some(0),
                right: Some(0),
            },
            DisplayLine::Split {
                file: 0,
                hunk: 0,
                left: Some(1),
                right: Some(3),
            },
            DisplayLine::Split {
                file: 0,
                hunk: 0,
                left: Some(2),
                right: None,
            },
            DisplayLine::Split {
                file: 0,
                hunk: 0,
                left: Some(4),
                right: Some(4),
            },
        ];

        // act
        let lines = build_lines(&files, DiffLayout::SideBySide);

        // assert
        assert_eq!(&lines[2..], expected);
    }

    #[test]
    fn a_pure_addition_shows_only_the_right_side() {
        // arrange
        let files = [slot(vec![row(0, Row::Added { new: line(1) })])];
        let expected = DisplayLine::Split {
            file: 0,
            hunk: 0,
            left: None,
            right: Some(0),
        };

        // act
        let lines = build_lines(&files, DiffLayout::SideBySide);

        // assert
        assert_eq!(lines[2], expected);
    }

    #[test]
    fn files_without_body_or_text_get_placeholders_and_a_gap_after_all_but_the_last() {
        // arrange
        let pending = FileSlot {
            body: None,
            ..slot(Vec::new())
        };
        let binary = FileSlot {
            body: Some(FileBody::NonText(NonTextKind::Binary)),
            ..slot(Vec::new())
        };
        let unchanged = FileSlot {
            body: Some(FileBody::Text { hunks: Vec::new() }),
            ..slot(Vec::new())
        };
        let expected = vec![
            DisplayLine::FileHeader { file: 0 },
            DisplayLine::Loading { file: 0 },
            DisplayLine::Gap { file: 0 },
            DisplayLine::FileHeader { file: 1 },
            DisplayLine::Placeholder {
                file: 1,
                kind: NonTextKind::Binary,
            },
            DisplayLine::Gap { file: 1 },
            DisplayLine::FileHeader { file: 2 },
            DisplayLine::NoChanges { file: 2 },
        ];

        // act
        let lines = build_lines(&[pending, binary, unchanged], DiffLayout::Unified);

        // assert
        assert_eq!(lines, expected);
    }

    #[test]
    fn a_split_line_covers_both_of_its_rows() {
        // arrange
        let files = [slot(replacement_rows())];
        let lines = build_lines(&files, DiffLayout::SideBySide);

        // act
        let area = rows_area(&files, 0, lines[3].rows());

        // assert
        assert_eq!(
            area.map(|(_, area)| area),
            Some(MarkArea::Rows {
                first: RowIndex(1),
                last: RowIndex(3)
            })
        );
    }

    #[test]
    fn hunk_area_spans_all_rows_of_the_hunk() {
        // arrange
        let files = [slot(replacement_rows())];

        // act
        let area = hunk_area(&files, 0, 0);

        // assert
        assert_eq!(
            area.map(|(_, area)| area),
            Some(MarkArea::Rows {
                first: RowIndex(0),
                last: RowIndex(4)
            })
        );
    }
}

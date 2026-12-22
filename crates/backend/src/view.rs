//! A computed file of the current view: the projection of every commit's
//! changes onto the view's diff, plus the text needed to show it.

use std::ops::Range;
use std::sync::Arc;

use review_core::api::{
    FileBody, FileEntry, FileFreshness, FileStatus, FileView, HUNK_CONTEXT_LINES, HunkView, RowView,
};
use review_core::commits::Progress;
use review_core::ids::RepositoryPath;
use review_core::projection::{CommitFile, FileProjection, RowMarkState};
use review_core::review::ReviewState;
use review_core::text_diff::{Row, RowIndex};

use crate::repo::texts::{ContentChange, FileContent, ViewFileTexts};

#[derive(Clone, Debug)]
pub struct ViewFile {
    pub path: RepositoryPath,
    pub status: FileStatus,
    pub freshness: FileFreshness,
    pub projection: FileProjection,
    body: ViewBody,
}

#[derive(Clone, Debug)]
enum ViewBody {
    Text { old: LineIndex, new: LineIndex },
    NonText(review_core::api::NonTextKind),
}

/// The lines of one text, addressable by line index.
#[derive(Clone, Debug)]
pub struct LineIndex {
    text: Arc<str>,
    lines: Vec<Range<usize>>,
}

impl LineIndex {
    fn new(text: String) -> Self {
        let lines = text
            .split_inclusive('\n')
            .scan(0, |start, line| {
                let range = *start..*start + line.len();
                *start = range.end;
                Some(range)
            })
            .collect();
        Self {
            text: Arc::from(text),
            lines,
        }
    }

    pub fn text(&self) -> &Arc<str> {
        &self.text
    }

    /// The line without its line ending.
    pub fn line(&self, index: usize) -> &str {
        let line = &self.text[self.lines[index].clone()];
        line.strip_suffix('\n')
            .map_or(line, |line| line.strip_suffix('\r').unwrap_or(line))
    }
}

/// What the highlighter needs for one file.
#[derive(Clone, Debug)]
pub struct HighlightInput {
    pub path: RepositoryPath,
    pub old: Arc<str>,
    pub new: Arc<str>,
    /// The shown rows, in the order of the file's hunks.
    pub rows: Vec<Row>,
}

impl ViewFile {
    /// Computes the projection. Heavy: runs on a blocking thread.
    pub fn compute(texts: ViewFileTexts, freshness: FileFreshness) -> Self {
        let status = texts.status();
        let ViewFileTexts {
            path,
            base,
            head,
            commits,
        } = texts;
        let commit_files = commits
            .iter()
            .map(|sides| CommitFile {
                version: sides.version.clone(),
                change: sides.change().as_projection(),
            })
            .collect::<Vec<_>>();
        let view_change = base.change_to(&head);
        let (projection, body) = match view_change {
            ContentChange::Text { old, new } => {
                let projection =
                    FileProjection::compute(path.clone(), Some(old), Some(new), &commit_files);
                (projection, None)
            }
            ContentChange::NonText(kind) => {
                let projection = FileProjection::compute(path.clone(), None, None, &commit_files);
                (projection, Some(ViewBody::NonText(kind)))
            }
        };
        let body = body.unwrap_or_else(|| ViewBody::Text {
            old: LineIndex::new(into_text(base)),
            new: LineIndex::new(into_text(head)),
        });
        Self {
            path,
            status,
            freshness,
            projection,
            body,
        }
    }

    pub fn entry(&self, review: &ReviewState) -> FileEntry {
        FileEntry {
            path: self.path.clone(),
            status: self.status,
            freshness: self.freshness,
            progress: Some(self.projection.progress(review)),
        }
    }

    pub fn to_view(&self, review: &ReviewState) -> FileView {
        let body = match &self.body {
            ViewBody::NonText(kind) => FileBody::NonText(*kind),
            ViewBody::Text { old, new } => FileBody::Text {
                hunks: self
                    .hunk_rows()
                    .into_iter()
                    .map(|rows| HunkView {
                        rows: rows
                            .into_iter()
                            .map(|(index, row)| RowView {
                                index,
                                row,
                                text: row_text(row, old, new).to_owned(),
                                mark: self.projection.row_state(index, review),
                            })
                            .collect(),
                    })
                    .collect(),
            },
        };
        FileView {
            entry: self.entry(review),
            body,
        }
    }

    pub fn row_states(&self, review: &ReviewState) -> Vec<(RowIndex, RowMarkState)> {
        self.projection.row_states(review)
    }

    pub fn progress(&self, review: &ReviewState) -> Progress {
        self.projection.progress(review)
    }

    pub fn highlight_input(&self) -> Option<HighlightInput> {
        let ViewBody::Text { old, new } = &self.body else {
            return None;
        };
        Some(HighlightInput {
            path: self.path.clone(),
            old: old.text().clone(),
            new: new.text().clone(),
            rows: self
                .hunk_rows()
                .into_iter()
                .flatten()
                .map(|(_, row)| row)
                .collect(),
        })
    }

    fn hunk_rows(&self) -> Vec<Vec<(RowIndex, Row)>> {
        let diff = self.projection.view_diff();
        diff.hunks(HUNK_CONTEXT_LINES)
            .into_iter()
            .map(|hunk| {
                let (RowIndex(first), RowIndex(last)) = (*hunk.start(), *hunk.end());
                diff.rows()[first..=last]
                    .iter()
                    .enumerate()
                    .map(|(offset, row)| (RowIndex(first + offset), *row))
                    .collect()
            })
            .collect()
    }
}

fn row_text<'a>(row: Row, old: &'a LineIndex, new: &'a LineIndex) -> &'a str {
    match row {
        Row::Context { new: line, .. } | Row::Added { new: line } => new.line(line.index()),
        Row::Removed { old: line } => old.line(line.index()),
    }
}

fn into_text(content: FileContent) -> String {
    match content {
        FileContent::Text { text, .. } => text,
        FileContent::Absent | FileContent::NonText(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use review_core::event::{
        Author, ChangedLine, ChangedPart, Event, EventKind, Mark, Side, Target, VersionId,
    };
    use review_core::ids::{ChangeId, CommitId, EventId, LineNumber, ReviewId};

    use super::*;
    use crate::repo::texts::CommitSides;

    fn path() -> RepositoryPath {
        RepositoryPath::new("src/a.rs".to_owned())
    }

    fn version() -> VersionId {
        VersionId::JjCommit {
            change: ChangeId::new("kxqpzmro".to_owned()),
            commit: CommitId::new("aaaa".to_owned()),
        }
    }

    fn text(text: &str) -> FileContent {
        FileContent::Text {
            text: text.to_owned(),
            executable: false,
        }
    }

    fn texts(old: &str, new: &str) -> ViewFileTexts {
        ViewFileTexts {
            path: path(),
            base: text(old),
            head: text(new),
            commits: vec![CommitSides {
                version: version(),
                old: text(old),
                new: text(new),
            }],
        }
    }

    fn empty_review() -> ReviewState {
        ReviewState::opened(
            ReviewId::new(),
            Target::Repository {
                workspace_root: "/work".into(),
            },
            jiff::Timestamp::UNIX_EPOCH,
        )
    }

    #[test]
    fn a_text_file_becomes_hunks_with_row_text_and_marks() {
        // arrange
        let file = ViewFile::compute(texts("a\nb\r\nc\n", "a\nB\nc\n"), FileFreshness::Unchanged);
        let expected = vec![
            ("a", RowMarkState::NoParts),
            ("b", RowMarkState::Unreviewed),
            ("B", RowMarkState::Unreviewed),
            ("c", RowMarkState::NoParts),
        ];

        // act
        let view = file.to_view(&empty_review());

        // assert
        let FileBody::Text { hunks } = view.body else {
            panic!("expected a text body");
        };
        assert_eq!(hunks.len(), 1);
        let rows = hunks[0]
            .rows
            .iter()
            .map(|row| (row.text.as_str(), row.mark))
            .collect::<Vec<_>>();
        assert_eq!(rows, expected);
    }

    #[test]
    fn marks_of_the_review_show_on_the_rows_and_in_the_progress() {
        // arrange
        let file = ViewFile::compute(texts("a\n", "b\n"), FileFreshness::Unchanged);
        let marked = ChangedPart::Line(ChangedLine {
            path: path(),
            side: Side::New,
            line: LineNumber::from_index(0),
        });
        let review = empty_review().apply(&Event {
            id: EventId::new(),
            at: jiff::Timestamp::UNIX_EPOCH,
            author: Author::Reviewer,
            kind: EventKind::LinesMarked {
                version: version(),
                parts: vec![marked],
                mark: Mark::Reviewed,
            },
        });
        let expected_progress = Progress {
            reviewed: 1,
            total: 2,
        };
        let expected_rows = vec![
            (RowIndex(0), RowMarkState::Unreviewed),
            (RowIndex(1), RowMarkState::Reviewed),
        ];

        // act
        let progress = file.progress(&review);
        let rows = file.row_states(&review);

        // assert
        assert_eq!(progress, expected_progress);
        assert_eq!(rows, expected_rows);
    }

    #[test]
    fn a_binary_view_has_a_non_text_body_and_one_whole_file_part() {
        // arrange
        let binary = FileContent::NonText(review_core::api::NonTextKind::Binary);
        let file = ViewFile::compute(
            ViewFileTexts {
                path: path(),
                base: FileContent::Absent,
                head: binary.clone(),
                commits: vec![CommitSides {
                    version: version(),
                    old: FileContent::Absent,
                    new: binary,
                }],
            },
            FileFreshness::Changed,
        );

        // act
        let view = file.to_view(&empty_review());

        // assert
        assert_eq!(
            view.body,
            FileBody::NonText(review_core::api::NonTextKind::Binary)
        );
        assert_eq!(view.entry.status, FileStatus::Added);
        assert_eq!(view.entry.freshness, FileFreshness::Changed);
        assert_eq!(
            view.entry.progress,
            Some(Progress {
                reviewed: 0,
                total: 1
            })
        );
    }

    #[test]
    fn highlight_input_lists_the_shown_rows_in_hunk_order() {
        // arrange
        let file = ViewFile::compute(texts("a\nb\n", "a\nB\n"), FileFreshness::Unchanged);
        let expected_rows = 3;

        // act
        let input = file.highlight_input().expect("text file");

        // assert
        assert_eq!(input.rows.len(), expected_rows);
        assert_eq!(&*input.old, "a\nb\n");
        assert_eq!(&*input.new, "a\nB\n");
    }
}

use std::collections::HashMap;

use crate::commits::Progress;
use crate::event::{ChangedPart, Side, VersionId};
use crate::ids::{LineNumber, RepositoryPath};
use crate::review::ReviewState;
use crate::text_diff::{Row, RowIndex, TextDiff};

/// One commit's version of a file inside a view.
pub struct CommitFile<'a> {
    pub version: VersionId,
    pub change: FileChange<'a>,
}

pub enum FileChange<'a> {
    /// Absent sides are empty text.
    Text {
        old: &'a str,
        new: &'a str,
    },
    /// Its only part is `ChangedPart::WholeFile(path)`.
    NonText,
    Unchanged,
}

impl FileChange<'_> {
    /// Every part of the file that a reviewer can mark for this change.
    pub fn changed_parts(&self, path: &RepositoryPath) -> Vec<ChangedPart> {
        match self {
            Self::Unchanged => Vec::new(),
            Self::NonText => vec![ChangedPart::WholeFile(path.clone())],
            Self::Text { old, new } => TextDiff::compute(old, new)
                .changed_lines(path)
                .map(ChangedPart::Line)
                .collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Position {
    /// The line is shown as this row.
    At(RowIndex),
    /// The line is not shown; it sits right before this row (or at the end
    /// when the index equals the row count).
    Before(RowIndex),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkArea {
    Rows { first: RowIndex, last: RowIndex },
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowMarkState {
    NoParts,
    Reviewed,
    Partial,
    Unreviewed,
}

/// The changed parts of every commit of a view, placed on the rows of the
/// view's diff. A view shows one file diff from `base` (the merged parents of
/// the range's bottom commit) to `head` (the range's top commit); a single
/// commit is a range of length one.
#[derive(Clone, Debug)]
pub struct FileProjection {
    path: RepositoryPath,
    view_diff: TextDiff,
    parts: Vec<PlacedPart>,
    /// Parts shown on each row, as indexes into `parts`. Rendering asks for
    /// every row, so the lookup must not scan all parts.
    parts_by_row: HashMap<RowIndex, Vec<usize>>,
}

#[derive(Clone, Debug)]
struct PlacedPart {
    version: VersionId,
    part: ChangedPart,
    /// `None` for `WholeFile` parts, which belong to no row.
    position: Option<Position>,
}

impl FileProjection {
    pub fn compute(
        path: RepositoryPath,
        base: Option<&str>,
        head: Option<&str>,
        commits: &[CommitFile<'_>],
    ) -> Self {
        let (base, head) = (base.unwrap_or_default(), head.unwrap_or_default());
        let view_diff = TextDiff::compute(base, head);
        let parts = commits
            .iter()
            .flat_map(|commit| commit.place_parts(&path, base, head, &view_diff))
            .collect::<Vec<_>>();
        let parts_by_row = parts.iter().enumerate().fold(
            HashMap::<_, Vec<_>>::new(),
            |mut by_row, (index, placed)| {
                if let Some(Position::At(row)) = placed.position {
                    by_row.entry(row).or_default().push(index);
                }
                by_row
            },
        );
        Self {
            path,
            view_diff,
            parts,
            parts_by_row,
        }
    }

    pub fn path(&self) -> &RepositoryPath {
        &self.path
    }

    /// The diff from `base` to `head`, in full unified order.
    pub fn view_diff(&self) -> &TextDiff {
        &self.view_diff
    }

    /// Parts covered by the area, grouped per version in order of first appearance.
    pub fn parts_in(&self, area: &MarkArea) -> Vec<(VersionId, Vec<ChangedPart>)> {
        self.parts
            .iter()
            .filter(|placed| placed.is_covered_by(area))
            .fold(Vec::new(), |mut groups, placed| {
                match groups
                    .iter_mut()
                    .find(|(version, _)| *version == placed.version)
                {
                    Some((_, parts)) => parts.push(placed.part.clone()),
                    None => groups.push((placed.version.clone(), vec![placed.part.clone()])),
                }
                groups
            })
    }

    pub fn row_state(&self, row: RowIndex, review: &ReviewState) -> RowMarkState {
        let Some(indexes) = self.parts_by_row.get(&row) else {
            return RowMarkState::NoParts;
        };
        let reviewed = indexes
            .iter()
            .filter(|&&index| self.parts[index].is_reviewed(review))
            .count();
        match reviewed {
            0 => RowMarkState::Unreviewed,
            count if count == indexes.len() => RowMarkState::Reviewed,
            _ => RowMarkState::Partial,
        }
    }

    /// The state of every row that has parts, in row order.
    pub fn row_states(&self, review: &ReviewState) -> Vec<(RowIndex, RowMarkState)> {
        let mut rows = self.parts_by_row.keys().copied().collect::<Vec<_>>();
        rows.sort();
        rows.into_iter()
            .map(|row| (row, self.row_state(row, review)))
            .collect()
    }

    pub fn progress(&self, review: &ReviewState) -> Progress {
        Progress {
            reviewed: self
                .parts
                .iter()
                .filter(|placed| placed.is_reviewed(review))
                .count(),
            total: self.parts.len(),
        }
    }
}

impl CommitFile<'_> {
    fn place_parts(
        &self,
        path: &RepositoryPath,
        base: &str,
        head: &str,
        view_diff: &TextDiff,
    ) -> Vec<PlacedPart> {
        match self.change {
            FileChange::Unchanged => Vec::new(),
            FileChange::NonText => vec![PlacedPart {
                version: self.version.clone(),
                part: ChangedPart::WholeFile(path.clone()),
                position: None,
            }],
            FileChange::Text { old, new } => {
                let commit_diff = TextDiff::compute(old, new);
                let anchors_in_head = Anchors::new(&TextDiff::compute(new, head));
                let anchors_in_base = Anchors::new(&TextDiff::compute(old, base));
                commit_diff
                    .changed_lines(path)
                    .map(|line| {
                        let position = match line.side {
                            Side::New => anchors_in_head.locate(line.line, Side::New, view_diff),
                            Side::Old => anchors_in_base.locate(line.line, Side::Old, view_diff),
                        };
                        PlacedPart {
                            version: self.version.clone(),
                            part: ChangedPart::Line(line),
                            position: Some(position),
                        }
                    })
                    .collect()
            }
        }
    }
}

impl PlacedPart {
    fn is_covered_by(&self, area: &MarkArea) -> bool {
        match (area, self.position) {
            (MarkArea::File, _) => true,
            (MarkArea::Rows { .. }, None) => false,
            (MarkArea::Rows { first, last }, Some(Position::At(row))) => {
                first <= &row && &row <= last
            }
            (MarkArea::Rows { first, last }, Some(Position::Before(row))) => {
                first < &row && &row <= last
            }
        }
    }

    fn is_reviewed(&self, review: &ReviewState) -> bool {
        review.is_reviewed(&self.version, &self.part)
    }
}

/// For each line of a commit's text, the nearest unchanged line at or before it
/// in the alignment with a view side's text.
struct Anchors(Vec<Option<(LineNumber, LineNumber)>>);

impl Anchors {
    /// `alignment` has the commit's text as its old side and the view side's text as its new side.
    fn new(alignment: &TextDiff) -> Self {
        let anchors = alignment
            .rows()
            .iter()
            .scan(None, |anchor, row| {
                if let Row::Context { old, new } = *row {
                    *anchor = Some((old, new));
                }
                Some(match row {
                    Row::Added { .. } => None,
                    Row::Context { .. } | Row::Removed { .. } => Some(*anchor),
                })
            })
            .flatten()
            .collect();
        Self(anchors)
    }

    fn locate(&self, line: LineNumber, view_side: Side, view_diff: &TextDiff) -> Position {
        let Some((anchor_line, anchored_view_line)) = self.0[line.index()] else {
            return Position::Before(RowIndex(0));
        };
        let RowIndex(anchor_row) = view_diff.row_of(view_side, anchored_view_line);
        if anchor_line == line {
            Position::At(RowIndex(anchor_row))
        } else {
            Position::Before(RowIndex(anchor_row + 1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Author, ChangedLine, Event, EventKind, Mark, Target};
    use crate::ids::{ChangeId, CommitId, EventId, ReviewId};

    fn path() -> RepositoryPath {
        RepositoryPath::new("src/a.rs".to_owned())
    }

    fn version(commit: &str) -> VersionId {
        VersionId::JjCommit {
            change: ChangeId::new(format!("change-{commit}")),
            commit: CommitId::new(commit.to_owned()),
        }
    }

    fn text_file<'a>(commit: &str, old: &'a str, new: &'a str) -> CommitFile<'a> {
        CommitFile {
            version: version(commit),
            change: FileChange::Text { old, new },
        }
    }

    fn line_part(side: Side, number: usize) -> ChangedPart {
        ChangedPart::Line(ChangedLine {
            path: path(),
            side,
            line: LineNumber::from_index(number - 1),
        })
    }

    fn review_with(marked: &[(VersionId, ChangedPart)]) -> ReviewState {
        let at = jiff::Timestamp::from_second(1).expect("valid timestamp");
        let events = std::iter::once(Event {
            id: EventId::new(),
            at,
            author: Author::Reviewer,
            kind: EventKind::ReviewOpened {
                target: Target::Repository {
                    workspace_root: "/work/repo".into(),
                },
            },
        })
        .chain(marked.iter().map(|(version, part)| Event {
            id: EventId::new(),
            at,
            author: Author::Reviewer,
            kind: EventKind::LinesMarked {
                version: version.clone(),
                parts: vec![part.clone()],
                mark: Mark::Reviewed,
            },
        }))
        .collect::<Vec<_>>();
        ReviewState::replay(ReviewId::new(), &events).expect("replays")
    }

    fn positions(projection: &FileProjection) -> Vec<Option<Position>> {
        projection
            .parts
            .iter()
            .map(|placed| placed.position)
            .collect()
    }

    #[test]
    fn a_single_commit_places_every_changed_line_at_its_own_row() {
        // arrange
        let (old, new) = ("a\nb\nc\n", "a\nB\nc\nd\n");
        let commits = [text_file("c1", old, new)];
        let expected = vec![
            Some(Position::At(RowIndex(1))),
            Some(Position::At(RowIndex(2))),
            Some(Position::At(RowIndex(4))),
        ];

        // act
        let projection = FileProjection::compute(path(), Some(old), Some(new), &commits);

        // assert
        assert_eq!(positions(&projection), expected);
    }

    #[test]
    fn a_line_cancelled_by_a_later_commit_becomes_a_gap_between_its_neighbours() {
        // arrange
        let base = "a\nc\n";
        let added = "a\nb\nc\n";
        let commits = [text_file("c1", base, added), text_file("c2", added, base)];
        let expected_positions = vec![
            Some(Position::Before(RowIndex(1))),
            Some(Position::Before(RowIndex(1))),
        ];
        let expected_in_hunk = 2;

        // act
        let projection = FileProjection::compute(path(), Some(base), Some(base), &commits);
        let spanning = projection.parts_in(&MarkArea::Rows {
            first: RowIndex(0),
            last: RowIndex(1),
        });
        let before_gap = projection.parts_in(&MarkArea::Rows {
            first: RowIndex(0),
            last: RowIndex(0),
        });
        let after_gap = projection.parts_in(&MarkArea::Rows {
            first: RowIndex(1),
            last: RowIndex(1),
        });

        // assert
        assert_eq!(positions(&projection), expected_positions);
        assert_eq!(
            spanning.iter().map(|(_, parts)| parts.len()).sum::<usize>(),
            expected_in_hunk
        );
        assert!(before_gap.is_empty());
        assert!(after_gap.is_empty());
    }

    #[test]
    fn a_line_removed_and_added_back_lands_on_a_context_row() {
        // arrange
        let text = "a\nb\nc\n";
        let without = "a\nc\n";
        let commits = [
            text_file("c1", text, without),
            text_file("c2", without, text),
        ];
        let expected_positions = vec![
            Some(Position::At(RowIndex(1))),
            Some(Position::At(RowIndex(1))),
        ];
        let reviewed_first_only = review_with(&[(version("c1"), line_part(Side::Old, 2))]);
        let reviewed_both = review_with(&[
            (version("c1"), line_part(Side::Old, 2)),
            (version("c2"), line_part(Side::New, 2)),
        ]);

        // act
        let projection = FileProjection::compute(path(), Some(text), Some(text), &commits);
        let unreviewed = projection.row_state(RowIndex(1), &review_with(&[]));
        let partial = projection.row_state(RowIndex(1), &reviewed_first_only);
        let reviewed = projection.row_state(RowIndex(1), &reviewed_both);

        // assert
        assert_eq!(positions(&projection), expected_positions);
        assert_eq!(unreviewed, RowMarkState::Unreviewed);
        assert_eq!(partial, RowMarkState::Partial);
        assert_eq!(reviewed, RowMarkState::Reviewed);
    }

    #[test]
    fn a_line_added_before_any_unchanged_line_sits_before_the_first_row() {
        // arrange
        let base = "";
        let added = "x\n";
        let commits = [text_file("c1", base, added), text_file("c2", added, base)];
        let expected = vec![
            Some(Position::Before(RowIndex(0))),
            Some(Position::Before(RowIndex(0))),
        ];

        // act
        let projection = FileProjection::compute(path(), Some(base), Some(base), &commits);

        // assert
        assert_eq!(positions(&projection), expected);
    }

    #[test]
    fn a_non_text_part_is_covered_only_by_a_file_mark() {
        // arrange
        let commits = [CommitFile {
            version: version("c1"),
            change: FileChange::NonText,
        }];
        let expected = vec![(version("c1"), vec![ChangedPart::WholeFile(path())])];

        // act
        let projection = FileProjection::compute(path(), None, None, &commits);
        let by_rows = projection.parts_in(&MarkArea::Rows {
            first: RowIndex(0),
            last: RowIndex(100),
        });
        let by_file = projection.parts_in(&MarkArea::File);

        // assert
        assert!(by_rows.is_empty());
        assert_eq!(by_file, expected);
    }

    #[test]
    fn a_file_without_net_change_is_covered_by_a_file_mark() {
        // arrange
        let base = "a\nb\n";
        let edited = "a\nB\n";
        let commits = [text_file("c1", base, edited), text_file("c2", edited, base)];
        let expected_parts = 4;

        // act
        let projection = FileProjection::compute(path(), Some(base), Some(base), &commits);
        let covered = projection.parts_in(&MarkArea::File);

        // assert
        assert!(
            projection
                .view_diff()
                .rows()
                .iter()
                .all(|row| !row.is_changed())
        );
        assert_eq!(
            covered.iter().map(|(_, parts)| parts.len()).sum::<usize>(),
            expected_parts
        );
    }

    #[test]
    fn changed_parts_lists_changed_lines_or_the_whole_file() {
        // arrange
        let text = FileChange::Text {
            old: "a\nb\n",
            new: "a\nB\n",
        };
        let expected_text = vec![line_part(Side::Old, 2), line_part(Side::New, 2)];
        let expected_non_text = vec![ChangedPart::WholeFile(path())];

        // act
        let from_text = text.changed_parts(&path());
        let from_non_text = FileChange::NonText.changed_parts(&path());
        let from_unchanged = FileChange::Unchanged.changed_parts(&path());

        // assert
        assert_eq!(from_text, expected_text);
        assert_eq!(from_non_text, expected_non_text);
        assert!(from_unchanged.is_empty());
    }

    #[test]
    fn progress_counts_reviewed_parts_of_all_commits() {
        // arrange
        let (old, new) = ("a\n", "b\n");
        let commits = [text_file("c1", old, new)];
        let review = review_with(&[(version("c1"), line_part(Side::New, 1))]);
        let expected = Progress {
            reviewed: 1,
            total: 2,
        };

        // act
        let projection = FileProjection::compute(path(), Some(old), Some(new), &commits);
        let progress = projection.progress(&review);

        // assert
        assert_eq!(progress, expected);
    }

    #[test]
    fn row_states_list_only_rows_with_parts_in_row_order() {
        // arrange
        let (old, new) = ("a\nb\nc\n", "a\nB\nc\n");
        let commits = [text_file("c1", old, new)];
        let expected = vec![
            (RowIndex(1), RowMarkState::Unreviewed),
            (RowIndex(2), RowMarkState::Unreviewed),
        ];

        // act
        let projection = FileProjection::compute(path(), Some(old), Some(new), &commits);
        let states = projection.row_states(&review_with(&[]));

        // assert
        assert_eq!(states, expected);
    }
}

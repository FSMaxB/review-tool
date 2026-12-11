use std::ops::RangeInclusive;

use imara_diff::{Algorithm, Diff, InternedInput};

use crate::event::{ChangedLine, Side};
use crate::ids::{LineNumber, RepositoryPath};

/// Index into the full unified order of a file diff (context unlimited).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RowIndex(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Context { old: LineNumber, new: LineNumber },
    Removed { old: LineNumber },
    Added { new: LineNumber },
}

impl Row {
    pub fn is_changed(&self) -> bool {
        !matches!(self, Self::Context { .. })
    }
}

/// Diff of two texts in full unified order: every line of both sides appears
/// exactly once; within a change, removed rows come before added rows.
///
/// Lines are split as imara-diff splits `&str`, so a missing final newline does
/// not create a phantom change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextDiff {
    rows: Vec<Row>,
    /// Row of each old-side line, by line index.
    old_rows: Vec<RowIndex>,
    /// Row of each new-side line, by line index.
    new_rows: Vec<RowIndex>,
}

impl TextDiff {
    pub fn compute(old: &str, new: &str) -> Self {
        let input = InternedInput::new(old, new);
        let mut diff = Diff::compute(Algorithm::Histogram, &input);
        diff.postprocess_lines(&input);

        let old_count = input.before.len();
        let new_count = input.after.len();
        let mut rows = Vec::with_capacity(old_count.max(new_count));
        let (mut old_index, mut new_index) = (0, 0);
        for hunk in diff.hunks() {
            let (before_start, before_end) =
                (to_usize(hunk.before.start), to_usize(hunk.before.end));
            let (after_start, after_end) = (to_usize(hunk.after.start), to_usize(hunk.after.end));
            let context_lines = before_start - old_index;
            rows.extend((0..context_lines).map(|offset| Row::Context {
                old: LineNumber::from_index(old_index + offset),
                new: LineNumber::from_index(new_index + offset),
            }));
            rows.extend((before_start..before_end).map(|index| Row::Removed {
                old: LineNumber::from_index(index),
            }));
            rows.extend((after_start..after_end).map(|index| Row::Added {
                new: LineNumber::from_index(index),
            }));
            (old_index, new_index) = (before_end, after_end);
        }
        rows.extend((0..old_count - old_index).map(|offset| Row::Context {
            old: LineNumber::from_index(old_index + offset),
            new: LineNumber::from_index(new_index + offset),
        }));

        Self::from_rows(rows, old_count, new_count)
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Changed rows grouped with `context` lines around them; overlapping or
    /// touching groups merge, as in `git diff`.
    pub fn hunks(&self, context: usize) -> Vec<RangeInclusive<RowIndex>> {
        let last_row = self.rows.len().saturating_sub(1);
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.is_changed())
            .map(|(index, _)| {
                (
                    index.saturating_sub(context),
                    (index + context).min(last_row),
                )
            })
            .fold(Vec::<(usize, usize)>::new(), |mut groups, (start, end)| {
                match groups.last_mut() {
                    Some((_, previous_end)) if start <= *previous_end + 1 => *previous_end = end,
                    _ => groups.push((start, end)),
                }
                groups
            })
            .into_iter()
            .map(|(start, end)| RowIndex(start)..=RowIndex(end))
            .collect()
    }

    pub fn changed_lines<'a>(
        &'a self,
        path: &'a RepositoryPath,
    ) -> impl Iterator<Item = ChangedLine> + 'a {
        self.rows
            .iter()
            .filter_map(|row| match *row {
                Row::Context { .. } => None,
                Row::Removed { old } => Some((Side::Old, old)),
                Row::Added { new } => Some((Side::New, new)),
            })
            .map(|(side, line)| ChangedLine {
                path: path.clone(),
                side,
                line,
            })
    }

    /// Row holding the given line of one side. The line must exist in that side's text.
    pub fn row_of(&self, side: Side, line: LineNumber) -> RowIndex {
        let rows = match side {
            Side::Old => &self.old_rows,
            Side::New => &self.new_rows,
        };
        rows[line.index()]
    }

    /// Where an old-side line went on the new side, if unchanged.
    pub fn new_line_of(&self, old: LineNumber) -> Option<LineNumber> {
        let RowIndex(row) = *self.old_rows.get(old.index())?;
        match self.rows[row] {
            Row::Context { new, .. } => Some(new),
            Row::Removed { .. } | Row::Added { .. } => None,
        }
    }

    /// Where a new-side line came from on the old side, if unchanged.
    pub fn old_line_of(&self, new: LineNumber) -> Option<LineNumber> {
        let RowIndex(row) = *self.new_rows.get(new.index())?;
        match self.rows[row] {
            Row::Context { old, .. } => Some(old),
            Row::Removed { .. } | Row::Added { .. } => None,
        }
    }

    fn from_rows(rows: Vec<Row>, old_count: usize, new_count: usize) -> Self {
        let placeholder = RowIndex(0);
        let mut old_rows = vec![placeholder; old_count];
        let mut new_rows = vec![placeholder; new_count];
        for (index, row) in rows.iter().enumerate() {
            match *row {
                Row::Context { old, new } => {
                    old_rows[old.index()] = RowIndex(index);
                    new_rows[new.index()] = RowIndex(index);
                }
                Row::Removed { old } => old_rows[old.index()] = RowIndex(index),
                Row::Added { new } => new_rows[new.index()] = RowIndex(index),
            }
        }
        Self {
            rows,
            old_rows,
            new_rows,
        }
    }
}

fn to_usize(value: u32) -> usize {
    usize::try_from(value).unwrap_or_else(|_| unreachable!("usize is at least 32 bits wide"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(number: usize) -> LineNumber {
        LineNumber::from_index(number - 1)
    }

    fn context(old: usize, new: usize) -> Row {
        Row::Context {
            old: line(old),
            new: line(new),
        }
    }

    fn removed(old: usize) -> Row {
        Row::Removed { old: line(old) }
    }

    fn added(new: usize) -> Row {
        Row::Added { new: line(new) }
    }

    #[test]
    fn pure_insertion_adds_rows_between_context() {
        // arrange
        let expected = vec![context(1, 1), added(2), context(2, 3)];

        // act
        let diff = TextDiff::compute("a\nc\n", "a\nb\nc\n");

        // assert
        assert_eq!(diff.rows(), expected);
    }

    #[test]
    fn pure_deletion_removes_rows_between_context() {
        // arrange
        let expected = vec![context(1, 1), removed(2), context(3, 2)];

        // act
        let diff = TextDiff::compute("a\nb\nc\n", "a\nc\n");

        // assert
        assert_eq!(diff.rows(), expected);
    }

    #[test]
    fn replacement_puts_removed_rows_before_added_rows() {
        // arrange
        let expected = vec![context(1, 1), removed(2), added(2), context(3, 3)];

        // act
        let diff = TextDiff::compute("a\nb\nc\n", "a\nB\nc\n");

        // assert
        assert_eq!(diff.rows(), expected);
    }

    #[test]
    fn identical_texts_have_only_context_and_no_hunks() {
        // arrange
        let expected = vec![context(1, 1), context(2, 2)];

        // act
        let diff = TextDiff::compute("a\nb\n", "a\nb\n");

        // assert
        assert_eq!(diff.rows(), expected);
        assert!(diff.hunks(3).is_empty());
    }

    #[test]
    fn an_empty_old_side_makes_every_line_added() {
        // arrange
        let expected = vec![added(1), added(2)];

        // act
        let diff = TextDiff::compute("", "a\nb\n");

        // assert
        assert_eq!(diff.rows(), expected);
    }

    #[test]
    fn an_empty_new_side_makes_every_line_removed() {
        // arrange
        let expected = vec![removed(1), removed(2)];

        // act
        let diff = TextDiff::compute("a\nb\n", "");

        // assert
        assert_eq!(diff.rows(), expected);
    }

    #[test]
    fn two_empty_texts_have_no_rows() {
        // arrange
        let expected = Vec::<Row>::new();

        // act
        let diff = TextDiff::compute("", "");

        // assert
        assert_eq!(diff.rows(), expected);
    }

    #[test]
    fn a_missing_trailing_newline_on_both_sides_is_not_a_change() {
        // arrange
        let expected = vec![context(1, 1), context(2, 2)];

        // act
        let diff = TextDiff::compute("a\nb", "a\nb");

        // assert
        assert_eq!(diff.rows(), expected);
    }

    /// Two single-line changes with `gap` unchanged lines between them.
    fn diff_with_gap(gap: usize) -> TextDiff {
        let middle = "m\n".repeat(gap);
        TextDiff::compute(&format!("a\n{middle}b\n"), &format!("A\n{middle}B\n"))
    }

    #[test]
    fn hunks_merge_when_the_gap_is_at_most_twice_the_context() {
        // arrange
        let context = 3;
        let diff = diff_with_gap(2 * context);

        // act
        let hunks = diff.hunks(context);

        // assert
        assert_eq!(hunks.len(), 1);
    }

    #[test]
    fn hunks_stay_apart_when_the_gap_exceeds_twice_the_context() {
        // arrange
        let context = 3;
        let diff = diff_with_gap(2 * context + 1);

        // act
        let hunks = diff.hunks(context);

        // assert
        assert_eq!(hunks.len(), 2);
    }

    #[test]
    fn hunks_clamp_context_to_the_file() {
        // arrange
        let diff = TextDiff::compute("a\nb\nc\nd\ne\n", "a\nB\nc\nd\ne\n");
        let expected = vec![RowIndex(0)..=RowIndex(5)];

        // act
        let hunks = diff.hunks(3);

        // assert
        assert_eq!(hunks, expected);
    }

    #[test]
    fn changed_lines_lists_removed_and_added_lines_with_their_side() {
        // arrange
        let diff = TextDiff::compute("a\nb\nc\n", "a\nB\nc\n");
        let path = RepositoryPath::new("src/a.rs".to_owned());
        let expected = vec![
            ChangedLine {
                path: path.clone(),
                side: Side::Old,
                line: line(2),
            },
            ChangedLine {
                path: path.clone(),
                side: Side::New,
                line: line(2),
            },
        ];

        // act
        let changed = diff.changed_lines(&path).collect::<Vec<_>>();

        // assert
        assert_eq!(changed, expected);
    }

    #[test]
    fn alignment_lookups_follow_unchanged_lines_only() {
        // arrange
        let diff = TextDiff::compute("a\nb\nc\n", "x\na\nB\nc\n");

        // act
        let new_of_first = diff.new_line_of(line(1));
        let new_of_changed = diff.new_line_of(line(2));
        let old_of_last = diff.old_line_of(line(4));
        let old_of_added = diff.old_line_of(line(1));

        // assert
        assert_eq!(new_of_first, Some(line(2)));
        assert_eq!(new_of_changed, None);
        assert_eq!(old_of_last, Some(line(3)));
        assert_eq!(old_of_added, None);
    }

    #[test]
    fn row_of_finds_the_row_of_each_side() {
        // arrange
        let diff = TextDiff::compute("a\nb\nc\n", "a\nB\nc\n");

        // act
        let removed_row = diff.row_of(Side::Old, line(2));
        let added_row = diff.row_of(Side::New, line(2));
        let shared_row = diff.row_of(Side::New, line(3));

        // assert
        assert_eq!(removed_row, RowIndex(1));
        assert_eq!(added_row, RowIndex(2));
        assert_eq!(shared_row, RowIndex(3));
        assert_eq!(diff.row_of(Side::Old, line(3)), shared_row);
    }
}

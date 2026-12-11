use crate::event::{ChangedLine, Side};
use crate::ids::{LineNumber, RepositoryPath};
use crate::text_diff::{Row, TextDiff};

/// The texts of one file across a rewrite of a commit. `None` means the file
/// is absent on that side and counts as empty text.
pub struct RewriteTexts<'a> {
    pub path: RepositoryPath,
    /// The old commit's parent tree (merged parents).
    pub old_base: Option<&'a str>,
    /// The old commit's tree.
    pub old_tip: Option<&'a str>,
    /// The old commit's changes rebased onto the new commit's parents.
    pub rebased_tip: Option<&'a str>,
    /// The new commit's parent tree.
    pub new_base: Option<&'a str>,
    /// The new commit's tree.
    pub new_tip: Option<&'a str>,
}

impl RewriteTexts<'_> {
    /// The marked lines that the interdiff (rebased old tree to new tree)
    /// leaves untouched, in the new version's numbering.
    pub fn carry(&self, marked: &[ChangedLine]) -> Vec<ChangedLine> {
        let (added, removed) = marked
            .iter()
            .partition::<Vec<_>, _>(|marked| marked.side == Side::New);
        let carried_added = self.carry_added(added.iter().map(|marked| marked.line));
        let carried_removed = self.carry_removed(removed.iter().map(|marked| marked.line));
        carried_added
            .map(|line| (Side::New, line))
            .chain(carried_removed.map(|line| (Side::Old, line)))
            .map(|(side, line)| ChangedLine {
                path: self.path.clone(),
                side,
                line,
            })
            .collect()
    }

    fn carry_added(
        &self,
        lines: impl Iterator<Item = LineNumber>,
    ) -> impl Iterator<Item = LineNumber> {
        let mut lines = lines.peekable();
        let diffs = lines.peek().is_some().then(|| AddedLineDiffs {
            old_to_rebased: TextDiff::compute(text(self.old_tip), text(self.rebased_tip)),
            interdiff: TextDiff::compute(text(self.rebased_tip), text(self.new_tip)),
            new_change: TextDiff::compute(text(self.new_base), text(self.new_tip)),
        });
        lines.filter_map(move |line| diffs.as_ref()?.carry(line))
    }

    fn carry_removed(
        &self,
        lines: impl Iterator<Item = LineNumber>,
    ) -> impl Iterator<Item = LineNumber> {
        let mut lines = lines.peekable();
        let diffs = lines.peek().is_some().then(|| RemovedLineDiffs {
            base_move: TextDiff::compute(text(self.old_base), text(self.new_base)),
            new_change: TextDiff::compute(text(self.new_base), text(self.new_tip)),
            rebased_change: TextDiff::compute(text(self.new_base), text(self.rebased_tip)),
        });
        lines.filter_map(move |line| diffs.as_ref()?.carry(line))
    }
}

struct AddedLineDiffs {
    old_to_rebased: TextDiff,
    interdiff: TextDiff,
    new_change: TextDiff,
}

impl AddedLineDiffs {
    fn carry(&self, line: LineNumber) -> Option<LineNumber> {
        let rebased = self.old_to_rebased.new_line_of(line)?;
        let new = self.interdiff.new_line_of(rebased)?;
        self.new_change.is_added(new).then_some(new)
    }
}

struct RemovedLineDiffs {
    base_move: TextDiff,
    new_change: TextDiff,
    rebased_change: TextDiff,
}

impl RemovedLineDiffs {
    fn carry(&self, line: LineNumber) -> Option<LineNumber> {
        let moved = self.base_move.new_line_of(line)?;
        let removed_in_new = self.new_change.is_removed(moved);
        let removed_in_rebased = self.rebased_change.is_removed(moved);
        (removed_in_new && removed_in_rebased).then_some(moved)
    }
}

impl TextDiff {
    fn is_added(&self, new: LineNumber) -> bool {
        let row = self.row_of(Side::New, new);
        matches!(self.rows()[row.0], Row::Added { .. })
    }

    fn is_removed(&self, old: LineNumber) -> bool {
        let row = self.row_of(Side::Old, old);
        matches!(self.rows()[row.0], Row::Removed { .. })
    }
}

fn text(file: Option<&str>) -> &str {
    file.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path() -> RepositoryPath {
        RepositoryPath::new("src/a.rs".to_owned())
    }

    fn marked(side: Side, number: usize) -> ChangedLine {
        ChangedLine {
            path: path(),
            side,
            line: LineNumber::from_index(number - 1),
        }
    }

    #[test]
    fn a_pure_rebase_onto_a_moved_parent_carries_all_marks_with_new_numbers() {
        // arrange
        let texts = RewriteTexts {
            path: path(),
            old_base: Some("a\nb\nc\n"),
            old_tip: Some("a\nc\nX\n"),
            rebased_tip: Some("z\na\nc\nX\n"),
            new_base: Some("z\na\nb\nc\n"),
            new_tip: Some("z\na\nc\nX\n"),
        };
        let marks = [marked(Side::Old, 2), marked(Side::New, 3)];
        let expected = vec![marked(Side::New, 4), marked(Side::Old, 3)];

        // act
        let carried = texts.carry(&marks);

        // assert
        assert_eq!(carried, expected);
    }

    #[test]
    fn an_edited_added_line_drops_out_and_the_others_stay() {
        // arrange
        let texts = RewriteTexts {
            path: path(),
            old_base: Some("a\n"),
            old_tip: Some("a\nX\nY\n"),
            rebased_tip: Some("a\nX\nY\n"),
            new_base: Some("a\n"),
            new_tip: Some("a\nX\nY2\n"),
        };
        let marks = [marked(Side::New, 2), marked(Side::New, 3)];
        let expected = vec![marked(Side::New, 2)];

        // act
        let carried = texts.carry(&marks);

        // assert
        assert_eq!(carried, expected);
    }

    #[test]
    fn a_line_inserted_above_the_marks_shifts_them() {
        // arrange
        let texts = RewriteTexts {
            path: path(),
            old_base: Some("a\n"),
            old_tip: Some("a\nX\n"),
            rebased_tip: Some("a\nX\n"),
            new_base: Some("a\n"),
            new_tip: Some("a\nNEW\nX\n"),
        };
        let marks = [marked(Side::New, 2)];
        let expected = vec![marked(Side::New, 3)];

        // act
        let carried = texts.carry(&marks);

        // assert
        assert_eq!(carried, expected);
    }

    #[test]
    fn a_removed_line_that_the_new_version_keeps_drops_out() {
        // arrange
        let texts = RewriteTexts {
            path: path(),
            old_base: Some("a\nb\n"),
            old_tip: Some("a\n"),
            rebased_tip: Some("a\n"),
            new_base: Some("a\nb\n"),
            new_tip: Some("a\nb\n"),
        };
        let marks = [marked(Side::Old, 2)];
        let expected = Vec::<ChangedLine>::new();

        // act
        let carried = texts.carry(&marks);

        // assert
        assert_eq!(carried, expected);
    }

    #[test]
    fn a_file_deleted_in_the_new_version_carries_no_added_line() {
        // arrange
        let texts = RewriteTexts {
            path: path(),
            old_base: Some("a\n"),
            old_tip: Some("a\nX\n"),
            rebased_tip: Some("a\nX\n"),
            new_base: Some("a\n"),
            new_tip: None,
        };
        let marks = [marked(Side::New, 2)];
        let expected = Vec::<ChangedLine>::new();

        // act
        let carried = texts.carry(&marks);

        // assert
        assert_eq!(carried, expected);
    }

    #[test]
    fn a_file_absent_before_the_rewrite_carries_nothing() {
        // arrange
        let texts = RewriteTexts {
            path: path(),
            old_base: None,
            old_tip: None,
            rebased_tip: None,
            new_base: None,
            new_tip: Some("a\n"),
        };
        let marks = [marked(Side::New, 1)];
        let expected = Vec::<ChangedLine>::new();

        // act
        let carried = texts.carry(&marks);

        // assert
        assert_eq!(carried, expected);
    }
}

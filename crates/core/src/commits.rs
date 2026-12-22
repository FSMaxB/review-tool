use std::collections::HashMap;

use crate::event::VersionId;
use crate::ids::{ChangeId, CommitId};

/// How many of the changed parts of something are reviewed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Progress {
    pub reviewed: usize,
    pub total: usize,
}

impl Progress {
    /// Something without any changed part counts as complete.
    pub fn is_complete(self) -> bool {
        self.reviewed == self.total
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitSummary {
    pub version: VersionId,
    pub parents: Vec<CommitId>,
    /// First description line, may be empty.
    pub summary: String,
    pub author: String,
    pub authored_at: jiff::Timestamp,
    pub freshness: Freshness,
}

impl CommitSummary {
    pub fn commit(&self) -> &CommitId {
        self.version.commit()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    Unchanged,
    /// The change was not in scope when the session started.
    New,
    /// The change was in scope with a different commit when the session started.
    Rewritten,
}

/// Commits in jj log order (children before parents).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct CommitList(Vec<CommitSummary>);

/// The selected commits: every commit between `anchor` and `cursor`, inclusive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: CommitId,
    pub cursor: CommitId,
}

impl Selection {
    pub fn single(commit: CommitId) -> Self {
        Self {
            anchor: commit.clone(),
            cursor: commit,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Towards newer commits (the top of the list).
    Up,
    /// Towards older commits.
    Down,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RangeError {
    #[error("the range would cross a merge or branch point")]
    NotLinear,
    #[error("the commit is not in the list")]
    Missing,
}

impl CommitList {
    pub fn new(summaries: Vec<CommitSummary>) -> Self {
        Self(summaries)
    }

    pub fn summaries(&self) -> &[CommitSummary] {
        &self.0
    }

    /// Flags each commit by comparing its change with the commit that change
    /// had when the session started.
    pub fn with_freshness(self, session_start: &HashMap<ChangeId, CommitId>) -> Self {
        Self(
            self.0
                .into_iter()
                .map(|summary| {
                    let freshness = match session_start.get(summary.version.change()) {
                        None => Freshness::New,
                        Some(commit) if commit == summary.commit() => Freshness::Unchanged,
                        Some(_) => Freshness::Rewritten,
                    };
                    CommitSummary {
                        freshness,
                        ..summary
                    }
                })
                .collect(),
        )
    }

    /// The change and commit of every listed commit.
    pub fn commits_by_change(&self) -> HashMap<ChangeId, CommitId> {
        self.0
            .iter()
            .map(|summary| (summary.version.change().clone(), summary.commit().clone()))
            .collect()
    }

    pub fn summary(&self, commit: &CommitId) -> Option<&CommitSummary> {
        self.index_of(commit).map(|index| &self.0[index])
    }

    /// Moves the cursor; the anchor follows, so a single commit is selected.
    pub fn move_cursor(&self, selection: &Selection, direction: Direction) -> Selection {
        let Some(index) = self.index_of(&selection.cursor) else {
            return selection.clone();
        };
        let target = self.step(index, direction);
        Selection::single(self.0[target].commit().clone())
    }

    /// Moves only the cursor, if the rows from the anchor to the new cursor stay one linear chain.
    pub fn extend(
        &self,
        selection: &Selection,
        direction: Direction,
    ) -> Result<Selection, RangeError> {
        let cursor = self.require_index(&selection.cursor)?;
        let target = self.step(cursor, direction);
        self.extend_to(selection, self.0[target].commit())
    }

    /// Keeps the anchor and moves the cursor to `target`, if the range stays linear.
    pub fn extend_to(
        &self,
        selection: &Selection,
        target: &CommitId,
    ) -> Result<Selection, RangeError> {
        let anchor = self.require_index(&selection.anchor)?;
        let target_index = self.require_index(target)?;
        self.require_linear(anchor.min(target_index), anchor.max(target_index))?;
        Ok(Selection {
            anchor: selection.anchor.clone(),
            cursor: target.clone(),
        })
    }

    /// Selects every commit, if the whole list is one linear chain.
    pub fn select_all(&self) -> Result<Selection, RangeError> {
        let (Some(top), Some(bottom)) = (self.0.first(), self.0.last()) else {
            return Err(RangeError::Missing);
        };
        self.require_linear(0, self.0.len() - 1)?;
        Ok(Selection {
            anchor: bottom.commit().clone(),
            cursor: top.commit().clone(),
        })
    }

    /// Top (newest) and bottom (oldest) commit of a selection, in list order.
    pub fn bounds(&self, selection: &Selection) -> Option<(CommitId, CommitId)> {
        let anchor = self.index_of(&selection.anchor)?;
        let cursor = self.index_of(&selection.cursor)?;
        let (top, bottom) = (anchor.min(cursor), anchor.max(cursor));
        Some((
            self.0[top].commit().clone(),
            self.0[bottom].commit().clone(),
        ))
    }

    /// Maps a selection of `previous` to this list by change id. `None` when a
    /// selected change is gone or the mapped range is no longer linear.
    pub fn remap(&self, selection: &Selection, previous: &CommitList) -> Option<Selection> {
        let remapped = Selection {
            anchor: self.commit_of_change_of(&selection.anchor, previous)?,
            cursor: self.commit_of_change_of(&selection.cursor, previous)?,
        };
        self.extend_to(&remapped, &remapped.cursor).ok()
    }

    fn commit_of_change_of(&self, commit: &CommitId, previous: &CommitList) -> Option<CommitId> {
        let change = previous.summary(commit)?.version.change();
        self.0
            .iter()
            .find(|summary| summary.version.change() == change)
            .map(|summary| summary.commit().clone())
    }

    fn index_of(&self, commit: &CommitId) -> Option<usize> {
        self.0.iter().position(|summary| summary.commit() == commit)
    }

    fn require_index(&self, commit: &CommitId) -> Result<usize, RangeError> {
        self.index_of(commit).ok_or(RangeError::Missing)
    }

    fn step(&self, index: usize, direction: Direction) -> usize {
        match direction {
            Direction::Up => index.saturating_sub(1),
            Direction::Down => (index + 1).min(self.0.len() - 1),
        }
    }

    /// Rows `top..=bottom` are linear when every row except the last has
    /// exactly the next row's commit as its parent.
    fn require_linear(&self, top: usize, bottom: usize) -> Result<(), RangeError> {
        let linear = self.0[top..=bottom].windows(2).all(|pair| {
            let [child, parent] = pair else {
                unreachable!("windows(2) yields pairs")
            };
            child.parents == [parent.commit().clone()]
        });
        if linear {
            Ok(())
        } else {
            Err(RangeError::NotLinear)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ChangeId;

    fn commit(name: &str) -> CommitId {
        CommitId::new(name.to_owned())
    }

    /// `parents` are commit names; the change id is the commit name with a `-change` suffix.
    fn summary(name: &str, parents: &[&str]) -> CommitSummary {
        CommitSummary {
            version: VersionId::JjCommit {
                change: ChangeId::new(format!("{name}-change")),
                commit: commit(name),
            },
            parents: parents.iter().map(|parent| commit(parent)).collect(),
            summary: String::new(),
            author: String::new(),
            authored_at: jiff::Timestamp::UNIX_EPOCH,
            freshness: Freshness::Unchanged,
        }
    }

    fn linear_list() -> CommitList {
        CommitList::new(vec![
            summary("c", &["b"]),
            summary("b", &["a"]),
            summary("a", &["root"]),
        ])
    }

    /// `d` and `c` both have `b` as parent: a branch point; `m` merges `d` and `c`.
    fn branching_list() -> CommitList {
        CommitList::new(vec![
            summary("m", &["d", "c"]),
            summary("d", &["b"]),
            summary("c", &["b"]),
            summary("b", &["a"]),
        ])
    }

    #[test]
    fn move_cursor_selects_one_commit_and_clamps_at_the_ends() {
        // arrange
        let list = linear_list();
        let start = Selection::single(commit("b"));
        let expected_down = Selection::single(commit("a"));
        let expected_clamped = Selection::single(commit("a"));

        // act
        let down = list.move_cursor(&start, Direction::Down);
        let clamped = list.move_cursor(&down, Direction::Down);

        // assert
        assert_eq!(down, expected_down);
        assert_eq!(clamped, expected_clamped);
    }

    #[test]
    fn extending_down_a_linear_chain_keeps_the_anchor() {
        // arrange
        let list = linear_list();
        let start = Selection::single(commit("c"));
        let expected = Selection {
            anchor: commit("c"),
            cursor: commit("a"),
        };

        // act
        let once = list.extend(&start, Direction::Down).expect("linear");
        let twice = list.extend(&once, Direction::Down).expect("linear");

        // assert
        assert_eq!(twice, expected);
    }

    #[test]
    fn extending_across_a_merge_fails() {
        // arrange
        let list = branching_list();
        let start = Selection::single(commit("m"));

        // act
        let result = list.extend(&start, Direction::Down);

        // assert
        assert_eq!(result, Err(RangeError::NotLinear));
    }

    #[test]
    fn extending_to_a_sibling_branch_fails() {
        // arrange
        let list = branching_list();

        // act
        let down_from_d = list.extend(&Selection::single(commit("d")), Direction::Down);
        let up_from_c = list.extend(&Selection::single(commit("c")), Direction::Up);

        // assert
        assert_eq!(down_from_d, Err(RangeError::NotLinear));
        assert_eq!(up_from_c, Err(RangeError::NotLinear));
    }

    #[test]
    fn a_linear_part_below_a_branch_point_can_be_extended() {
        // arrange
        let list = CommitList::new(vec![
            summary("x", &["b"]),
            summary("y", &["b"]),
            summary("b", &["a"]),
            summary("a", &["root"]),
        ]);
        let start = Selection::single(commit("b"));
        let expected = Selection {
            anchor: commit("b"),
            cursor: commit("a"),
        };

        // act
        let result = list.extend(&start, Direction::Down);

        // assert
        assert_eq!(result, Ok(expected));
    }

    #[test]
    fn shrinking_towards_the_anchor_works() {
        // arrange
        let list = linear_list();
        let extended = Selection {
            anchor: commit("c"),
            cursor: commit("a"),
        };
        let expected = Selection {
            anchor: commit("c"),
            cursor: commit("b"),
        };

        // act
        let shrunk = list.extend(&extended, Direction::Up);

        // assert
        assert_eq!(shrunk, Ok(expected));
    }

    #[test]
    fn extend_to_jumps_over_several_commits_if_linear() {
        // arrange
        let list = linear_list();
        let start = Selection::single(commit("c"));
        let expected = Selection {
            anchor: commit("c"),
            cursor: commit("a"),
        };

        // act
        let result = list.extend_to(&start, &commit("a"));

        // assert
        assert_eq!(result, Ok(expected));
    }

    #[test]
    fn extending_a_commit_that_is_not_listed_is_missing() {
        // arrange
        let list = linear_list();
        let start = Selection::single(commit("gone"));

        // act
        let result = list.extend(&start, Direction::Down);

        // assert
        assert_eq!(result, Err(RangeError::Missing));
    }

    #[test]
    fn select_all_works_on_a_linear_list_only() {
        // arrange
        let expected = Selection {
            anchor: commit("a"),
            cursor: commit("c"),
        };

        // act
        let linear = linear_list().select_all();
        let branching = branching_list().select_all();
        let empty = CommitList::default().select_all();

        // assert
        assert_eq!(linear, Ok(expected));
        assert_eq!(branching, Err(RangeError::NotLinear));
        assert_eq!(empty, Err(RangeError::Missing));
    }

    #[test]
    fn bounds_return_top_and_bottom_regardless_of_anchor_side() {
        // arrange
        let list = linear_list();
        let upwards = Selection {
            anchor: commit("a"),
            cursor: commit("c"),
        };
        let downwards = Selection {
            anchor: commit("c"),
            cursor: commit("a"),
        };
        let expected = Some((commit("c"), commit("a")));

        // act
        let from_upwards = list.bounds(&upwards);
        let from_downwards = list.bounds(&downwards);

        // assert
        assert_eq!(from_upwards, expected);
        assert_eq!(from_downwards, expected);
    }

    #[test]
    fn remap_follows_a_rewritten_change_to_its_new_commit() {
        // arrange
        let previous = linear_list();
        let rewritten = CommitList::new(vec![
            summary("c", &["b2"]),
            CommitSummary {
                version: VersionId::JjCommit {
                    change: ChangeId::new("b-change".to_owned()),
                    commit: commit("b2"),
                },
                ..summary("b2", &["a"])
            },
            summary("a", &["root"]),
        ]);
        let selection = Selection::single(commit("b"));
        let expected = Selection::single(commit("b2"));

        // act
        let remapped = rewritten.remap(&selection, &previous);

        // assert
        assert_eq!(remapped, Some(expected));
    }

    #[test]
    fn freshness_compares_each_change_with_the_session_start() {
        // arrange
        let start = linear_list().commits_by_change();
        let later = CommitList::new(vec![
            summary("new", &["b2"]),
            CommitSummary {
                version: VersionId::JjCommit {
                    change: ChangeId::new("b-change".to_owned()),
                    commit: commit("b2"),
                },
                ..summary("b2", &["a"])
            },
            summary("a", &["root"]),
        ]);
        let expected = vec![Freshness::New, Freshness::Rewritten, Freshness::Unchanged];

        // act
        let flagged = later.with_freshness(&start);

        // assert
        let freshness = flagged
            .summaries()
            .iter()
            .map(|summary| summary.freshness)
            .collect::<Vec<_>>();
        assert_eq!(freshness, expected);
    }

    #[test]
    fn remap_after_an_abandon_is_none() {
        // arrange
        let previous = linear_list();
        let abandoned = CommitList::new(vec![summary("c", &["a"]), summary("a", &["root"])]);
        let selection = Selection::single(commit("b"));

        // act
        let remapped = abandoned.remap(&selection, &previous);

        // assert
        assert_eq!(remapped, None);
    }
}

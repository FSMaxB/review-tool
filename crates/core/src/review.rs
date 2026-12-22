use std::collections::{HashMap, HashSet};

use crate::event::{ChangedPart, Event, EventKind, Mark, Target, VersionId};
use crate::ids::{ChangeId, ReviewId, RevsetText};

/// A review rebuilt from its event log.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewState {
    pub id: ReviewId,
    pub target: Target,
    pub scopes: Vec<RevsetText>,
    /// Reviewed parts per version. A version without entry has no marks.
    pub marks: HashMap<VersionId, HashSet<ChangedPart>>,
    /// The version of each change that was last marked or carried to.
    pub latest_versions: HashMap<ChangeId, VersionId>,
    pub last_activity: jiff::Timestamp,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ReplayError {
    #[error("the log is empty")]
    Empty,
    #[error("the log does not start with review_opened")]
    MissingOpening,
}

impl ReviewState {
    pub fn replay(id: ReviewId, events: &[Event]) -> Result<Self, ReplayError> {
        let (first, rest) = events.split_first().ok_or(ReplayError::Empty)?;
        let EventKind::ReviewOpened { target } = &first.kind else {
            return Err(ReplayError::MissingOpening);
        };
        let opened = Self::opened(id, target.clone(), first.at);
        Ok(rest.iter().fold(opened, Self::apply))
    }

    /// A review without scopes or marks.
    pub fn opened(id: ReviewId, target: Target, at: jiff::Timestamp) -> Self {
        Self {
            id,
            target,
            scopes: Vec::new(),
            marks: HashMap::new(),
            latest_versions: HashMap::new(),
            last_activity: at,
        }
    }

    pub fn apply(mut self, event: &Event) -> Self {
        self.last_activity = event.at;
        match &event.kind {
            EventKind::ReviewOpened { .. } => {}
            EventKind::ScopeAdded(scope) => {
                if !self.scopes.contains(scope) {
                    self.scopes.push(scope.clone());
                }
            }
            EventKind::LinesMarked {
                version,
                parts,
                mark,
            } => {
                let marked = self.marks.entry(version.clone()).or_default();
                match mark {
                    Mark::Reviewed => marked.extend(parts.iter().cloned()),
                    Mark::Unreviewed => parts.iter().for_each(|part| {
                        marked.remove(part);
                    }),
                }
                self.latest_versions
                    .insert(version.change().clone(), version.clone());
            }
            EventKind::MarksCarried { to, parts, .. } => {
                self.marks
                    .insert(to.clone(), parts.iter().cloned().collect());
                self.latest_versions.insert(to.change().clone(), to.clone());
            }
        }
        self
    }

    pub fn is_reviewed(&self, version: &VersionId, part: &ChangedPart) -> bool {
        self.marks
            .get(version)
            .is_some_and(|marked| marked.contains(part))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Author, ChangedLine, Side};
    use crate::ids::{CommitId, EventId, LineNumber, RepositoryPath};

    fn event(seconds: i64, kind: EventKind) -> Event {
        Event {
            id: EventId::new(),
            at: jiff::Timestamp::from_second(seconds).expect("valid timestamp"),
            author: Author::Reviewer,
            kind,
        }
    }

    fn opened(seconds: i64) -> Event {
        event(
            seconds,
            EventKind::ReviewOpened {
                target: Target::Repository {
                    workspace_root: "/work/repo".into(),
                },
            },
        )
    }

    fn version(change: &str, commit: &str) -> VersionId {
        VersionId::JjCommit {
            change: ChangeId::new(change.to_owned()),
            commit: CommitId::new(commit.to_owned()),
        }
    }

    fn line(number: usize) -> ChangedPart {
        ChangedPart::Line(ChangedLine {
            path: RepositoryPath::new("src/a.rs".to_owned()),
            side: Side::New,
            line: LineNumber::from_index(number - 1),
        })
    }

    fn marked(version: &VersionId, parts: Vec<ChangedPart>, mark: Mark) -> EventKind {
        EventKind::LinesMarked {
            version: version.clone(),
            parts,
            mark,
        }
    }

    #[test]
    fn marking_then_unmarking_leaves_only_the_remaining_parts() {
        // arrange
        let version = version("kxqpzmro", "aaaa");
        let events = vec![
            opened(1),
            event(
                2,
                marked(&version, vec![line(1), line(2), line(3)], Mark::Reviewed),
            ),
            event(3, marked(&version, vec![line(2)], Mark::Unreviewed)),
        ];

        // act
        let state = ReviewState::replay(ReviewId::new(), &events).expect("replays");

        // assert
        assert!(state.is_reviewed(&version, &line(1)));
        assert!(!state.is_reviewed(&version, &line(2)));
        assert!(state.is_reviewed(&version, &line(3)));
    }

    #[test]
    fn scopes_are_collected_once_in_order() {
        // arrange
        let first = RevsetText::new("trunk()..@".to_owned());
        let second = RevsetText::new("@-".to_owned());
        let events = vec![
            opened(1),
            event(2, EventKind::ScopeAdded(first.clone())),
            event(3, EventKind::ScopeAdded(second.clone())),
            event(4, EventKind::ScopeAdded(first.clone())),
        ];
        let expected = vec![first, second];

        // act
        let state = ReviewState::replay(ReviewId::new(), &events).expect("replays");

        // assert
        assert_eq!(state.scopes, expected);
    }

    #[test]
    fn a_carry_replaces_the_marks_of_the_new_version() {
        // arrange
        let old = version("kxqpzmro", "aaaa");
        let new = version("kxqpzmro", "bbbb");
        let events = vec![
            opened(1),
            event(2, marked(&old, vec![line(1), line(2)], Mark::Reviewed)),
            event(3, marked(&new, vec![line(9)], Mark::Reviewed)),
            event(
                4,
                EventKind::MarksCarried {
                    from: old.clone(),
                    to: new.clone(),
                    parts: vec![line(2)],
                },
            ),
        ];

        // act
        let state = ReviewState::replay(ReviewId::new(), &events).expect("replays");

        // assert
        assert!(state.is_reviewed(&new, &line(2)));
        assert!(!state.is_reviewed(&new, &line(9)));
        assert!(state.is_reviewed(&old, &line(1)));
    }

    #[test]
    fn latest_versions_follow_the_newest_event() {
        // arrange
        let old = version("kxqpzmro", "aaaa");
        let new = version("kxqpzmro", "bbbb");
        let change = ChangeId::new("kxqpzmro".to_owned());
        let events = vec![
            opened(1),
            event(2, marked(&old, vec![line(1)], Mark::Reviewed)),
            event(
                3,
                EventKind::MarksCarried {
                    from: old,
                    to: new.clone(),
                    parts: Vec::new(),
                },
            ),
        ];

        // act
        let state = ReviewState::replay(ReviewId::new(), &events).expect("replays");

        // assert
        assert_eq!(state.latest_versions.get(&change), Some(&new));
    }

    #[test]
    fn last_activity_is_the_time_of_the_last_event() {
        // arrange
        let events = vec![
            opened(1),
            event(2, EventKind::ScopeAdded(RevsetText::new("@".to_owned()))),
        ];
        let expected = jiff::Timestamp::from_second(2).expect("valid timestamp");

        // act
        let state = ReviewState::replay(ReviewId::new(), &events).expect("replays");

        // assert
        assert_eq!(state.last_activity, expected);
    }

    #[test]
    fn a_second_opening_event_changes_nothing_but_the_activity_time() {
        // arrange
        let events = vec![opened(1), opened(5)];

        // act
        let state = ReviewState::replay(ReviewId::new(), &events).expect("replays");

        // assert
        assert!(state.scopes.is_empty());
        assert!(state.marks.is_empty());
    }

    #[test]
    fn replaying_an_empty_log_fails() {
        // arrange
        let events = Vec::new();

        // act
        let result = ReviewState::replay(ReviewId::new(), &events);

        // assert
        assert_eq!(result, Err(ReplayError::Empty));
    }

    #[test]
    fn replaying_a_log_without_opening_fails() {
        // arrange
        let events = vec![event(
            1,
            EventKind::ScopeAdded(RevsetText::new("@".to_owned())),
        )];

        // act
        let result = ReviewState::replay(ReviewId::new(), &events);

        // assert
        assert_eq!(result, Err(ReplayError::MissingOpening));
    }
}

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ids::{ChangeId, CommitId, EventId, LineNumber, RepositoryPath, RevsetText};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: EventId,
    pub at: jiff::Timestamp,
    pub author: Author,
    pub kind: EventKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    Reviewer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// Always the first event of a log.
    ReviewOpened {
        target: Target,
    },
    ScopeAdded(RevsetText),
    LinesMarked {
        version: VersionId,
        parts: Vec<ChangedPart>,
        mark: Mark,
    },
    /// Replaces the marks of `to` with `parts`. Recorded when the backend sees
    /// a rewrite, because `from` can disappear from the repository later.
    MarksCarried {
        from: VersionId,
        to: VersionId,
        parts: Vec<ChangedPart>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Repository { workspace_root: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionId {
    JjCommit { change: ChangeId, commit: CommitId },
}

impl VersionId {
    pub fn change(&self) -> &ChangeId {
        let Self::JjCommit { change, .. } = self;
        change
    }

    pub fn commit(&self) -> &CommitId {
        let Self::JjCommit { commit, .. } = self;
        commit
    }
}

/// The unit a mark is stored for.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangedPart {
    Line(ChangedLine),
    /// A change without text lines: binary, symlink, submodule, conflict,
    /// file over the size limit, mode-only change, or an added/deleted empty file.
    WholeFile(RepositoryPath),
}

/// A changed line of one version's diff. Context lines have no identity
/// because they need no mark.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ChangedLine {
    pub path: RepositoryPath,
    pub side: Side,
    pub line: LineNumber,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// The parent side: a removed line.
    Old,
    /// The commit side: an added line.
    New,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    Reviewed,
    Unreviewed,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const EVENT_ID: &str = "0193a1f2-7c3e-7000-8000-000000000001";

    fn event_id() -> EventId {
        serde_json::from_value(json!(EVENT_ID)).expect("valid uuid")
    }

    fn timestamp() -> jiff::Timestamp {
        "2026-12-08T17:00:00Z".parse().expect("valid timestamp")
    }

    fn version(commit: &str) -> VersionId {
        VersionId::JjCommit {
            change: ChangeId::new("kxqpzmro".to_owned()),
            commit: CommitId::new(commit.to_owned()),
        }
    }

    #[test]
    fn review_opened_matches_hard_coded_json() {
        // arrange
        let json = json!({
            "id": EVENT_ID,
            "at": "2026-12-08T17:00:00Z",
            "author": "reviewer",
            "kind": {"review_opened": {"target": {"repository": {"workspace_root": "/work/repo"}}}},
        });
        let expected = Event {
            id: event_id(),
            at: timestamp(),
            author: Author::Reviewer,
            kind: EventKind::ReviewOpened {
                target: Target::Repository {
                    workspace_root: PathBuf::from("/work/repo"),
                },
            },
        };

        // act
        let parsed = serde_json::from_value::<Event>(json.clone()).expect("parses");
        let serialized = serde_json::to_value(&expected).expect("serializes");

        // assert
        assert_eq!(parsed, expected);
        assert_eq!(serialized, json);
    }

    #[test]
    fn scope_added_matches_hard_coded_json() {
        // arrange
        let json = json!({"scope_added": "trunk()..@"});
        let expected = EventKind::ScopeAdded(RevsetText::new("trunk()..@".to_owned()));

        // act
        let parsed = serde_json::from_value::<EventKind>(json.clone()).expect("parses");
        let serialized = serde_json::to_value(&expected).expect("serializes");

        // assert
        assert_eq!(parsed, expected);
        assert_eq!(serialized, json);
    }

    #[test]
    fn lines_marked_without_parts_matches_hard_coded_json() {
        // arrange
        let json = json!({
            "lines_marked": {
                "version": {"jj_commit": {"change": "kxqpzmro", "commit": "9f8e7d6"}},
                "parts": [],
                "mark": "unreviewed",
            }
        });
        let expected = EventKind::LinesMarked {
            version: version("9f8e7d6"),
            parts: Vec::new(),
            mark: Mark::Unreviewed,
        };

        // act
        let parsed = serde_json::from_value::<EventKind>(json.clone()).expect("parses");
        let serialized = serde_json::to_value(&expected).expect("serializes");

        // assert
        assert_eq!(parsed, expected);
        assert_eq!(serialized, json);
    }

    #[test]
    fn lines_marked_with_every_part_kind_matches_hard_coded_json() {
        // arrange
        let json = json!({
            "id": EVENT_ID,
            "at": "2026-12-08T17:00:00Z",
            "author": "reviewer",
            "kind": {
                "lines_marked": {
                    "version": {"jj_commit": {"change": "kxqpzmro", "commit": "9f8e7d6"}},
                    "parts": [
                        {"line": {"path": "src/a.rs", "side": "new", "line": 42}},
                        {"line": {"path": "src/a.rs", "side": "old", "line": 7}},
                        {"whole_file": "assets/logo.png"},
                    ],
                    "mark": "reviewed",
                }
            },
        });
        let expected = Event {
            id: event_id(),
            at: timestamp(),
            author: Author::Reviewer,
            kind: EventKind::LinesMarked {
                version: version("9f8e7d6"),
                parts: vec![
                    ChangedPart::Line(ChangedLine {
                        path: RepositoryPath::new("src/a.rs".to_owned()),
                        side: Side::New,
                        line: LineNumber::from_index(41),
                    }),
                    ChangedPart::Line(ChangedLine {
                        path: RepositoryPath::new("src/a.rs".to_owned()),
                        side: Side::Old,
                        line: LineNumber::from_index(6),
                    }),
                    ChangedPart::WholeFile(RepositoryPath::new("assets/logo.png".to_owned())),
                ],
                mark: Mark::Reviewed,
            },
        };

        // act
        let parsed = serde_json::from_value::<Event>(json.clone()).expect("parses");
        let serialized = serde_json::to_value(&expected).expect("serializes");

        // assert
        assert_eq!(parsed, expected);
        assert_eq!(serialized, json);
    }

    #[test]
    fn marks_carried_matches_hard_coded_json() {
        // arrange
        let json = json!({
            "marks_carried": {
                "from": {"jj_commit": {"change": "kxqpzmro", "commit": "9f8e7d6"}},
                "to": {"jj_commit": {"change": "kxqpzmro", "commit": "1a2b3c4"}},
                "parts": [{"line": {"path": "src/a.rs", "side": "new", "line": 43}}],
            }
        });
        let expected = EventKind::MarksCarried {
            from: version("9f8e7d6"),
            to: version("1a2b3c4"),
            parts: vec![ChangedPart::Line(ChangedLine {
                path: RepositoryPath::new("src/a.rs".to_owned()),
                side: Side::New,
                line: LineNumber::from_index(42),
            })],
        };

        // act
        let parsed = serde_json::from_value::<EventKind>(json.clone()).expect("parses");
        let serialized = serde_json::to_value(&expected).expect("serializes");

        // assert
        assert_eq!(parsed, expected);
        assert_eq!(serialized, json);
    }
}

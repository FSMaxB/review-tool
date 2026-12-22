//! Carrying marks from a rewritten commit to its successor.

use std::collections::{HashMap, HashSet};

use review_core::api::StatusMessage;
use review_core::carry::RewriteTexts;
use review_core::event::{ChangedLine, ChangedPart, VersionId};
use review_core::ids::{ChangeId, CommitId, RepositoryPath};

use crate::repo::RepoHandle;
use crate::repo::texts::{ContentChange, FileContent, RewriteFile};

/// Marks of the latest version of a change, to be carried to its current commit.
#[derive(Clone, Debug)]
pub struct CarryCandidate {
    pub latest: VersionId,
    pub marks: HashSet<ChangedPart>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    pub from: VersionId,
    pub to: VersionId,
    pub parts: Vec<ChangedPart>,
}

#[derive(Debug, Default)]
pub struct CarryOutcome {
    pub carried: Vec<Carried>,
    /// Changes whose old commit can no longer be read.
    pub unreadable: Vec<ChangeId>,
    pub messages: Vec<StatusMessage>,
}

/// Carries the marks of every candidate whose change now has exactly one
/// visible commit that differs from the marked one.
pub async fn carry_over(repo: &RepoHandle, candidates: Vec<CarryCandidate>) -> CarryOutcome {
    let changes = candidates
        .iter()
        .map(|candidate| candidate.latest.change().clone())
        .collect();
    let visible = match repo.visible_commits(changes).await {
        Ok(visible) => visible,
        Err(error) => {
            return CarryOutcome {
                messages: vec![StatusMessage::Error(format!(
                    "could not look up rewritten changes: {error:#}"
                ))],
                ..CarryOutcome::default()
            };
        }
    };
    let mut outcome = CarryOutcome::default();
    for candidate in candidates {
        let change = candidate.latest.change().clone();
        match visible.get(&change).map(Vec::as_slice) {
            Some([current]) if current != candidate.latest.commit() => {
                carry_one(repo, candidate, current.clone(), &mut outcome).await;
            }
            Some([_, _, ..]) => outcome.messages.push(StatusMessage::Info(format!(
                "change {change} is divergent; marks not carried"
            ))),
            Some(_) | None => {}
        }
    }
    outcome
}

async fn carry_one(
    repo: &RepoHandle,
    candidate: CarryCandidate,
    current: CommitId,
    outcome: &mut CarryOutcome,
) {
    let CarryCandidate { latest, marks } = candidate;
    let change = latest.change().clone();
    let files = match repo
        .rewrite_texts(latest.commit().clone(), current.clone())
        .await
    {
        Ok(files) => files,
        Err(error) => {
            tracing::warn!(%change, ?error, "could not read a rewritten change");
            outcome.messages.push(StatusMessage::Error(format!(
                "could not carry marks of change {change}: {error:#}"
            )));
            if is_object_not_found(&error) {
                outcome.unreadable.push(change);
            }
            return;
        }
    };
    let parts = tokio::task::spawn_blocking(move || carry_parts(&files, &marks))
        .await
        .unwrap_or_default();
    outcome.carried.push(Carried {
        to: VersionId::JjCommit {
            change,
            commit: current,
        },
        from: latest,
        parts,
    });
}

fn is_object_not_found(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<jj_lib::backend::BackendError>()
        .is_some_and(|error| matches!(error, jj_lib::backend::BackendError::ObjectNotFound { .. }))
}

/// The marks that survive the rewrite, in the new version's numbering.
pub fn carry_parts(files: &[RewriteFile], marks: &HashSet<ChangedPart>) -> Vec<ChangedPart> {
    let marked_lines = marks
        .iter()
        .filter_map(|part| match part {
            ChangedPart::Line(line) => Some((&line.path, line.clone())),
            ChangedPart::WholeFile(_) => None,
        })
        .fold(
            HashMap::<&RepositoryPath, Vec<ChangedLine>>::new(),
            |mut by_path, (path, line)| {
                by_path.entry(path).or_default().push(line);
                by_path
            },
        );
    let mut carried = files
        .iter()
        .flat_map(|file| {
            let lines = marked_lines.get(&file.path).map_or(&[][..], Vec::as_slice);
            let whole_file_marked = marks.contains(&ChangedPart::WholeFile(file.path.clone()));
            file.carry(lines, whole_file_marked)
        })
        .collect::<Vec<_>>();
    carried.sort();
    carried
}

impl RewriteFile {
    fn carry(&self, marked_lines: &[ChangedLine], whole_file_marked: bool) -> Vec<ChangedPart> {
        let lines = self
            .carry_lines(marked_lines)
            .into_iter()
            .map(ChangedPart::Line);
        let whole_file = (whole_file_marked && self.carries_whole_file())
            .then(|| ChangedPart::WholeFile(self.path.clone()));
        lines.chain(whole_file).collect()
    }

    /// Lines can only be matched when every text involved is text.
    fn carry_lines(&self, marked_lines: &[ChangedLine]) -> Vec<ChangedLine> {
        if marked_lines.is_empty() {
            return Vec::new();
        }
        let texts = [
            &self.old_base,
            &self.old_tip,
            &self.rebased_tip,
            &self.new_base,
            &self.new_tip,
        ]
        .map(FileContent::as_optional_text);
        let [
            Some(old_base),
            Some(old_tip),
            Some(rebased_tip),
            Some(new_base),
            Some(new_tip),
        ] = texts
        else {
            return Vec::new();
        };
        RewriteTexts {
            path: self.path.clone(),
            old_base,
            old_tip,
            rebased_tip,
            new_base,
            new_tip,
        }
        .carry(marked_lines)
    }

    fn carries_whole_file(&self) -> bool {
        self.rebased_matches_new
            && matches!(
                self.new_base.change_to(&self.new_tip),
                ContentChange::NonText(_)
            )
    }
}

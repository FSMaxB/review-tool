mod support;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use review_core::api::{FileBody, Request, ReviewChoice, StatusMessage, Update, ViewId};
use review_core::commits::Progress;
use review_core::ids::RepositoryPath;
use review_core::projection::{MarkArea, RowMarkState};
use support::{Session, TestRepo};

fn first_file_hunk_area(update: &Update) -> Option<(ViewId, RepositoryPath, MarkArea)> {
    let Update::FileReady { view, file } = update else {
        return None;
    };
    let FileBody::Text { hunks } = &file.body else {
        return None;
    };
    let rows = &hunks.first()?.rows;
    Some((
        *view,
        file.entry.path.clone(),
        MarkArea::Rows {
            first: rows.first()?.index,
            last: rows.last()?.index,
        },
    ))
}

fn log_of(data_dir: &Path) -> String {
    let repositories = data_dir.join("repositories");
    let workspace = fs::read_dir(repositories)
        .expect("repositories directory")
        .next()
        .expect("one workspace")
        .expect("entry")
        .path();
    let review = fs::read_dir(workspace)
        .expect("workspace directory")
        .next()
        .expect("one review")
        .expect("entry")
        .path();
    fs::read_to_string(review.join("events.jsonl")).expect("log")
}

fn marked_rows(update: &Update) -> Option<(Vec<RowMarkState>, Progress)> {
    let Update::MarksChanged { rows, progress, .. } = update else {
        return None;
    };
    Some((rows.iter().map(|(_, state)| *state).collect(), *progress))
}

fn repo_with_one_commit() -> TestRepo {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\ntwo\nthree\n");
    repo.commit("target");
    repo
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_creates_a_review_with_the_revset_as_scope() {
    // arrange
    let repo = repo_with_one_commit();
    let data = tempfile::tempdir().expect("tempdir");

    // act
    let mut session = Session::start(&repo, "@-", data.path());
    let active = session
        .wait_for(|update| match update {
            Update::ReviewActive(summary) => Some(summary.clone()),
            _ => None,
        })
        .await;

    // assert
    let log = log_of(data.path());
    assert!(log.contains("\"review_opened\""), "{log}");
    assert!(log.contains("\"scope_added\":\"@-\""), "{log}");
    assert_eq!(active.scopes.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_again_with_the_same_revset_resumes_the_review_silently() {
    // arrange
    let repo = repo_with_one_commit();
    let data = tempfile::tempdir().expect("tempdir");
    let mut first = Session::start(&repo, "@-", data.path());
    let created = first
        .wait_for(|update| match update {
            Update::ReviewActive(summary) => Some(summary.id),
            _ => None,
        })
        .await;
    drop(first);

    // act
    let mut second = Session::start(&repo, "@-", data.path());
    let resumed = second
        .wait_for(|update| match update {
            Update::ReviewActive(summary) => Some(summary.id),
            _ => None,
        })
        .await;

    // assert
    assert_eq!(resumed, created);
    assert!(
        !second
            .seen
            .iter()
            .any(|update| matches!(update, Update::OverlapFound(_)))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_overlapping_revset_asks_which_review_to_use() {
    // arrange
    let repo = repo_with_one_commit();
    let data = tempfile::tempdir().expect("tempdir");
    let mut first = Session::start(&repo, "@-", data.path());
    let existing = first
        .wait_for(|update| match update {
            Update::ReviewActive(summary) => Some(summary.id),
            _ => None,
        })
        .await;
    drop(first);

    // act
    let mut second = Session::start(&repo, "::@ ~ root()", data.path());
    let offered = second
        .wait_for(|update| match update {
            Update::OverlapFound(reviews) => Some(reviews.clone()),
            _ => None,
        })
        .await;
    second.send(Request::ChooseReview(ReviewChoice::AttachAndAddScope(
        existing,
    )));
    let active = second
        .wait_for(|update| match update {
            Update::ReviewActive(summary) => Some(summary.clone()),
            _ => None,
        })
        .await;

    // assert
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].id, existing);
    assert_eq!(active.id, existing);
    assert_eq!(active.scopes.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn toggling_a_hunk_marks_it_and_toggling_again_unmarks_it() {
    // arrange
    let repo = repo_with_one_commit();
    let data = tempfile::tempdir().expect("tempdir");
    let mut session = Session::start(&repo, "@-", data.path());
    let (view, path, area) = session.wait_for(first_file_hunk_area).await;
    let toggle = Request::ToggleMark { view, path, area };

    // act
    session.send(toggle.clone());
    let (marked, marked_progress) = session.wait_for(marked_rows).await;
    session.send(toggle);
    let (unmarked, unmarked_progress) = session.wait_for(marked_rows).await;

    // assert
    assert!(marked.iter().all(|state| *state == RowMarkState::Reviewed));
    assert_eq!(
        marked_progress,
        Progress {
            reviewed: 3,
            total: 3
        }
    );
    assert!(
        unmarked
            .iter()
            .all(|state| *state == RowMarkState::Unreviewed)
    );
    assert_eq!(
        unmarked_progress,
        Progress {
            reviewed: 0,
            total: 3
        }
    );
    let log = log_of(data.path());
    assert!(log.contains("\"mark\":\"reviewed\""), "{log}");
    assert!(log.contains("\"mark\":\"unreviewed\""), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn describing_a_marked_commit_carries_its_marks() {
    // arrange
    let repo = repo_with_one_commit();
    let change = repo.change_id("@-");
    let data = tempfile::tempdir().expect("tempdir");
    let mut session = Session::start(&repo, &change, data.path());
    let (view, path, area) = session.wait_for(first_file_hunk_area).await;
    session.send(Request::ToggleMark { view, path, area });
    session.wait_for(marked_rows).await;
    let old_commit = last_commit_list(&session)
        .summaries()
        .first()
        .expect("one commit")
        .commit()
        .clone();

    // act
    repo.describe(&change, "renamed");
    let complete = Progress {
        reviewed: 3,
        total: 3,
    };
    let carried = session
        .wait_for(|update| match update {
            Update::ProgressChanged(progress) => progress
                .iter()
                .find(|(commit, progress)| *commit != old_commit && *progress == complete)
                .map(|(commit, _)| commit.clone()),
            _ => None,
        })
        .await;

    // assert
    assert_ne!(carried, old_commit);
    assert!(log_of(data.path()).contains("\"marks_carried\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn editing_a_marked_line_unreviews_only_that_line() {
    // arrange
    let repo = repo_with_one_commit();
    let change = repo.change_id("@-");
    let data = tempfile::tempdir().expect("tempdir");
    let mut session = Session::start(&repo, &change, data.path());
    let (view, path, area) = session.wait_for(first_file_hunk_area).await;
    session.send(Request::ToggleMark { view, path, area });
    session.wait_for(marked_rows).await;
    let old_commit = last_commit_list(&session)
        .summaries()
        .first()
        .expect("one commit")
        .commit()
        .clone();

    // act
    repo.edit(&change);
    repo.write("a.txt", "one\nTWO\nthree\n");
    repo.new_change("@");
    let expected = Progress {
        reviewed: 2,
        total: 3,
    };
    let progress = session
        .wait_for(|update| match update {
            Update::ProgressChanged(progress) => progress
                .iter()
                .find(|(commit, progress)| *commit != old_commit && *progress == expected)
                .map(|(_, progress)| *progress),
            _ => None,
        })
        .await;

    // assert
    assert_eq!(progress, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_commit_in_scope_is_delivered_within_two_seconds() {
    // arrange
    let repo = repo_with_one_commit();
    let data = tempfile::tempdir().expect("tempdir");
    let mut session = Session::start(&repo, "::@ ~ root()", data.path());
    session
        .wait_for(|update| matches!(update, Update::ReviewActive(_)).then_some(()))
        .await;
    let before = last_commit_list(&session).summaries().len();

    // act
    let started = Instant::now();
    repo.write("b.txt", "more\n");
    repo.commit("second");
    let after = session
        .wait_for(|update| match update {
            Update::CommitsChanged(list) if list.summaries().len() > before => {
                Some(list.summaries().len())
            }
            _ => None,
        })
        .await;

    // assert
    assert!(after > before);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revset_that_does_not_parse_is_reported_as_an_error() {
    // arrange
    let repo = repo_with_one_commit();
    let data = tempfile::tempdir().expect("tempdir");

    // act
    let mut session = Session::start(&repo, "((", data.path());
    let message = session
        .wait_for(|update| match update {
            Update::Status(StatusMessage::Error(message)) => Some(message.clone()),
            _ => None,
        })
        .await;

    // assert
    assert!(message.contains("revset"), "{message}");
}

fn last_commit_list(session: &Session) -> review_core::commits::CommitList {
    session
        .seen
        .iter()
        .rev()
        .find_map(|update| match update {
            Update::CommitsChanged(list) => Some(list.clone()),
            _ => None,
        })
        .expect("a commit list was sent")
}

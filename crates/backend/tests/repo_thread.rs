mod support;

use review_backend::repo::RepoHandle;
use review_backend::repo::load::{ReloadOutcome, UserConfig};
use review_backend::repo::texts::{ContentChange, FileContent};
use review_core::api::FileStatus;
use review_core::commits::CommitList;
use review_core::ids::{CommitId, RepositoryPath, RevsetText};

use support::TestRepo;

fn scope(revset: &str) -> Vec<RevsetText> {
    vec![RevsetText::new(revset.to_owned())]
}

async fn start(repo: &TestRepo) -> RepoHandle {
    let (handle, _) = RepoHandle::start(repo.path(), UserConfig::Skip)
        .await
        .expect("start");
    handle
}

fn commit_of(list: &CommitList, summary: &str) -> CommitId {
    list.summaries()
        .iter()
        .find(|candidate| candidate.summary == summary)
        .unwrap_or_else(|| panic!("no commit `{summary}`"))
        .commit()
        .clone()
}

fn path(text: &str) -> RepositoryPath {
    RepositoryPath::new(text.to_owned())
}

#[tokio::test]
async fn evaluate_returns_commits_in_jj_log_order() {
    // arrange
    let repo = TestRepo::new();
    repo.write("a.txt", "one\n");
    repo.commit("first");
    repo.write("a.txt", "two\n");
    repo.commit("second");
    let handle = start(&repo).await;
    let expected = vec!["", "second", "first"];

    // act
    let list = handle
        .evaluate(scope("::@ ~ root()"))
        .await
        .expect("evaluate");

    // assert
    let summaries = list
        .summaries()
        .iter()
        .map(|commit| commit.summary.as_str())
        .collect::<Vec<_>>();
    assert_eq!(summaries, expected);
    let newest = &list.summaries()[0];
    assert_eq!(newest.parents, vec![commit_of(&list, "second")]);
}

#[tokio::test]
async fn view_texts_of_a_range_includes_a_file_without_net_change() {
    // arrange
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    repo.commit("base");
    repo.write("a.txt", "b\n");
    repo.write("new.txt", "n\n");
    repo.commit("edit");
    repo.write("a.txt", "a\n");
    repo.commit("revert");
    let handle = start(&repo).await;
    let list = handle
        .evaluate(scope("::@ ~ root()"))
        .await
        .expect("evaluate");
    let (top, bottom) = (commit_of(&list, "revert"), commit_of(&list, "edit"));

    // act
    let view = handle.view_texts(top, bottom).await.expect("view texts");

    // assert
    let statuses = view
        .files
        .iter()
        .map(|file| (file.path.clone(), file.status()))
        .collect::<Vec<_>>();
    assert_eq!(
        statuses,
        vec![
            (path("a.txt"), FileStatus::NoNetChange),
            (path("new.txt"), FileStatus::Added),
        ]
    );
    let a = &view.files[0];
    assert_eq!(a.commits.len(), 2);
    assert_eq!(
        a.commits[0].change(),
        ContentChange::Text {
            old: "a\n",
            new: "b\n"
        }
    );
}

#[tokio::test]
async fn rewrite_texts_after_describe_are_identical() {
    // arrange
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    repo.commit("base");
    repo.write("a.txt", "b\n");
    repo.commit("target");
    let handle = start(&repo).await;
    let list = handle
        .evaluate(scope("::@ ~ root()"))
        .await
        .expect("evaluate");
    let old = commit_of(&list, "target");
    let change = list.summary(&old).expect("listed").version.change().clone();
    repo.describe(change.as_str(), "renamed");
    handle.reload().await.expect("reload");
    let new = handle
        .visible_commits(vec![change.clone()])
        .await
        .expect("visible commits")
        .remove(&change)
        .expect("change is visible")
        .remove(0);

    // act
    let files = handle
        .rewrite_texts(old.clone(), new.clone())
        .await
        .expect("rewrite texts");

    // assert
    assert_ne!(old, new);
    let [file] = files.as_slice() else {
        panic!("expected one file, got {files:?}");
    };
    let expected = FileContent::Text {
        text: "b\n".to_owned(),
        executable: false,
    };
    assert_eq!(file.old_tip, expected);
    assert_eq!(file.rebased_tip, expected);
    assert_eq!(file.new_tip, expected);
    assert_eq!(file.old_base, file.new_base);
    assert!(file.rebased_matches_new);
}

#[tokio::test]
async fn reload_reports_a_change_after_a_new_operation() {
    // arrange
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    repo.commit("base");
    let handle = start(&repo).await;

    // act
    let unchanged = handle.reload().await.expect("reload");
    repo.write("a.txt", "b\n");
    repo.commit("another");
    let changed = handle.reload().await.expect("reload");
    let settled = handle.reload().await.expect("reload");

    // assert
    assert_eq!(unchanged, ReloadOutcome::Unchanged);
    assert_eq!(changed, ReloadOutcome::Changed);
    assert_eq!(settled, ReloadOutcome::Unchanged);
}

//! Works on real repositories with the real Git.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::path::{Path, PathBuf};

use kk_git::{Repository, act, branches, compare, details, history, init, stashes, status};
use kk_ipc::{GitAct, GitCompare, GitDoing};

/// Runs Git directly, to prepare a case and to check the result without our own code.
fn git(folder: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").current_dir(folder).args(args).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

async fn repository(name: &str) -> (PathBuf, Repository) {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("git").join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    // The folder is inside Karkhana's own repository, so it needs one of its own.
    init(&root).await.unwrap();
    for (key, value) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", "none"),
    ] {
        git(&root, &["config", key, value]);
    }
    git(&root, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    let place = Repository::find(&root).await.unwrap();
    (root, place)
}

async fn commit(place: &Repository, message: &str) {
    let commit = GitAct::Commit { message: message.into(), all: true, amend: false };
    act(place, commit).await.unwrap();
}

/// Staged and changed letters by path.
async fn letters(place: &Repository) -> Vec<(String, Option<char>, Option<char>)> {
    let status = status(place).await.unwrap();
    status.files.into_iter().map(|file| (file.path, file.staged, file.changed)).collect()
}

#[tokio::test]
async fn a_file_goes_from_new_to_committed() {
    let (root, place) = repository("basics").await;
    assert_eq!(history(&place, 0, None).await.unwrap(), []);
    let name = || "a [1].txt".to_owned();
    std::fs::write(root.join(name()), "one\n").unwrap();
    assert_eq!(letters(&place).await, [(name(), None, Some('U'))]);
    act(&place, GitAct::Stage { paths: vec![name()] }).await.unwrap();
    assert_eq!(letters(&place).await, [(name(), Some('A'), None)]);
    // Before the first commit, unstaging is another command.
    act(&place, GitAct::Unstage { paths: vec![name()] }).await.unwrap();
    assert_eq!(letters(&place).await, [(name(), None, Some('U'))]);
    commit(&place, "Begin\n\nWith a \"second\" line.").await;
    assert_eq!(letters(&place).await, []);
    let commits = history(&place, 0, None).await.unwrap();
    assert_eq!((commits.len(), commits[0].subject.as_str()), (1, "Begin"));
    let details = details(&place, &commits[0].id).await.unwrap();
    assert_eq!(details.message, "Begin\n\nWith a \"second\" line.");
    assert_eq!((details.files[0].path.clone(), details.files[0].staged), (name(), Some('A')));
}

#[tokio::test]
async fn parts_are_staged_exactly() {
    let (root, place) = repository("parts").await;
    // Windows line ends inside the repository must stay.
    std::fs::write(root.join("a.txt"), "one\r\ntwo\r\nthree\r\n").unwrap();
    commit(&place, "Begin").await;
    std::fs::write(root.join("a.txt"), "ONE\r\ntwo\r\nTHREE\r\n").unwrap();
    let sides = compare(&place, "a.txt", None, &GitCompare::Work).await.unwrap();
    assert_eq!(sides.before.as_deref(), Some("one\ntwo\nthree\n"));
    assert_eq!(sides.after.as_deref(), Some("ONE\ntwo\nTHREE\n"));
    let text = "ONE\ntwo\nthree\n".to_owned();
    act(&place, GitAct::StageText { path: "a.txt".into(), text }).await.unwrap();
    assert_eq!(git(&root, &["show", ":a.txt"]), "ONE\r\ntwo\r\nthree\r\n");
    assert_eq!(letters(&place).await, [("a.txt".into(), Some('M'), Some('M'))]);
    let commit = GitAct::Commit { message: "Part".into(), all: false, amend: false };
    act(&place, commit).await.unwrap();
    assert_eq!(git(&root, &["show", "HEAD:a.txt"]), "ONE\r\ntwo\r\nthree\r\n");
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "ONE\r\ntwo\r\nTHREE\r\n");
    assert!(compare(&place, "../a.txt", None, &GitCompare::Work).await.is_err());
}

#[tokio::test]
async fn discarding_touches_only_the_chosen_files() {
    let (root, place) = repository("discard").await;
    std::fs::write(root.join("a.txt"), "a\n").unwrap();
    std::fs::write(root.join("b.txt"), "b\n").unwrap();
    commit(&place, "Begin").await;
    for name in ["a.txt", "b.txt", "new.txt"] {
        std::fs::write(root.join(name), "changed\n").unwrap();
    }
    let paths = vec!["a.txt".into(), "new.txt".into(), "../outside.txt".into()];
    act(&place, GitAct::Discard { paths }).await.unwrap();
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "a\n");
    assert!(!root.join("new.txt").exists());
    assert_eq!(letters(&place).await, [("b.txt".into(), None, Some('M'))]);
    // Nothing chosen must not mean everything.
    act(&place, GitAct::Discard { paths: vec![] }).await.unwrap();
    assert_eq!(std::fs::read_to_string(root.join("b.txt")).unwrap(), "changed\n");
}

#[tokio::test]
async fn a_conflict_is_shown_solved_and_given_up() {
    let (root, place) = repository("conflict").await;
    let file = root.join("a.txt");
    std::fs::write(&file, "base\n").unwrap();
    commit(&place, "Begin").await;
    act(&place, GitAct::CreateBranch { name: "other".into() }).await.unwrap();
    std::fs::write(&file, "theirs\n").unwrap();
    commit(&place, "Theirs").await;
    act(&place, GitAct::Switch { branch: "main".into() }).await.unwrap();
    std::fs::write(&file, "ours\n").unwrap();
    commit(&place, "Ours").await;
    let merge = || GitAct::Merge { branch: "other".into() };
    let said = act(&place, merge()).await.unwrap_err().to_string();
    assert!(said.contains("CONFLICT"), "{said}");
    let now = status(&place).await.unwrap();
    assert_eq!(now.doing, Some(GitDoing::Merge));
    assert!(now.files[0].conflict);
    act(&place, GitAct::Abort).await.unwrap();
    assert_eq!(status(&place).await.unwrap().doing, None);
    assert!(act(&place, merge()).await.is_err());
    let take = GitAct::TakeSide { paths: vec!["a.txt".into()], ours: false };
    act(&place, take).await.unwrap();
    act(&place, GitAct::Continue).await.unwrap();
    let now = status(&place).await.unwrap();
    assert_eq!((now.doing, now.files.len()), (None, 0));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "theirs\n");
    assert_eq!(history(&place, 0, None).await.unwrap()[0].parents.len(), 2);
    act(&place, GitAct::DeleteBranch { name: "other".into(), force: false }).await.unwrap();
    assert_eq!(branches(&place).await.unwrap().len(), 1);
}

#[tokio::test]
async fn pushing_stashing_and_options_in_disguise() {
    let (root, place) = repository("server").await;
    std::fs::write(root.join("a.txt"), "a\n").unwrap();
    commit(&place, "Begin").await;
    let said = act(&place, GitAct::Push).await.unwrap_err().to_string();
    assert!(said.contains("no server"), "{said}");
    let server = root.with_file_name("server.git");
    let _ = std::fs::remove_dir_all(&server);
    git(&root, &["init", "--bare", &server.to_string_lossy()]);
    git(&root, &["remote", "add", "origin", &server.to_string_lossy()]);
    act(&place, GitAct::Push).await.unwrap();
    let now = status(&place).await.unwrap();
    assert_eq!((now.upstream.as_deref(), now.remote), (Some("origin/main"), true));
    std::fs::write(root.join("a.txt"), "b\n").unwrap();
    commit(&place, "More").await;
    assert_eq!(status(&place).await.unwrap().ahead, 1);
    act(&place, GitAct::Push).await.unwrap();
    act(&place, GitAct::Pull).await.unwrap();
    assert_eq!(status(&place).await.unwrap().ahead, 0);

    std::fs::write(root.join("a.txt"), "later\n").unwrap();
    act(&place, GitAct::Stash { message: "For later".into() }).await.unwrap();
    assert_eq!(status(&place).await.unwrap().stashes, 1);
    assert!(stashes(&place).await.unwrap()[0].text.contains("For later"));
    act(&place, GitAct::ApplyStash { index: 0, drop: true }).await.unwrap();
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "later\n");

    for bad in [
        GitAct::Switch { branch: "--detach".into() },
        GitAct::Merge { branch: "-X".into() },
        GitAct::RevertCommit { id: "--all".into() },
    ] {
        assert!(act(&place, bad).await.is_err());
    }
}

#[tokio::test]
async fn a_project_can_be_a_part_of_a_repository() {
    let (root, _) = repository("inside").await;
    std::fs::create_dir_all(root.join("app")).unwrap();
    std::fs::write(root.join("app/a.txt"), "a\n").unwrap();
    let place = Repository::find(&root.join("app")).await.unwrap();
    assert_eq!(place.inside, "app/");
    assert_eq!(letters(&place).await, [("app/a.txt".into(), None, Some('U'))]);
    let nowhere = Repository::find(&std::env::temp_dir()).await;
    assert!(matches!(nowhere, Err(kk_git::GitError::NoRepository)));
}

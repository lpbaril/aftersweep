//! Worktrees and uncommitted work: ported from `AgentLeftoverDetectorTests.swift`, plus the new
//! checks of design rules 2 and 3 and the unusual repository states of Review Focus 3.

mod support;

use aftersweep_core::detect::dirty::dirty_files;
use aftersweep_core::detect::worktrees::{WorktreeFinder, inspect_worktree, list_worktrees};
use aftersweep_core::git::{Git, GitCaps};
use aftersweep_core::model::{AgentTag, Kind, Leftover};
use aftersweep_core::paths::same_path;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use support::FakeHome;

fn git() -> Git {
    Git::find().expect("find git")
}

fn finder(repos: &[&Path]) -> WorktreeFinder {
    WorktreeFinder::new(git(), repos.iter().map(|r| r.to_path_buf()).collect())
}

fn paths(names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(PathBuf::from).collect()
}

/// The rule of the model: whatever is unknown comes with a problem.
fn assert_unknown_has_problem(item: &Leftover) {
    let unknown = item.unpushed.is_none()
        || item.dirty.is_none()
        || item.ignored_other.is_none()
        || item.has_stash.is_none()
        || item.size.is_none()
        || item.modified.is_none();
    if unknown {
        assert!(
            !item.problems.is_empty(),
            "unknown without a problem: {item:#?}"
        );
    }
}

/// A repo with a pushed `main`, so only later commits count as unpushed.
fn repo_with_remote(fake: &FakeHome, name: &str) -> PathBuf {
    let repo = fake.repo(name);
    let origin = fake.root().join(format!("{name}-origin.git"));
    fake.git(
        &fake.root(),
        &["init", "-q", "--bare", origin.to_str().unwrap()],
    );
    fake.git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    fake.git(&repo, &["push", "-q", "-u", "origin", "main"]);
    repo
}

fn add_commit(fake: &FakeHome, name: &str, dir: &Path) {
    fs::write(dir.join(name), format!("{name}\n")).unwrap();
    fake.git(dir, &["add", "-A"]);
    fake.git(dir, &["commit", "-q", "-m", name]);
}

fn commit_file(fake: &FakeHome, dir: &Path, name: &str, contents: &str) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
    fake.git(dir, &["add", "-A"]);
    fake.git(dir, &["commit", "-q", "-m", name]);
}

/// A newer mtime, so git can't trust the index's stat data and reads the file.
fn bump_mtime(path: &Path) {
    let later = filetime::FileTime::from_system_time(SystemTime::now() + Duration::from_secs(60));
    filetime::set_file_mtime(path, later).unwrap();
}

/// Changes the content but not the size (README is 10 bytes), with a newer mtime, so git can only
/// tell the file changed by reading it, which with a filter means running the clean filter.
fn same_size_edit(path: &Path) {
    fs::write(path, [2u8; 10]).unwrap();
    bump_mtime(path);
}

/// A path as a POSIX shell inside a script or git config value wants it (forward slashes on Windows).
fn sh_path(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

fn script(path: &Path, body: &str) -> PathBuf {
    support::write_script(path, body)
}

#[test]
fn linked_worktree_is_found_with_branch_and_unpushed_count() {
    let fake = FakeHome::new();
    let repo = repo_with_remote(&fake, "proj");
    let wt = fake.worktree(&repo, "wt", Some("codex/x"));
    add_commit(&fake, "a.txt", &wt);
    add_commit(&fake, "b.txt", &wt);

    let found = finder(&[&repo]).classify(&wt).expect("listed");
    assert_eq!(found.kind, Kind::Worktree);
    assert_eq!(found.branch.as_deref(), Some("codex/x"));
    assert_eq!(found.unpushed, Some(2));
    assert_eq!(found.markers, vec![AgentTag::Codex]);
    assert!(same_path(found.project.as_ref().unwrap(), &repo).unwrap());
    assert!(!found.detached);
    assert_eq!(found.dirty, Some(vec![]));
    assert_eq!(found.ignored_other, Some(vec![]));
    assert!(found.size.unwrap() > 0);
    assert!(found.problems.is_empty(), "{:?}", found.problems);

    let listed = list_worktrees(&git(), &repo).unwrap();
    assert_eq!(listed.len(), 2);
    assert!(same_path(&listed[0].path, &repo).unwrap());
    assert!(same_path(&listed[1].path, &wt).unwrap());
    assert_eq!(listed[1].branch.as_deref(), Some("codex/x"));
}

#[test]
fn dirty_files_lists_non_ignored_changes() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    fs::write(repo.join(".gitignore"), "x\n").unwrap();
    let wt = fake.worktree(&repo, "wt", Some("feature"));
    fs::write(wt.join("scratch.txt"), "x\n").unwrap();

    assert_eq!(dirty_files(&git(), &wt).unwrap(), paths(&["scratch.txt"]));
    let found = finder(&[&repo]).classify(&wt).expect("listed");
    assert_eq!(found.dirty, Some(paths(&["scratch.txt"])));
}

#[test]
fn detached_worktree_is_marked_detached() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", None);
    let found = finder(&[&repo]).classify(&wt).expect("listed");
    assert!(found.detached);
    assert_eq!(found.branch, None);
    assert!(found.head.is_some());
}

#[test]
fn main_checkout_is_never_a_candidate() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    fake.worktree(&repo, "wt", Some("x"));
    assert_eq!(finder(&[&repo]).classify(&repo), None);
}

#[test]
fn orphan_folder_in_worktrees_dir_is_found() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let orphan = repo.join(".codex-worktrees/old");
    fs::create_dir_all(&orphan).unwrap();
    fs::write(orphan.join("notes.txt"), "old\n").unwrap();
    fs::create_dir_all(orphan.join("src/node_modules/pkg")).unwrap();
    fs::write(orphan.join("src/node_modules/pkg/index.js"), "x\n").unwrap();
    fs::write(orphan.join("src/main.rs"), "fn main() {}\n").unwrap();
    let found = finder(&[&repo]).classify(&orphan).expect("listed");
    assert_eq!(found.kind, Kind::OrphanWorktree);
    assert!(same_path(found.project.as_ref().unwrap(), &repo).unwrap());
    assert_eq!(found.markers, vec![AgentTag::Codex]);
    assert!(found.problems.is_empty(), "{:?}", found.problems);
    // R17: nothing tracks an orphan's files, so every one is uncommitted work; build output isn't.
    assert_eq!(found.dirty, Some(paths(&["notes.txt", "src/main.rs"])));
    assert_eq!(found.ignored_other, Some(vec![]));
    assert_eq!(found.unpushed, Some(0));
    assert_eq!(found.has_stash, Some(false));
    assert_unknown_has_problem(&found);
}

#[test]
fn nested_repository_inside_an_orphan_makes_its_history_unknown() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let orphan = repo.join(".codex-worktrees/old");
    fs::create_dir_all(&orphan).unwrap();
    fs::write(orphan.join("notes.txt"), "old\n").unwrap();
    let nested = fake.repo("proj/.codex-worktrees/old/vendor/lib");
    let found = finder(&[&repo]).classify(&orphan).expect("listed");
    assert_eq!(found.kind, Kind::OrphanWorktree);
    // R18b: the nested repository may hold commits and stashes nobody has elsewhere.
    assert_eq!(found.unpushed, None);
    assert_eq!(found.has_stash, None);
    assert_eq!(found.ignored_other, None);
    assert!(
        found.has_problem("nested_repository"),
        "{:?}",
        found.problems
    );
    assert!(nested.join(".git").is_dir());
    assert_eq!(
        found.dirty,
        Some(paths(&[
            "notes.txt",
            "vendor/lib/.git",
            "vendor/lib/README.md"
        ]))
    );
    assert_unknown_has_problem(&found);
}

#[test]
fn orphan_git_file_naming_the_root_is_not_verified() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let orphan = repo.join(".worktrees/x");
    fs::create_dir_all(&orphan).unwrap();
    // Exactly enough `..` to land on the root, and far more than enough: neither may verify.
    let exact = orphan.components().count();
    for ups in [exact, 64] {
        let gitdir = format!("nonexist/{}", "../".repeat(ups));
        fs::write(orphan.join(".git"), format!("gitdir: {gitdir}\n")).unwrap();
        let found = finder(&[&repo]).classify(&orphan).expect("listed");
        assert_eq!(found.kind, Kind::OrphanWorktree);
        assert!(
            found.has_problem("worktree_unverified"),
            "{ups}: {:?}",
            found.problems
        );
        assert_eq!(found.dirty, None);
    }
}

#[test]
fn stray_file_in_worktree_records_is_not_unreadable() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    fs::create_dir_all(repo.join(".git/worktrees")).unwrap();
    fs::write(repo.join(".git/worktrees/.DS_Store"), "x").unwrap();
    let orphan = repo.join(".worktrees/old");
    fs::create_dir_all(&orphan).unwrap();
    let found = finder(&[&repo]).classify(&orphan).expect("listed");
    assert!(found.problems.is_empty(), "{:?}", found.problems);
}

#[test]
fn locked_worktree_needs_a_person() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fake.git(&repo, &["worktree", "lock", wt.to_str().unwrap()]);
    let item = inspect_worktree(&git(), &wt);
    assert!(item.has_problem("locked_worktree"), "{:?}", item.problems);
}

#[test]
fn non_utf8_paths_serialize() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    #[allow(unused_mut)]
    let mut item = inspect_worktree(&git(), &wt);
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let odd = PathBuf::from(std::ffi::OsStr::from_bytes(b"caf\xe9.txt"));
        item.dirty = Some(vec![odd.clone()]);
        item.project = Some(odd);
    }
    let json = serde_json::to_value(&item).expect("serializes");
    assert!(json["path"].is_object(), "{json}");
}

#[test]
fn worktree_whose_main_checkout_is_outside_scan_roots_is_not_anything() {
    let fake = FakeHome::new();
    let outside = fake.root().join("elsewhere/proj");
    fs::create_dir_all(&outside).unwrap();
    fake.git(&outside, &["init", "-q", "--initial-branch=main"]);
    commit_file(&fake, &outside, "README.md", "fake repo\n");
    let wt = fake.worktree(&outside, "tkt155-w20261208-d25", Some("x"));
    let inside = fake.repo("proj");
    assert_eq!(finder(&[&inside]).classify(&wt), None);
}

#[test]
fn git_failure_is_reported_as_problem_not_as_clean() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    // The branch now points at an object that does not exist, so rev-list and status cannot read it.
    fs::write(
        repo.join(".git/refs/heads/x"),
        "1111111111111111111111111111111111111111\n",
    )
    .unwrap();
    let found = finder(&[&repo]).classify(&wt).expect("still listed");
    assert!(!found.problems.is_empty(), "{found:#?}");
    assert_unknown_has_problem(&found);

    let ok = fake.repo("proj2");
    let wt2 = fake.worktree(&ok, "wt2", Some("y"));
    let found = finder(&[&ok]).classify(&wt2).expect("listed");
    assert!(found.problems.is_empty(), "{:?}", found.problems);
}

#[test]
fn sibling_worktree_own_filter_config_is_honoured() {
    let fake = FakeHome::new();
    let marker = fake.root().join("sibling-filter-ran");
    let filter = script(
        &fake.root().join("sibling-filter.sh"),
        &format!("touch '{}'\ncat", sh_path(&marker)),
    );
    let filter = sh_path(&filter);
    let repo = fake.repo("proj");
    commit_file(&fake, &repo, ".gitattributes", "* filter=evil\n");
    fake.git(&repo, &["config", "extensions.worktreeConfig", "true"]);
    let first = fake.worktree(&repo, "a-first", Some("one"));
    let second = fake.worktree(&repo, "b-second", Some("two"));
    fake.git(
        &second,
        &["config", "--worktree", "filter.evil.clean", &filter],
    );
    fake.git(
        &second,
        &["config", "--worktree", "filter.evil.process", &filter],
    );
    same_size_edit(&first.join("README.md"));
    same_size_edit(&second.join("README.md"));
    let _ = fs::remove_file(&marker);

    let finder = finder(&[&repo]);
    let first_item = finder.classify(&first).expect("first listed");
    let second_item = finder.classify(&second).expect("second listed");
    assert!(first_item.problems.is_empty(), "{:?}", first_item.problems);
    assert_eq!(first_item.dirty, Some(paths(&["README.md"])));
    assert!(
        second_item.has_problem("config_filters"),
        "{:?}",
        second_item.problems
    );
    assert_eq!(second_item.dirty, None);
    assert!(!marker.exists(), "filter ran");
}

/// The shared `.git/config` includes a filter definition only on the second worktree's branch.
/// Checking the first worktree must not make the second look safe.
#[test]
fn conditional_include_in_shared_config_is_honoured() {
    let fake = FakeHome::new();
    let marker = fake.root().join("include-filter-ran");
    let filter = script(
        &fake.root().join("include-filter.sh"),
        &format!("touch '{}'\ncat", sh_path(&marker)),
    );
    let filter = sh_path(&filter);
    let evil = fake.root().join("evil.gitconfig");
    let evil_arg = evil.to_str().unwrap();
    fake.git(
        &fake.root(),
        &["config", "--file", evil_arg, "filter.evil.clean", &filter],
    );
    fake.git(
        &fake.root(),
        &["config", "--file", evil_arg, "filter.evil.process", &filter],
    );

    let repo = fake.repo("proj");
    commit_file(&fake, &repo, ".gitattributes", "* filter=evil\n");
    let first = fake.worktree(&repo, "a-first", Some("one"));
    let second = fake.worktree(&repo, "b-second", Some("two"));
    fake.git(
        &repo,
        &["config", "includeIf.onbranch:two.path", &sh_path(&evil)],
    );
    same_size_edit(&first.join("README.md"));
    same_size_edit(&second.join("README.md"));
    let _ = fs::remove_file(&marker);

    let finder = finder(&[&repo]);
    let _ = finder.classify(&first);
    let second_item = finder.classify(&second).expect("second listed");
    assert!(
        second_item.has_problem("config_includes"),
        "{:?}",
        second_item.problems
    );
    assert_eq!(second_item.dirty, None);
    assert!(!marker.exists(), "filter ran");
}

#[test]
fn plain_include_is_not_inspected() {
    let fake = FakeHome::new();
    let harmless = fake.root().join("harmless.gitconfig");
    fake.git(
        &fake.root(),
        &[
            "config",
            "--file",
            harmless.to_str().unwrap(),
            "core.abbrev",
            "12",
        ],
    );
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fake.git(&repo, &["config", "include.path", &sh_path(&harmless)]);
    fs::write(wt.join("untracked.txt"), "new\n").unwrap();

    let item = finder(&[&repo]).classify(&wt).expect("listed");
    assert!(item.has_problem("config_includes"), "{:?}", item.problems);
    assert_eq!(item.dirty, None);
    let direct = inspect_worktree(&git(), &wt);
    assert!(
        direct.has_problem("config_includes"),
        "{:?}",
        direct.problems
    );
    assert_eq!(direct.dirty, None);
    assert!(dirty_files(&git(), &wt).is_err());
}

/// An include naming a FIFO makes every git command that reads config block in `open()`. The
/// runner's timeout turns that into a bounded failure, and so a refusal. If git does block past
/// the test's own limit, the test unblocks it itself so the suite can't hang.
#[cfg(unix)]
#[test]
fn include_of_a_fifo_is_refused_within_the_timeout() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::time::Instant;

    let fake = FakeHome::new();
    let fifo = fake.root().join("include.fifo");
    let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: plain system call with a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "proj/.worktrees/wt", Some("x"));
    // Writing config doesn't read includes.
    fake.git(&repo, &["config", "include.path", fifo.to_str().unwrap()]);
    let git = Git::at(git().executable(), Duration::from_secs(1)).unwrap();

    let start = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    let (repo2, wt2) = (repo.clone(), wt.clone());
    std::thread::spawn(move || {
        let classified = WorktreeFinder::new(git.clone(), vec![repo2]).classify(&wt2);
        let direct = inspect_worktree(&git, &wt2);
        let _ = tx.send((classified, direct));
    });
    let mut result = rx.recv_timeout(Duration::from_secs(60)).ok();
    if result.is_none() {
        // Each git blocked in open() on the FIFO returns once a writer opens and closes it.
        while result.is_none() {
            // SAFETY: plain system calls; the descriptor is closed right away.
            unsafe {
                let fd = libc::open(c_fifo.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK);
                if fd >= 0 {
                    libc::close(fd);
                }
            }
            result = rx.recv_timeout(Duration::from_millis(50)).ok();
        }
        panic!("git blocked on the FIFO include");
    }
    assert!(start.elapsed() < Duration::from_secs(60));
    let (classified, direct) = result.unwrap();
    // Refused: either not a leftover at all, or one with a problem; never a clean one.
    if let Some(item) = classified {
        assert!(!item.problems.is_empty(), "{item:#?}");
        assert_unknown_has_problem(&item);
    }
    assert!(!direct.problems.is_empty(), "{direct:#?}");
    assert_unknown_has_problem(&direct);
}

#[test]
fn assume_unchanged_file_is_reported() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fs::write(wt.join("README.md"), "edited by an agent\n").unwrap();
    fake.git(&wt, &["update-index", "--assume-unchanged", "README.md"]);
    let item = inspect_worktree(&git(), &wt);
    assert!(
        item.has_problem("hidden_index_entry"),
        "{:?}",
        item.problems
    );
    assert!(dirty_files(&git(), &wt).is_err());

    let skip = fake.worktree(&repo, "skip", Some("y"));
    fs::write(skip.join("README.md"), "edited by an agent\n").unwrap();
    fake.git(&skip, &["update-index", "--skip-worktree", "README.md"]);
    let item = inspect_worktree(&git(), &skip);
    assert!(
        item.has_problem("hidden_index_entry"),
        "{:?}",
        item.problems
    );
}

#[test]
fn info_exclude_cannot_hide_new_files() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fs::create_dir(wt.join("src")).unwrap();
    fs::write(wt.join("src/new.rs"), "fn main() {}\n").unwrap();
    // Comments and blank lines (git's own template) hide nothing.
    fs::write(repo.join(".git/info/exclude"), "# git ls-files\n\n#*.o\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert!(item.problems.is_empty(), "{:?}", item.problems);

    // `#` is a comment only in the first column: `  #x` is a pattern.
    fs::write(repo.join(".git/info/exclude"), "  #x\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert!(
        item.has_problem("hidden_by_settings"),
        "{:?}",
        item.problems
    );

    fs::write(repo.join(".git/info/exclude"), "src/new.rs\nsrc/\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert_eq!(item.dirty, Some(paths(&["src/new.rs"])));
    assert!(
        item.has_problem("hidden_by_settings"),
        "{:?}",
        item.problems
    );
    assert!(dirty_files(&git(), &wt).is_err());
}

#[test]
fn show_untracked_no_cannot_hide_new_files() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fake.git(&repo, &["config", "status.showUntrackedFiles", "no"]);
    fs::write(wt.join("new.txt"), "work\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert_eq!(item.dirty, Some(paths(&["new.txt"])));
    assert!(
        item.has_problem("hidden_by_settings"),
        "{:?}",
        item.problems
    );
}

#[test]
fn core_excludes_file_cannot_hide_new_files() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    let excludes = fake.root().join("excludes");
    fs::write(&excludes, "new.txt\n").unwrap();
    fake.git(
        &repo,
        &["config", "core.excludesFile", excludes.to_str().unwrap()],
    );
    fs::write(wt.join("new.txt"), "work\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert_eq!(item.dirty, Some(paths(&["new.txt"])));
    assert!(
        item.has_problem("hidden_by_settings"),
        "{:?}",
        item.problems
    );
}

#[test]
fn remote_ref_not_set_by_a_fetch_is_not_trusted() {
    let fake = FakeHome::new();
    let repo = repo_with_remote(&fake, "proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    add_commit(&fake, "a.txt", &wt);
    // A remote-tracking ref pointed at local work by hand: it would hide the commit.
    fake.git(&wt, &["update-ref", "refs/remotes/origin/x", "HEAD"]);
    let item = inspect_worktree(&git(), &wt);
    assert!(
        item.has_problem("unverified_remote_ref"),
        "{:?}",
        item.problems
    );

    // Refs of a remote with no URL hold nothing back.
    let other = fake.worktree(&repo, "other", Some("y"));
    add_commit(&fake, "b.txt", &other);
    fake.git(&other, &["update-ref", "refs/remotes/stray/y", "HEAD"]);
    let item = inspect_worktree(&git(), &other);
    assert_eq!(item.unpushed, Some(1));
}

#[test]
fn fresh_clone_remote_refs_without_reflog_are_trusted() {
    let fake = FakeHome::new();
    let origin = repo_with_remote(&fake, "proj");
    fake.git(&origin, &["checkout", "-q", "-b", "feature"]);
    add_commit(&fake, "f.txt", &origin);
    fake.git(&origin, &["push", "-q", "origin", "feature"]);
    let bare = fake.root().join("proj-origin.git");
    let clone = fake.home().join("clone");
    fake.git(
        &fake.home(),
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    // clone packs the remote-tracking refs and writes no reflog for them.
    let packed = fs::read_to_string(clone.join(".git/packed-refs")).unwrap();
    assert!(packed.contains("refs/remotes/origin/feature"), "{packed}");
    assert!(!clone.join(".git/logs/refs/remotes/origin/feature").exists());

    let wt = fake.worktree(&clone, "wt", Some("x"));
    add_commit(&fake, "local.txt", &wt);
    let item = inspect_worktree(&git(), &wt);
    assert!(item.problems.is_empty(), "{:?}", item.problems);
    assert_eq!(item.unpushed, Some(1));
}

#[test]
fn remote_ref_from_a_real_fetch_is_trusted() {
    let fake = FakeHome::new();
    let repo = repo_with_remote(&fake, "proj");
    let origin = fake.root().join("proj-origin.git");
    // Someone else pushes a branch; a real fetch brings it in.
    let other = fake.root().join("other");
    fake.git(
        &fake.root(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    fake.git(&other, &["checkout", "-q", "-b", "shared"]);
    add_commit(&fake, "c.txt", &other);
    fake.git(&other, &["push", "-q", "origin", "shared"]);
    fake.git(&repo, &["fetch", "-q", "origin"]);

    let wt = fake.worktree(&repo, "wt", Some("x"));
    let item = inspect_worktree(&git(), &wt);
    assert!(item.problems.is_empty(), "{:?}", item.problems);
    assert_eq!(item.unpushed, Some(0));
}

/// A reftable repository with a pushed `main` (git keeps its reflogs inside the table), or `None`
/// when this git can't make one.
fn reftable_repo_with_remote(fake: &FakeHome, name: &str) -> Option<PathBuf> {
    let repo = fake.home().join(name);
    fs::create_dir_all(&repo).unwrap();
    let made = fake.git_unchecked(
        &repo,
        &[
            "init",
            "-q",
            "--initial-branch=main",
            "--ref-format=reftable",
        ],
    );
    if !made.status.success() {
        eprintln!("skipped: this git can't make reftable repositories");
        return None;
    }
    commit_file(fake, &repo, "README.md", "fake repo\n");
    assert!(repo.join(".git/reftable").is_dir());
    let origin = fake.root().join(format!("{name}-origin.git"));
    fake.git(
        &fake.root(),
        &["init", "-q", "--bare", origin.to_str().unwrap()],
    );
    fake.git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    fake.git(&repo, &["push", "-q", "-u", "origin", "main"]);
    Some(repo)
}

#[test]
fn reftable_remote_ref_moved_by_update_ref_is_not_trusted() {
    let fake = FakeHome::new();
    let Some(repo) = reftable_repo_with_remote(&fake, "proj") else {
        return;
    };
    let wt = fake.worktree(&repo, "wt", Some("x"));
    add_commit(&fake, "a.txt", &wt);
    fake.git(&wt, &["update-ref", "refs/remotes/origin/x", "HEAD"]);
    let item = inspect_worktree(&git(), &wt);
    assert_eq!(item.unpushed, Some(0));
    assert!(
        item.has_problem("unverified_remote_ref"),
        "{:?}",
        item.problems
    );
}

#[test]
fn reftable_remote_ref_from_a_real_fetch_is_trusted() {
    let fake = FakeHome::new();
    let Some(repo) = reftable_repo_with_remote(&fake, "proj") else {
        return;
    };
    let origin = fake.root().join("proj-origin.git");
    let other = fake.root().join("other");
    fake.git(
        &fake.root(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    fake.git(&other, &["checkout", "-q", "-b", "shared"]);
    add_commit(&fake, "c.txt", &other);
    fake.git(&other, &["push", "-q", "origin", "shared"]);
    fake.git(&repo, &["fetch", "-q", "origin"]);

    let wt = fake.worktree(&repo, "wt", Some("x"));
    add_commit(&fake, "local.txt", &wt);
    let item = inspect_worktree(&git(), &wt);
    assert!(item.problems.is_empty(), "{:?}", item.problems);
    assert_eq!(item.unpushed, Some(1));
}

#[test]
fn worktree_config_cannot_change_how_refs_are_read() {
    let fake = FakeHome::new();
    let Some(repo) = reftable_repo_with_remote(&fake, "proj") else {
        return;
    };
    let wt = fake.worktree(&repo, "wt", Some("x"));
    add_commit(&fake, "a.txt", &wt);
    fake.git(&repo, &["config", "extensions.worktreeConfig", "true"]);
    fake.git(
        &wt,
        &["config", "--worktree", "extensions.refStorage", "files"],
    );
    // extensions.worktreeConfig alone, with nothing set per worktree, is fine.
    let clean = fake.worktree(&repo, "clean", Some("y"));
    let item = inspect_worktree(&git(), &clean);
    assert!(item.problems.is_empty(), "{:?}", item.problems);

    fake.git(&wt, &["update-ref", "refs/remotes/origin/x", "HEAD"]);
    let item = inspect_worktree(&git(), &wt);
    assert_eq!(item.unpushed, Some(0));
    let problem = item
        .problems
        .iter()
        .find(|p| p.code == "unverified_remote_ref")
        .unwrap_or_else(|| panic!("{:?}", item.problems));
    assert!(
        problem.text.contains("extensions.refstorage"),
        "{problem:?}"
    );
}

#[test]
fn worktree_config_that_cannot_be_listed_is_not_clean() {
    let fake = FakeHome::new();
    let repo = repo_with_remote(&fake, "proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fake.git(&repo, &["config", "extensions.worktreeConfig", "true"]);
    // No config.worktree yet: git fails to list it, and that only means it has no entries.
    let item = inspect_worktree(&git(), &wt);
    assert!(item.problems.is_empty(), "{:?}", item.problems);

    // One that is there but can't be parsed is not "no entries".
    fake.git(&wt, &["config", "--worktree", "some.key", "value"]);
    let own = repo.join(".git/worktrees/wt/config.worktree");
    assert!(own.is_file());
    fs::write(&own, "[extensions\n").unwrap();
    let problem = dirty_files(&git(), &wt).expect_err("not clean");
    assert_eq!(problem.code, "config_unreadable", "{problem:?}");
    // The whole item: git can't list the worktrees either, so it is refused even earlier.
    let item = inspect_worktree(&git(), &wt);
    assert!(!item.problems.is_empty(), "{item:#?}");
    assert_unknown_has_problem(&item);
}

#[test]
fn reftable_remote_ref_made_without_a_reflog_is_accepted() {
    let fake = FakeHome::new();
    let Some(repo) = reftable_repo_with_remote(&fake, "proj") else {
        return;
    };
    let wt = fake.worktree(&repo, "wt", Some("x"));
    add_commit(&fake, "a.txt", &wt);
    // The known residual (R16b): a ref with no reflog entry is accepted.
    fake.git(
        &wt,
        &[
            "-c",
            "core.logAllRefUpdates=false",
            "update-ref",
            "refs/remotes/origin/x",
            "HEAD",
        ],
    );
    let item = inspect_worktree(&git(), &wt);
    assert!(item.problems.is_empty(), "{:?}", item.problems);
    assert_eq!(item.unpushed, Some(0));
}

#[test]
fn unknown_ref_storage_is_not_trusted() {
    let fake = FakeHome::new();
    let repo = repo_with_remote(&fake, "proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    // Written into the config file directly. Current git refuses formats it doesn't know (so
    // every git run fails); the scan's own check refuses them too. Either way: not clean.
    let config = repo.join(".git/config");
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str("[extensions]\n\trefStorage = tables-of-the-future\n");
    fs::write(&config, text).unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert!(!item.problems.is_empty(), "{item:#?}");
    assert_unknown_has_problem(&item);
}

#[test]
fn fetched_ref_changed_by_hand_is_not_trusted() {
    let fake = FakeHome::new();
    let repo = repo_with_remote(&fake, "proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    add_commit(&fake, "a.txt", &wt);
    // origin/main has a reflog from the push; its value is then rewritten without a log entry.
    let head = fake.git_stdout(&wt, &["rev-parse", "HEAD"]);
    let loose = repo.join(".git/refs/remotes/origin/main");
    assert!(repo.join(".git/logs/refs/remotes/origin/main").exists());
    fake.git(&repo, &["pack-refs", "--all"]);
    let packed = repo.join(".git/packed-refs");
    let text = fs::read_to_string(&packed).unwrap();
    let rewritten: String = text
        .lines()
        .map(|l| {
            if l.ends_with(" refs/remotes/origin/main") {
                format!("{head} refs/remotes/origin/main\n")
            } else {
                format!("{l}\n")
            }
        })
        .collect();
    assert_ne!(text, rewritten);
    fs::write(&packed, rewritten).unwrap();
    assert!(!loose.exists());
    let item = inspect_worktree(&git(), &wt);
    assert!(
        item.has_problem("unverified_remote_ref"),
        "{:?}",
        item.problems
    );
}

#[test]
fn locally_changed_gitignore_needs_a_person() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    commit_file(&fake, &repo, ".gitignore", "node_modules/\n");
    let edited = fake.worktree(&repo, "edited", Some("x"));
    fs::write(edited.join(".gitignore"), "node_modules/\n*.rs\n").unwrap();
    let item = inspect_worktree(&git(), &edited);
    assert!(item.has_problem("gitignore_changed"), "{:?}", item.problems);

    let added = fake.worktree(&repo, "added", Some("y"));
    fs::create_dir(added.join("src")).unwrap();
    fs::write(added.join("src/.gitignore"), "*\n").unwrap();
    let item = inspect_worktree(&git(), &added);
    assert!(item.has_problem("gitignore_changed"), "{:?}", item.problems);

    // Committed on this branch but on no remote: still not the rules anyone agreed to.
    let committed = fake.worktree(&repo, "committed", Some("z"));
    commit_file(&fake, &committed, ".gitignore", "node_modules/\nsecret/\n");
    let item = inspect_worktree(&git(), &committed);
    assert!(
        item.has_problem("gitignore_unpushed"),
        "{:?}",
        item.problems
    );
}

#[test]
fn crlf_gitignore_matches_after_normalising() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    commit_file(&fake, &repo, ".gitignore", "node_modules/\n.env\n");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fs::write(wt.join(".gitignore"), "node_modules/\r\n.env\r\n").unwrap();
    bump_mtime(&wt.join(".gitignore"));
    // A tool's own cache `.gitignore`, written with Windows line endings.
    fs::create_dir(wt.join(".ruff_cache")).unwrap();
    fs::write(
        wt.join(".ruff_cache/.gitignore"),
        "# Automatically created by ruff.\r\n*\r\n",
    )
    .unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert!(
        !item.has_problem("gitignore_changed"),
        "{:?}",
        item.problems
    );
    assert_eq!(item.ignored_other, Some(vec![]));

    // A real change with Windows line endings is still a change.
    let changed = fake.worktree(&repo, "changed", Some("y"));
    fs::write(
        changed.join(".gitignore"),
        "node_modules/\r\n.env\r\n*.rs\r\n",
    )
    .unwrap();
    let item = inspect_worktree(&git(), &changed);
    assert!(item.has_problem("gitignore_changed"), "{:?}", item.problems);
}

#[test]
fn ignored_env_file_is_listed_as_not_rebuildable() {
    let fake = FakeHome::new();
    let repo = repo_with_remote(&fake, "proj");
    commit_file(&fake, &repo, ".gitignore", ".env\nnode_modules/\n*.log\n");
    fake.git(&repo, &["push", "-q", "origin", "main"]);
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fs::write(wt.join(".env"), "TOKEN=secret\n").unwrap();
    fs::create_dir_all(wt.join("node_modules/left-pad")).unwrap();
    fs::write(wt.join("node_modules/left-pad/index.js"), "x\n").unwrap();
    fs::create_dir_all(wt.join("web/node_modules")).unwrap();
    fs::write(wt.join("web/node_modules/a.js"), "x\n").unwrap();
    fs::write(wt.join("debug.log"), "x\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert_eq!(item.ignored_other, Some(paths(&[".env", "debug.log"])));
    assert_eq!(item.dirty, Some(vec![]));
    assert!(item.problems.is_empty(), "{:?}", item.problems);
}

#[test]
fn old_git_marks_items_git_too_old() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    let orphan_like = fake.worktree(&repo, "proj/.worktrees/agent", Some("y"));
    let old = git().with_caps(GitCaps {
        version: (2, 39, 5),
        attr_source: false,
    });
    let direct = inspect_worktree(&old, &wt);
    assert!(direct.has_problem("git_too_old"), "{:?}", direct.problems);
    assert_unknown_has_problem(&direct);
    let finder = WorktreeFinder::new(old, vec![repo.clone()]);
    let listed = finder
        .classify(&orphan_like)
        .expect("listed, with a problem");
    assert!(listed.has_problem("git_too_old"), "{:?}", listed.problems);
    assert_unknown_has_problem(&listed);
}

/// Review Focus 3: each state gives correct data or a problem, never a clean answer by mistake.
#[test]
fn unusual_repo_states_are_never_clean() {
    let fake = FakeHome::new();

    // Rebase stopped on a conflict.
    let repo = fake.repo("rebasing");
    let wt = fake.worktree(&repo, "rebasing-wt", Some("topic"));
    commit_file(&fake, &wt, "README.md", "topic side\n");
    commit_file(&fake, &repo, "README.md", "main side\n");
    let out = fake.git_unchecked(&wt, &["rebase", "main"]);
    assert!(!out.status.success(), "expected a conflict");
    let item = inspect_worktree(&git(), &wt);
    assert!(
        item.has_problem("operation_in_progress"),
        "{:?}",
        item.problems
    );
    assert!(
        item.dirty
            .as_ref()
            .is_some_and(|d| d.contains(&PathBuf::from("README.md"))),
        "{item:#?}"
    );
    assert_unknown_has_problem(&item);

    // Shallow clone: git answers correctly.
    let origin = fake.repo("origin");
    add_commit(&fake, "second.txt", &origin);
    let shallow = fake.home().join("shallow");
    let url = format!("file://{}", sh_path(&origin));
    let url = if url.starts_with("file:///") {
        url
    } else {
        url.replacen("file://", "file:///", 1)
    };
    fake.git(
        &fake.home(),
        &[
            "clone",
            "-q",
            "--depth",
            "1",
            &url,
            shallow.to_str().unwrap(),
        ],
    );
    let wt = fake.worktree(&shallow, "shallow-wt", Some("topic"));
    add_commit(&fake, "local.txt", &wt);
    fs::write(wt.join("new.txt"), "work\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert_eq!(item.unpushed, Some(1), "{item:#?}");
    assert_eq!(item.dirty, Some(paths(&["new.txt"])));
    assert!(item.problems.is_empty(), "{:?}", item.problems);

    // Sparse checkout: files outside the cone are skip-worktree entries, which hide changes.
    let repo = fake.repo("sparse");
    commit_file(&fake, &repo, "sub/kept.txt", "kept\n");
    commit_file(&fake, &repo, "other/hidden.txt", "hidden\n");
    let wt = fake.worktree(&repo, "sparse-wt", Some("topic"));
    fake.git(&wt, &["sparse-checkout", "set", "sub"]);
    let item = inspect_worktree(&git(), &wt);
    assert!(
        item.has_problem("hidden_index_entry"),
        "{:?}",
        item.problems
    );
    assert_unknown_has_problem(&item);

    // SHA-256 repository: git answers correctly.
    let repo = fake.home().join("sha256");
    fs::create_dir(&repo).unwrap();
    fake.git(
        &repo,
        &[
            "init",
            "-q",
            "--object-format=sha256",
            "--initial-branch=main",
        ],
    );
    commit_file(&fake, &repo, "README.md", "fake repo\n");
    let wt = fake.worktree(&repo, "sha256-wt", Some("topic"));
    add_commit(&fake, "local.txt", &wt);
    fs::write(wt.join("new.txt"), "work\n").unwrap();
    let found = finder(&[&repo]).classify(&wt).expect("listed");
    assert_eq!(found.kind, Kind::Worktree);
    assert_eq!(found.head.as_ref().map(String::len), Some(64), "{found:#?}");
    // No remote: every commit counts.
    assert_eq!(found.unpushed, Some(2));
    assert_eq!(found.dirty, Some(paths(&["new.txt"])));
    assert!(found.problems.is_empty(), "{:?}", found.problems);
}

#[test]
fn ignored_file_inside_a_tracked_build_folder_is_listed() {
    let fake = FakeHome::new();
    let repo = repo_with_remote(&fake, "proj");
    commit_file(&fake, &repo, "build/Makefile", "all:\n");
    commit_file(&fake, &repo, ".gitignore", "*.env\n");
    fake.git(&repo, &["push", "-q", "origin", "main"]);
    let wt = fake.worktree(&repo, "wt", Some("x"));
    // git lists it by name, since `build/` is not wholly ignored: design rule 3 keeps it.
    fs::write(wt.join("build/prod.env"), "SECRET=1\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert_eq!(item.ignored_other, Some(paths(&["build/prod.env"])));
    assert!(item.needs_person());
    fs::write(wt.join("top.env"), "SECRET=1\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert_eq!(
        item.ignored_other,
        Some(paths(&["build/prod.env", "top.env"]))
    );
}

#[test]
fn ignored_files_in_a_partly_tracked_node_modules_are_listed() {
    let fake = FakeHome::new();
    let repo = repo_with_remote(&fake, "proj");
    commit_file(&fake, &repo, "node_modules/vendored/index.js", "x\n");
    commit_file(&fake, &repo, ".gitignore", "*.log\n");
    fake.git(&repo, &["push", "-q", "origin", "main"]);
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fs::write(wt.join("node_modules/vendored/debug.log"), "x\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert_eq!(
        item.ignored_other,
        Some(paths(&["node_modules/vendored/debug.log"]))
    );
}

#[test]
fn wholly_ignored_build_folders_are_still_left_out() {
    let fake = FakeHome::new();
    let repo = repo_with_remote(&fake, "proj");
    commit_file(&fake, &repo, ".gitignore", "node_modules/\ntarget\n");
    fake.git(&repo, &["push", "-q", "origin", "main"]);
    let wt = fake.worktree(&repo, "wt", Some("x"));
    for file in [
        "node_modules/a/index.js",
        "web/node_modules/b.js",
        "target/debug/app",
        "crates/x/target/out.o",
    ] {
        let path = wt.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x\n").unwrap();
    }
    // A tool cache ignores itself from the inside: git lists the folder and its files too.
    fs::create_dir_all(wt.join(".ruff_cache/0.1")).unwrap();
    fs::write(
        wt.join(".ruff_cache/.gitignore"),
        "# Automatically created by ruff.\n*\n",
    )
    .unwrap();
    fs::write(wt.join(".ruff_cache/0.1/entry"), "x\n").unwrap();
    fs::write(wt.join(".ruff_cache/CACHEDIR.TAG"), "x\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert_eq!(item.ignored_other, Some(vec![]), "{item:#?}");
    assert!(item.problems.is_empty(), "{:?}", item.problems);
}

#[test]
fn worktree_git_cannot_list_has_unknown_stash() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    let old = git().with_caps(GitCaps {
        version: (2, 39, 5),
        attr_source: false,
    });
    let item = inspect_worktree(&old, &wt);
    assert_eq!(item.has_stash, None, "{item:#?}");
    // A folder git doesn't list as a linked worktree (the main checkout) is unknown too.
    let main = inspect_worktree(&git(), &repo);
    assert!(
        main.has_problem("worktree_unverified"),
        "{:?}",
        main.problems
    );
    assert_eq!(main.has_stash, None);
    // A verified linked worktree loses no stash.
    let listed = inspect_worktree(&git(), &wt);
    assert_eq!(listed.has_stash, Some(false));
}

#[test]
fn external_diff_in_config_is_refused() {
    let fake = FakeHome::new();
    let repo = repo_with_remote(&fake, "proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fake.git(&repo, &["config", "diff.external", "/bin/false"]);
    let item = inspect_worktree(&git(), &wt);
    assert!(item.has_problem("config_commands"), "{:?}", item.problems);
    assert_eq!(item.dirty, None);
}

/// The `git clone --bare` + `git worktree add` layout: the shared config says `core.bare = true`,
/// which git ignores in a linked worktree, so the worktree reads itself and its work is listed.
#[test]
fn worktree_of_a_bare_repository_is_inspected() {
    let fake = FakeHome::new();
    let source = fake.repo("source");
    let bare = fake.root().join("proj.git");
    fake.git(
        &fake.root(),
        &[
            "clone",
            "-q",
            "--bare",
            source.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    assert_eq!(
        fake.git_stdout(&bare, &["config", "--local", "core.bare"]),
        "true"
    );
    let wt = fake.home().join("wt");
    fake.git(
        &bare,
        &["worktree", "add", "-q", "-b", "x", wt.to_str().unwrap()],
    );
    fs::write(wt.join("unsaved.txt"), "only copy\n").unwrap();
    let item = inspect_worktree(&git(), &wt);
    assert!(
        !item
            .problems
            .iter()
            .any(|p| p.code == "worktree_redirected"),
        "{:?}",
        item.problems
    );
    assert_eq!(item.dirty, Some(paths(&["unsaved.txt"])), "{item:#?}");
    assert_eq!(item.ignored_other, Some(vec![]), "{item:#?}");

    // Its own `config.worktree` still counts.
    fake.git(&bare, &["config", "extensions.worktreeConfig", "true"]);
    fake.git(&wt, &["config", "--worktree", "core.bare", "true"]);
    let item = inspect_worktree(&git(), &wt);
    assert!(
        item.problems
            .iter()
            .any(|p| p.code == "worktree_redirected"),
        "{:?}",
        item.problems
    );
    assert_eq!(item.dirty, None);
}

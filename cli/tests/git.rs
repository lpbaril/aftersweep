//! The hardened git runner: ported from `AgentLeftoverDetectorTests.swift` plus the new rules of
//! design rule 1. Every "never run" test also runs the plain test git as a control, to prove the
//! planted program really would have run without the hardening.

mod support;

use aftersweep_core::git::{Git, GitCaps, GitOutput, nul_fields};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};
use support::FakeHome;

fn git() -> Git {
    Git::find().expect("find git")
}

fn run(git: &Git, dir: &Path, args: &[&str]) -> GitOutput {
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    git.run(&args, dir)
}

/// A path as a POSIX shell inside a script or git config value wants it (forward slashes on Windows).
fn sh_path(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

/// Writes an executable shell script.
fn script(path: &Path, body: &str) -> PathBuf {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    path.to_path_buf()
}

/// Changes the content but not the size (README is 10 bytes), with a newer mtime, so git can only
/// tell the file changed by reading it, which with a filter means running the clean filter.
fn same_size_edit(path: &Path) {
    fs::write(path, [2u8; 10]).unwrap();
    let later = filetime::FileTime::from_system_time(SystemTime::now() + Duration::from_secs(60));
    filetime::set_file_mtime(path, later).unwrap();
}

/// Runs `body` on another thread and gives up after `limit`, so a hang fails the test instead of the suite.
#[cfg(unix)]
fn bounded<T: Send + 'static>(
    limit: Duration,
    body: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(body());
    });
    rx.recv_timeout(limit).ok()
}

#[test]
fn repo_config_cannot_run_commands_during_scan() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    let fsmonitor_marker = fake.root().join("fsmonitor-ran");
    let hook_marker = fake.root().join("hook-ran");
    let fsmonitor = script(
        &fake.root().join("fsmonitor.sh"),
        &format!("touch '{}'", sh_path(&fsmonitor_marker)),
    );
    let hooks = fake.root().join("hooks");
    fs::create_dir(&hooks).unwrap();
    script(
        &hooks.join("post-index-change"),
        &format!("touch '{}'", sh_path(&hook_marker)),
    );
    fake.git(&repo, &["config", "core.fsmonitor", &sh_path(&fsmonitor)]);
    fake.git(&repo, &["config", "core.hooksPath", &sh_path(&hooks)]);
    // A newer mtime makes status refresh the index, which is when git would write it and run the hook.
    for dir in [&repo, &wt] {
        let later =
            filetime::FileTime::from_system_time(SystemTime::now() + Duration::from_secs(60));
        filetime::set_file_mtime(dir.join("README.md"), later).unwrap();
    }

    let git = git();
    for dir in [&repo, &wt] {
        let out = run(&git, dir, &["status", "--porcelain=v2", "-z"]);
        assert!(out.ok(), "{}", out.err);
    }
    // `status` never writes the index (no optional locks), so it can't fire the hook anyway; a
    // command that does write it shows the hooks folder itself is switched off.
    let out = run(&git, &repo, &["update-index", "-q", "--refresh"]);
    assert!(out.ok(), "{}", out.err);
    assert!(!fsmonitor_marker.exists(), "fsmonitor ran");
    assert!(!hook_marker.exists(), "hook ran");

    // Control: the plain git runs both.
    fake.git_unchecked(&wt, &["status", "--porcelain"]);
    assert!(
        fsmonitor_marker.exists(),
        "control: plain git did not run the fsmonitor"
    );
    assert!(
        hook_marker.exists(),
        "control: plain git did not run the hook"
    );
}

#[test]
fn repo_filter_drivers_are_never_run() {
    let fake = FakeHome::new();
    let marker = fake.root().join("filter-ran");
    let filter = script(
        &fake.root().join("filter.sh"),
        &format!("touch '{}'\ncat", sh_path(&marker)),
    );
    let filter = sh_path(&filter);

    let repo = fake.repo("proj");
    fs::write(repo.join(".gitattributes"), "* filter=evil\n").unwrap();
    fake.git(&repo, &["add", "-A"]);
    fake.git(&repo, &["commit", "-q", "-m", "attrs"]);
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fake.git(&repo, &["config", "filter.evil.clean", &filter]);
    fake.git(&repo, &["config", "filter.evil.process", &filter]);
    same_size_edit(&wt.join("README.md"));

    let clone = fake.repo("task-checkout");
    fs::write(clone.join(".gitattributes"), "* filter=evil\n").unwrap();
    fake.git(&clone, &["add", "-A"]);
    fake.git(&clone, &["commit", "-q", "-m", "attrs"]);
    fake.git(&clone, &["config", "filter.evil.clean", &filter]);
    same_size_edit(&clone.join("README.md"));
    let _ = fs::remove_file(&marker);

    let git = git();
    for dir in [&wt, &clone] {
        let out = run(&git, dir, &["status", "--porcelain=v2", "-z"]);
        assert!(out.ok(), "{}", out.err);
        // git read the file itself (no filter) and saw the edit.
        let changed = nul_fields(&out.out)
            .iter()
            .any(|f| f.starts_with(b"1 .M") && f.ends_with(b" README.md"));
        assert!(changed, "{}", String::from_utf8_lossy(&out.out));
        let out = run(&git, dir, &["diff-files", "--name-only", "-z"]);
        assert!(out.ok(), "{}", out.err);
    }
    assert!(!marker.exists(), "filter ran");

    // Control: the plain git runs the filter.
    fake.git_unchecked(&clone, &["status", "--porcelain"]);
    assert!(marker.exists(), "control: plain git did not run the filter");
}

#[cfg(unix)]
#[test]
fn git_that_sleeps_past_the_timeout_fails() {
    let fake = FakeHome::new();
    let slow = script(&fake.root().join("slow-git"), "exec sleep 20");
    let root = fake.root();
    let start = std::time::Instant::now();
    let result = bounded(Duration::from_secs(10), move || {
        let git = Git::at(&slow, Duration::from_millis(500)).unwrap();
        run(&git, &root, &["status"])
    })
    .expect("Git::run did not return");
    assert!(!result.ok());
    assert!(result.timed_out);
    assert_ne!(result.status, Some(0));
    assert!(result.err.contains("git timed out"), "{}", result.err);
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
}

/// git exits (killed) but a child it started keeps the output pipe open: still bounded.
#[cfg(unix)]
#[test]
fn child_holding_the_pipe_open_is_bounded() {
    let fake = FakeHome::new();
    let slow = script(&fake.root().join("slow-git-child"), "sleep 20\nexit 0");
    let root = fake.root();
    let result = bounded(Duration::from_secs(10), move || {
        let git = Git::at(&slow, Duration::from_millis(500)).unwrap();
        run(&git, &root, &["status"])
    })
    .expect("Git::run did not return");
    assert!(!result.ok());
    assert!(result.timed_out);
    assert!(result.err.contains("git timed out"), "{}", result.err);
}

/// Runner level: a git that answers `worktree list` but hangs on everything else gives a failed,
/// timed-out result for the hanging command, never an empty successful answer.
#[cfg(unix)]
#[test]
fn timed_out_git_is_a_git_problem_never_clean() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "proj/.worktrees/wt", Some("x"));
    let real = git();
    let real = sh_path(real.executable());
    let picky = script(
        &fake.root().join("picky-git"),
        &format!(
            "for a in \"$@\"; do [ \"$a\" = worktree ] && exec '{real}' \"$@\"; \
             [ \"$a\" = version ] && exec '{real}' \"$@\"; done\nexec sleep 20"
        ),
    );
    let result = bounded(Duration::from_secs(60), move || {
        let git = Git::at(&picky, Duration::from_millis(500)).unwrap();
        let list = run(&git, &wt, &["worktree", "list", "--porcelain", "-z"]);
        let status = run(&git, &wt, &["status", "--porcelain=v2", "-z"]);
        (list, status)
    });
    let (list, status) = result.expect("Git::run did not return");
    assert!(list.ok(), "{}", list.err);
    assert!(!status.ok(), "a hung status must not read as clean");
    assert!(status.timed_out);
    assert!(status.err.contains("git timed out"), "{}", status.err);
}

#[test]
fn bare_repository_is_never_found_implicitly() {
    let fake = FakeHome::new();
    let bare = fake.root().join("planted.git");
    fake.git(
        &fake.root(),
        &["init", "-q", "--bare", bare.to_str().unwrap()],
    );
    let git = git();
    assert!(!run(&git, &bare, &["rev-parse", "--git-dir"]).ok());
    let explicit = run(
        &git,
        &fake.root(),
        &[
            "--git-dir",
            bare.to_str().unwrap(),
            "rev-parse",
            "--git-dir",
        ],
    );
    assert!(explicit.ok(), "{}", explicit.err);

    // Control: the plain git finds it.
    assert!(
        fake.git_unchecked(&bare, &["rev-parse", "--git-dir"])
            .status
            .success()
    );
}

/// Every file under the repository's object store, so a lazy fetch (a new pack) would show.
fn object_files(git_dir: &Path) -> BTreeSet<PathBuf> {
    fn walk(dir: &Path, found: &mut BTreeSet<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, found);
            } else {
                found.insert(path);
            }
        }
    }
    let mut found = BTreeSet::new();
    walk(&git_dir.join("objects"), &mut found);
    found
}

fn file_url(path: &Path) -> String {
    let path = sh_path(path);
    if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("file:///{path}")
    }
}

fn mentions_fetch(err: &str) -> bool {
    let err = err.to_lowercase();
    ["fetch", "promisor", "remote", "transport"]
        .iter()
        .any(|w| err.contains(w))
}

#[test]
fn partial_clone_never_fetches() {
    let fake = FakeHome::new();
    let origin = fake.repo("origin");
    fs::write(origin.join("a.txt"), "aaa\n").unwrap();
    fs::write(origin.join("b.txt"), "bbb\n").unwrap();
    fake.git(&origin, &["add", "-A"]);
    fake.git(&origin, &["commit", "-q", "-m", "two files"]);
    fake.git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    let a = fake.git_stdout(&origin, &["rev-parse", "HEAD:a.txt"]);
    let b = fake.git_stdout(&origin, &["rev-parse", "HEAD:b.txt"]);
    let clone = fake.root().join("clone");
    fake.git(
        &fake.root(),
        &[
            "clone",
            "-q",
            "--no-checkout",
            "--filter=blob:none",
            &file_url(&origin),
            clone.to_str().unwrap(),
        ],
    );
    let git_dir = clone.join(".git");
    let git = git();

    // The origin is still there, so only the hardening stops a fetch.
    let before = object_files(&git_dir);
    let out = run(&git, &clone, &["cat-file", "-p", &a]);
    assert!(!out.ok(), "the missing blob was read");
    assert!(!mentions_fetch(&out.err), "{}", out.err);
    assert_eq!(object_files(&git_dir), before, "a new object appeared");

    // Control: the plain git fetches a missing blob lazily.
    let control = fake.git_unchecked(&clone, &["cat-file", "-p", &b]);
    assert!(control.status.success(), "control: plain git did not fetch");
    assert_eq!(control.stdout, b"bbb\n");
    let after_control = object_files(&git_dir);
    assert_ne!(after_control, before, "control: no new object");

    // With the origin gone too.
    fs::remove_dir_all(&origin).unwrap();
    let out = run(&git, &clone, &["cat-file", "-p", &a]);
    assert!(!out.ok(), "the missing blob was read");
    assert!(!mentions_fetch(&out.err), "{}", out.err);
    assert_eq!(
        object_files(&git_dir),
        after_control,
        "a new object appeared"
    );
}

const ENV_CHILD: &str = "AFTERSWEEP_TEST_ENV_CHILD_REPO";

/// `GIT_DIR` and `GIT_WORK_TREE` set in the parent are ignored. Setting them in this test process
/// would disturb the tests running beside it, so the test reruns itself in a child process.
#[test]
fn env_git_variables_are_stripped() {
    if let Some(repo) = std::env::var_os(ENV_CHILD) {
        let repo = PathBuf::from(repo);
        // Control: the plain git (inheriting this environment) follows GIT_DIR elsewhere.
        let control = Command::new("git")
            .args(["rev-parse", "--absolute-git-dir"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(control.status.success());
        let control_dir = PathBuf::from(String::from_utf8(control.stdout).unwrap().trim());
        assert_ne!(
            fs::canonicalize(control_dir).unwrap(),
            fs::canonicalize(repo.join(".git")).unwrap(),
            "control: GIT_DIR was not followed"
        );

        let out = run(&git(), &repo, &["rev-parse", "--absolute-git-dir"]);
        assert!(out.ok(), "{}", out.err);
        let found = PathBuf::from(String::from_utf8(out.out).unwrap().trim());
        assert_eq!(
            fs::canonicalize(found).unwrap(),
            fs::canonicalize(repo.join(".git")).unwrap()
        );
        return;
    }

    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let other = fake.repo("other");
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "env_git_variables_are_stripped",
            "--exact",
            "--test-threads=1",
        ])
        .env(ENV_CHILD, &repo)
        .env("GIT_DIR", other.join(".git"))
        .env("GIT_WORK_TREE", &other)
        .env("GIT_CONFIG_GLOBAL", fake.git_config())
        .env("GIT_CONFIG_SYSTEM", fake.git_config())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(
        stdout.contains("1 passed"),
        "the child ran no test: {stdout}"
    );
}

#[test]
fn caps_reports_version_and_attr_source() {
    let git = git();
    let caps = git.caps();
    let (major, minor, patch) = caps.version;
    assert!(major >= 2, "{caps:?}");
    assert_eq!(caps.attr_source, caps.version >= (2, 40, 0), "{caps:?}");
    let plain = Command::new(git.executable())
        .arg("version")
        .output()
        .unwrap();
    let plain = String::from_utf8(plain.stdout).unwrap();
    assert!(
        plain.starts_with(&format!("git version {major}.{minor}.{patch}")),
        "{plain} vs {caps:?}"
    );

    let old = GitCaps {
        version: (2, 30, 0),
        attr_source: false,
    };
    assert_eq!(git.with_caps(old).caps(), old);
}

/// A git older than 2.40 rejects `--attr-source`: it is reported, and never passed (or every
/// command would fail); callers decide what an old git means.
#[cfg(unix)]
#[test]
fn old_git_without_attr_source_is_reported_and_not_passed_it() {
    let fake = FakeHome::new();
    let old = script(
        &fake.root().join("old-git"),
        "for a in \"$@\"; do case \"$a\" in --attr-source*) echo \"unknown option: $a\" >&2; exit 129;; esac; done\n\
         echo 'git version 2.39.5 (Apple Git-154)'",
    );
    let git = Git::at(&old, Duration::from_secs(5)).unwrap();
    assert_eq!(
        git.caps(),
        GitCaps {
            version: (2, 39, 5),
            attr_source: false
        }
    );
    let out = run(&git, &fake.root(), &["status"]);
    assert!(out.ok(), "{}", out.err);
}

#[test]
fn nul_fields_splits_porcelain_output() {
    assert!(nul_fields(b"").is_empty());
    assert_eq!(nul_fields(b"a\0b c\0"), vec![&b"a"[..], &b"b c"[..]]);
    assert_eq!(nul_fields(b"a\0\0b"), vec![&b"a"[..], &b""[..], &b"b"[..]]);
}

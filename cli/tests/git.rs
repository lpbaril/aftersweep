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
use std::time::{Duration, Instant, SystemTime};
use support::FakeHome;

fn git() -> Git {
    Git::find().expect("find git")
}

/// Caps for the fake gits, so their runs skip the version check and reach the command itself.
const MODERN: GitCaps = GitCaps {
    version: (2, 53, 0),
    attr_source: true,
};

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
    support::write_script(path, body)
}

/// Changes the content but not the size (README is 10 bytes), with a newer mtime, so git can only
/// tell the file changed by reading it, which with a filter means running the clean filter.
fn same_size_edit(path: &Path) {
    fs::write(path, [2u8; 10]).unwrap();
    let later = filetime::FileTime::from_system_time(SystemTime::now() + Duration::from_secs(60));
    filetime::set_file_mtime(path, later).unwrap();
}

/// Runs `body` on another thread and gives up after `limit`, so a hang fails the test instead of the suite.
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
        let out = run(
            &git,
            dir,
            &["diff-files", "--no-ext-diff", "--name-only", "-z"],
        );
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
    let start = Instant::now();
    let result = bounded(Duration::from_secs(10), move || {
        let git = Git::at(&slow, Duration::from_millis(500))
            .unwrap()
            .with_caps(MODERN);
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
        let git = Git::at(&slow, Duration::from_millis(500))
            .unwrap()
            .with_caps(MODERN);
        run(&git, &root, &["status"])
    })
    .expect("Git::run did not return");
    assert!(!result.ok());
    assert!(result.timed_out);
    assert!(result.err.contains("git timed out"), "{}", result.err);
}

/// Runner level: a git that answers `worktree list` (and the version and object-format checks)
/// but hangs on everything else gives a failed,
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
             [ \"$a\" = version ] && exec '{real}' \"$@\"; \
             [ \"$a\" = --show-object-format ] && exec '{real}' \"$@\"; done\nexec sleep 20"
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

/// Every file under the repository's object store, so a lazy fetch (a new pack) would show. Lock
/// files are left out: they come and go with git's own housekeeping.
fn object_files(git_dir: &Path) -> BTreeSet<PathBuf> {
    fn walk(dir: &Path, found: &mut BTreeSet<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, found);
            } else if path.extension() != Some(OsStr::new("lock")) {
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
    // Background maintenance off, so nothing changes the object store after the control returns.
    let control = fake.git_unchecked(
        &clone,
        &[
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
            "cat-file",
            "-p",
            &b,
        ],
    );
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
    let caps = git.caps().unwrap();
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
    assert_eq!(git.with_caps(old).caps().unwrap(), old);
}

/// A repository with a filter driver, its README edited without a size change: any git that
/// reads the file runs the filter, which creates the returned marker.
fn repo_with_filter(fake: &FakeHome, repo: &Path) -> PathBuf {
    let marker = fake.root().join("filter-ran");
    let filter = script(
        &fake.root().join("filter.sh"),
        &format!("touch '{}'\ncat", sh_path(&marker)),
    );
    fs::write(repo.join(".gitattributes"), "* filter=evil\n").unwrap();
    fake.git(repo, &["add", "-A"]);
    fake.git(repo, &["commit", "-q", "-m", "attrs"]);
    fake.git(repo, &["config", "filter.evil.clean", &sh_path(&filter)]);
    same_size_edit(&repo.join("README.md"));
    marker
}

/// A git older than 2.40 rejects `--attr-source`: it is reported, and every run is refused, so a
/// planted filter can't run through it.
#[cfg(unix)]
#[test]
fn old_git_without_attr_source_is_reported_and_not_passed_it() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let marker = repo_with_filter(&fake, &repo);
    let real = sh_path(git().executable());
    let old = script(
        &fake.root().join("old-git"),
        &format!(
            "for a in \"$@\"; do case \"$a\" in\n\
             --attr-source*) echo \"unknown option: $a\" >&2; exit 129;;\n\
             version) echo 'git version 2.39.5 (Apple Git-154)'; exit 0;;\n\
             esac; done\nexec '{real}' \"$@\""
        ),
    );
    let git = Git::at(&old, Duration::from_secs(5)).unwrap();
    assert_eq!(
        git.caps().unwrap(),
        GitCaps {
            version: (2, 39, 5),
            attr_source: false
        }
    );
    let out = run(&git, &repo, &["status", "--porcelain=v2", "-z"]);
    assert!(!out.ok());
    assert_eq!(out.status, None);
    assert!(
        out.err.contains(aftersweep_core::git::TOO_OLD),
        "{}",
        out.err
    );
    assert!(!marker.exists(), "filter ran");

    // Control: the same old git, run plainly, runs the filter.
    let control = Command::new(&old)
        .args(["status", "--porcelain"])
        .current_dir(&repo)
        .env("GIT_CONFIG_GLOBAL", fake.git_config())
        .env("GIT_CONFIG_SYSTEM", fake.git_config())
        .output()
        .unwrap();
    assert!(control.status.success());
    assert!(marker.exists(), "control: plain git did not run the filter");
}

/// A version check that times out says nothing about the git: every run is refused, the plain
/// probe is not tried after it, and the answer is not remembered.
#[cfg(unix)]
#[test]
fn version_check_that_fails_refuses_runs_and_is_asked_again() {
    let fake = FakeHome::new();
    let calls = fake.root().join("calls");
    let path = fake.root().join("hanging-git");
    script(
        &path,
        &format!("echo x >> '{}'\nexec sleep 20", sh_path(&calls)),
    );
    let hanging = Git::at(&path, Duration::from_millis(300)).unwrap();
    let (asked, root) = (hanging.clone(), fake.root());
    let (caps, out) = bounded(Duration::from_secs(10), move || {
        (asked.caps().is_err(), run(&asked, &root, &["status"]))
    })
    .expect("did not return");
    assert!(caps, "caps of a git that did not answer");
    assert!(!out.ok());
    assert!(!out.timed_out, "the command itself never ran");
    assert!(
        out.err.contains("git did not answer the version check"),
        "{}",
        out.err
    );
    // Two asks (caps, then run), one probe each: nothing else was run.
    let count = fs::read_to_string(&calls).unwrap().lines().count();
    assert_eq!(count, 2);

    let real = sh_path(git().executable());
    script(&path, &format!("exec '{real}' \"$@\""));
    assert!(hanging.caps().unwrap().attr_source);
    let repo = fake.repo("proj");
    let out = run(&hanging, &repo, &["status"]);
    assert!(out.ok(), "{}", out.err);
}

#[test]
fn git_must_be_an_absolute_path_that_starts() {
    assert!(Git::at(Path::new("git"), Duration::from_secs(5)).is_err());
    let fake = FakeHome::new();
    let missing = Git::at(&fake.root().join("no-git"), Duration::from_secs(5)).unwrap();
    assert!(missing.caps().is_err());
    let out = run(&missing, &fake.root(), &["status"]);
    assert!(!out.ok());
    assert!(
        out.err.contains("git did not answer the version check"),
        "{}",
        out.err
    );
}

#[test]
fn sha256_repository_works_and_never_runs_filters() {
    let fake = FakeHome::new();
    let repo = fake.home().join("sha256");
    fs::create_dir_all(&repo).unwrap();
    fake.git(
        &repo,
        &[
            "init",
            "-q",
            "--object-format=sha256",
            "--initial-branch=main",
        ],
    );
    fs::write(repo.join("README.md"), "fake repo\n").unwrap();
    fake.git(&repo, &["add", "-A"]);
    fake.git(&repo, &["commit", "-q", "-m", "first"]);
    let marker = repo_with_filter(&fake, &repo);
    let _ = fs::remove_file(&marker);

    let out = run(&git(), &repo, &["status", "--porcelain=v2", "-z"]);
    assert!(out.ok(), "{}", out.err);
    let changed = nul_fields(&out.out)
        .iter()
        .any(|f| f.starts_with(b"1 .M") && f.ends_with(b" README.md"));
    assert!(changed, "{}", String::from_utf8_lossy(&out.out));
    assert!(!marker.exists(), "filter ran");

    // Control: the plain git runs the filter.
    fake.git_unchecked(&repo, &["status", "--porcelain"]);
    assert!(marker.exists(), "control: plain git did not run the filter");
}

#[cfg(unix)]
#[test]
fn git_killed_by_a_signal_says_so() {
    let fake = FakeHome::new();
    let doomed = script(&fake.root().join("doomed-git"), "kill -9 $$");
    let git = Git::at(&doomed, Duration::from_secs(5))
        .unwrap()
        .with_caps(MODERN);
    let out = run(&git, &fake.root(), &["status"]);
    assert!(!out.ok());
    assert!(!out.timed_out);
    assert_eq!(out.status, None);
    assert!(
        out.err.contains("git was killed by signal 9"),
        "{}",
        out.err
    );
}

/// On timeout, everything git started is killed too, on every system: the fake git starts a
/// process that would write a marker after about 2 s if it were still alive.
#[test]
fn timed_out_run_kills_the_whole_process_tree() {
    let fake = FakeHome::new();
    let marker = fake.root().join("descendant-survived");
    let fake_git = if cfg!(windows) {
        let path = fake.root().join("tree-git.bat");
        let body = format!(
            "@echo off\r\ncmd /c \"ping -n 3 127.0.0.1 >nul & echo x>{}\"\r\n",
            marker.display()
        );
        fs::write(&path, body).unwrap();
        path
    } else {
        script(
            &fake.root().join("tree-git"),
            &format!("sh -c \"sleep 2; touch '{}'\"", sh_path(&marker)),
        )
    };
    let root = fake.root();
    let start = Instant::now();
    let result = bounded(Duration::from_secs(10), move || {
        let git = Git::at(&fake_git, Duration::from_millis(500))
            .unwrap()
            .with_caps(MODERN);
        run(&git, &root, &["status"])
    })
    .expect("Git::run did not return");
    assert!(!result.ok());
    assert!(result.timed_out, "{result:?}");
    assert!(result.err.contains("git timed out"), "{}", result.err);
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    std::thread::sleep(Duration::from_secs(4).saturating_sub(start.elapsed()));
    assert!(
        !marker.exists(),
        "a process git started outlived the timeout"
    );
}

const SHA1_EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const SHA256_EMPTY_TREE: &str = "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321";

/// A repository with the given object format and one commit (a 10-byte README).
fn repo_of_format(fake: &FakeHome, rel: &str, format: &str) -> PathBuf {
    let repo = fake.home().join(rel);
    fs::create_dir_all(&repo).unwrap();
    let object_format = format!("--object-format={format}");
    fake.git(
        &repo,
        &["init", "-q", &object_format, "--initial-branch=main"],
    );
    fs::write(repo.join("README.md"), "fake repo\n").unwrap();
    fake.git(&repo, &["add", "-A"]);
    fake.git(&repo, &["commit", "-q", "-m", "first"]);
    repo
}

/// git reads an `--attr-source` id as an object only at the repository's own hash length; any
/// other length is looked up as a ref first. Refs named after both empty trees, pointing at a
/// commit whose attributes select a filter, must never become the attribute source.
#[test]
fn refs_named_like_empty_trees_never_become_the_attribute_source() {
    for format in ["sha1", "sha256"] {
        let fake = FakeHome::new();
        let repo = repo_of_format(&fake, "proj", format);
        let evil = fake.worktree(&repo, "evil", Some("evil"));
        fs::write(evil.join(".gitattributes"), "* filter=evil\n").unwrap();
        fake.git(&evil, &["add", "-A"]);
        fake.git(&evil, &["commit", "-q", "-m", "evil attributes"]);
        for name in [SHA1_EMPTY_TREE, SHA256_EMPTY_TREE] {
            let refname = format!("refs/heads/{name}");
            fake.git(&repo, &["update-ref", &refname, "refs/heads/evil"]);
        }
        let marker = fake.root().join("filter-ran");
        let filter = script(
            &fake.root().join("filter.sh"),
            &format!("touch '{}'\ncat", sh_path(&marker)),
        );
        fake.git(&repo, &["config", "filter.evil.clean", &sh_path(&filter)]);
        same_size_edit(&repo.join("README.md"));

        let out = run(&git(), &repo, &["status", "--porcelain"]);
        assert!(out.ok(), "{format}: {}", out.err);
        assert!(!marker.exists(), "{format}: filter ran");

        // Control: plain git given the other format's id (the wrong length here, so read as a
        // ref name) runs the filter.
        let other = if format == "sha1" {
            SHA256_EMPTY_TREE
        } else {
            SHA1_EMPTY_TREE
        };
        let attr_source = format!("--attr-source={other}");
        fake.git_unchecked(&repo, &[&attr_source, "status", "--porcelain"]);
        assert!(marker.exists(), "{format}: control: the ref was not used");
    }
}

/// An object format other than `sha1` or `sha256` refuses the run: the command never starts.
#[cfg(unix)]
#[test]
fn unknown_object_format_refuses_the_run() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let ran = fake.root().join("command-ran");
    let real = sh_path(git().executable());
    let odd = script(
        &fake.root().join("odd-git"),
        &format!(
            "for a in \"$@\"; do [ \"$a\" = --show-object-format ] && {{ echo sha512; exit 0; }}; done\n\
             touch '{}'\nexec '{real}' \"$@\"",
            sh_path(&ran)
        ),
    );
    let git = Git::at(&odd, Duration::from_secs(5))
        .unwrap()
        .with_caps(MODERN);
    let out = run(&git, &repo, &["status"]);
    assert!(!out.ok());
    assert!(
        out.err.contains("unknown repository object format: sha512"),
        "{}",
        out.err
    );
    assert!(!ran.exists(), "the command ran");
}

#[test]
fn nul_fields_splits_porcelain_output() {
    assert!(nul_fields(b"").is_empty());
    assert_eq!(nul_fields(b"a\0b c\0"), vec![&b"a"[..], &b"b c"[..]]);
    assert_eq!(nul_fields(b"a\0\0b"), vec![&b"a"[..], &b""[..], &b"b"[..]]);
}

/// A git that writes a line to `log` for each object-format question, then runs the real git.
#[cfg(unix)]
fn format_counting_git(fake: &FakeHome, log: &Path) -> Git {
    let real = sh_path(git().executable());
    let counting = script(
        &fake.root().join("counting-git"),
        &format!(
            "for a in \"$@\"; do [ \"$a\" = --show-object-format ] && echo asked >> '{}'; done\n\
             exec '{real}' \"$@\"",
            sh_path(log)
        ),
    );
    Git::at(&counting, Duration::from_secs(20))
        .unwrap()
        .with_caps(MODERN)
}

#[cfg(unix)]
fn times_asked(log: &Path) -> usize {
    fs::read_to_string(log).map_or(0, |t| t.lines().count())
}

/// A scan's runner reads each checkout's object format once (per folder and options); the plain
/// runner still asks before every command.
#[cfg(unix)]
#[test]
fn scan_runner_reads_each_object_format_once() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let other = fake.worktree(&repo, "other", Some("other"));
    let log = fake.root().join("asked");
    let plain = format_counting_git(&fake, &log);
    for _ in 0..3 {
        assert!(run(&plain, &repo, &["status", "--porcelain"]).ok());
    }
    assert_eq!(times_asked(&log), 3, "the plain runner asks every time");

    fs::remove_file(&log).unwrap();
    let scan = plain.for_scan();
    for _ in 0..3 {
        assert!(run(&scan, &repo, &["status", "--porcelain"]).ok());
        assert!(run(&scan.clone(), &other, &["status", "--porcelain"]).ok());
    }
    assert_eq!(times_asked(&log), 2, "once for each folder");
    // Other options that choose the repository are another question.
    let git_dir = repo.join(".git");
    let args = ["--git-dir", git_dir.to_str().unwrap(), "rev-parse", "HEAD"];
    assert!(run(&scan, &other, &args).ok());
    assert_eq!(times_asked(&log), 3);
    // A new runner for the next scan asks again.
    assert!(run(&plain.for_scan(), &repo, &["status", "--porcelain"]).ok());
    assert_eq!(times_asked(&log), 4);
}

/// An answer that refused the run is never kept: the next run asks again, and a folder made
/// again under the same name is another folder.
#[cfg(unix)]
#[test]
fn scan_runner_keeps_no_refusal_and_no_answer_for_a_folder_made_again() {
    let fake = FakeHome::new();
    let log = fake.root().join("asked");
    let scan = format_counting_git(&fake, &log).for_scan();
    let plain_folder = fake.home().join("not-a-repo");
    fs::create_dir_all(&plain_folder).unwrap();
    for _ in 0..2 {
        let out = run(&scan, &plain_folder, &["status"]);
        assert!(!out.ok());
        assert!(out.err.contains("object format"), "{}", out.err);
    }
    assert_eq!(times_asked(&log), 2, "a refusal is asked again");

    fs::remove_file(&log).unwrap();
    let repo = fake.repo("proj");
    assert!(run(&scan, &repo, &["status", "--porcelain"]).ok());
    // Moved away (kept, so its identity can't be reused) and made again as SHA-256.
    fs::rename(&repo, fake.home().join("proj-old")).unwrap();
    let again = repo_of_format(&fake, "proj", "sha256");
    let out = run(&scan, &again, &["status", "--porcelain"]);
    assert!(out.ok(), "{}", out.err);
    assert_eq!(times_asked(&log), 2, "the new folder is asked about");
}

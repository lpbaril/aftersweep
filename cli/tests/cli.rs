//! The `aftersweep` command line: exit codes, where output goes, the `conversation` command, and
//! that `scan` changes nothing. Commands that would list items (and so ask the system's process
//! list) run in-process with a fake process list; the binary itself is only run where no item is
//! listed, with its home folder pointed at a fake one.

mod support;

use aftersweep_core::authors::HistorySources;
use aftersweep_core::clock::FixedClock;
use aftersweep_core::commands::{self, OpenError, Shell};
use aftersweep_core::detect::Detector;
use aftersweep_core::git::Git;
use aftersweep_core::inuse::ProcessDirs;
use aftersweep_core::location::LocationEnv;
use aftersweep_core::model::{AgentTag, Author};
use aftersweep_core::paths;
use assert_cmd::Command;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use support::FakeHome;

const DAY: u64 = 24 * 60 * 60;
const SESSION: &str = "6f1c9a52-3b7d-4e0a-8f21-9c4d5e6f7a8b";

/// The binary, with its home folder (and every folder it would read cloud settings from) inside
/// the fake home.
fn binary(fake: &FakeHome) -> Command {
    let mut command = Command::cargo_bin("aftersweep").unwrap();
    command
        .env("HOME", fake.home())
        .env("USERPROFILE", fake.home())
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("LOCALAPPDATA")
        .env_remove("APPDATA");
    command
}

/// A detector 8 days ahead, with no process working anywhere, and Claude Code sessions (if any)
/// in `claude_projects`.
fn detector(fake: &FakeHome, claude_projects: PathBuf) -> Detector {
    detector_with_roots(fake, claude_projects, Vec::new())
}

/// [`detector`] with `--root` folders.
fn detector_with_roots(fake: &FakeHome, claude_projects: PathBuf, roots: Vec<PathBuf>) -> Detector {
    let now = SystemTime::now() + Duration::from_secs(8 * DAY);
    Detector::new(
        fake.home(),
        roots,
        Git::find().expect("find git"),
        Box::new(FixedClock(now)),
        LocationEnv::new(Vec::new(), false, &fake.home()),
    )
    .with_processes(Box::new(|| (ProcessDirs::Known(Vec::new()), Vec::new())))
    .with_histories(HistorySources::new(Vec::new(), claude_projects, None))
}

fn conversation(fake: &FakeHome, claude: PathBuf, path: &Path) -> (u8, String, String) {
    conversation_with_roots(fake, claude, path, Vec::new())
}

fn conversation_with_roots(
    fake: &FakeHome,
    claude: PathBuf,
    path: &Path,
    roots: Vec<PathBuf>,
) -> (u8, String, String) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = commands::conversation(
        &detector_with_roots(fake, claude, roots),
        path,
        &fake.home(),
        &mut out,
        &mut err,
    );
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

#[test]
fn version_prints_name_and_version() {
    let output = Command::cargo_bin("aftersweep")
        .unwrap()
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("aftersweep 0.1.0"), "got: {stdout}");
}

#[test]
fn fake_home_makes_repos_worktrees_and_old_files() {
    let fake = FakeHome::new();
    let repo = fake.repo("code/app");
    assert!(repo.join(".git").exists());

    let worktree = fake.worktree(&repo, "code/app/.worktrees/task-1", Some("task-1"));
    assert!(worktree.join("README.md").exists());
    let detached = fake.worktree(&repo, "code/app/.worktrees/task-2", None);
    assert!(detached.join("README.md").exists());

    let file = fake.write("notes/old.txt", "hello");
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
    fake.touch_old(&file, 10);
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    let age = SystemTime::now().duration_since(modified).unwrap();
    assert!(
        age >= Duration::from_secs(10 * 24 * 60 * 60 - 60),
        "{age:?}"
    );
    assert!(file.starts_with(fake.home()));
}

#[test]
fn touch_old_ages_read_only_files_and_folders() {
    let fake = FakeHome::new();
    let file = fake.write("objects/ab/cdef", "blob");
    let folder = file.parent().unwrap().to_path_buf();
    let mut read_only = fs::metadata(&file).unwrap().permissions();
    read_only.set_readonly(true);
    fs::set_permissions(&file, read_only).unwrap();
    for path in [&file, &folder] {
        fake.touch_old(path, 40);
        let modified = fs::metadata(path).unwrap().modified().unwrap();
        let age = SystemTime::now().duration_since(modified).unwrap();
        assert!(
            age >= Duration::from_secs(40 * DAY - 60),
            "{}: {age:?}",
            path.display()
        );
    }
    // Aging changed no attribute.
    let mut writable = fs::metadata(&file).unwrap().permissions();
    assert!(writable.readonly());
    #[allow(clippy::permissions_set_readonly_false)]
    writable.set_readonly(false);
    fs::set_permissions(&file, writable).unwrap();
}

#[test]
fn usage_errors_exit_2() {
    let fake = FakeHome::new();
    for args in [
        &["scan", "--nope"][..],
        &["conversation"][..],
        &["frobnicate"][..],
        &["scan", "--root"][..],
    ] {
        let output = binary(&fake).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?} wrote to stdout");
    }
}

#[test]
fn json_goes_to_stdout_and_progress_to_stderr() {
    let fake = FakeHome::new();
    // Nothing here is listed (so the system's process list is never asked): a task folder the
    // project's docs protect, and a path they name that doesn't exist.
    let repo = fake.repo("code/app");
    let kept = fake.home().join("tkt200-w20261201-d1");
    fs::create_dir_all(&kept).unwrap();
    // The binary's clock is the system's: the task folder must be idle for 7 days.
    fake.touch_old(&kept, 10);
    fs::write(
        repo.join("README.md"),
        "Data: ~/tkt200-w20261201-d1 and ~/datasets/eval\n",
    )
    .unwrap();
    let output = binary(&fake).args(["scan", "--json"]).output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    let docs: Vec<Value> = serde_json::Deserializer::from_slice(&output.stdout)
        .into_iter::<Value>()
        .collect::<Result<_, _>>()
        .expect("stdout is JSON only");
    assert_eq!(docs.len(), 1, "exactly one document");
    let doc = &docs[0];
    assert_eq!(doc["schema"], 1);
    assert!(doc["groups"].as_array().unwrap().is_empty(), "{doc}");
    assert_eq!(doc["protected"]["refused"].as_array().unwrap().len(), 1);
    assert_eq!(doc["protected"]["named_only"].as_array().unwrap().len(), 1);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("Scanning"), "{stderr}");

    // The text report goes to stdout too, its progress to stderr.
    let output = binary(&fake).arg("scan").output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains("Scanning"), "{stdout}");
    assert!(stdout.contains("Project data, kept"), "{stdout}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("Scanning"), "{stderr}");
}

#[test]
fn conversation_prints_resume_command() {
    let fake = FakeHome::new();
    let task = fake.home().join("tkt155-w20261208-d25");
    fs::create_dir_all(&task).unwrap();
    fs::write(task.join("notes.txt"), "x").unwrap();
    let projects = claude_session_naming(&fake, &task);

    let (code, out, err) = conversation(&fake, projects, &task);
    assert_eq!(code, 0, "{err}");
    // A task folder has no main checkout: the command starts in the home folder (as Swift).
    let home = paths::resolve(&fake.home()).unwrap();
    let home = home.to_str().unwrap();
    let cd = if cfg!(windows) {
        format!("Set-Location -LiteralPath '{home}'")
    } else {
        format!("cd '{home}'")
    };
    assert_eq!(out, format!("{cd}\nclaude --resume {SESSION}\n"));
    assert!(err.contains("Claude Code"), "{err}");
}

/// A Claude Code session (`SESSION`) whose history names `item`; returns the projects folder.
fn claude_session_naming(fake: &FakeHome, item: &Path) -> PathBuf {
    let real = paths::resolve(item).unwrap();
    let projects = fake.root().join("claude-projects");
    fs::create_dir_all(projects.join("-x")).unwrap();
    let cwd = serde_json::to_string(real.to_str().unwrap()).unwrap();
    fs::write(
        projects.join("-x").join(format!("{SESSION}.jsonl")),
        format!("{{\"cwd\":{cwd}}}\n"),
    )
    .unwrap();
    projects
}

#[test]
fn conversation_takes_root_like_scan() {
    let fake = FakeHome::new();
    // A task folder outside the home folder: listed only with its folder as a `--root`.
    let elsewhere = fake.root().join("elsewhere");
    let task = elsewhere.join("tkt155-w20261208-d25");
    fs::create_dir_all(&task).unwrap();
    fs::write(task.join("notes.txt"), "x").unwrap();
    let projects = claude_session_naming(&fake, &task);

    let (code, out, err) = conversation(&fake, projects.clone(), &task);
    assert_eq!(code, 1, "{out}");
    assert!(err.contains("not a leftover"), "{err}");
    let (code, out, err) = conversation_with_roots(&fake, projects, &task, vec![elsewhere.clone()]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.ends_with(&format!("\nclaude --resume {SESSION}\n")),
        "{out}"
    );
    // A root itself, and a folder holding it, are not leftovers.
    for folder in [elsewhere.clone(), fake.root()] {
        let (code, out, err) = conversation_with_roots(
            &fake,
            fake.root().join("no-claude-history"),
            &folder,
            vec![elsewhere.clone()],
        );
        assert_eq!(code, 1, "{}: {out}", folder.display());
        assert!(err.contains("not a leftover"), "{err}");
    }
    // The binary accepts it (a missing path: nothing listed, no process list asked).
    let output = binary(&fake)
        .arg("conversation")
        .arg(elsewhere.join("missing"))
        .arg("--root")
        .arg(&elsewhere)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn panic_is_exit_1_with_a_message() {
    let mut err = Vec::new();
    let code = commands::guarded(|| panic!("injected for the test"), &mut err);
    assert_eq!(code, 1);
    let err = String::from_utf8(err).unwrap();
    assert!(err.contains("internal error"), "{err}");
    let mut err = Vec::new();
    assert_eq!(commands::guarded(|| 0, &mut err), 0);
    assert!(err.is_empty());
}

#[test]
fn conversation_without_author_exits_1() {
    let fake = FakeHome::new();
    let none = fake.root().join("no-claude-history");
    // No author at all.
    let plain = fake.home().join("tkt155-w20261208-d25");
    fs::create_dir_all(&plain).unwrap();
    // A marker gives the author (bb) but no conversation.
    let marked = fake.home().join("tkt156-w20261208-d25");
    fs::create_dir_all(&marked).unwrap();
    fs::write(marked.join(".bb-env-setup.sh"), "# bb\n").unwrap();
    // Not a leftover at all.
    let other = fake.home().join("Documents");
    fs::create_dir_all(&other).unwrap();
    let missing = fake.home().join("does-not-exist");
    for (path, says) in [
        (&plain, "no conversation"),
        (&marked, "no conversation"),
        (&other, "not a leftover"),
        (&missing, "not a leftover"),
    ] {
        let (code, out, err) = conversation(&fake, none.clone(), path);
        assert_eq!(code, 1, "{}: {err}", path.display());
        assert!(out.is_empty(), "{out}");
        assert!(err.contains(says), "{}: {err}", path.display());
    }
    // The binary says so too (nothing listed, so no process list is asked).
    let output = binary(&fake)
        .arg("conversation")
        .arg(&missing)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
}

fn author(agent: AgentTag, id: Option<&str>) -> Author {
    let name = match agent {
        AgentTag::Codex => "Codex",
        AgentTag::Claude => "Claude Code",
        AgentTag::Bb => "bb",
    };
    Author {
        agent,
        agent_name: name.to_string(),
        conversation_id: id.map(str::to_string),
        matched: id.is_some(),
    }
}

/// Port of Swift's `testOpenConversationScriptRunsResumeCommand`, for the commands the CLI prints
/// (Codex and Claude Code ids are UUIDs here: design rule 11).
#[test]
fn open_conversation_script_runs_resume_command() {
    let dir = Path::new("/home/me/Code/my shop's");
    let open = commands::resume_command(&author(AgentTag::Codex, Some(SESSION)), dir).unwrap();
    assert_eq!(open.command, format!("codex resume {SESSION}"));
    assert_eq!(
        open.cd(Shell::Posix).as_deref(),
        Some("cd '/home/me/Code/my shop'\\''s'")
    );
    assert_eq!(
        open.cd(Shell::PowerShell).as_deref(),
        Some("Set-Location -LiteralPath '/home/me/Code/my shop''s'")
    );
    let claude = commands::resume_command(&author(AgentTag::Claude, Some(SESSION)), dir).unwrap();
    assert_eq!(claude.command, format!("claude --resume {SESSION}"));
    let bb = commands::resume_command(&author(AgentTag::Bb, Some("t_9")), dir).unwrap();
    assert_eq!(bb.command, "bb thread open t_9");
    // PowerShell also reads the typographic single quotes as quotes.
    let typographic =
        commands::resume_command(&author(AgentTag::Bb, Some("t_9")), Path::new("/a\u{2019}b"))
            .unwrap();
    assert_eq!(
        typographic.cd(Shell::PowerShell).as_deref(),
        Some("Set-Location -LiteralPath '/a\u{2019}\u{2019}b'")
    );
    // A folder whose name can't be typed safely gets no `cd`.
    let odd =
        commands::resume_command(&author(AgentTag::Bb, Some("t_9")), Path::new("/a\nb")).unwrap();
    assert_eq!(odd.cd(Shell::Posix), None);
    assert_eq!(odd.cd(Shell::PowerShell), None);
}

/// Port of Swift's `testOpenConversationThrowsWithoutConversationOrWithBadID`.
#[test]
fn open_conversation_throws_without_conversation_or_with_bad_id() {
    let dir = Path::new("/home/me/Code/shop");
    let long = "a".repeat(129);
    let bad = [
        "",
        "x; rm -rf ~",
        "a b",
        "$(whoami)",
        "a\nb",
        "`id`",
        long.as_str(),
        "-rf",
        "a'b",
    ];
    for agent in [AgentTag::Codex, AgentTag::Claude, AgentTag::Bb] {
        assert_eq!(
            commands::resume_command(&author(agent, None), dir).unwrap_err(),
            OpenError::NoConversation
        );
        for id in bad {
            assert_eq!(
                commands::resume_command(&author(agent, Some(id)), dir).unwrap_err(),
                OpenError::InvalidConversationId,
                "{agent:?} {id:?}"
            );
        }
    }
    // Only the validated id and the agent decide the command.
    let open = commands::resume_command(&author(AgentTag::Bb, Some("ok-1")), dir).unwrap();
    assert_eq!(open.command, "bb thread open ok-1");
}

/// Everything under `root`: kind, length, modification time and contents of each entry (links
/// not followed).
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (String, u64, SystemTime, Vec<u8>)> {
    let mut found = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let meta = fs::symlink_metadata(&path).unwrap();
        let kind = format!("{:?}", meta.file_type());
        let contents = if meta.is_file() {
            fs::read(&path).unwrap()
        } else {
            Vec::new()
        };
        if meta.is_dir() {
            for entry in fs::read_dir(&path).unwrap() {
                stack.push(entry.unwrap().path());
            }
        }
        found.insert(
            path.clone(),
            (kind, meta.len(), meta.modified().unwrap(), contents),
        );
    }
    found
}

/// The fake home's git starts nothing in the background: `commit` would otherwise spawn
/// `git maintenance run --auto --detach`, which can add and remove files in `.git` after the
/// command returned, while [`scan_changes_nothing`] lists and ages every file.
#[test]
fn test_git_starts_no_background_maintenance() {
    let fake = FakeHome::new();
    let repo = fake.repo("code/app");
    fs::write(repo.join("README.md"), "changed\n").unwrap();
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["commit", "-q", "-am", "change"])
        .env("GIT_CONFIG_GLOBAL", fake.git_config())
        .env("GIT_CONFIG_SYSTEM", fake.git_config())
        .env("GIT_AUTHOR_NAME", "Test Author")
        .env("GIT_AUTHOR_EMAIL", "author@example.com")
        .env("GIT_COMMITTER_NAME", "Test Author")
        .env("GIT_COMMITTER_EMAIL", "author@example.com")
        .env("GIT_TRACE", "1")
        .output()
        .unwrap();
    assert!(out.status.success());
    let trace = String::from_utf8_lossy(&out.stderr);
    assert!(
        !trace.contains("maintenance") && !trace.contains(" gc "),
        "{trace}"
    );
}

#[test]
fn scan_changes_nothing() {
    let fake = FakeHome::new();
    let repo = fake.repo("code/app");
    fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    fake.git(&repo, &["add", ".gitignore"]);
    fake.git(&repo, &["commit", "-q", "-m", "ignore"]);
    fs::create_dir_all(repo.join("node_modules/pkg")).unwrap();
    fs::write(repo.join("node_modules/pkg/index.js"), "x").unwrap();
    let wt = fake.worktree(&repo, "code/app/.worktrees/task-1", Some("task-1"));
    fs::write(wt.join("new.txt"), "uncommitted").unwrap();
    fs::write(wt.join("README.md"), "changed").unwrap();
    fs::create_dir_all(repo.join(".worktrees/orphan")).unwrap();
    fs::write(repo.join(".worktrees/orphan/file.txt"), "orphan").unwrap();
    let task = fake.home().join("tkt155-w20261208-d25");
    fs::create_dir_all(&task).unwrap();
    fs::write(task.join(".bb-env-setup.sh"), "# bb\n").unwrap();
    fake.repo("tkt262-w20261208-d25-checkout");
    fs::write(repo.join("README.md"), "See ~/datasets/eval\n").unwrap();
    // Everything old, so the scan reaches every check (idle checkouts, task folders).
    for path in snapshot(&fake.root()).keys() {
        if !fs::symlink_metadata(path).unwrap().file_type().is_symlink() {
            fake.touch_old(path, 40);
        }
    }

    let before = snapshot(&fake.root());
    let projects = fake.root().join("no-claude-history");
    for json in [false, true] {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = commands::scan(
            &detector(&fake, projects.clone()),
            json,
            &fake.home(),
            SystemTime::now(),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0);
        assert!(!out.is_empty());
    }
    for path in [&task, &wt, &repo.join("node_modules")] {
        let (code, _, _) = conversation(&fake, projects.clone(), path);
        assert_eq!(code, 1);
    }
    let after = snapshot(&fake.root());
    assert_eq!(before.len(), after.len());
    for (path, was) in &before {
        assert_eq!(Some(was), after.get(path), "{} changed", path.display());
    }
}

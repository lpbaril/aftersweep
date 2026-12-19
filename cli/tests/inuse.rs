//! Whether something is working in an item (design rule 9): ported from
//! `AgentLeftoverDetectorTests.swift`, plus git's lock files, Linux `/proc`, the change-time walk
//! and the Windows Restart Manager.
//!
//! Process lists are injected (or fake programs and a fake `/proc` folder); the clock is set ahead
//! instead of ageing folders.

mod support;

use aftersweep_core::authors::HistorySources;
use aftersweep_core::clock::FixedClock;
use aftersweep_core::detect::Detector;
use aftersweep_core::git::Git;
use aftersweep_core::inuse::{IN_USE_WINDOW, ProcessDirs, in_use};
use aftersweep_core::location::LocationEnv;
use aftersweep_core::model::{InUse, Kind, Leftover, Problem, codes};
use aftersweep_core::paths;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use support::FakeHome;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn detector(fake: &FakeHome, now: SystemTime, processes: ProcessDirs) -> Detector {
    let home = fake.home();
    Detector::new(
        home.clone(),
        Vec::new(),
        Git::find().expect("find git"),
        Box::new(FixedClock(now)),
        LocationEnv::new(Vec::new(), false, &home),
    )
    .with_processes(Box::new(move || (processes.clone(), Vec::<Problem>::new())))
    .with_histories(HistorySources::new(
        Vec::new(),
        fake.root().join("no-claude"),
        None,
    ))
}

fn known(dirs: &[PathBuf]) -> ProcessDirs {
    ProcessDirs::Known(dirs.to_vec())
}

fn set_mtime(path: &Path, when: SystemTime) {
    filetime::set_file_mtime(path, filetime::FileTime::from_system_time(when)).unwrap();
}

fn is_yes(state: &InUse) -> bool {
    matches!(state, InUse::Yes { .. })
}

fn is_unknown(state: &InUse) -> bool {
    matches!(state, InUse::Unknown { .. })
}

fn classify(d: &Detector, path: &Path) -> Leftover {
    d.classify(path)
        .unwrap_or_else(|| panic!("{} is not listed", path.display()))
}

/// The admin folder git keeps for the linked worktree at `wt`: `<common>/worktrees/<id>`.
fn admin_folder(fake: &FakeHome, wt: &Path) -> PathBuf {
    PathBuf::from(fake.git_stdout(wt, &["rev-parse", "--absolute-git-dir"]))
}

#[test]
fn worktree_changed_today_or_with_process_inside_is_in_use() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let busy = fake.worktree(&repo, "busy", Some("b1"));
    let fresh = fake.worktree(&repo, "fresh", Some("b2"));
    let idle = fake.worktree(&repo, "idle", Some("b3"));
    let busy = paths::resolve(&busy).unwrap();
    // Two days ahead: everything made now is two days old, except what is changed "today".
    let now = SystemTime::now() + 2 * DAY;
    let today = fresh.join("today.txt");
    fs::write(&today, "x").unwrap();
    set_mtime(&today, now - Duration::from_secs(3600));
    let d = detector(&fake, now, known(&[busy.join("Sources")]));
    assert!(is_yes(&classify(&d, &busy).in_use));
    assert!(is_yes(&classify(&d, &fresh).in_use));
    let idle = classify(&d, &idle);
    assert_eq!(idle.in_use, InUse::No, "{:?}", idle.problems);
    assert!(!idle.has_problem(codes::IN_USE_UNKNOWN));
}

#[test]
fn lsof_that_hangs_or_fails_means_unknown_not_idle() {
    #[cfg(unix)]
    {
        use aftersweep_core::inuse::lsof_dirs;
        use std::os::unix::fs::PermissionsExt;
        use std::time::Instant;
        let tmp = tempfile::TempDir::new().unwrap();
        let script = |name: &str, body: &str| {
            let path = tmp.path().join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let hang = script("slow-lsof", "exec sleep 20");
        let fail = script("bad-lsof", "exit 1");
        let empty = script("empty-lsof", "exit 0");
        let start = Instant::now();
        assert!(matches!(
            lsof_dirs(&hang, Duration::from_millis(500)),
            ProcessDirs::Unknown(_)
        ));
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(matches!(
            lsof_dirs(&fail, Duration::from_secs(5)),
            ProcessDirs::Unknown(_)
        ));
        assert!(matches!(
            lsof_dirs(&empty, Duration::from_secs(5)),
            ProcessDirs::Unknown(_)
        ));
        let missing = tmp.path().join("no-such-lsof");
        assert!(matches!(
            lsof_dirs(&missing, Duration::from_secs(5)),
            ProcessDirs::Unknown(_)
        ));
    }
    #[cfg(target_os = "macos")]
    match aftersweep_core::inuse::lsof_dirs(Path::new("/usr/sbin/lsof"), Duration::from_secs(30)) {
        ProcessDirs::Known(dirs) => assert!(!dirs.is_empty()),
        ProcessDirs::Unknown(why) => panic!("lsof: {why}"),
    }

    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let idle = fake.worktree(&repo, "idle", Some("b"));
    let now = SystemTime::now() + 2 * DAY;
    assert_eq!(
        classify(&detector(&fake, now, known(&[])), &idle).in_use,
        InUse::No
    );
    let unknown = classify(
        &detector(&fake, now, ProcessDirs::Unknown("lsof timed out".into())),
        &idle,
    );
    assert!(is_unknown(&unknown.in_use));
    assert!(unknown.has_problem(codes::IN_USE_UNKNOWN));
    assert!(
        unknown
            .problems
            .iter()
            .any(|p| p.code == codes::IN_USE_UNKNOWN && p.text.contains("lsof timed out"))
    );
}

#[test]
fn git_index_lock_in_admin_folder_means_in_use() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "proj/.worktrees/a", Some("b"));
    let now = SystemTime::now() + 2 * DAY;
    let d = detector(&fake, now, known(&[]));
    assert_eq!(classify(&d, &wt).in_use, InUse::No);
    let admin = admin_folder(&fake, &wt);
    assert!(admin.ends_with("worktrees/a") || admin.ends_with(r"worktrees\a"));
    let lock = admin.join("index.lock");
    fs::write(&lock, "").unwrap();
    assert!(is_yes(&classify(&d, &wt).in_use));
    // The same through `in_use` directly, and the main checkout's own lock doesn't count for it.
    let clock = FixedClock(now);
    assert!(is_yes(&in_use(&wt, &known(&[]), &clock, Some(&admin))));
    fs::remove_file(&lock).unwrap();
    fs::write(repo.join(".git").join("index.lock"), "").unwrap();
    assert_eq!(in_use(&wt, &known(&[]), &clock, Some(&admin)), InUse::No);
    // An admin folder that can't be read is unknown, never idle.
    let gone = admin.with_file_name("no-such-entry");
    assert!(is_unknown(&in_use(&wt, &known(&[]), &clock, Some(&gone))));
}

#[test]
fn main_checkout_index_lock_makes_build_output_in_use() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    fake.write("proj/.gitignore", "node_modules/\n");
    fake.git(&repo, &["add", ".gitignore"]);
    fake.git(&repo, &["commit", "-q", "-m", "ignore"]);
    let output = repo.join("node_modules");
    fs::create_dir(&output).unwrap();
    fs::write(output.join("x.js"), "x").unwrap();
    let now = SystemTime::now() + 31 * DAY;
    let d = detector(&fake, now, known(&[]));
    let item = classify(&d, &output);
    assert_eq!(item.kind, Kind::Regenerable);
    assert_eq!(item.in_use, InUse::No);
    fs::write(repo.join(".git").join("index.lock"), "").unwrap();
    assert!(is_yes(&classify(&d, &output).in_use));
}

#[cfg(unix)]
#[test]
fn unreadable_process_is_reported_not_ignored() {
    use aftersweep_core::inuse::proc_dirs;
    use std::os::unix::fs::{MetadataExt, symlink};
    let tmp = tempfile::TempDir::new().unwrap();
    let proc_root = tmp.path().join("proc");
    let work = tmp.path().join("work");
    fs::create_dir_all(&work).unwrap();
    // 100: a readable working folder. 200: ended (no `cwd` any more). 300: a `cwd` that can't be
    // read as a link. `self` and `stat` are not processes.
    fs::create_dir_all(proc_root.join("100")).unwrap();
    symlink(&work, proc_root.join("100/cwd")).unwrap();
    fs::create_dir_all(proc_root.join("200")).unwrap();
    fs::create_dir_all(proc_root.join("300")).unwrap();
    fs::write(proc_root.join("300/cwd"), "not a link").unwrap();
    fs::create_dir_all(proc_root.join("self")).unwrap();
    fs::write(proc_root.join("stat"), "").unwrap();
    let uid = fs::metadata(&proc_root).unwrap().uid();

    let (dirs, problems) = proc_dirs(&proc_root, uid);
    assert_eq!(dirs, ProcessDirs::Known(vec![work.clone()]));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].code, codes::PROCESS_UNREADABLE);
    assert!(problems[0].text.contains("300"));
    assert!(!problems.iter().any(|p| p.text.contains("200")));

    // Another user's processes are not looked at.
    let (dirs, _) = proc_dirs(&proc_root, uid.wrapping_add(1));
    assert!(matches!(dirs, ProcessDirs::Unknown(_)));
    // Listing the processes at all fails: unknown.
    let (dirs, _) = proc_dirs(&tmp.path().join("no-proc"), uid);
    assert!(matches!(dirs, ProcessDirs::Unknown(_)));
    // An item where process 100 works is in use; elsewhere it is idle.
    let clock = FixedClock(SystemTime::now() + 2 * DAY);
    let known = ProcessDirs::Known(vec![work.clone()]);
    assert!(is_yes(&in_use(&work, &known, &clock, None)));
    let other = tmp.path().join("other");
    fs::create_dir(&other).unwrap();
    assert_eq!(in_use(&other, &known, &clock, None), InUse::No);
}

#[cfg(unix)]
#[test]
fn process_folder_is_matched_by_identity_not_text() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::TempDir::new().unwrap();
    let item = tmp.path().join("item");
    fs::create_dir_all(item.join("src")).unwrap();
    let alias = tmp.path().join("alias");
    symlink(&item, &alias).unwrap();
    let clock = FixedClock(SystemTime::now() + 2 * DAY);
    // The process's folder is spelled through a link to the item.
    let dirs = ProcessDirs::Known(vec![alias.join("src")]);
    assert!(is_yes(&in_use(&item, &dirs, &clock, None)));
    // A sibling whose name starts the same is not inside.
    let sibling = tmp.path().join("item-2");
    fs::create_dir(&sibling).unwrap();
    let dirs = ProcessDirs::Known(vec![sibling.clone()]);
    assert_eq!(in_use(&item, &dirs, &clock, None), InUse::No);
}

#[test]
fn change_walk_skips_build_output_and_git_internals() {
    let tmp = tempfile::TempDir::new().unwrap();
    let item = tmp.path().join("clone");
    for dir in ["node_modules/pkg", ".git/objects/ab", "src"] {
        fs::create_dir_all(item.join(dir)).unwrap();
    }
    fs::write(item.join("node_modules/pkg/index.js"), "x").unwrap();
    fs::write(item.join(".git/objects/ab/cd"), "x").unwrap();
    fs::write(item.join(".git/index"), "x").unwrap();
    fs::write(item.join("src/main.rs"), "x").unwrap();
    let now = SystemTime::now() + 2 * DAY;
    let recent = now - Duration::from_secs(3600);
    let clock = FixedClock(now);
    let none = ProcessDirs::Known(Vec::new());
    assert_eq!(in_use(&item, &none, &clock, None), InUse::No);
    // Build output and most git internals don't count.
    set_mtime(&item.join("node_modules/pkg/index.js"), recent);
    set_mtime(&item.join(".git/objects/ab/cd"), recent);
    assert_eq!(in_use(&item, &none, &clock, None), InUse::No);
    // The files that move on commit, checkout and staging do, and so does everything else.
    set_mtime(&item.join(".git/index"), recent);
    assert!(is_yes(&in_use(&item, &none, &clock, None)));
    set_mtime(&item.join(".git/index"), SystemTime::now());
    set_mtime(&item.join("src/main.rs"), recent);
    assert!(is_yes(&in_use(&item, &none, &clock, None)));
    // Just outside the window is idle.
    set_mtime(
        &item.join("src/main.rs"),
        now - IN_USE_WINDOW - Duration::from_secs(60),
    );
    assert_eq!(in_use(&item, &none, &clock, None), InUse::No);
}

#[cfg(unix)]
#[test]
fn partial_walk_can_prove_in_use_but_never_idle() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::TempDir::new().unwrap();
    let item = tmp.path().join("item");
    let locked = item.join("locked");
    fs::create_dir_all(&locked).unwrap();
    fs::write(locked.join("f"), "x").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&locked).is_ok() {
        // Running as root: nothing is unreadable.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let now = SystemTime::now() + 2 * DAY;
    let clock = FixedClock(now);
    let none = ProcessDirs::Known(Vec::new());
    let state = in_use(&item, &none, &clock, None);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(is_unknown(&state), "{state:?}");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    fs::write(item.join("new.txt"), "x").unwrap();
    set_mtime(&item.join("new.txt"), now - Duration::from_secs(60));
    let state = in_use(&item, &none, &clock, None);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(is_yes(&state), "{state:?}");
}

#[cfg(windows)]
#[test]
fn file_held_open_makes_item_in_use() {
    let tmp = tempfile::TempDir::new().unwrap();
    let item = tmp.path().join("item");
    fs::create_dir(&item).unwrap();
    let held = item.join("held.txt");
    fs::write(&held, "x").unwrap();
    let clock = FixedClock(SystemTime::now() + 2 * DAY);
    let none = ProcessDirs::Known(Vec::new());
    assert_eq!(in_use(&item, &none, &clock, None), InUse::No);
    let open = fs::File::open(&held).unwrap();
    assert!(is_yes(&in_use(&item, &none, &clock, None)));
    drop(open);
}

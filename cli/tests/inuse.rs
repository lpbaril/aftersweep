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
use aftersweep_core::inuse::{ChangeWalk, IN_USE_WINDOW, ProcessDirs, in_use, in_use_with};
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
        use std::time::Instant;
        let tmp = tempfile::TempDir::new().unwrap();
        let script = |name: &str, body: &str| support::write_script(&tmp.path().join(name), body);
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
        ProcessDirs::Known(dirs) | ProcessDirs::Partial { dirs, .. } => assert!(!dirs.is_empty()),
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

/// A fake `/proc/<pid>` whose working folder can't be read, with what else Linux says about it.
#[cfg(unix)]
fn hidden_process(proc_root: &Path, pid: u32, comm: &str, parent: u32, uid: u32, cgroup: &str) {
    let dir = proc_root.join(pid.to_string());
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("cwd"), "not a link").unwrap();
    fs::write(dir.join("comm"), format!("{comm}\n")).unwrap();
    let status = format!("Name:\t{comm}\nPPid:\t{parent}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n");
    fs::write(dir.join("status"), status).unwrap();
    fs::write(dir.join("cgroup"), format!("0::{cgroup}\n")).unwrap();
}

/// The pids named by the problems, in order.
#[cfg(unix)]
fn reported(problems: &[Problem]) -> Vec<u32> {
    let mut pids: Vec<u32> = problems
        .iter()
        .map(|p| {
            assert_eq!(p.code, codes::PROCESS_UNREADABLE);
            let rest = p.text.split("process ").nth(1).unwrap();
            rest.split(' ').next().unwrap().parse().unwrap()
        })
        .collect();
    pids.sort_unstable();
    pids
}

/// Every Linux login has a few processes whose working folder even their owner can't read. They
/// never work in a project, so they aren't reported.
#[cfg(unix)]
#[test]
fn login_services_are_not_reported() {
    use aftersweep_core::inuse::proc_dirs;
    use std::os::unix::fs::{MetadataExt, symlink};
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().join("proc");
    let work = tmp.path().join("work");
    fs::create_dir_all(root.join("100")).unwrap();
    fs::create_dir_all(&work).unwrap();
    symlink(&work, root.join("100/cwd")).unwrap();
    let uid = fs::metadata(&root).unwrap().uid();
    let manager = format!("/user.slice/user-{uid}.slice/user@{uid}.service/init.scope");
    let session = format!("/user.slice/user-{uid}.slice/session-5.scope");
    // The user's own systemd and its helper; the unprivileged half of an ssh login (named `sshd`
    // before OpenSSH 9.8), started by the server's root half.
    hidden_process(&root, 201, "systemd", 1, uid, &manager);
    hidden_process(&root, 202, "(sd-pam)", 201, uid, &manager);
    hidden_process(&root, 300, "sshd-session", 1, 0, &session);
    hidden_process(&root, 301, "sshd-session", 300, uid, &session);
    hidden_process(&root, 310, "sshd", 1, 0, &session);
    hidden_process(&root, 311, "sshd", 310, uid, &session);
    // Two hierarchies, as with cgroup v1.
    hidden_process(&root, 203, "systemd", 1, uid, &manager);
    let v1 = format!("4:memory:/user.slice\n1:name=systemd:{manager}\n");
    fs::write(root.join("203/cgroup"), v1).unwrap();
    // The server's root halves are reported only because these fake folders belong to the user
    // running the test; real ones belong to root and are skipped as another user's.
    let (dirs, problems) = proc_dirs(&root, uid);
    assert_eq!(dirs, ProcessDirs::Known(vec![work.clone()]));
    assert_eq!(reported(&problems), vec![300, 310], "{problems:?}");
    // One whose working folder can be read counts like any other process.
    fs::remove_file(root.join("201/cwd")).unwrap();
    let elsewhere = tmp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, root.join("201/cwd")).unwrap();
    let (dirs, _) = proc_dirs(&root, uid);
    assert_eq!(dirs, ProcessDirs::Known(vec![elsewhere, work]));
}

/// Anything that only resembles a login service is still reported: unknown is never clean.
#[cfg(unix)]
#[test]
fn lookalikes_of_login_services_are_still_reported() {
    use aftersweep_core::inuse::proc_dirs;
    use std::os::unix::fs::{MetadataExt, symlink};
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().join("proc");
    fs::create_dir_all(root.join("100")).unwrap();
    symlink(tmp.path(), root.join("100/cwd")).unwrap();
    let uid = fs::metadata(&root).unwrap().uid();
    let other = uid + 1;
    let slice = format!("/user.slice/user-{uid}.slice");
    let session = format!("{slice}/session-5.scope");
    // Named like systemd, but running as an app, in a login session, in another user's manager, or
    // below the manager's own group.
    let app = format!("{slice}/user@{uid}.service/app.slice/editor.scope");
    hidden_process(&root, 401, "systemd", 1, uid, &app);
    hidden_process(&root, 402, "(sd-pam)", 1, uid, &session);
    let others = format!("/user.slice/user-{other}.slice/user@{other}.service/init.scope");
    hidden_process(&root, 403, "systemd", 1, uid, &others);
    let below = format!("{slice}/user@{uid}.service/init.scope/x");
    hidden_process(&root, 404, "systemd", 1, uid, &below);
    // In the manager's group, but not one of its two processes.
    let manager = format!("{slice}/user@{uid}.service/init.scope");
    hidden_process(&root, 405, "bash", 201, uid, &manager);
    // Named like the ssh session, but started by the user's own process, by a root process that
    // isn't the ssh server, or by one that is gone; and another program the ssh server started.
    hidden_process(&root, 500, "sshd-session", 1, other, &session);
    hidden_process(&root, 501, "sshd-session", 500, uid, &session);
    hidden_process(&root, 510, "cron", 1, 0, &session);
    hidden_process(&root, 511, "sshd-session", 510, uid, &session);
    hidden_process(&root, 521, "sshd-session", 9999, uid, &session);
    hidden_process(&root, 530, "sshd-session", 1, 0, &session);
    hidden_process(&root, 531, "vim", 530, uid, &session);
    // Nothing else can be read about it.
    fs::create_dir_all(root.join("600")).unwrap();
    fs::write(root.join("600/cwd"), "not a link").unwrap();
    let (_, problems) = proc_dirs(&root, uid);
    let expected = vec![
        401, 402, 403, 404, 405, 500, 501, 510, 511, 521, 530, 531, 600,
    ];
    assert_eq!(reported(&problems), expected, "{problems:?}");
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

/// The environment variable that makes `hold_file_open_for_test` hold a file open.
#[cfg(windows)]
const HOLD: &str = "AFTERSWEEP_TEST_HOLD_FILE";

/// Run by `file_held_open_makes_item_in_use` as a child process: holds the file named in `HOLD`
/// open until killed. Does nothing in a normal test run.
#[cfg(windows)]
#[test]
fn hold_file_open_for_test() {
    let Some(path) = std::env::var_os(HOLD) else {
        return;
    };
    let _file = fs::File::open(&path).unwrap();
    println!("holding the file open");
    std::thread::sleep(Duration::from_secs(120));
}

#[cfg(windows)]
#[test]
fn file_held_open_makes_item_in_use() {
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    struct Kill(Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let tmp = tempfile::TempDir::new().unwrap();
    let item = tmp.path().join("item");
    fs::create_dir(&item).unwrap();
    let held = item.join("held.txt");
    fs::write(&held, "x").unwrap();
    let clock = FixedClock(SystemTime::now() + 2 * DAY);
    let none = ProcessDirs::Known(Vec::new());
    assert_eq!(in_use(&item, &none, &clock, None), InUse::No);
    // Another process holds it: this test binary again, running only the helper above.
    let mut child = Kill(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "hold_file_open_for_test", "--nocapture"])
            .env(HOLD, &held)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let out = BufReader::new(child.0.stdout.take().unwrap());
    let holding = out
        .lines()
        .map_while(Result::ok)
        .any(|line| line.contains("holding the file open"));
    assert!(holding, "the helper process didn't open the file");
    assert!(is_yes(&in_use(&item, &none, &clock, None)));
    drop(child);
}

#[cfg(windows)]
#[test]
fn too_many_files_to_check_for_open_handles_is_unknown() {
    use aftersweep_core::inuse::MAX_OPEN_FILE_CHECKS;
    let tmp = tempfile::TempDir::new().unwrap();
    let item = tmp.path().join("item");
    fs::create_dir(&item).unwrap();
    for n in 0..=MAX_OPEN_FILE_CHECKS {
        fs::write(item.join(format!("f{n}")), "x").unwrap();
    }
    let clock = FixedClock(SystemTime::now() + 2 * DAY);
    let none = ProcessDirs::Known(Vec::new());
    match in_use(&item, &none, &clock, None) {
        InUse::Unknown { why } => assert!(why.contains("open handles"), "{why}"),
        other => panic!("{other:?}"),
    }
}

/// A fake `lsof` that prints `names` as `n` lines of one process each (as lsof's text).
#[cfg(unix)]
fn fake_lsof(dir: &Path, names: &[&[u8]]) -> ProcessDirs {
    let mut out = Vec::new();
    for (pid, name) in names.iter().enumerate() {
        out.extend_from_slice(format!("p{}\nfcwd\nn", pid + 1).as_bytes());
        out.extend_from_slice(name);
        out.push(b'\n');
    }
    let text = dir.join("lsof-out.txt");
    fs::write(&text, out).unwrap();
    let quoted = text.to_str().unwrap().replace('\'', r"'\''");
    let script = support::write_script(&dir.join("lsof"), &format!("exec cat '{quoted}'"));
    aftersweep_core::inuse::lsof_dirs(&script, Duration::from_secs(10))
}

#[cfg(unix)]
#[test]
fn lsof_escaped_names_are_read_back() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let tmp = tempfile::TempDir::new().unwrap();
    let base = paths::resolve(tmp.path()).unwrap();
    let bin = tempfile::TempDir::new().unwrap();
    let make = |name: &[u8]| {
        let path = base.join(OsStr::from_bytes(name));
        fs::create_dir_all(path.join("src")).unwrap();
        path
    };
    let other = make(b"other");
    let clock = FixedClock(SystemTime::now() + 2 * DAY);
    let at = |escaped: &[u8]| {
        let mut name = base.as_os_str().as_bytes().to_vec();
        name.push(b'/');
        name.extend_from_slice(escaped);
        name
    };
    // How lsof prints each name with LC_ALL=C (checked against /usr/sbin/lsof on macOS).
    let cases: [(&[u8], &[u8]); 11] = [
        (b"caf\xc3\xa9", br"caf\xc3\xa9/src"),
        (br"back\slash", br"back\\slash"),
        (b"new\nline", br"new\nline/src"),
        (b"tab\tbed", br"tab\tbed"),
        (b"cr\ry", br"cr\ry"),
        (b"bs\x08y", br"bs\by"),
        (b"ff\x0cy", br"ff\fy"),
        (b"del\x7fy", br"del\x7fy"),
        // `^` then a backslash: lsof doubles the backslash, so `^\\n` is `^`, `\`, `n`...
        (br"x^\ny", br"x^\\ny"),
        // ...and `^\` alone is 0x1c, `^[` escape.
        (b"fs\x1cy", br"fs^\y"),
        (b"es\x1by", br"es^[y"),
    ];
    for (real, printed) in cases {
        let item = make(real);
        let dirs = fake_lsof(bin.path(), &[&at(printed)]);
        assert!(matches!(dirs, ProcessDirs::Known(_)), "{dirs:?}");
        assert!(is_yes(&in_use(&item, &dirs, &clock, None)), "{dirs:?}");
        assert_eq!(in_use(&other, &dirs, &clock, None), InUse::No);
    }
    // `^A` is a control character or the two characters: either may be the process's folder.
    let control = make(b"x\x01y");
    let caret = make(b"x^Ay");
    let dirs = fake_lsof(bin.path(), &[&at(b"x^Ay")]);
    assert!(is_yes(&in_use(&control, &dirs, &clock, None)), "{dirs:?}");
    assert!(is_yes(&in_use(&caret, &dirs, &clock, None)), "{dirs:?}");
    assert_eq!(in_use(&other, &dirs, &clock, None), InUse::No);
    // lsof prints byte 0xff as `^?`: that too is read both ways. (APFS refuses a name that isn't
    // UTF-8, so the 0xff folder is checked among the readings, not made.)
    let literal = make(b"ab^?c");
    let dirs = fake_lsof(bin.path(), &[&at(b"ab^?c")]);
    let ProcessDirs::Known(readings) = &dirs else {
        panic!("{dirs:?}");
    };
    let read = |name: &[u8]| base.join(OsStr::from_bytes(name));
    assert_eq!(readings, &[read(b"ab^?c"), read(b"ab\xffc")]);
    assert!(is_yes(&in_use(&literal, &dirs, &clock, None)), "{dirs:?}");
    assert_eq!(in_use(&other, &dirs, &clock, None), InUse::No);
    // Too many `^` to try every reading: not known.
    let dirs = fake_lsof(bin.path(), &[&at(b"m^Am^Am^Am^Am^Am^Am^A")]);
    assert!(matches!(dirs, ProcessDirs::Partial { .. }), "{dirs:?}");
    // An escape lsof doesn't write: the folder can't be known, so no item is idle...
    let dirs = fake_lsof(bin.path(), &[&at(br"odd\qname")]);
    assert!(matches!(dirs, ProcessDirs::Partial { .. }), "{dirs:?}");
    match in_use(&other, &dirs, &clock, None) {
        InUse::Unknown { why } => assert!(why.contains(r"odd\\qname"), "{why}"),
        state => panic!("{state:?}"),
    }
    // ...but another process can still show one in use.
    let dirs = fake_lsof(bin.path(), &[&at(br"odd\qname"), &at(b"other/src")]);
    assert!(is_yes(&in_use(&other, &dirs, &clock, None)));
}

#[cfg(unix)]
#[test]
fn lsof_runs_in_the_c_locale() {
    let bin = tempfile::TempDir::new().unwrap();
    let script = support::write_script(
        &bin.path().join("lsof"),
        "printf 'p1\\nfcwd\\nn/%s\\n' \"$LC_ALL\"",
    );
    assert_eq!(
        aftersweep_core::inuse::lsof_dirs(&script, Duration::from_secs(10)),
        ProcessDirs::Known(vec![PathBuf::from("/C")])
    );
}

#[test]
fn change_walk_stops_at_its_entry_limit_or_the_first_change() {
    let tmp = tempfile::TempDir::new().unwrap();
    let item = tmp.path().join("item");
    fs::create_dir_all(item.join("sub")).unwrap();
    for n in 0..20 {
        fs::write(item.join("sub").join(format!("f{n}")), "x").unwrap();
    }
    let now = SystemTime::now() + 2 * DAY;
    let clock = FixedClock(now);
    let none = ProcessDirs::Known(Vec::new());
    let bounded = |max_entries| ChangeWalk {
        max_entries,
        build_output: false,
    };
    assert_eq!(in_use(&item, &none, &clock, None), InUse::No);
    match in_use_with(&item, &none, &clock, None, bounded(5)) {
        InUse::Unknown { why } => assert!(why.contains("stopped after 5 entries"), "{why}"),
        state => panic!("{state:?}"),
    }
    // A recent change found before the limit proves it in use.
    set_mtime(&item, now - Duration::from_secs(60));
    assert!(is_yes(&in_use_with(&item, &none, &clock, None, bounded(0))));
}

#[test]
fn build_output_item_walks_folders_named_like_build_output() {
    let tmp = tempfile::TempDir::new().unwrap();
    let item = tmp.path().join("node_modules");
    fs::create_dir_all(item.join("dist")).unwrap();
    let file = item.join("dist").join("x.js");
    fs::write(&file, "x").unwrap();
    let now = SystemTime::now() + 2 * DAY;
    set_mtime(&file, now - Duration::from_secs(60));
    let clock = FixedClock(now);
    let none = ProcessDirs::Known(Vec::new());
    let walk = |build_output| ChangeWalk {
        build_output,
        ..ChangeWalk::default()
    };
    // In a checkout, `dist` at the top is build output and doesn't count...
    assert_eq!(
        in_use_with(&item, &none, &clock, None, walk(false)),
        InUse::No
    );
    // ...but inside build output everything does.
    assert!(is_yes(&in_use_with(&item, &none, &clock, None, walk(true))));
}

#[test]
fn single_path_check_carries_unreadable_processes() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let idle = fake.worktree(&repo, "idle", Some("b"));
    let now = SystemTime::now() + 2 * DAY;
    let home = fake.home();
    let d = Detector::new(
        home.clone(),
        Vec::new(),
        Git::find().expect("find git"),
        Box::new(FixedClock(now)),
        LocationEnv::new(Vec::new(), false, &home),
    )
    .with_processes(Box::new(|| {
        let problem = Problem::new(
            codes::PROCESS_UNREADABLE,
            "the working folder of process 300 could not be read",
        );
        (ProcessDirs::Known(Vec::new()), vec![problem])
    }))
    .with_histories(HistorySources::new(
        Vec::new(),
        fake.root().join("no-claude"),
        None,
    ));
    // Design rule 9: a process that can't be read is reported, once, for the whole scan; it
    // doesn't make every item unknown.
    let scan = d.scan();
    assert!(
        scan.problems
            .iter()
            .any(|p| p.code == codes::PROCESS_UNREADABLE)
    );
    let listed = scan
        .groups
        .iter()
        .flat_map(|g| g.items.iter())
        .find(|i| paths::same_path(&i.path, &idle).unwrap_or(false))
        .expect("listed")
        .clone();
    assert_eq!(listed.in_use, InUse::No);
    assert!(!listed.has_problem(codes::PROCESS_UNREADABLE));
    // A check of one path (as stage 2 does before acting) decides in-use the same way, and
    // carries the scan-level problem on the item, so it still needs a person.
    let item = classify(&d, &idle);
    assert_eq!(item.in_use, InUse::No, "{:?}", item.in_use);
    assert!(!item.has_problem(codes::IN_USE_UNKNOWN));
    assert!(item.has_problem(codes::PROCESS_UNREADABLE));
    assert!(item.needs_person());
    let mut without = item.clone();
    without
        .problems
        .retain(|p| p.code != codes::PROCESS_UNREADABLE);
    assert_eq!(without, listed);
}

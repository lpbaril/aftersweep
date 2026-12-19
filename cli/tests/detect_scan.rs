//! Scan roots, task folders, regenerable output and grouping: ported from
//! `AgentLeftoverDetectorTests.swift`, plus `--root`, cloud locations, unreadable folders (Review
//! Focus 4) and a large build folder (Review Focus 5).
//!
//! Instead of ageing folders, the detector's clock is set days ahead: a folder made now is then
//! that many days old, on every system.

mod support;

use aftersweep_core::authors::HistorySources;
use aftersweep_core::clock::FixedClock;
use aftersweep_core::detect::Detector;
use aftersweep_core::detect::tasks::matches_task_name;
use aftersweep_core::git::Git;
use aftersweep_core::inuse::ProcessDirs;
use aftersweep_core::location::{CloudRoot, Location, LocationEnv};
use aftersweep_core::model::{AgentTag, InUse, Kind, Leftover, Scan, codes};
use aftersweep_core::paths::{self, same_path};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use support::FakeHome;

const DAY: u64 = 24 * 60 * 60;

fn git() -> Git {
    Git::find().expect("find git")
}

/// A detector whose clock is `days` days ahead, with no extra roots, no cloud folders, no process
/// working anywhere and no agent history.
fn detector(fake: &FakeHome, days: u64) -> Detector {
    detector_with(fake, days, Vec::new(), Vec::new())
}

fn detector_with(
    fake: &FakeHome,
    days: u64,
    extra_roots: Vec<PathBuf>,
    clouds: Vec<CloudRoot>,
) -> Detector {
    detector_full(fake, days, extra_roots, clouds, git())
}

fn detector_full(
    fake: &FakeHome,
    days: u64,
    extra_roots: Vec<PathBuf>,
    clouds: Vec<CloudRoot>,
    git: Git,
) -> Detector {
    let now = SystemTime::now() + Duration::from_secs(days * DAY);
    let location = LocationEnv::new(clouds, false, &fake.home());
    Detector::new(
        fake.home(),
        extra_roots,
        git,
        Box::new(FixedClock(now)),
        location,
    )
    .with_processes(Box::new(|| (ProcessDirs::Known(Vec::new()), Vec::new())))
    .with_histories(HistorySources::new(
        Vec::new(),
        fake.root().join("no-claude-history"),
        None,
    ))
}

fn items(scan: &Scan) -> Vec<&Leftover> {
    scan.groups.iter().flat_map(|g| g.items.iter()).collect()
}

fn same(a: &Path, b: &Path) -> bool {
    same_path(a, b).unwrap_or(false)
}

fn find<'a>(scan: &'a Scan, path: &Path) -> Option<&'a Leftover> {
    items(scan).into_iter().find(|i| same(&i.path, path))
}

fn dir(path: &Path) -> PathBuf {
    fs::create_dir_all(path).unwrap();
    path.to_path_buf()
}

fn add_commit(fake: &FakeHome, name: &str, dir: &Path) {
    fs::write(dir.join(name), format!("{name}\n")).unwrap();
    fake.git(dir, &["add", "-A"]);
    fake.git(dir, &["commit", "-q", "-m", name]);
}

#[test]
fn task_folder_name_patterns() {
    let fake = FakeHome::new();
    let matches = [
        "tkt155-w20261208-d25",
        "tkt262-uv-w20261208-d25",
        "abc12-2026-12-08",
    ];
    let misses = [
        "Screenshots 2026-12-08",
        "tkt-archive",
        "eval-data",
        "Documents",
        "GitHub",
        "Movies",
        "w20261208",
    ];
    for name in matches.iter().chain(&misses) {
        dir(&fake.home().join(name));
    }
    let d = detector(&fake, 8);
    let scan = d.scan();
    let mut found: Vec<String> = items(&scan)
        .iter()
        .filter(|i| i.kind == Kind::TaskFolder)
        .map(|i| i.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    found.sort();
    let mut expected: Vec<String> = matches.iter().map(|s| s.to_string()).collect();
    expected.sort();
    assert_eq!(found, expected);
    for name in misses {
        assert!(d.classify(&fake.home().join(name)).is_none(), "{name}");
        assert!(!matches_task_name(name), "{name}");
    }
    for name in matches {
        assert!(matches_task_name(name), "{name}");
    }
}

#[test]
fn task_folder_with_bb_marker_and_no_pattern_matches() {
    let fake = FakeHome::new();
    let folder = dir(&fake.home().join("scratch"));
    fs::write(folder.join(".bb-env-setup.sh"), "echo\n").unwrap();
    let scan = detector(&fake, 8).scan();
    let found = find(&scan, &folder).expect("listed");
    assert_eq!(found.kind, Kind::TaskFolder);
    assert_eq!(found.markers, vec![AgentTag::Bb]);
    assert_eq!(found.project, None);
    // No repository: nothing is committed anywhere, so every file is uncommitted work.
    assert_eq!(found.dirty, Some(vec![PathBuf::from(".bb-env-setup.sh")]));
    assert_eq!(found.unpushed, Some(0));
    assert_eq!(found.has_stash, Some(false));
    assert_eq!(found.ignored_other, Some(vec![]));
    assert!(found.size.is_some());
    assert!(found.modified.is_some());
    assert!(found.problems.is_empty(), "{:?}", found.problems);
}

#[test]
fn task_folder_younger_than_7_days_is_skipped() {
    let fake = FakeHome::new();
    let folder = dir(&fake.home().join("tkt155-w20261208-d25"));
    let d = detector(&fake, 3);
    assert!(d.scan().groups.is_empty());
    assert!(d.classify(&folder).is_none());
    assert!(detector(&fake, 8).classify(&folder).is_some());
}

#[test]
fn task_folder_that_is_a_clone_is_task_clone() {
    let fake = FakeHome::new();
    let clone = fake.repo("tkt262-w20261208-d25-checkout");
    let d = detector(&fake, 8);
    assert_eq!(d.classify(&clone).map(|i| i.kind), Some(Kind::TaskClone));
    let scan = d.scan();
    assert_eq!(find(&scan, &clone).map(|i| i.kind), Some(Kind::TaskClone));
    assert!(!d.scan_roots().iter().any(|r| same(r, &clone)));
}

#[test]
fn standard_home_folder_is_never_a_candidate() {
    let fake = FakeHome::new();
    // A checkout with an agent marker would be a task clone anywhere else in the home folder.
    let documents = fake.repo("Documents");
    fs::write(documents.join(".bb-env-setup.sh"), "echo\n").unwrap();
    let elsewhere = fake.repo("scratch");
    fs::write(elsewhere.join(".bb-env-setup.sh"), "echo\n").unwrap();
    let d = detector(&fake, 40);
    assert!(d.classify(&documents).is_none());
    assert_eq!(
        d.classify(&elsewhere).map(|i| i.kind),
        Some(Kind::TaskClone)
    );
    assert!(find(&d.scan(), &documents).is_none());
}

#[test]
fn ignored_output_in_idle_main_checkout() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    dir(&repo.join("node_modules"));
    dir(&repo.join("build")); // not ignored
    let scan = detector(&fake, 31).scan();
    let found = items(&scan);
    let names: Vec<_> = found.iter().map(|i| i.path.file_name().unwrap()).collect();
    assert_eq!(names, vec!["node_modules"]);
    assert_eq!(found[0].kind, Kind::Regenerable);
    assert!(same(found[0].project.as_ref().unwrap(), &repo));
    assert_eq!(found[0].size, Some(0));
    assert!(found[0].problems.is_empty(), "{:?}", found[0].problems);

    // Changed 10 days ago: not idle for 30 days, so nothing.
    assert!(detector(&fake, 10).scan().groups.is_empty());
}

#[test]
fn scan_roots_include_folders_holding_repos() {
    let fake = FakeHome::new();
    fake.repo("GitHub/p");
    dir(&fake.home().join("Music"));
    let roots = detector(&fake, 2).scan_roots();
    assert!(roots.iter().any(|r| same(r, &fake.home())));
    assert!(roots.iter().any(|r| same(r, &fake.home().join("GitHub"))));
    assert!(!roots.iter().any(|r| same(r, &fake.home().join("Music"))));
}

#[test]
fn agent_history_folders_are_never_candidates() {
    let fake = FakeHome::new();
    for history in [".codex", ".bb", ".claude"] {
        let folder = dir(&fake.home().join(history).join("tkt155-w20261208-d25"));
        fs::write(folder.join(".bb-env-setup.sh"), "echo\n").unwrap();
    }
    let d = detector(&fake, 40);
    assert!(d.scan().groups.is_empty());
    let inside = fake.home().join(".codex/tkt155-w20261208-d25");
    assert!(d.classify(&inside).is_none());
    // A root can't override the exclusion.
    let rooted = detector_with(&fake, 40, vec![fake.home().join(".codex")], Vec::new());
    assert!(rooted.scan().groups.is_empty());
    assert!(rooted.classify(&inside).is_none());
}

#[test]
fn groups_are_one_per_project_plus_home_folder() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    fs::write(task.join("notes.txt"), "x".repeat(10_000)).unwrap();
    let scan = detector(&fake, 9).scan();
    assert_eq!(scan.groups.len(), 2, "{:#?}", scan.groups);
    let project = scan.groups.iter().find(|g| g.project.is_some()).unwrap();
    assert!(same(project.project.as_ref().unwrap(), &repo));
    assert!(project.items.iter().any(|i| same(&i.path, &wt)));
    let home = scan.groups.iter().find(|g| g.project.is_none()).unwrap();
    assert!(home.items.iter().any(|i| same(&i.path, &task)));
    for group in &scan.groups {
        let known: u64 = group.items.iter().filter_map(|i| i.size).sum();
        assert_eq!(group.sort_bytes, known);
        let mut sorted = group.items.clone();
        sorted.sort_by(|a, b| {
            a.path
                .as_os_str()
                .as_encoded_bytes()
                .cmp(b.path.as_os_str().as_encoded_bytes())
        });
        assert_eq!(group.items, sorted);
    }
    let totals: Vec<u64> = scan.groups.iter().map(|g| g.sort_bytes).collect();
    let mut descending = totals.clone();
    descending.sort_by(|a, b| b.cmp(a));
    assert_eq!(totals, descending);
}

#[test]
fn folder_with_agent_marker_is_never_a_scan_root() {
    let fake = FakeHome::new();
    let folder = dir(&fake.home().join("scratch"));
    fs::write(folder.join(".bb-env-setup.sh"), "echo\n").unwrap();
    fake.repo("scratch/p");
    let roots = detector(&fake, 2).scan_roots();
    assert!(!roots.iter().any(|r| same(r, &folder)));
}

#[test]
fn task_clone_reports_local_commits_and_stash() {
    let fake = FakeHome::new();
    let clone = fake.repo("tkt262-w20261208-d25-checkout");
    add_commit(&fake, "local.txt", &clone);
    fs::write(clone.join("README.md"), "y".repeat(99)).unwrap();
    fake.git(&clone, &["stash", "-q"]);
    let found = detector(&fake, 8).classify(&clone).expect("listed");
    assert_eq!(found.kind, Kind::TaskClone);
    assert!(found.unpushed.unwrap() > 0);
    assert_eq!(found.has_stash, Some(true));
    assert_eq!(found.dirty, Some(vec![]));
    assert!(found.size.unwrap() > 0);
    assert!(found.problems.is_empty(), "{:?}", found.problems);
}

#[test]
fn main_checkout_is_never_a_candidate() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let d = detector(&fake, 40);
    assert!(d.classify(&repo).is_none());
    assert!(find(&d.scan(), &repo).is_none());
}

#[test]
fn worktree_whose_main_checkout_is_outside_scan_roots_is_not_anything() {
    let fake = FakeHome::new();
    let outside = fake.root().join("elsewhere/proj");
    fs::create_dir_all(&outside).unwrap();
    fake.git(&outside, &["init", "-q", "--initial-branch=main"]);
    add_commit(&fake, "README.md", &outside);
    // Named like a task folder: a linked worktree is never one.
    let wt = fake.home().join("tkt155-w20261208-d25");
    fake.git(
        &outside,
        &["worktree", "add", "-q", "-b", "x", wt.to_str().unwrap()],
    );
    let d = detector(&fake, 9);
    assert!(d.classify(&wt).is_none());
    assert!(find(&d.scan(), &wt).is_none());
}

#[test]
fn classify_gives_the_item_the_scan_lists() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    fs::write(wt.join("new.txt"), "new\n").unwrap();
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    fs::write(task.join("notes.txt"), "notes\n").unwrap();
    let d = detector(&fake, 9);
    let scan = d.scan();
    for path in [&wt, &task] {
        let listed = find(&scan, path).expect("listed");
        assert_eq!(d.classify(path).as_ref(), Some(listed));
    }
}

#[test]
fn extra_root_is_scanned_but_never_a_candidate() {
    let fake = FakeHome::new();
    let outside = dir(&fake.root().join("work"));
    let outside_task = dir(&outside.join("tkt155-w20261208-d25"));
    // A root named like a task folder, in the home folder.
    let task_root = dir(&fake.home().join("tkt999-w20261208-d25"));
    let inner_task = dir(&task_root.join("tkt888-w20261208-d25"));
    // A root inside a task-named folder: that folder is the root's ancestor.
    let ancestor = dir(&fake.home().join("tkt777-w20261208-d25"));
    let deep_root = dir(&ancestor.join("inner"));
    let missing = fake.root().join("nope");
    let file = fake.root().join("afile");
    fs::write(&file, "x").unwrap();

    let d = detector_with(
        &fake,
        8,
        vec![
            outside.clone(),
            task_root.clone(),
            deep_root.clone(),
            missing.clone(),
            file.clone(),
        ],
        Vec::new(),
    );
    let roots = d.scan_roots();
    for root in [&outside, &task_root, &deep_root] {
        assert!(roots.iter().any(|r| same(r, root)), "{root:?} in {roots:?}");
    }
    let scan = d.scan();
    assert!(find(&scan, &outside_task).is_some());
    assert!(find(&scan, &inner_task).is_some());
    assert!(find(&scan, &task_root).is_none());
    assert!(find(&scan, &ancestor).is_none());
    assert!(d.classify(&task_root).is_none());
    assert!(d.classify(&ancestor).is_none());
    assert!(d.classify(&outside).is_none());
    for bad in [&missing, &file] {
        let shown = paths::display(bad);
        assert!(
            scan.problems
                .iter()
                .any(|p| p.code == codes::ROOT_UNUSABLE && p.text.contains(&shown)),
            "{shown} in {:?}",
            scan.problems
        );
    }
}

#[test]
fn cloud_item_is_listed_with_location() {
    let fake = FakeHome::new();
    let sync = dir(&fake.home().join("Sync"));
    fake.repo("Sync/proj"); // makes `Sync` a scan root
    let in_cloud = dir(&sync.join("tkt155-w20261208-d25"));
    let local = dir(&fake.home().join("tkt262-w20261208-d25"));
    let cloud = CloudRoot {
        path: sync.clone(),
        provider: "TestCloud".to_string(),
    };
    let scan = detector_with(&fake, 8, Vec::new(), vec![cloud]).scan();
    assert_eq!(
        find(&scan, &in_cloud).expect("listed").location,
        Location::Cloud {
            provider: "TestCloud".to_string()
        }
    );
    assert!(!matches!(
        find(&scan, &local).expect("listed").location,
        Location::Cloud { .. }
    ));
}

/// Makes a folder unreadable for this user until dropped.
struct Locked(PathBuf);

impl Locked {
    #[cfg(unix)]
    fn new(path: &Path) -> Locked {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        Locked(path.to_path_buf())
    }

    /// Denies listing to Everyone; the owner can still change the ACL back.
    #[cfg(windows)]
    fn new(path: &Path) -> Locked {
        let status = std::process::Command::new("icacls")
            .arg(path)
            .args(["/deny", "*S-1-1-0:(RD)"])
            .output()
            .expect("run icacls");
        assert!(status.status.success(), "{status:?}");
        Locked(path.to_path_buf())
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("icacls")
                .arg(&self.0)
                .args(["/remove:d", "*S-1-1-0"])
                .output();
        }
    }
}

#[test]
fn unreadable_folder_is_a_problem_and_scan_continues() {
    let fake = FakeHome::new();
    let locked = dir(&fake.home().join("locked"));
    dir(&locked.join("inside"));
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    let shown = paths::display(&paths::resolve(&locked).unwrap());
    let guard = Locked::new(&locked);
    if fs::read_dir(&locked).is_ok() {
        eprintln!("skipped: this user can read folders it has no permission for (root?)");
        return;
    }
    let scan = detector(&fake, 8).scan();
    drop(guard);
    assert!(find(&scan, &task).is_some(), "{scan:#?}");
    assert!(
        scan.problems
            .iter()
            .any(|p| p.code == codes::UNREADABLE_FOLDER && p.text.contains(&shown)),
        "{shown} in {:?}",
        scan.problems
    );
}

#[cfg(unix)]
#[test]
fn task_folder_with_an_unreadable_entry_has_unknown_size_and_files() {
    let fake = FakeHome::new();
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    fs::write(task.join("notes.txt"), "notes\n").unwrap();
    let secret = dir(&task.join("secret"));
    fs::write(secret.join("key"), "k").unwrap();
    let guard = Locked::new(&secret);
    if fs::read_dir(&secret).is_ok() {
        eprintln!("skipped: this user can read folders it has no permission for (root?)");
        return;
    }
    let found = detector(&fake, 8).classify(&task).expect("listed");
    drop(guard);
    assert_eq!(found.size, None);
    assert_eq!(found.dirty, None);
    // Its age is unknown too: the newest time seen is only of what could be read.
    assert_eq!(found.modified, None);
    // What can't be read may be a repository: no history is known by construction.
    assert_eq!(found.unpushed, None);
    assert_eq!(found.has_stash, None);
    assert_eq!(found.ignored_other, None);
    assert!(found.has_problem(codes::UNREADABLE_ENTRIES), "{found:#?}");
}

#[test]
fn tracked_files_in_build_output_need_a_person() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let build = dir(&repo.join("build"));
    fs::write(build.join("keep.txt"), "tracked\n").unwrap();
    fake.git(&repo, &["add", "build/keep.txt"]);
    fake.git(&repo, &["commit", "-q", "-m", "keep"]);
    fs::write(repo.join(".gitignore"), "build/\n").unwrap();
    let found = detector(&fake, 31).classify(&build).expect("listed");
    assert_eq!(found.kind, Kind::Regenerable);
    assert!(
        found.has_problem(codes::TRACKED_IN_BUILD_OUTPUT),
        "{found:#?}"
    );
    assert_eq!(found.dirty, None);
}

#[test]
fn large_regenerable_folder_size_is_reported() {
    let start = Instant::now();
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    let modules = dir(&repo.join("node_modules"));
    for n in 0..10_000 {
        fs::write(modules.join(format!("f{n}")), b"0123456789").unwrap();
    }
    let scan = detector(&fake, 31).scan();
    let found = find(&scan, &modules).expect("listed");
    assert_eq!(found.kind, Kind::Regenerable);
    assert!(found.size.unwrap() >= 100_000, "{:?}", found.size);
    // On Windows the Restart Manager can't be asked about 10,000 files at the item's top, so
    // whether something has one open is unknown; that is the only problem.
    #[cfg(windows)]
    {
        assert!(
            matches!(found.in_use, InUse::Unknown { ref why } if why.contains("open handles")),
            "{:?}",
            found.in_use
        );
        let codes: Vec<&str> = found.problems.iter().map(|p| p.code.as_str()).collect();
        assert_eq!(codes, [codes::IN_USE_UNKNOWN], "{:?}", found.problems);
    }
    #[cfg(not(windows))]
    {
        assert_eq!(found.in_use, InUse::No);
        assert!(found.problems.is_empty(), "{:?}", found.problems);
    }
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn clone_inside_a_task_folder_makes_its_history_unknown() {
    let fake = FakeHome::new();
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    fs::write(task.join("notes.txt"), "notes\n").unwrap();
    fake.repo("tkt155-w20261208-d25/sub");
    let d = detector(&fake, 8);
    // Design rule 6: a candidate holding a repository is refused, shown under `protected`.
    assert!(d.classify(&task).is_none());
    let scan = d.scan();
    assert!(find(&scan, &task).is_none());
    let found = scan
        .protected
        .iter()
        .find(|p| same(&p.path, &task))
        .and_then(|p| p.refused.as_ref())
        .unwrap_or_else(|| panic!("{:#?}", scan.protected));
    assert_eq!(found.kind, Kind::TaskFolder);
    // R18b: the clone may hold commits and stashes nobody has elsewhere.
    assert_eq!(found.unpushed, None);
    assert_eq!(found.has_stash, None);
    assert_eq!(found.ignored_other, None);
    let problem = found
        .problems
        .iter()
        .find(|p| p.code == codes::NESTED_REPOSITORY)
        .unwrap_or_else(|| panic!("{found:#?}"));
    assert!(
        problem
            .text
            .contains(&paths::display(&found.path.join("sub"))),
        "{problem:?}"
    );
    // The clone's `.git` is one entry, not its internals.
    assert_eq!(
        found.dirty,
        Some(vec![
            PathBuf::from("notes.txt"),
            PathBuf::from("sub/.git"),
            PathBuf::from("sub/README.md"),
        ])
    );
}

#[test]
fn extra_root_that_is_a_main_checkout_is_a_repository() {
    let fake = FakeHome::new();
    let repo = dir(&fake.root().join("work/proj"));
    fake.git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    add_commit(&fake, "README.md", &repo);
    let modules = dir(&repo.join("node_modules"));
    let task_named = dir(&repo.join("tkt155-w20261208-d25"));
    fs::write(task_named.join("notes.txt"), "notes\n").unwrap();
    let d = detector_with(&fake, 40, vec![repo.clone()], Vec::new());
    let scan = d.scan();
    let found = items(&scan);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].kind, Kind::Regenerable);
    assert!(same(&found[0].path, &modules));
    assert!(same(found[0].project.as_ref().unwrap(), &repo));
    // Inside a checkout, a task-named folder is part of the project, not an agent's task folder.
    assert!(d.classify(&task_named).is_none());
    assert!(d.classify(&repo).is_none());
}

#[test]
fn listed_worktree_git_cannot_inspect_is_a_scan_problem() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "proj-side", Some("side"));
    // Its `.git` no longer leads to the repository, but the repository still lists it.
    fs::write(wt.join(".git"), "gitdir: /nonexistent/gitdir\n").unwrap();
    let scan = detector(&fake, 8).scan();
    assert!(find(&scan, &wt).is_none());
    let shown = paths::display(&paths::resolve(&wt).unwrap());
    assert!(
        scan.problems
            .iter()
            .any(|p| p.code == codes::WORKTREE_UNVERIFIED && p.text.contains(&shown)),
        "{:#?}",
        scan.problems
    );
}

/// A git that fails `check-ignore` and runs everything else with the real one.
#[cfg(unix)]
fn git_failing_check_ignore(fake: &FakeHome) -> Git {
    let real = git().executable().to_path_buf();
    let script = support::write_script(
        &dir(&fake.root().join("fake-git")).join("git"),
        &format!(
            "for a in \"$@\"; do\n  if [ \"$a\" = check-ignore ]; then\n    \
             echo 'fatal: check-ignore refused' >&2\n    exit 128\n  fi\ndone\nexec '{}' \"$@\"",
            real.display()
        ),
    );
    Git::at(&script, Duration::from_secs(60)).unwrap()
}

#[cfg(unix)]
#[test]
fn check_ignore_failure_is_a_scan_problem() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    let modules = dir(&repo.join("node_modules"));
    let d = detector_full(
        &fake,
        31,
        Vec::new(),
        Vec::new(),
        git_failing_check_ignore(&fake),
    );
    let scan = d.scan();
    assert!(scan.groups.is_empty(), "{:#?}", scan.groups);
    let shown = paths::display(&paths::resolve(&modules).unwrap());
    assert!(
        scan.problems
            .iter()
            .any(|p| p.code == codes::GIT_FAILED && p.text.contains(&shown)),
        "{:#?}",
        scan.problems
    );
}

#[cfg(windows)]
#[test]
fn app_data_is_a_standard_home_folder() {
    let fake = FakeHome::new();
    fake.repo("AppData/proj");
    let app_data = fake.home().join("AppData");
    let d = detector(&fake, 40);
    assert!(!d.scan_roots().iter().any(|r| same(r, &app_data)));
    // With an agent marker it would be a task folder anywhere else in the home folder.
    fs::write(app_data.join(".bb-env-setup.sh"), "echo\n").unwrap();
    assert!(d.classify(&app_data).is_none());
    assert!(find(&d.scan(), &app_data).is_none());
}

#[test]
fn worktree_whose_git_names_another_checkout_is_a_scan_problem() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "proj-side", Some("side"));
    // A checkout outside the scan with a worktree of its own; `proj-side` is made to point there.
    let other = dir(&fake.root().join("elsewhere/other"));
    fake.git(&other, &["init", "--quiet", "--initial-branch=main"]);
    add_commit(&fake, "README.md", &other);
    let other_wt = fake.root().join("elsewhere/other-wt");
    fake.git(
        &other,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "x",
            other_wt.to_str().unwrap(),
        ],
    );
    let admin = paths::resolve(&other.join(".git/worktrees/other-wt")).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
    let scan = detector(&fake, 8).scan();
    assert!(find(&scan, &wt).is_none());
    let shown = paths::display(&paths::resolve(&wt).unwrap());
    assert!(
        scan.problems
            .iter()
            .any(|p| p.code == codes::WORKTREE_UNVERIFIED && p.text.contains(&shown)),
        "{:#?}",
        scan.problems
    );
}

#[test]
fn group_totals_count_nested_items_once() {
    let fake = FakeHome::new();
    // A task clone is also a main checkout of the scan: its ignored build output is listed too,
    // inside the clone, whose size already counts it.
    let clone = fake.repo("tkt262-w20261208-d25-checkout");
    fs::write(clone.join(".gitignore"), "node_modules/\n").unwrap();
    add_commit(&fake, "ignore", &clone);
    let modules = dir(&clone.join("node_modules/pkg"));
    fs::write(modules.join("index.js"), "x".repeat(50_000)).unwrap();
    let scan = detector(&fake, 40).scan();
    let outer = find(&scan, &clone).expect("the task clone is listed");
    assert_eq!(outer.kind, Kind::TaskClone);
    let inner = find(&scan, &clone.join("node_modules")).expect("its build output is listed");
    assert_eq!(inner.kind, Kind::Regenerable);
    let inner_size = inner.size.expect("known size");
    assert!(inner_size >= 50_000);
    assert!(outer.size.expect("known size") >= inner_size);
    let all: u64 = scan.groups.iter().map(|g| g.sort_bytes).sum();
    let tops: u64 = items(&scan)
        .iter()
        .filter(|i| !same(&i.path, &inner.path))
        .filter_map(|i| i.size)
        .sum();
    assert_eq!(all, tops, "{:#?}", scan.groups);
}

/// A pushed `main`, so only later commits count as unpushed.
fn push_to_new_remote(fake: &FakeHome, repo: &Path, name: &str) {
    let origin = fake.root().join(format!("{name}-origin.git"));
    fake.git(
        &fake.root(),
        &["init", "-q", "--bare", origin.to_str().unwrap()],
    );
    fake.git(repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    fake.git(repo, &["push", "-q", "-u", "origin", "main"]);
}

/// A pristine copy of the fake repo's files somewhere else, for `core.worktree` to point at.
fn pristine_elsewhere(fake: &FakeHome) -> PathBuf {
    let elsewhere = dir(&fake.root().join("elsewhere"));
    fs::write(elsewhere.join("README.md"), "fake repo\n").unwrap();
    elsewhere
}

fn assert_redirected(item: &Leftover) {
    assert!(
        item.has_problem(codes::WORKTREE_REDIRECTED),
        "{:?}",
        item.problems
    );
    assert_eq!(item.dirty, None, "{item:#?}");
    assert_eq!(item.ignored_other, None, "{item:#?}");
    assert_eq!(item.unpushed, None, "{item:#?}");
    assert!(item.needs_person());
}

#[test]
fn task_clone_whose_config_points_git_elsewhere_is_not_clean() {
    let fake = FakeHome::new();
    let clone = fake.repo("tkt262-w20261208-d25-checkout");
    push_to_new_remote(&fake, &clone, "c");
    fs::write(clone.join("unsaved.txt"), "only copy\n").unwrap();
    fs::write(clone.join("README.md"), "edited, not committed\n").unwrap();
    let before = detector(&fake, 8).classify(&clone).expect("listed");
    assert!(
        !before.has_problem(codes::WORKTREE_REDIRECTED),
        "{:?}",
        before.problems
    );
    assert_eq!(
        before.dirty,
        Some(vec![
            PathBuf::from("README.md"),
            PathBuf::from("unsaved.txt")
        ])
    );

    let elsewhere = pristine_elsewhere(&fake);
    fake.git(
        &clone,
        &["config", "core.worktree", elsewhere.to_str().unwrap()],
    );
    let d = detector(&fake, 8);
    let after = d.classify(&clone).expect("listed");
    assert_redirected(&after);
    assert_eq!(after.has_stash, None);
    let scan = d.scan();
    let listed = find(&scan, &clone).expect("listed by the scan too");
    assert_redirected(listed);
}

#[test]
fn bare_flag_in_a_task_clone_config_is_not_clean() {
    let fake = FakeHome::new();
    let clone = fake.repo("tkt262-w20261208-d25-checkout");
    push_to_new_remote(&fake, &clone, "c");
    fs::write(clone.join("unsaved.txt"), "only copy\n").unwrap();
    fake.git(&clone, &["config", "core.bare", "true"]);
    let item = detector(&fake, 8).classify(&clone).expect("listed");
    assert_redirected(&item);
}

#[test]
fn linked_worktree_whose_own_config_points_git_elsewhere_is_not_clean() {
    let fake = FakeHome::new();
    let repo = fake.repo("code/app");
    push_to_new_remote(&fake, &repo, "a");
    let wt = fake.worktree(&repo, "code/app/.worktrees/task-1", None);
    fs::write(wt.join("unsaved.txt"), "only copy\n").unwrap();
    let before = detector(&fake, 8).classify(&wt).expect("listed");
    assert_eq!(before.dirty, Some(vec![PathBuf::from("unsaved.txt")]));
    assert!(before.problems.is_empty(), "{:?}", before.problems);

    let elsewhere = pristine_elsewhere(&fake);
    fake.git(&repo, &["config", "extensions.worktreeConfig", "true"]);
    fake.git(
        &wt,
        &[
            "config",
            "--worktree",
            "core.worktree",
            elsewhere.to_str().unwrap(),
        ],
    );
    let d = detector(&fake, 8);
    let after = d.classify(&wt).expect("listed");
    assert_redirected(&after);
    let scan = d.scan();
    let listed = find(&scan, &wt).expect("listed by the scan too");
    assert_redirected(listed);
    // The other worktrees of the repository read their own folders: unaffected.
    let sibling = fake.worktree(&repo, "code/app/.worktrees/task-2", None);
    let item = detector(&fake, 8).classify(&sibling).expect("listed");
    assert!(item.problems.is_empty(), "{:?}", item.problems);
    assert_eq!(item.dirty, Some(vec![]));
}

#[cfg(unix)]
#[test]
fn worktree_with_an_unreadable_entry_has_unknown_size() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "wt", Some("x"));
    let secret = dir(&wt.join("secret"));
    fs::write(secret.join("key"), "k").unwrap();
    let guard = Locked::new(&secret);
    if fs::read_dir(&secret).is_ok() {
        eprintln!("skipped: this user can read folders it has no permission for (root?)");
        return;
    }
    let found = detector(&fake, 8).classify(&wt).expect("listed");
    drop(guard);
    assert_eq!(found.size, None, "{found:#?}");
    assert!(found.has_problem(codes::UNREADABLE_ENTRIES), "{found:#?}");
}

#[cfg(unix)]
#[test]
fn history_folder_whose_identity_cannot_be_read_is_a_scan_problem() {
    let fake = FakeHome::new();
    let share = dir(&fake.home().join(".local/share"));
    dir(&share.join("opencode"));
    let shown = paths::display(&paths::resolve(&share).unwrap().join("opencode"));
    let guard = Locked::new(&share);
    if fs::read_dir(&share).is_ok() {
        eprintln!("skipped: this user can read folders it has no permission for (root?)");
        return;
    }
    let scan = detector(&fake, 8).scan();
    drop(guard);
    assert!(
        scan.problems
            .iter()
            .any(|p| p.code == codes::UNREADABLE_FOLDER && p.text.contains(&shown)),
        "{shown} in {:?}",
        scan.problems
    );
}

/// Writes `files` (relative path, contents) under `dir`, making folders as needed.
fn write_files(dir: &Path, files: &[(&str, &str)]) {
    for (rel, text) in files {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

/// The same work in a linked worktree and in a task clone (the two places `work_facts` reads):
/// `committed` committed and pushed first, `untracked` written after. Each item as `classify`
/// gives it, with what it was (for messages). The fake homes are returned to keep them alive.
fn worktree_and_clone(
    committed: &[(&str, &str)],
    untracked: &[(&str, &str)],
) -> Vec<(&'static str, FakeHome, Leftover)> {
    let mut found = Vec::new();
    for what in ["linked worktree", "task clone"] {
        let fake = FakeHome::new();
        let repo = if what == "task clone" {
            fake.repo("tkt262-w20261208-d25-checkout")
        } else {
            fake.repo("code/app")
        };
        if !committed.is_empty() {
            write_files(&repo, committed);
            fake.git(&repo, &["add", "-A"]);
            fake.git(&repo, &["commit", "-q", "-m", "setup"]);
        }
        push_to_new_remote(&fake, &repo, "r");
        let checkout = if what == "task clone" {
            repo
        } else {
            fake.worktree(&repo, "code/app/.worktrees/task-1", None)
        };
        write_files(&checkout, untracked);
        let item = detector(&fake, 8).classify(&checkout).expect("listed");
        found.push((what, fake, item));
    }
    found
}

#[test]
fn ignored_file_in_an_untracked_build_folder_is_listed() {
    for (what, _fake, item) in
        worktree_and_clone(&[(".gitignore", "*.env\n")], &[("build/prod.env", "S=1\n")])
    {
        let listed = item.ignored_other.clone().unwrap_or_default();
        assert!(
            listed.contains(&PathBuf::from("build/prod.env")),
            "{what}: {item:#?}"
        );
        assert!(item.needs_person(), "{what}: {item:#?}");
    }
}

#[test]
fn ignored_files_in_an_untracked_node_modules_are_listed() {
    for (what, _fake, item) in worktree_and_clone(
        &[(".gitignore", "*.env\n*.log\n")],
        &[
            ("node_modules/a.env", "S=1\n"),
            ("node_modules/b.log", "x\n"),
        ],
    ) {
        let listed = item.ignored_other.clone().unwrap_or_default();
        for file in ["node_modules/a.env", "node_modules/b.log"] {
            assert!(listed.contains(&PathBuf::from(file)), "{what}: {item:#?}");
        }
        assert!(item.needs_person(), "{what}: {item:#?}");
    }
}

#[test]
fn node_modules_ignored_as_a_folder_is_still_left_out() {
    for (what, _fake, item) in worktree_and_clone(
        &[(".gitignore", "node_modules/\n*.env\n")],
        &[
            ("node_modules/pkg/index.js", "x\n"),
            ("node_modules/pkg/.env", "x\n"),
            ("web/node_modules/b.js", "x\n"),
        ],
    ) {
        assert_eq!(item.ignored_other, Some(vec![]), "{what}: {item:#?}");
        assert!(item.problems.is_empty(), "{what}: {:?}", item.problems);
    }
}

#[test]
fn files_in_a_self_ignoring_build_folder_are_listed() {
    for (what, _fake, item) in worktree_and_clone(
        &[],
        &[("dist/.gitignore", "*\n"), ("dist/prod.env", "S=1\n")],
    ) {
        let listed = item.ignored_other.clone().unwrap_or_default();
        assert!(
            listed.contains(&PathBuf::from("dist/prod.env")),
            "{what}: {item:#?}"
        );
        // As before: a .gitignore that ignores itself can hide files.
        assert!(
            item.has_problem(codes::GITIGNORE_CHANGED),
            "{what}: {:?}",
            item.problems
        );
    }
}

#[test]
fn tool_cache_is_left_out_only_with_its_own_gitignore() {
    let ruff = "# Automatically created by ruff.\n*\n";
    for (what, _fake, item) in worktree_and_clone(
        &[],
        &[
            (".ruff_cache/.gitignore", ruff),
            (".ruff_cache/CACHEDIR.TAG", "x\n"),
            (".ruff_cache/0.1/entry", "x\n"),
        ],
    ) {
        assert_eq!(item.ignored_other, Some(vec![]), "{what}: {item:#?}");
        assert!(item.problems.is_empty(), "{what}: {:?}", item.problems);
    }
    // A cache folder whose `.gitignore` is not exactly the tool's: its files are listed.
    for (what, _fake, item) in worktree_and_clone(
        &[],
        &[
            (".ruff_cache/.gitignore", "# mine\n*\n"),
            (".ruff_cache/notes.txt", "x\n"),
        ],
    ) {
        let listed = item.ignored_other.clone().unwrap_or_default();
        assert!(
            listed.contains(&PathBuf::from(".ruff_cache/notes.txt")),
            "{what}: {item:#?}"
        );
        assert!(item.needs_person(), "{what}: {item:#?}");
    }
}

#[test]
fn ignored_file_in_a_tracked_build_folder_is_listed_in_both_checkouts() {
    for (what, _fake, item) in worktree_and_clone(
        &[("build/Makefile", "all:\n"), (".gitignore", "*.env\n")],
        &[("build/prod.env", "S=1\n")],
    ) {
        assert_eq!(
            item.ignored_other,
            Some(vec![PathBuf::from("build/prod.env")]),
            "{what}: {item:#?}"
        );
        assert!(item.needs_person(), "{what}");
    }
}

#[test]
fn build_named_folder_inside_an_ignored_folder_is_not_build_output() {
    // git never looks inside `notes/`, so it never judged `notes/build`: the folder is listed.
    for (what, _fake, item) in worktree_and_clone(
        &[(".gitignore", "notes/\n")],
        &[("notes/build/prod.env", "S=1\n")],
    ) {
        assert_eq!(
            item.ignored_other,
            Some(vec![PathBuf::from("notes")]),
            "{what}: {item:#?}"
        );
    }
    // One git lists as regenerable inside a folder whose files are all ignored still counts as
    // build output.
    for (what, _fake, item) in worktree_and_clone(
        &[(".gitignore", "node_modules/\n")],
        &[("web/node_modules/b.js", "x\n")],
    ) {
        assert_eq!(item.ignored_other, Some(vec![]), "{what}: {item:#?}");
    }
}

/// A main checkout whose own config points git at another folder: `check-ignore` would read that
/// folder's `.gitignore`, so the checkout's build folders are not listed, and the scan says why.
#[test]
fn main_checkout_whose_config_points_git_elsewhere_lists_no_build_output() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let modules = dir(&repo.join("node_modules"));
    fs::write(modules.join("notes.txt"), "only copy\n").unwrap();
    // Not ignored here: not build output.
    assert!(detector(&fake, 31).scan().groups.is_empty());

    let elsewhere = pristine_elsewhere(&fake);
    // git reads this `.gitignore` instead (`node_modules/` would match too once the other folder
    // has a `node_modules` folder).
    fs::write(elsewhere.join(".gitignore"), "node_modules\n").unwrap();
    fake.git(
        &repo,
        &["config", "core.worktree", elsewhere.to_str().unwrap()],
    );
    let scan = detector(&fake, 31).scan();
    assert!(find(&scan, &modules).is_none(), "{:#?}", scan.groups);
    let shown = paths::display(&paths::resolve(&modules).unwrap());
    assert!(
        scan.problems
            .iter()
            .any(|p| p.code == codes::WORKTREE_REDIRECTED && p.text.contains(&shown)),
        "{:#?}",
        scan.problems
    );
}

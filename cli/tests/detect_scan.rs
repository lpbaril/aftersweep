//! Scan roots, task folders, regenerable output and grouping: ported from
//! `AgentLeftoverDetectorTests.swift`, plus `--root`, cloud locations, unreadable folders (Review
//! Focus 4) and a large build folder (Review Focus 5).
//!
//! Instead of ageing folders, the detector's clock is set days ahead: a folder made now is then
//! that many days old, on every system.

mod support;

use aftersweep_core::clock::FixedClock;
use aftersweep_core::detect::Detector;
use aftersweep_core::detect::tasks::matches_task_name;
use aftersweep_core::git::Git;
use aftersweep_core::location::{CloudRoot, Location, LocationEnv};
use aftersweep_core::model::{AgentTag, Kind, Leftover, Scan, codes};
use aftersweep_core::paths::{self, same_path};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use support::FakeHome;

const DAY: u64 = 24 * 60 * 60;

fn git() -> Git {
    Git::find().expect("find git")
}

/// A detector whose clock is `days` days ahead, with no extra roots and no cloud folders.
fn detector(fake: &FakeHome, days: u64) -> Detector {
    detector_with(fake, days, Vec::new(), Vec::new())
}

fn detector_with(
    fake: &FakeHome,
    days: u64,
    extra_roots: Vec<PathBuf>,
    clouds: Vec<CloudRoot>,
) -> Detector {
    let now = SystemTime::now() + Duration::from_secs(days * DAY);
    let location = LocationEnv::new(clouds, false, &fake.home());
    Detector::new(
        fake.home(),
        extra_roots,
        git(),
        Box::new(FixedClock(now)),
        location,
    )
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
        assert_eq!(group.total, known);
        let mut sorted = group.items.clone();
        sorted.sort_by(|a, b| {
            a.path
                .as_os_str()
                .as_encoded_bytes()
                .cmp(b.path.as_os_str().as_encoded_bytes())
        });
        assert_eq!(group.items, sorted);
    }
    let totals: Vec<u64> = scan.groups.iter().map(|g| g.total).collect();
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
    assert!(found.problems.is_empty(), "{:?}", found.problems);
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "{:?}",
        start.elapsed()
    );
}

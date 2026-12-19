//! Protected project data (design rule 6): ported from `ProjectDataGuardTests.swift`, plus the
//! path forms the CLI reads on every system and the candidates it refuses for what they hold.
//!
//! Instead of ageing folders, the detector's clock is set days ahead: a folder made now is then
//! that many days old, on every system.

mod support;

use aftersweep_core::authors::HistorySources;
use aftersweep_core::clock::FixedClock;
use aftersweep_core::detect::Detector;
use aftersweep_core::git::Git;
use aftersweep_core::inuse::ProcessDirs;
use aftersweep_core::location::LocationEnv;
use aftersweep_core::model::{Leftover, Protected, Scan, codes};
use aftersweep_core::paths::{self, Visit};
use aftersweep_core::protect::{NESTED_SEARCH_DEPTH, NESTED_SEARCH_ENTRIES, ProjectDataGuard};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use support::FakeHome;

const DAY: u64 = 24 * 60 * 60;

/// A detector whose clock is `days` days ahead, with no extra roots, no cloud folders, no process
/// working anywhere and no agent history.
fn detector(fake: &FakeHome, days: u64) -> Detector {
    let now = SystemTime::now() + Duration::from_secs(days * DAY);
    Detector::new(
        fake.home(),
        Vec::new(),
        Git::find().expect("find git"),
        Box::new(FixedClock(now)),
        LocationEnv::new(Vec::new(), false, &fake.home()),
    )
    .with_processes(Box::new(|| (ProcessDirs::Known(Vec::new()), Vec::new())))
    .with_histories(HistorySources::new(
        Vec::new(),
        fake.root().join("no-claude-history"),
        None,
    ))
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn dir(path: &Path) -> PathBuf {
    fs::create_dir_all(path).unwrap();
    path.to_path_buf()
}

fn real(path: &Path) -> PathBuf {
    paths::resolve(path).unwrap()
}

/// The resolved fake home: named paths are built on it.
fn home(fake: &FakeHome) -> PathBuf {
    real(&fake.home())
}

/// The files (relative to `project`) that name `path` in the guard's table; `None` when it isn't
/// there.
fn named(guard: &ProjectDataGuard, path: &Path, project: &Path) -> Option<Vec<PathBuf>> {
    let project = real(project);
    guard
        .protected_paths()
        .iter()
        .find(|p| p.path == path)
        .map(|p| {
            p.named_in
                .iter()
                .map(|f| f.strip_prefix(&project).unwrap().to_path_buf())
                .collect()
        })
}

fn listed(scan: &Scan) -> Vec<PathBuf> {
    scan.groups
        .iter()
        .flat_map(|g| g.items.iter())
        .map(|i| i.path.clone())
        .collect()
}

/// Every path in the scan's protected list (refused candidates and named paths alike).
fn protected(scan: &Scan) -> Vec<PathBuf> {
    scan.protected.iter().map(|p| p.path.clone()).collect()
}

fn entry<'a>(scan: &'a Scan, path: &Path) -> &'a Protected {
    let path = real(path);
    scan.protected
        .iter()
        .find(|p| p.path == path)
        .unwrap_or_else(|| panic!("{} not in {:#?}", path.display(), scan.protected))
}

/// The listed item at `path`.
fn item<'a>(scan: &'a Scan, path: &Path) -> &'a Leftover {
    let path = real(path);
    scan.groups
        .iter()
        .flat_map(|g| g.items.iter())
        .find(|i| i.path == path)
        .unwrap_or_else(|| panic!("{} not listed in {scan:#?}", path.display()))
}

/// Makes `folder` unlistable; false (and nothing changed) where this user can read it anyway.
#[cfg(unix)]
fn lock(folder: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(folder, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(folder).is_ok() {
        unlock(folder);
        return false;
    }
    true
}

#[cfg(unix)]
fn unlock(folder: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
}

fn rel(files: &[PathBuf], project: &Path) -> Vec<PathBuf> {
    let project = real(project);
    files
        .iter()
        .map(|f| f.strip_prefix(&project).unwrap().to_path_buf())
        .collect()
}

fn pb(s: &str) -> PathBuf {
    PathBuf::from(s)
}

// MARK: Ported from ProjectDataGuardTests.swift

#[test]
fn gitignore_comment_and_docs_protect_eval_data() {
    let fake = FakeHome::new();
    let repo = fake.repo("caption-app");
    write(
        &repo.join(".gitignore"),
        "node_modules\n# Private recordings (~/eval-data/), never commit them\n",
    );
    write(
        &repo.join("docs/eval/setup.md"),
        "Recordings live in `~/eval-data/<recording-id>/`.\nNames: <home>/eval-data/names.txt\n",
    );
    let g = ProjectDataGuard::read(&fake.home(), &[repo.clone()]);
    let h = home(&fake);
    assert_eq!(
        named(&g, &h.join("eval-data"), &repo),
        Some(vec![pb(".gitignore"), pb("docs/eval/setup.md")])
    );
    assert_eq!(
        named(&g, &h.join("eval-data/names.txt"), &repo),
        Some(vec![pb("docs/eval/setup.md")])
    );
    assert_eq!(named(&g, &h.join("eval-data/<recording-id>"), &repo), None);
}

#[test]
fn protected_task_folder_moves_to_protected() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(
        &repo.join("AGENTS.md"),
        "Keep ~/tkt99-w20261208-data, it holds the eval set.\n",
    );
    let folder = dir(&fake.home().join("tkt99-w20261208-data"));
    fs::write(folder.join("take1.wav"), "fake audio\n").unwrap();
    let other = dir(&fake.home().join("tkt98-w20261208-data"));

    let d = detector(&fake, 8);
    let scan = d.scan();
    let listed = listed(&scan);
    assert!(!listed.contains(&real(&folder)), "{listed:?}");
    assert!(listed.contains(&real(&other)), "{listed:?}");
    assert_eq!(protected(&scan), vec![real(&folder)]);
    let found = entry(&scan, &folder);
    assert_eq!(rel(&found.named_in, &repo), vec![pb("AGENTS.md")]);
    assert_eq!(found.named, vec![home(&fake).join("tkt99-w20261208-data")]);
    let item = found.refused.as_ref().expect("a refused candidate");
    assert!(item.size.unwrap_or(0) > 0, "{item:#?}");
    assert!(item.has_problem(codes::PROTECTED_DATA), "{item:#?}");
    assert!(d.classify(&folder).is_none());
    assert!(d.classify(&other).is_some());
}

#[test]
fn bare_home_is_not_protected() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(
        &repo.join("README.md"),
        "Use ~/ or ~ or <home>/ or `~/*` or ~/<name>/x or ~/../x\n",
    );
    let g = ProjectDataGuard::read(&fake.home(), &[repo]);
    assert!(g.protected_paths().is_empty(), "{:#?}", g.protected_paths());
}

#[test]
fn folder_inside_protected_path_is_protected() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(&repo.join("CLAUDE.md"), "Data is in ~/eval-data.\n");
    let g = ProjectDataGuard::read(&fake.home(), &[repo]);
    let root = fake.home().join("eval-data");
    assert!(g.is_protected(&root));
    let mut slashed = root.clone().into_os_string();
    slashed.push("/");
    assert!(g.is_protected(Path::new(&slashed)));
    assert!(g.is_protected(&root.join("tkt77-w20261208-x/inner")));
    assert!(!g.is_protected(&fake.home().join("eval-data-2")));

    // As a detector candidate: a task folder inside the protected folder is never listed.
    let inner = dir(&root.join("tkt77-w20261208-x"));
    assert!(detector(&fake, 8).classify(&inner).is_none());
}

#[test]
fn folder_containing_protected_path_is_protected() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(
        &repo.join("docs/data.md"),
        "Recordings: ~/tkt99-w20261208-data/recordings and ~/TKT97-W20261208-Data/Recordings\n",
    );
    let holder = dir(&fake.home().join("tkt99-w20261208-data"));
    dir(&holder.join("recordings"));
    let variant = dir(&fake.home().join("tkt97-w20261208-data"));
    dir(&variant.join("recordings"));
    let sibling = dir(&fake.home().join("tkt98-w20261208-data"));

    let d = detector(&fake, 8);
    let scan = d.scan();
    // The other spelling names the variant only where this folder ignores case.
    let insensitive = !paths::dir_is_case_sensitive(&fake.home()).unwrap_or(false);
    if insensitive {
        assert_eq!(listed(&scan), vec![real(&sibling)]);
        let mut found = protected(&scan);
        found.sort();
        let mut expected = vec![real(&holder), real(&variant)];
        expected.sort();
        assert_eq!(found, expected);
    } else {
        let mut found = listed(&scan);
        found.sort();
        let mut expected = vec![real(&sibling), real(&variant)];
        expected.sort();
        assert_eq!(found, expected);
        // The other spelling names nothing here, so it is listed as itself.
        assert_eq!(
            protected(&scan),
            vec![
                real(&holder),
                home(&fake).join("TKT97-W20261208-Data/Recordings")
            ]
        );
    }
    assert_eq!(
        rel(&scan.protected[0].named_in, &repo),
        vec![pb("docs/data.md")]
    );
    assert!(d.classify(&holder).is_none());
    assert_eq!(d.classify(&variant).is_none(), insensitive);
    assert!(d.classify(&sibling).is_some());
}

#[test]
fn read_limits() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    // Past 512 KB is not read.
    write(
        &repo.join("README.md"),
        &format!("{}\n~/beyond-cap\n", "x".repeat(600_000)),
    );
    // Only 200 files per project are read.
    for i in 0..210 {
        write(
            &repo.join(format!("docs/d{i:03}.md")),
            &format!("~/doc{i:03}\n"),
        );
    }
    let g = ProjectDataGuard::read(&fake.home(), &[repo.clone()]);
    let h = home(&fake);
    assert_eq!(named(&g, &h.join("beyond-cap"), &repo), None);
    assert!(named(&g, &h.join("doc000"), &repo).is_some());
    assert_eq!(named(&g, &h.join("doc209"), &repo), None);
}

#[test]
fn eval_notes_are_read_before_many_docs() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    for i in 0..250 {
        write(
            &repo.join(format!("docs/d{i:03}.md")),
            &format!("Notes {i}\n"),
        );
    }
    write(
        &repo.join("eval/notes.md"),
        "The eval set lives in ~/data.\n",
    );
    write(&repo.join("eval/config.toml"), "data = \"~/data2\"\n");
    let g = ProjectDataGuard::read(&fake.home(), &[repo.clone()]);
    let h = home(&fake);
    assert_eq!(
        named(&g, &h.join("data"), &repo),
        Some(vec![pb("eval/notes.md")])
    );
    assert_eq!(
        named(&g, &h.join("data2"), &repo),
        Some(vec![pb("eval/config.toml")])
    );
}

/// A project with a linked worktree at `<project>/.worktrees/x`; the docs text is written into
/// the project.
fn project_with_worktree(fake: &FakeHome, docs: impl Fn(&Path) -> String) -> (PathBuf, PathBuf) {
    let repo = fake.repo("biz");
    let wt = fake.worktree(&repo, "biz/.worktrees/x", Some("feature/x"));
    write(&repo.join("docs/plan.md"), &docs(&repo));
    (repo, wt)
}

#[test]
fn worktree_is_listed_when_docs_name_the_project_root() {
    let fake = FakeHome::new();
    let (repo, wt) =
        project_with_worktree(&fake, |r| format!("The repo lives at {}.\n", r.display()));
    let d = detector(&fake, 8);
    let scan = d.scan();
    assert!(listed(&scan).contains(&real(&wt)), "{scan:#?}");
    assert!(!protected(&scan).contains(&real(&wt)));
    assert!(d.classify(&wt).is_some());
    let group = scan
        .groups
        .iter()
        .find(|g| g.items.iter().any(|i| i.path == real(&wt)))
        .unwrap();
    assert_eq!(group.project, Some(real(&repo)));
}

#[test]
fn worktree_is_listed_when_docs_name_the_projects_parent_folder() {
    let fake = FakeHome::new();
    let project = fake.repo("clients/acme/app");
    let wt = fake.worktree(&project, "clients/acme/app/.worktrees/y", Some("feature/y"));
    write(
        &project.join("docs/plan.md"),
        "Everything under ~/clients/acme is the Acme account.\n",
    );
    let d = detector(&fake, 8);
    let scan = d.scan();
    assert!(listed(&scan).contains(&real(&wt)), "{scan:#?}");
    assert!(!protected(&scan).contains(&real(&wt)));
    assert!(d.classify(&wt).is_some());
    assert!(!d.is_protected(&wt));
}

#[test]
fn worktree_named_directly_stays_protected() {
    let fake = FakeHome::new();
    let (_, wt) = project_with_worktree(&fake, |r| {
        format!(
            "Keep {}, it holds the eval set.\n",
            r.join(".worktrees").join("x").display()
        )
    });
    let d = detector(&fake, 8);
    let scan = d.scan();
    assert!(!listed(&scan).contains(&real(&wt)));
    assert_eq!(protected(&scan), vec![real(&wt)]);
    assert!(d.classify(&wt).is_none());
    assert!(d.is_protected(&wt));
}

#[test]
fn data_inside_project_still_protects_worktrees_inside_it() {
    let fake = FakeHome::new();
    let (_, wt) = project_with_worktree(&fake, |r| {
        format!(
            "Data: {} and {}\n",
            r.join(".worktrees").display(),
            r.display()
        )
    });
    let d = detector(&fake, 8);
    assert!(!listed(&d.scan()).contains(&real(&wt)));
    assert!(d.is_protected(&wt));
}

#[test]
fn home_folder_candidate_inside_named_path_stays_protected() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(&repo.join("docs/plan.md"), "Private data is in ~/data.\n");
    let inner = dir(&fake.home().join("data/tkt77-w20261208-x"));
    let d = detector(&fake, 8);
    assert!(d.classify(&inner).is_none());
    assert!(!listed(&d.scan()).contains(&real(&inner)));
    assert!(d.is_protected(&inner));
}

#[test]
fn task_clone_named_by_another_project_stays_protected() {
    let fake = FakeHome::new();
    let other = fake.repo("other");
    let clone = fake.repo("tkt262-w20261208-d25-checkout");
    write(
        &other.join("docs/plan.md"),
        &format!("The checkout is {}.\n", clone.display()),
    );
    let d = detector(&fake, 8);
    let scan = d.scan();
    assert!(!listed(&scan).contains(&real(&clone)));
    assert_eq!(protected(&scan), vec![real(&clone)]);
    assert!(d.classify(&clone).is_none());
    assert!(d.is_protected(&clone));
}

/// R22 is only for a project's own files: another project's docs naming this project's root (or a
/// folder above it) still protect everything inside it.
#[test]
fn other_project_naming_the_root_still_protects_worktrees() {
    let fake = FakeHome::new();
    // Own docs: exempt (R22).
    let (repo, wt) =
        project_with_worktree(&fake, |r| format!("The repo lives at {}.\n", r.display()));
    let other = fake.repo("other");
    write(
        &other.join("docs/plan.md"),
        &format!("Our data sits in {}.\n", repo.display()),
    );
    let d = detector(&fake, 8);
    assert!(!listed(&d.scan()).contains(&real(&wt)));
    assert!(d.classify(&wt).is_none());
    assert!(d.is_protected(&wt));
    assert_eq!(protected(&d.scan()), vec![real(&wt)]);

    let parent = fake.repo("clients/acme/app");
    let wt2 = fake.worktree(&parent, "clients/acme/app/.worktrees/y", Some("feature/y"));
    write(
        &other.join("AGENTS.md"),
        "Everything under ~/clients/acme is client data.\n",
    );
    assert!(d.is_protected(&wt2));
    assert!(d.classify(&wt2).is_none());
}

#[test]
fn is_protected_agrees_with_listing_for_project_root_named() {
    let fake = FakeHome::new();
    let (_, wt) = project_with_worktree(&fake, |r| format!("The repo lives at {}.\n", r.display()));
    let d = detector(&fake, 8);
    assert!(listed(&d.scan()).contains(&real(&wt)));
    assert!(!d.is_protected(&wt));
}

// MARK: New: path forms (design rule 6)

#[test]
fn windows_drive_and_unc_paths_in_docs_are_read() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(
        &repo.join("README.md"),
        "Recordings: D:\\data\\recordings (and D:/data/consent).\n\
         Consent forms: \\\\nas\\share\\consent, never in git.\n\
         Not paths: https://example.com/x, C:\\ alone, \\\\nas\\share alone.\n",
    );
    let g = ProjectDataGuard::read(&fake.home(), &[repo.clone()]);
    let mut found: Vec<PathBuf> = g.protected_paths().iter().map(|p| p.path.clone()).collect();
    found.sort();
    let mut expected = vec![
        pb(r"D:\data\recordings"),
        pb(r"D:\data\consent"),
        pb(r"\\nas\share\consent"),
    ];
    expected.sort();
    assert_eq!(found, expected);
    assert_eq!(
        named(&g, Path::new(r"\\nas\share\consent"), &repo),
        Some(vec![pb("README.md")])
    );
    // No candidate is or holds them: they are listed as themselves, so the user sees them.
    let scan = detector(&fake, 8).scan();
    let shown = scan
        .protected
        .iter()
        .find(|p| p.path == Path::new(r"\\nas\share\consent"))
        .expect("listed");
    assert!(shown.refused.is_none());
    assert_eq!(rel(&shown.named_in, &repo), vec![pb("README.md")]);
}

#[test]
fn quoted_path_with_spaces_is_read() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(
        &repo.join("README.md"),
        "Eval: \"~/My Data/eval\", backups in '~/Old Backups/2026' and `~/Raw Takes`.\n\
         Unclosed: \"~/half quoted\n",
    );
    let g = ProjectDataGuard::read(&fake.home(), &[repo.clone()]);
    let h = home(&fake);
    let readme = Some(vec![pb("README.md")]);
    assert_eq!(named(&g, &h.join("My Data").join("eval"), &repo), readme);
    assert_eq!(
        named(&g, &h.join("Old Backups").join("2026"), &repo),
        readme
    );
    assert_eq!(named(&g, &h.join("Raw Takes"), &repo), readme);
    // Without a closing quote on the line, the path ends at the space.
    assert_eq!(named(&g, &h.join("half"), &repo), readme);
    assert_eq!(g.protected_paths().len(), 4, "{:#?}", g.protected_paths());

    // A quoted path with spaces protects the folder it names.
    let data = dir(&fake.home().join("My Data"));
    dir(&data.join("eval"));
    assert!(
        ProjectDataGuard::read(&fake.home(), &[repo]).is_protected(&data),
        "a folder holding named data"
    );
}

#[test]
fn env_var_forms_are_read() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(
        &repo.join("README.md"),
        "Windows: %USERPROFILE%\\eval-store\n",
    );
    write(
        &repo.join("AGENTS.md"),
        "Unix: $HOME/eval-store or ${HOME}/eval-cache\n",
    );
    write(
        &repo.join("CLAUDE.md"),
        "Bare: $HOME and %USERPROFILE% name nothing; $HOMEWORK/x is not $HOME.\n",
    );
    let g = ProjectDataGuard::read(&fake.home(), &[repo.clone()]);
    let h = home(&fake);
    assert_eq!(
        named(&g, &h.join("eval-store"), &repo),
        Some(vec![pb("AGENTS.md"), pb("README.md")])
    );
    assert_eq!(
        named(&g, &h.join("eval-cache"), &repo),
        Some(vec![pb("AGENTS.md")])
    );
    assert_eq!(g.protected_paths().len(), 2, "{:#?}", g.protected_paths());
}

#[test]
fn absolute_paths_on_other_volumes_are_read() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(
        &repo.join("docs/data.md"),
        "Raw audio: /Volumes/Field Recorder/takes is not read (spaces), \"/Volumes/Field Recorder/takes\" is; \
         also /mnt/data/consent.\nURLs are not paths: https://example.com/a/b and and/or.\n",
    );
    let g = ProjectDataGuard::read(&fake.home(), &[repo.clone()]);
    let mut found: Vec<PathBuf> = g.protected_paths().iter().map(|p| p.path.clone()).collect();
    found.sort();
    let mut expected = vec![
        pb("/Volumes/Field"),
        pb("/Volumes/Field Recorder/takes"),
        pb("/mnt/data/consent"),
    ];
    expected.sort();
    assert_eq!(found, expected);
}

#[test]
fn doc_text_with_any_bytes_never_panics() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let mut bytes: Vec<u8> = (0..=255u8).collect();
    for piece in [
        &b"\"~/"[..],
        b"'~/a\xff\xfeb'",
        b"`<home>/",
        b"%USERPROFILE%\\",
        b"${HOME}/\xc3",
        b"\\\\",
        b"\\\\x\\",
        b"Z:",
        b"Z:\\",
        b"~/\xe2\x80\xae/x",
        b"\xf0\x9f\x98",
    ] {
        bytes.extend_from_slice(piece);
        bytes.extend_from_slice(&(0..=255u8).rev().collect::<Vec<_>>());
    }
    fs::write(repo.join("README.md"), &bytes).unwrap();
    let g = ProjectDataGuard::read(&fake.home(), &[repo]);
    // Whatever it found, asking about it works.
    for p in g.protected_paths() {
        let _ = g.is_protected(&p.path);
    }
}

// MARK: New: candidates refused for what they hold (design rule 6)

#[test]
fn candidate_holding_a_nested_repo_is_refused() {
    let fake = FakeHome::new();
    // A repository inside build output, which the task folder's file listing doesn't look into.
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    fs::write(task.join("notes.txt"), "notes\n").unwrap();
    dir(&task.join("node_modules/dep/.git"));
    // A clone below the top, which the listing sees.
    let holder = dir(&fake.home().join("tkt157-w20261208-d25"));
    fake.repo("tkt157-w20261208-d25/sub");
    let plain = dir(&fake.home().join("tkt156-w20261208-d25"));
    fs::write(plain.join("notes.txt"), "notes\n").unwrap();

    let d = detector(&fake, 8);
    let scan = d.scan();
    assert_eq!(listed(&scan), vec![real(&plain)]);
    for folder in [&task, &holder] {
        let found = entry(&scan, folder);
        assert!(found.named_in.is_empty());
        assert!(found.named.is_empty());
        let item = found.refused.as_ref().expect("a refused candidate");
        assert!(item.has_problem(codes::NESTED_REPOSITORY), "{item:#?}");
        // Its history is unknown (R18b).
        assert_eq!(item.unpushed, None);
        assert_eq!(item.has_stash, None);
        assert!(d.classify(folder).is_none());
        assert!(d.is_protected(folder));
    }
    assert!(d.classify(&plain).is_some());
}

#[test]
fn nested_repo_in_build_output_is_refused() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    let modules = dir(&repo.join("node_modules"));
    fs::write(modules.join("index.js"), "x\n").unwrap();
    dir(&modules.join("vendored/.git"));
    let d = detector(&fake, 31);
    let scan = d.scan();
    assert!(!listed(&scan).contains(&real(&modules)));
    let item = entry(&scan, &modules).refused.as_ref().unwrap();
    assert!(item.has_problem(codes::NESTED_REPOSITORY), "{item:#?}");
    assert!(d.classify(&modules).is_none());
}

#[test]
fn submodule_or_gitlink_in_a_worktree_is_refused() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let head = fake.git_stdout(&repo, &["rev-parse", "HEAD"]);
    let with_modules = fake.worktree(&repo, "proj/.worktrees/a", Some("feature/a"));
    fs::write(
        with_modules.join(".gitmodules"),
        "[submodule \"lib\"]\n\tpath = lib\n\turl = ../lib\n",
    )
    .unwrap();
    let with_link = fake.worktree(&repo, "proj/.worktrees/b", Some("feature/b"));
    fake.git(
        &with_link,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{head},lib"),
        ],
    );
    let plain = fake.worktree(&repo, "proj/.worktrees/c", Some("feature/c"));

    let d = detector(&fake, 8);
    let scan = d.scan();
    assert_eq!(listed(&scan), vec![real(&plain)]);
    for wt in [&with_modules, &with_link] {
        let item = entry(&scan, wt).refused.as_ref().unwrap();
        assert!(item.has_problem(codes::SUBMODULE), "{item:#?}");
        assert!(d.classify(wt).is_none());
    }
}

#[test]
fn clone_serving_worktrees_elsewhere_is_refused() {
    let fake = FakeHome::new();
    let clone = fake.repo("tkt262-w20261208-d25-checkout");
    let elsewhere = fake.home().join("feature-wt");
    fake.git(
        &clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "feature",
            elsewhere.to_str().unwrap(),
        ],
    );
    let d = detector(&fake, 8);
    let scan = d.scan();
    assert!(!listed(&scan).contains(&real(&clone)));
    let item = entry(&scan, &clone).refused.as_ref().unwrap();
    assert!(item.has_problem(codes::SERVES_WORKTREES), "{item:#?}");
    assert!(d.classify(&clone).is_none());
}

#[test]
fn search_depth_limit_makes_item_cannot_check() {
    let fake = FakeHome::new();
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    let mut deep = task.clone();
    for _ in 0..=NESTED_SEARCH_DEPTH {
        deep.push("d");
    }
    dir(&deep);
    fs::write(deep.join("f"), "x\n").unwrap();
    let d = detector(&fake, 8);
    let scan = d.scan();
    // R19b: it needs a person, and stays listed in its group.
    assert!(scan.protected.is_empty(), "{scan:#?}");
    assert!(item(&scan, &task).has_problem(codes::CANNOT_CHECK));
    assert!(d.classify(&task).unwrap().has_problem(codes::CANNOT_CHECK));
    assert!(!d.is_protected(&task));
}

#[cfg(unix)]
#[test]
fn link_to_protected_data_inside_a_candidate_is_refused() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(&repo.join("AGENTS.md"), "Recordings: ~/eval-data/takes\n");
    let data = dir(&fake.home().join("eval-data"));
    dir(&data.join("takes"));
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    std::os::unix::fs::symlink(&data, task.join("data")).unwrap();
    let d = detector(&fake, 8);
    let scan = d.scan();
    assert!(!listed(&scan).contains(&real(&task)));
    let found = entry(&scan, &task);
    assert_eq!(rel(&found.named_in, &repo), vec![pb("AGENTS.md")]);
    assert_eq!(found.named, vec![home(&fake).join("eval-data/takes")]);
    let item = found.refused.as_ref().unwrap();
    assert!(item.has_problem(codes::PROTECTED_DATA), "{item:#?}");
    assert!(d.classify(&task).is_none());
    // Shown with the candidate, not again on its own.
    assert_eq!(protected(&scan), vec![real(&task)]);
}

// MARK: Fix round 1

/// git's version as (major, minor).
fn git_version(fake: &FakeHome) -> (u32, u32) {
    let text = fake.git_stdout(&fake.home(), &["--version"]);
    let number = text.split_whitespace().nth(2).unwrap_or("0.0");
    let mut parts = number.split('.').map(|n| n.parse().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
}

#[test]
fn clone_serving_worktrees_through_relative_paths_is_refused() {
    let fake = FakeHome::new();
    if git_version(&fake) < (2, 48) {
        eprintln!("skipped: git before 2.48 has no --relative-paths");
        return;
    }
    let clone = fake.repo("tkt263-w20261208-d25-checkout");
    fake.git(
        &clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "--relative-paths",
            "-b",
            "feature",
            "../feature-wt",
        ],
    );
    let gitdir = fs::read_to_string(clone.join(".git/worktrees/feature-wt/gitdir")).unwrap();
    assert!(gitdir.starts_with(".."), "gitdir is not relative: {gitdir}");
    let d = detector(&fake, 8);
    let scan = d.scan();
    assert!(!listed(&scan).contains(&real(&clone)), "{scan:#?}");
    let item = entry(&scan, &clone).refused.as_ref().unwrap();
    assert!(item.has_problem(codes::SERVES_WORKTREES), "{item:#?}");
    assert!(d.classify(&clone).is_none());
}

#[test]
fn clone_whose_relative_worktree_is_inside_serves_nothing_elsewhere() {
    let fake = FakeHome::new();
    if git_version(&fake) < (2, 48) {
        eprintln!("skipped: git before 2.48 has no --relative-paths");
        return;
    }
    let clone = fake.repo("tkt264-w20261208-d25-checkout");
    fake.git(
        &clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "--relative-paths",
            "-b",
            "inner",
            "inner-wt",
        ],
    );
    let scan = detector(&fake, 8).scan();
    // The worktree inside is a repository inside it, but serves nothing elsewhere.
    let found = entry(&scan, &clone).refused.as_ref().unwrap();
    assert!(found.has_problem(codes::NESTED_REPOSITORY), "{found:#?}");
    assert!(!found.has_problem(codes::SERVES_WORKTREES), "{found:#?}");
}

#[cfg(unix)]
#[test]
fn unreadable_entry_inside_a_candidate_is_cannot_check() {
    let fake = FakeHome::new();
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    fs::write(task.join("notes.txt"), "notes\n").unwrap();
    let locked = dir(&task.join("locked"));
    dir(&locked.join("inner/.git"));
    if !lock(&locked) {
        eprintln!("skipped: this user can read the locked folder anyway");
        return;
    }
    let d = detector(&fake, 8);
    let scan = d.scan();
    let classified = d.classify(&task);
    unlock(&locked);
    // R19b: the repository inside is unknown, not found; it stays listed for a person.
    assert!(scan.protected.is_empty(), "{scan:#?}");
    let found = item(&scan, &task);
    assert!(found.has_problem(codes::CANNOT_CHECK), "{found:#?}");
    assert!(!found.has_problem(codes::NESTED_REPOSITORY));
    assert!(classified.unwrap().has_problem(codes::CANNOT_CHECK));
}

#[test]
fn search_stops_after_its_entry_limit() {
    let fake = FakeHome::new();
    let folder = dir(&fake.home().join("many"));
    for n in 0..10 {
        fs::write(folder.join(format!("f{n}")), "x\n").unwrap();
    }
    let walk = |_: &std::ffi::OsStr, _: usize| Visit::Walk;
    assert!(paths::search_tree(&folder, 64, 5, &walk).too_many);
    assert!(!paths::search_tree(&folder, 64, 10, &walk).too_many);
    // Far above Swift's largest walk limit (5,000 Markdown files).
    const { assert!(NESTED_SEARCH_ENTRIES >= 5_000) };
}

#[test]
fn quoted_home_variables_are_read() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(
        &repo.join("README.md"),
        "Store: \"$HOME\"/eval-store, cache: '${HOME}'/eval-cache, \
         Windows: \"%USERPROFILE%\"\\eval-win and `$HOME`/eval-tick.\n",
    );
    let g = ProjectDataGuard::read(&fake.home(), &[repo.clone()]);
    let h = home(&fake);
    for name in ["eval-store", "eval-cache", "eval-win", "eval-tick"] {
        assert_eq!(
            named(&g, &h.join(name), &repo),
            Some(vec![pb("README.md")]),
            "{name}: {:#?}",
            g.protected_paths()
        );
    }
    assert_eq!(g.protected_paths().len(), 4, "{:#?}", g.protected_paths());
}

#[test]
fn markdown_emphasis_around_a_path_is_read() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(
        &repo.join("README.md"),
        "Keep **~/eval-data** and _~/consent_ and *~/takes*. Also __~/raw__, \
         and (**~/notes**). Not a path: snake_~/x_y.\n",
    );
    let g = ProjectDataGuard::read(&fake.home(), &[repo.clone()]);
    let h = home(&fake);
    for name in ["eval-data", "consent", "takes", "raw", "notes"] {
        assert_eq!(
            named(&g, &h.join(name), &repo),
            Some(vec![pb("README.md")]),
            "{name}: {:#?}",
            g.protected_paths()
        );
    }
    assert_eq!(g.protected_paths().len(), 5, "{:#?}", g.protected_paths());
}

#[test]
fn bare_repository_inside_a_candidate_is_refused() {
    let fake = FakeHome::new();
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    fs::write(task.join("notes.txt"), "notes\n").unwrap();
    fake.git(&task, &["init", "--bare", "--quiet", "store.git"]);
    let d = detector(&fake, 8);
    let scan = d.scan();
    assert!(!listed(&scan).contains(&real(&task)), "{scan:#?}");
    let found = entry(&scan, &task).refused.as_ref().unwrap();
    assert!(found.has_problem(codes::NESTED_REPOSITORY), "{found:#?}");
    assert!(d.classify(&task).is_none());
}

#[test]
fn named_path_held_only_by_a_listed_candidate_is_still_shown() {
    let fake = FakeHome::new();
    let (repo, wt) = project_with_worktree(&fake, |r| {
        format!("The repo lives at {}.\n", real(r).display())
    });
    let scan = detector(&fake, 8).scan();
    // R22 lets the worktree be listed; the named project root is still shown.
    assert!(listed(&scan).contains(&real(&wt)), "{scan:#?}");
    let shown = entry(&scan, &repo);
    assert!(shown.refused.is_none());
    assert_eq!(shown.named, vec![real(&repo)]);
    assert_eq!(rel(&shown.named_in, &repo), vec![pb("docs/plan.md")]);
}

#[cfg(unix)]
#[test]
fn unreadable_project_docs_make_its_items_cannot_check() {
    let fake = FakeHome::new();
    let (repo, wt) = project_with_worktree(&fake, |_| "Nothing named.\n".to_string());
    let docs = repo.join("docs");
    if !lock(&docs) {
        eprintln!("skipped: this user can read the locked folder anyway");
        return;
    }
    let scan = detector(&fake, 8).scan();
    unlock(&docs);
    assert!(
        scan.problems.iter().any(|p| p.code == codes::CANNOT_CHECK),
        "{scan:#?}"
    );
    let found = item(&scan, &wt);
    assert!(found.has_problem(codes::CANNOT_CHECK), "{found:#?}");
}

#[cfg(unix)]
#[test]
fn named_path_spelled_through_a_link_into_the_candidate_is_held() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    dir(&task.join("data"));
    std::os::unix::fs::symlink(&task, fake.home().join("via")).unwrap();
    for text in ["Data: ~/via/data\n", "Later: ~/via/missing/takes\n"] {
        write(&repo.join("AGENTS.md"), text);
        let g = ProjectDataGuard::read(&fake.home(), &[repo.clone()]);
        assert!(g.is_protected(&task), "{text}: {:#?}", g.protected_paths());
        assert!(g.is_protected(&real(&task)), "{text}");
        assert!(!g.is_protected(&fake.home().join("elsewhere")), "{text}");
    }
}

// MARK: Fix round 2

/// Puts a link to named data (`<under>/rec`), or a repository (`<under>/inner`), in `folder`.
#[cfg(unix)]
fn plant(folder: &Path, under: &str, link_to: Option<&Path>) {
    let holder = dir(&folder.join(under));
    match link_to {
        Some(target) => std::os::unix::fs::symlink(target, holder.join("rec")).unwrap(),
        None => {
            dir(&holder.join("inner/.git"));
        }
    }
}

/// `HEAD`, `head`… folders hide nothing: a link to named data or a repository below one is found.
#[cfg(unix)]
#[test]
fn folders_named_head_are_searched_in_worktrees() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(&repo.join("README.md"), "Recordings: ~/recordings\n");
    let data = dir(&fake.home().join("recordings"));
    let cases = [
        ("a", "out/head", true),
        ("b", "out/HEAD", true),
        ("c", "out/head", false),
        ("d", "out/HEAD", false),
    ];
    let mut worktrees = Vec::new();
    for (name, under, link) in cases {
        let wt = fake.worktree(
            &repo,
            &format!("proj/.worktrees/{name}"),
            Some(&format!("feature/{name}")),
        );
        plant(&wt, under, link.then_some(data.as_path()));
        worktrees.push((wt, link));
    }
    // A `HEAD` file or folder alone is just an entry.
    let plain = fake.worktree(&repo, "proj/.worktrees/e", Some("feature/e"));
    write(&plain.join("notes/HEAD"), "ref: refs/heads/main\n");
    dir(&plain.join("other/HEAD/deeper"));

    let d = detector(&fake, 8);
    let scan = d.scan();
    assert_eq!(listed(&scan), vec![real(&plain)], "{scan:#?}");
    for (wt, link) in &worktrees {
        let found = entry(&scan, wt).refused.as_ref().unwrap();
        let code = if *link {
            codes::PROTECTED_DATA
        } else {
            codes::NESTED_REPOSITORY
        };
        assert!(found.has_problem(code), "{found:#?}");
        assert!(d.classify(wt).is_none());
    }
}

#[cfg(unix)]
#[test]
fn folders_named_head_are_searched_in_build_output() {
    let fake = FakeHome::new();
    let data = dir(&fake.home().join("recordings"));
    let cases = [
        ("pa", "head", true),
        ("pb", "HEAD", true),
        ("pc", "head", false),
        ("pd", "HEAD", false),
    ];
    let mut outputs = Vec::new();
    for (name, under, link) in cases {
        let repo = fake.repo(name);
        fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
        write(&repo.join("README.md"), "Recordings: ~/recordings\n");
        let modules = dir(&repo.join("node_modules"));
        fs::write(modules.join("index.js"), "x\n").unwrap();
        plant(&modules, under, link.then_some(data.as_path()));
        outputs.push((modules, link));
    }
    let d = detector(&fake, 31);
    let scan = d.scan();
    for (modules, link) in &outputs {
        assert!(!listed(&scan).contains(&real(modules)), "{scan:#?}");
        let found = entry(&scan, modules).refused.as_ref().unwrap();
        let code = if *link {
            codes::PROTECTED_DATA
        } else {
            codes::NESTED_REPOSITORY
        };
        assert!(found.has_problem(code), "{found:#?}");
    }
}

#[test]
fn bare_repository_in_a_head_named_folder_is_still_found() {
    let fake = FakeHome::new();
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    dir(&task.join("HEAD"));
    fake.git(
        &task.join("HEAD"),
        &["init", "--bare", "--quiet", "store.git"],
    );
    let scan = detector(&fake, 8).scan();
    let found = entry(&scan, &task).refused.as_ref().unwrap();
    assert!(found.has_problem(codes::NESTED_REPOSITORY), "{found:#?}");
}

#[cfg(unix)]
#[test]
fn chain_of_links_to_missing_named_data_is_followed() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(&repo.join("AGENTS.md"), "Takes go to ~/recordings/takes\n");
    let h = fake.home();
    std::os::unix::fs::symlink(h.join("recordings/takes"), h.join("hop2")).unwrap();
    std::os::unix::fs::symlink(h.join("hop2"), h.join("hop1")).unwrap();
    let task = dir(&h.join("tkt155-w20261208-d25"));
    std::os::unix::fs::symlink(h.join("hop1"), task.join("data")).unwrap();
    // Longer than the systems' own limit (32 on macOS, 40 on Linux): resolving it fails with
    // "too many levels of symbolic links" before `MAX_LINK_HOPS` is reached, and that is what
    // makes it `cannot_check` here. The loop's own bound is tested in
    // `link_hop_limit_makes_the_item_cannot_check`.
    let long = dir(&h.join("tkt156-w20261208-d25"));
    fs::write(long.join("notes.txt"), "notes\n").unwrap();
    let hops = aftersweep_core::protect::MAX_LINK_HOPS + 1;
    for n in 1..=hops {
        let to = if n == hops {
            h.join("nowhere")
        } else {
            h.join(format!("l{}", n + 1))
        };
        std::os::unix::fs::symlink(to, h.join(format!("l{n}"))).unwrap();
    }
    std::os::unix::fs::symlink(h.join("l1"), long.join("x")).unwrap();

    let d = detector(&fake, 8);
    let scan = d.scan();
    let found = entry(&scan, &task);
    assert_eq!(found.named, vec![home(&fake).join("recordings/takes")]);
    let refused = found.refused.as_ref().unwrap();
    assert!(refused.has_problem(codes::PROTECTED_DATA), "{refused:#?}");
    let kept = item(&scan, &long);
    assert!(
        kept.problems
            .iter()
            .any(|p| p.code == codes::CANNOT_CHECK
                && p.text.to_lowercase().contains("symbolic links")),
        "{kept:#?}"
    );
}

#[test]
fn entry_limit_makes_the_item_cannot_check() {
    let fake = FakeHome::new();
    let task = dir(&fake.home().join("tkt155-w20261208-d25"));
    for n in 0..10 {
        fs::write(task.join(format!("f{n}")), "x\n").unwrap();
    }
    let d = detector(&fake, 8).with_search_entries(3);
    let scan = d.scan();
    assert!(scan.protected.is_empty(), "{scan:#?}");
    let found = item(&scan, &task);
    assert!(
        found
            .problems
            .iter()
            .any(|p| p.code == codes::CANNOT_CHECK && p.text.contains("after 3 entries")),
        "{found:#?}"
    );
    let unlimited = detector(&fake, 8).scan();
    assert!(!item(&unlimited, &task).has_problem(codes::CANNOT_CHECK));
}

// MARK: Fix round 3

#[cfg(unix)]
#[test]
fn link_through_a_dangling_link_above_its_target_is_followed() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(&repo.join("AGENTS.md"), "Takes go to ~/recordings/takes\n");
    let h = home(&fake);
    // `~/hop` leads to `~/recordings`, which isn't there yet.
    std::os::unix::fs::symlink(h.join("recordings"), h.join("hop")).unwrap();
    let task = dir(&h.join("tkt155-w20261208-d25"));
    std::os::unix::fs::symlink(h.join("hop/takes"), task.join("data")).unwrap();
    let d = detector(&fake, 8);
    let scan = d.scan();
    assert!(!listed(&scan).contains(&real(&task)), "{scan:#?}");
    let found = entry(&scan, &task);
    assert_eq!(found.named, vec![h.join("recordings/takes")]);
    let refused = found.refused.as_ref().unwrap();
    assert!(refused.has_problem(codes::PROTECTED_DATA), "{refused:#?}");
}

#[cfg(unix)]
#[test]
fn link_hop_limit_makes_the_item_cannot_check() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    write(&repo.join("AGENTS.md"), "Takes go to ~/recordings/takes\n");
    let h = home(&fake);
    // x -> l1 -> l2 -> l3 -> l4 -> l5 -> ~/nowhere: six links, well within the systems' limit.
    for n in 1..=5 {
        let to = if n == 5 {
            h.join("nowhere")
        } else {
            h.join(format!("l{}", n + 1))
        };
        std::os::unix::fs::symlink(to, h.join(format!("l{n}"))).unwrap();
    }
    let task = dir(&h.join("tkt155-w20261208-d25"));
    fs::write(task.join("notes.txt"), "notes\n").unwrap();
    std::os::unix::fs::symlink(h.join("l1"), task.join("x")).unwrap();

    let limited = detector(&fake, 8).with_link_hops(3).scan();
    let found = item(&limited, &task);
    assert!(
        found.problems.iter().any(|p| p.code == codes::CANNOT_CHECK
            && p.text.contains("more than 3 links in a row")),
        "{found:#?}"
    );
    let unlimited = detector(&fake, 8).scan();
    assert!(!item(&unlimited, &task).has_problem(codes::CANNOT_CHECK));
}

/// On a volume that ignores case, a clone's own `.git` must not count as a bare repository inside
/// it whatever its case; the walk matches `.git` in any case, so the exclusion does too.
#[test]
fn own_git_folder_in_another_case_is_not_a_nested_repository() {
    let fake = FakeHome::new();
    let clone = fake.repo("tkt262-w20261208-d25-checkout");
    let upper = clone.join(".GIT");
    if !upper.exists() {
        eprintln!("skipped: this volume is case-sensitive");
        return;
    }
    let renamed = clone.join(".tmp-git");
    fs::rename(clone.join(".git"), &renamed).unwrap();
    fs::rename(&renamed, &upper).unwrap();
    let scan = detector(&fake, 8).scan();
    let found = scan
        .groups
        .iter()
        .flat_map(|g| g.items.iter())
        .chain(scan.protected.iter().filter_map(|p| p.refused.as_ref()))
        .find(|i| i.path == real(&clone))
        .unwrap_or_else(|| panic!("{scan:#?}"));
    assert!(!found.has_problem(codes::NESTED_REPOSITORY), "{found:#?}");
}

//! Finding agent leftovers (port of `AgentLeftovers.swift`). Everything here only reads.

pub mod dirty;
pub mod regenerable;
pub mod roots;
pub mod tasks;
mod walks;
pub mod worktrees;

use crate::authors::{AuthorFinder, HistorySources};
use crate::clock::Clock;
use crate::git::{Git, GitOutput, TOO_OLD};
use crate::inuse::{self, ProcessDirs};
use crate::location::{self, LocationEnv};
use crate::model::{Group, InUse, Kind, Leftover, Problem, Protected, Scan, codes, enclosing};
use crate::paths::{self, Identity, SizeResult};
use crate::protect::{self, ProjectDataGuard};
use roots::{GitMarker, by_bytes, git_marker, is_standard_home_folder, join_rel, visible_children};
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt::Display;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tasks::is_task_folder;
use worktrees::WorktreeFinder;

/// Finds agent leftovers under the scan roots: linked and orphaned worktrees of the main checkouts
/// there, task folders and task clones directly in a root, and ignored build output in idle main
/// checkouts. Candidates that design rule 6 refuses (protected project data, what they hold) are
/// never listed: the scan shows them under `protected`. It only reads. Every item gets whether
/// something is working in it (design rule 9) and, when found, who made it (design rule 12).
pub struct Detector {
    home: PathBuf,
    extra_roots: Vec<PathBuf>,
    git: Git,
    clock: Box<dyn Clock>,
    location: LocationEnv,
    limits: protect::SearchLimits,
    processes: ProcessSource,
    histories: Option<HistorySources>,
}

/// Where the processes' working folders come from (with problems about single processes).
pub type ProcessSource = Box<dyn Fn() -> (ProcessDirs, Vec<Problem>)>;

impl Detector {
    /// `extra_roots` are `--root` folders: scanned like the default roots, never candidates
    /// themselves, nor are their ancestors.
    pub fn new(
        home: PathBuf,
        extra_roots: Vec<PathBuf>,
        git: Git,
        clock: Box<dyn Clock>,
        location: LocationEnv,
    ) -> Detector {
        Detector {
            home,
            extra_roots,
            git,
            clock,
            location,
            limits: protect::SearchLimits::default(),
            processes: Box::new(inuse::process_dirs),
            histories: None,
        }
    }

    /// Tests only: the same detector, taking the processes' working folders from `processes`
    /// instead of [`inuse::process_dirs`]. Asked at most once per scan or classification.
    #[doc(hidden)]
    pub fn with_processes(mut self, processes: ProcessSource) -> Detector {
        self.processes = processes;
        self
    }

    /// Tests only: the same detector, looking for authors in `histories` instead of
    /// [`HistorySources::live`] of the home folder.
    #[doc(hidden)]
    pub fn with_histories(mut self, histories: HistorySources) -> Detector {
        self.histories = Some(histories);
        self
    }

    /// Tests only: the same detector, with the search inside each candidate (for repositories and
    /// links to protected data) stopping after `entries` entries instead of
    /// [`NESTED_SEARCH_ENTRIES`](protect::NESTED_SEARCH_ENTRIES); an item it stops in gets
    /// `cannot_check`.
    #[doc(hidden)]
    pub fn with_search_entries(mut self, entries: usize) -> Detector {
        self.limits.entries = entries;
        self
    }

    /// Tests only: the same detector, following at most `hops` links in a row for a link to
    /// nothing inside a candidate instead of [`MAX_LINK_HOPS`](protect::MAX_LINK_HOPS); a longer
    /// chain gives `cannot_check`.
    #[doc(hidden)]
    pub fn with_link_hops(mut self, hops: usize) -> Detector {
        self.limits.link_hops = hops;
        self
    }

    /// The home folder, each top-level home folder (not a standard one) that holds a main checkout
    /// within two levels, and the extra roots that can be used. Checkouts, task-named folders and
    /// folders with an agent marker are never default roots.
    pub fn scan_roots(&self) -> Vec<PathBuf> {
        let problems = Problems::default();
        let home = self.resolved_home(&problems);
        roots::find_roots(&home, &self.extra_roots, &problems).0
    }

    /// Every leftover under the scan roots, one group per main checkout plus one (`project:
    /// None`) for the rest. Refused candidates are in `protected` (largest first), followed by the
    /// paths projects' files name that no refused candidate is, is inside or holds. What the scan itself
    /// couldn't do is in `problems`.
    pub fn scan(&self) -> Scan {
        let ctx = self.context();
        let mut candidates = Candidates::default();
        for (_, repo) in &ctx.repos {
            match ctx.finder.worktrees_of(repo) {
                Ok(list) => list.iter().skip(1).for_each(|e| candidates.add(&e.path)),
                Err(problem) => ctx.problems.add(Problem::new(
                    &problem.code,
                    format!(
                        "the worktrees of {} could not be listed: {}",
                        paths::display(repo),
                        problem.text
                    ),
                )),
            }
            for dir in WORKTREE_DIRS {
                for child in visible_children(&join_rel(repo, dir), &ctx.problems) {
                    candidates.add(&child);
                }
            }
            // Build output by its exact name on disk.
            match fs::read_dir(repo) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(entry) if is_regenerable_name(&entry.file_name()) => {
                                candidates.add(&entry.path())
                            }
                            Ok(_) => {}
                            Err(e) => {
                                ctx.problems.unreadable(repo, &e);
                                break;
                            }
                        }
                    }
                }
                Err(e) => ctx.problems.unreadable(repo, &e),
            }
        }
        for root in &ctx.roots {
            let at_home = *root == ctx.home;
            for child in visible_children(root, &ctx.problems) {
                if !(at_home && child.file_name().is_some_and(is_standard_home_folder)) {
                    candidates.add(&child);
                }
            }
        }
        let mut found = Vec::new();
        let mut protected = Vec::new();
        for path in &candidates.paths {
            match self.classify_in(&ctx, path) {
                Some(Found::Listed(mut item)) => {
                    self.check_in_use(&ctx, &mut item);
                    found.push(item);
                }
                Some(Found::Refused(kept)) => protected.push(kept),
                None => {}
            }
        }
        // After the loop, so each history file is read once for every item.
        self.find_authors(&ctx, &mut found);
        protected.sort_by(|a, b| {
            let size = |p: &Protected| p.refused.as_ref().and_then(|i| i.size).unwrap_or(0);
            size(b)
                .cmp(&size(a))
                .then_with(|| by_bytes(&a.path, &b.path))
        });
        protected.extend(ctx.guard.untouched(&ctx.touched.borrow()));
        for problem in ctx.finder.problems() {
            ctx.problems.add(problem);
        }
        for problem in ctx.authors.problems() {
            ctx.problems.add(problem);
        }
        let nested: Vec<bool> = found
            .iter()
            .map(|item| enclosing(&item.path, found.iter().map(|i| i.path.as_path())).is_some())
            .collect();
        let mut groups: Vec<Group> = Vec::new();
        for (item, nested) in found.into_iter().zip(nested) {
            // Only for ordering: a nested item's bytes are already in the size of the item
            // holding it, and an unknown size counts 0.
            let total = if nested { 0 } else { item.size.unwrap_or(0) };
            let same_project = |g: &&mut Group| match (&g.project, &item.project) {
                (None, None) => true,
                (Some(a), Some(b)) => a == b || same(a, b),
                _ => false,
            };
            match groups.iter_mut().find(same_project) {
                Some(group) => {
                    group.sort_bytes = group.sort_bytes.saturating_add(total);
                    group.items.push(item);
                }
                None => groups.push(Group {
                    project: item.project.clone(),
                    sort_bytes: total,
                    items: vec![item],
                }),
            }
        }
        for group in &mut groups {
            group.items.sort_by(|a, b| by_bytes(&a.path, &b.path));
        }
        groups.sort_by(|a, b| {
            b.sort_bytes
                .cmp(&a.sort_bytes)
                .then_with(|| match (&a.project, &b.project) {
                    (Some(a), Some(b)) => by_bytes(a, b),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                })
        });
        Scan {
            groups,
            protected,
            problems: ctx.problems.into_vec(),
        }
    }

    /// The leftover at `path` as [`scan`](Detector::scan) would list it (the same checks, run
    /// again for this one path, through the same [`check_in_use`](Detector::check_in_use) and
    /// [`find_authors`](Detector::find_authors)), or
    /// `None` when the scan wouldn't list it: also when design rule 6 refuses it. A link or reparse
    /// point is never one. The one difference: the scan-level problems met while checking it
    /// (`process_unreadable`, `history_unreadable`) are also put on the item, since a single-path
    /// check has no scan to report them in. Its facts, `in_use` included, are the scan's; the
    /// extra problems only make [`needs_person`](Leftover::needs_person) true.
    pub fn classify(&self, path: &Path) -> Option<Leftover> {
        if paths::is_link_or_reparse(path).unwrap_or(true) {
            return None;
        }
        let path = paths::resolve(path).ok()?;
        let ctx = self.context();
        let mut item = match self.classify_in(&ctx, &path)? {
            Found::Listed(item) => item,
            Found::Refused(_) => return None,
        };
        self.check_in_use(&ctx, &mut item);
        self.find_authors(&ctx, std::slice::from_mut(&mut item));
        let unread_processes: Vec<Problem> = ctx
            .processes
            .get()
            .map(|(_, problems)| problems.clone())
            .unwrap_or_default();
        for problem in unread_processes.into_iter().chain(ctx.authors.problems()) {
            if !item.problems.contains(&problem) {
                item.problems.push(problem);
            }
        }
        Some(item)
    }

    /// True when the scan would show `path` as protected: a candidate design rule 6 refuses, or,
    /// for any other path, one that a project's own files name, is inside such a path or holds
    /// one. A candidate uses its own main checkout for R22, as the listing does, so the two always
    /// agree.
    pub fn is_protected(&self, path: &Path) -> bool {
        let ctx = self.context();
        let resolved = paths::resolve(path).ok();
        if !paths::is_link_or_reparse(path).unwrap_or(true)
            && let Some(real) = &resolved
            && let Some(found) = self.classify_in(&ctx, real)
        {
            return matches!(found, Found::Refused(_));
        }
        ctx.guard.is_protected(path) || resolved.is_some_and(|r| ctx.guard.is_protected(&r))
    }

    /// The home folder with links resolved; as given (and a problem) when that fails.
    fn resolved_home(&self, problems: &Problems) -> PathBuf {
        match paths::resolve(&self.home) {
            Ok(home) => home,
            Err(e) => {
                problems.unreadable(&self.home, &e);
                self.home.clone()
            }
        }
    }

    /// Everything one scan or classification needs, found once.
    fn context(&self) -> Context {
        let problems = Problems::default();
        let home = self.resolved_home(&problems);
        let (roots, defaults) = roots::find_roots(&home, &self.extra_roots, &problems);
        let mut repos: Vec<(Identity, PathBuf)> = Vec::new();
        for (index, root) in roots.iter().enumerate() {
            // An extra root that is a main checkout itself is one of the repositories too.
            let own = match git_marker(root) {
                Ok(GitMarker::Folder) if index >= defaults => Some(root.clone()),
                Ok(_) => None,
                Err(e) => {
                    problems.unreadable(root, &e);
                    None
                }
            };
            for repo in own
                .into_iter()
                .chain(roots::repos_under(root, *root == home, &problems))
            {
                match Identity::of(&repo) {
                    Ok(id) if repos.iter().any(|(known, _)| *known == id) => {}
                    Ok(id) => repos.push((id, repo)),
                    Err(e) => problems.unreadable(&repo, &e),
                }
            }
        }
        let root_ids = roots.iter().flat_map(|r| Identity::of(r).ok()).collect();
        // Never candidates: the roots and their ancestors, and the agents' history folders, by
        // identity. One whose identity can't be read is kept out by its path instead (a weaker
        // guard: another spelling of it gets through), and the scan says so.
        let fallback = |path: &Path, e: &io::Error, what: &str| {
            problems.add(Problem::new(
                codes::UNREADABLE_FOLDER,
                format!(
                    "{} could not be read ({e}); as {what} it is never a candidate, but that is \
                     now checked by its path only",
                    paths::display(path)
                ),
            ));
        };
        let mut never = HashSet::new();
        let mut never_paths = HashSet::new();
        for path in roots.iter().flat_map(|r| r.ancestors()) {
            match Identity::of(path) {
                Ok(id) => {
                    never.insert(id);
                }
                Err(e) => {
                    if never_paths.insert(path.to_path_buf()) {
                        fallback(path, &e, "a scan root or a folder holding one");
                    }
                }
            }
        }
        let mut history = HashSet::new();
        let mut history_paths = Vec::new();
        for folder in roots::HISTORY_FOLDERS.iter().map(|h| join_rel(&home, h)) {
            match Identity::of(&folder) {
                Ok(id) => {
                    history.insert(id);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    fallback(&folder, &e, "an agent history folder");
                    history_paths.push(folder);
                }
            }
        }
        let repo_paths: Vec<PathBuf> = repos.iter().map(|(_, r)| r.clone()).collect();
        let guard = ProjectDataGuard::read(&home, &repo_paths);
        for problem in guard.problems() {
            problems.add(problem.clone());
        }
        // One runner for this scan: it reads each checkout's object format once.
        let git = self.git.for_scan();
        let finder = WorktreeFinder::new(git.clone(), repo_paths).with_walks(
            walks::CandidateWalks::for_scan(self.limits.entries, self.clock.now()),
        );
        let histories = self
            .histories
            .clone()
            .unwrap_or_else(|| HistorySources::live(&home));
        Context {
            git,
            home_id: Identity::of(&home).ok(),
            home,
            roots,
            root_ids,
            never,
            never_paths,
            history,
            history_paths,
            repos,
            finder,
            newest: RefCell::new(HashMap::new()),
            guard,
            touched: RefCell::new(HashSet::new()),
            processes: OnceCell::new(),
            authors: AuthorFinder::new(histories),
            problems,
        }
    }

    /// A candidate (see [`classify_raw`](Detector::classify_raw)) and what design rule 6 says
    /// about it: listed, or refused. Shared by `scan`, `classify` and `is_protected`.
    fn classify_in(&self, ctx: &Context, path: &Path) -> Option<Found> {
        // What the walks kept for earlier candidates is no longer needed.
        ctx.finder.walks().clear();
        let mut item = self.classify_raw(ctx, path)?;
        let searched = ctx
            .finder
            .walks()
            .take_search(&item.path, item.kind, self.limits.entries);
        let verdict = protect::check_candidate(
            &ctx.guard,
            &self.limits,
            &ctx.git,
            ctx.finder.gate(),
            searched,
            &mut item,
        );
        Some(if verdict.refused {
            // Nothing will act on it, so whether something works in it isn't asked.
            item.in_use = InUse::Unknown {
                why: "not checked: design rule 6 refuses it".to_string(),
            };
            // Named paths a refused candidate shows are not shown again on their own.
            ctx.touched.borrow_mut().extend(verdict.touched);
            Found::Refused(Protected {
                path: item.path.clone(),
                named_in: verdict.named_in,
                named: verdict.named,
                refused: Some(item),
            })
        } else {
            Found::Listed(item)
        })
    }

    /// Who made the items that stay listed (design rule 12), all at once: each history file is
    /// read once for all of them. With [`check_in_use`](Detector::check_in_use), the one place
    /// both `scan` and `classify` decide an item's details, so the two can't drift. Refused
    /// candidates and `is_protected` don't need either.
    fn find_authors(&self, ctx: &Context, items: &mut [Leftover]) {
        let authors = ctx.authors.authors(&items.iter().collect::<Vec<_>>());
        for (item, author) in items.iter_mut().zip(authors) {
            item.author = author;
        }
    }

    /// For an item that stays listed: whether something is working in it (design rule 9), with
    /// git's locks read from the item's real admin folder. When that folder can't be found the
    /// item is never idle. Design rule 9: a process whose working folder can't be read is
    /// reported (a scan-level `process_unreadable`), it doesn't make the item unknown; only a
    /// process list that can't be taken at all does.
    fn check_in_use(&self, ctx: &Context, item: &mut Leftover) {
        let (dirs, _) = ctx.processes.get_or_init(|| {
            let (dirs, problems) = (self.processes)();
            for problem in &problems {
                ctx.problems.add(problem.clone());
            }
            (dirs, problems)
        });
        let admin = git_admin(item);
        let admin_path = admin.as_ref().ok().and_then(|a| a.as_deref());
        let walk = walks::change_walk(item.kind, self.limits.entries);
        // Walked with the candidate's size when it was measured in this scan.
        let changed = ctx.finder.walks().take_change(&item.path, item.kind, walk);
        let state = inuse::in_use_given(
            &item.path,
            dirs,
            self.clock.as_ref(),
            admin_path,
            walk,
            changed,
        );
        item.in_use = match (state, admin) {
            (InUse::No, Err(why)) => InUse::Unknown { why },
            (InUse::Unknown { why }, Err(admin)) => InUse::Unknown {
                why: format!("{why}; {admin}"),
            },
            (state, _) => state,
        };
        item.problems.extend(inuse::unknown_problem(&item.in_use));
    }

    /// Port of Swift's `classifyItem`, for a path with links resolved. Every item gets its
    /// location. Design rule 6 is not applied here.
    fn classify_raw(&self, ctx: &Context, path: &Path) -> Option<Leftover> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return None,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
            Err(e) => {
                ctx.problems.unreadable(path, &e);
                return None;
            }
        }
        match paths::is_link_or_reparse(path) {
            Ok(false) => {}
            Ok(true) => return None,
            Err(e) => {
                ctx.problems.unreadable(path, &e);
                return None;
            }
        }
        if Identity::of(path).is_ok_and(|id| ctx.never.contains(&id))
            || ctx.never_paths.contains(path)
            || ctx.in_history(path)
        {
            return None;
        }
        let name = path.file_name()?;
        let parent_id = path.parent().and_then(|p| Identity::of(p).ok());
        let at_home = parent_id.is_some() && parent_id == ctx.home_id;
        if at_home && is_standard_home_folder(name) {
            return None;
        }
        let parent_is_root = parent_id.is_some_and(|id| ctx.root_ids.contains(&id));
        let parent_repo = ctx
            .repos
            .iter()
            .find(|(id, _)| Some(*id) == parent_id)
            .map(|(_, repo)| repo);
        let task_kind = |kind: Kind| -> Option<Leftover> {
            match is_task_folder(path) {
                Ok(true) => self.task_item(ctx, path, kind),
                Ok(false) => None,
                Err(e) => {
                    ctx.problems.unreadable(path, &e);
                    None
                }
            }
        };
        let mut item = match git_marker(path) {
            // A checkout of its own: only ever a task clone.
            Ok(GitMarker::Folder) if parent_is_root && parent_repo.is_none() => {
                task_kind(Kind::TaskClone)
            }
            Ok(GitMarker::Folder) => None,
            // A linked worktree, an orphan, or nothing: never a task folder.
            Ok(GitMarker::File) => ctx.finder.classify(path),
            Ok(GitMarker::Missing) => ctx.finder.classify(path).or_else(|| {
                if let Some(repo) = parent_repo {
                    return self.regenerable_item(ctx, path, repo);
                }
                if !parent_is_root || name.as_encoded_bytes().starts_with(b".") {
                    return None;
                }
                task_kind(Kind::TaskFolder)
            }),
            Err(e) => ctx.finder.classify(path).or_else(|| {
                ctx.problems.unreadable(path, &e);
                None
            }),
        }?;
        item.location = location::classify(&item.path, &self.location);
        Some(item)
    }
}

/// What one scan or classification found once: roots, main checkouts, the worktree finder, and the
/// problems met so far.
pub(crate) struct Context {
    /// This scan's git runner ([`Git::for_scan`]).
    git: Git,
    home: PathBuf,
    home_id: Option<Identity>,
    roots: Vec<PathBuf>,
    root_ids: HashSet<Identity>,
    /// The roots and all their ancestors: never candidates.
    never: HashSet<Identity>,
    /// Those of them whose identity couldn't be read, by path (with a scan-level problem).
    never_paths: HashSet<PathBuf>,
    /// The agents' history folders that exist.
    history: HashSet<Identity>,
    /// History folders whose identity couldn't be read, by path (with a scan-level problem).
    history_paths: Vec<PathBuf>,
    repos: Vec<(Identity, PathBuf)>,
    finder: WorktreeFinder,
    /// Each main checkout's newest change, found once.
    newest: RefCell<HashMap<PathBuf, Result<SystemTime, Problem>>>,
    /// The paths the main checkouts' own files name (design rule 6).
    guard: ProjectDataGuard,
    /// Which of the guard's paths a refused candidate was, was inside or held (through files R22
    /// leaves).
    touched: RefCell<HashSet<usize>>,
    /// The processes' working folders (and problems with single processes), listed once, when
    /// the first item needs them.
    processes: OnceCell<(ProcessDirs, Vec<Problem>)>,
    authors: AuthorFinder,
    problems: Problems,
}

/// A candidate, listed or refused by design rule 6.
enum Found {
    Listed(Leftover),
    Refused(Protected),
}

impl Context {
    /// True when `path` is an agent history folder or inside one (by identity, so no spelling of
    /// the path gets around it; by path for a history folder whose identity couldn't be read).
    fn in_history(&self, path: &Path) -> bool {
        if self.history_paths.iter().any(|h| path.starts_with(h)) {
            return true;
        }
        !self.history.is_empty()
            && path
                .ancestors()
                .any(|a| Identity::of(a).is_ok_and(|id| self.history.contains(&id)))
    }

    /// [`regenerable::repo_newest`], found once per checkout.
    fn repo_newest(&self, repo: &Path) -> Result<SystemTime, Problem> {
        if let Some(known) = self.newest.borrow().get(repo) {
            return known.clone();
        }
        let newest = regenerable::repo_newest(repo);
        self.newest
            .borrow_mut()
            .insert(repo.to_path_buf(), newest.clone());
        newest
    }
}

/// Scan-level problems, each listed once; a folder that can't be read is named once.
#[derive(Default)]
pub(crate) struct Problems {
    list: RefCell<Vec<Problem>>,
    unreadable: RefCell<HashSet<PathBuf>>,
}

impl Problems {
    pub(crate) fn add(&self, problem: Problem) {
        let mut list = self.list.borrow_mut();
        if !list.contains(&problem) {
            list.push(problem);
        }
    }

    /// `path` could not be read: whatever is in it is not listed.
    pub(crate) fn unreadable(&self, path: &Path, why: &dyn Display) {
        if self.unreadable.borrow_mut().insert(path.to_path_buf()) {
            self.add(Problem::new(
                codes::UNREADABLE_FOLDER,
                format!(
                    "{} could not be read ({why}); leftovers in it, if any, are not listed",
                    paths::display(path)
                ),
            ));
        }
    }

    fn into_vec(self) -> Vec<Problem> {
        self.list.into_inner()
    }
}

/// Paths to classify, each once (by identity when it exists, else by text), in the order found.
#[derive(Default)]
struct Candidates {
    paths: Vec<PathBuf>,
    ids: HashSet<Identity>,
    texts: HashSet<PathBuf>,
}

impl Candidates {
    fn add(&mut self, path: &Path) {
        let new = match Identity::of(path) {
            Ok(id) => self.ids.insert(id),
            Err(_) => self.texts.insert(path.to_path_buf()),
        };
        if new {
            self.paths.push(path.to_path_buf());
        }
    }
}

/// The folder where git keeps the item's index, for its `index.lock`: a linked worktree's admin
/// entry `<common>/worktrees/<id>` (found from git's records), the git folder of build output's
/// main checkout or of a task clone; `None` for items git doesn't manage. An error says why it
/// can't be found.
fn git_admin(item: &Leftover) -> Result<Option<PathBuf>, String> {
    let git_dir = |checkout: &Path| {
        let dot_git = checkout.join(".git");
        paths::resolve(&dot_git).map(Some).map_err(|e| {
            format!(
                "git's folder {} could not be read ({e})",
                paths::display(&dot_git)
            )
        })
    };
    match item.kind {
        Kind::Worktree => match &item.project {
            Some(repo) => worktrees::admin_folder(&item.path, repo).map(Some),
            None => Err("its main checkout is unknown, so git's lock can't be checked".to_string()),
        },
        Kind::Regenerable => match &item.project {
            Some(repo) => git_dir(repo),
            None => Err("its main checkout is unknown, so git's lock can't be checked".to_string()),
        },
        Kind::TaskClone => git_dir(&item.path),
        Kind::OrphanWorktree | Kind::TaskFolder => Ok(None),
    }
}

/// True for a name that is exactly one of [`REGENERABLE_NAMES`].
fn is_regenerable_name(name: &OsStr) -> bool {
    REGENERABLE_NAMES
        .iter()
        .any(|r| r.as_bytes() == name.as_encoded_bytes())
}

/// True when `time` is at least `age` before `now`.
pub(crate) fn older_than(time: SystemTime, now: SystemTime, age: Duration) -> bool {
    now.checked_sub(age).is_some_and(|limit| time <= limit)
}

/// The item's size when everything in it could be read; otherwise unknown, with a problem.
pub(crate) fn record_size(item: &mut Leftover, size: &SizeResult) {
    match size.unreadable.first() {
        None => item.size = Some(size.bytes),
        Some(first) => item.problems.push(Problem::new(
            codes::UNREADABLE_ENTRIES,
            format!(
                "{} entries could not be read (first: {}); size and contents are unknown",
                size.unreadable.len(),
                paths::display(first)
            ),
        )),
    }
}

/// True when both paths exist and are the same object.
fn same(a: &Path, b: &Path) -> bool {
    paths::same_path(a, b).unwrap_or(false)
}

/// The folders, inside a main checkout, where agents put their worktrees.
pub const WORKTREE_DIRS: [&str; 3] = [".worktrees", ".codex-worktrees", ".claude/worktrees"];

/// Build output that a build makes again.
pub const REGENERABLE_NAMES: [&str; 6] =
    ["node_modules", "target", ".next", "dist", "build", ".venv"];

/// The `.gitignore` of `*` that Ruff, pytest and mypy write into their own cache folders, by folder
/// name (`toolCacheIgnores` in Swift).
pub const TOOL_CACHE_IGNORES: [(&str, &str); 3] = [
    (".ruff_cache", "# Automatically created by ruff.\n*\n"),
    (".pytest_cache", "# Created by pytest automatically.\n*\n"),
    (".mypy_cache", "# Automatically created by mypy\n*\n"),
];

/// Whether git may be asked anything at all: its version check answered and it has
/// `--attr-source`. Callers stop at the first failure and carry it as a problem on every item, so
/// a git whose version check hangs is not asked again for each one.
pub fn git_gate(git: &Git) -> Result<(), Problem> {
    match git.caps() {
        Ok(caps) if caps.attr_source => Ok(()),
        Ok(_) => Err(Problem::new(codes::GIT_TOO_OLD, TOO_OLD)),
        // `GitError::VersionCheck` (it timed out, couldn't start, or gave no version), mostly.
        Err(e) => Err(Problem::new(codes::GIT_UNAVAILABLE, e.to_string())),
    }
}

/// Runs git with plain-text arguments.
pub(crate) fn run(git: &Git, dir: &Path, args: &[&str]) -> GitOutput {
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    git.run(&args, dir)
}

/// `what failed: <git's first line>`, as a `git_failed` problem.
pub(crate) fn git_failed(what: &str, out: &GitOutput) -> Problem {
    let reason = out
        .err
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("exit status");
    let reason = match out.status {
        Some(code) if reason == "exit status" => format!("exit status {code}"),
        _ => reason.to_string(),
    };
    Problem::new(codes::GIT_FAILED, format!("{what} failed: {reason}"))
}

/// A path git printed (bytes, `/`-separated, relative or absolute) as a native path. Unix keeps the
/// bytes; Windows git prints UTF-8.
pub(crate) fn path_from_git(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// True when the last component of a path git printed is `.gitignore` in any case: on a
/// case-insensitive volume git reads `.GitIgnore` as ignore rules. A trailing `/` (a folder) is
/// never one. (Swift also folds Unicode composition; no composed or decomposed form of a non-ASCII
/// character is any letter of `.gitignore`, so lowercasing is the same test.)
pub(crate) fn is_gitignore_path(path: &[u8]) -> bool {
    if path.ends_with(b"/") {
        return false;
    }
    let last = path.rsplit(|b| *b == b'/').next().unwrap_or(path);
    String::from_utf8_lossy(last).to_lowercase() == ".gitignore"
}

/// `text` with every CRLF turned into LF (design rule 2: a Windows checkout is not refused for line
/// endings alone).
pub(crate) fn normalise_crlf(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'\r' && text.get(i + 1) == Some(&b'\n') {
            i += 1;
            continue;
        }
        out.push(text[i]);
        i += 1;
    }
    out
}

/// Reads a regular file (never through a link, never a FIFO or device) of at most `limit` bytes.
pub(crate) fn read_small_file(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind, Read};
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    if meta.len() > limit {
        return Err(Error::new(ErrorKind::InvalidInput, "file too large"));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(Error::new(ErrorKind::InvalidInput, "file too large"));
    }
    Ok(data)
}

/// The last `limit` bytes (or all) of a regular file, read like [`read_small_file`] (never through a
/// link, never a FIFO or device): for logs that only grow, whose newest lines are at the end.
pub(crate) fn read_file_tail(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind, Read, Seek, SeekFrom};
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    file.seek(SeekFrom::Start(meta.len().saturating_sub(limit)))?;
    let mut data = Vec::new();
    file.take(limit).read_to_end(&mut data)?;
    Ok(data)
}

/// True for a folder name that is known build output or a tool cache (design rule 3).
pub(crate) fn is_rebuildable_name(name: &[u8]) -> bool {
    REGENERABLE_NAMES.iter().any(|r| r.as_bytes() == name)
        || TOOL_CACHE_IGNORES.iter().any(|(r, _)| r.as_bytes() == name)
}

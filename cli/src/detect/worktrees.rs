//! Linked worktrees and orphaned worktree folders (port of `worktrees(of:)`, `worktreeItem`,
//! `orphanItem`, `orphanProblem` and their helpers in `AgentLeftovers.swift`).

use super::dirty::{RemoteRefChecks, work_facts_with};
use super::walks::CandidateWalks;
use super::{
    WORKTREE_DIRS, git_failed, git_gate, is_rebuildable_name, path_from_git, read_small_file,
    record_size, run,
};
use crate::git::{Git, nul_fields};
use crate::model::{AgentTag, Kind, Leftover, Problem, codes};
use crate::paths::{self, same_path};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// One entry of `git worktree list --porcelain`. The first entry of a list is the main checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    /// With links resolved when it exists; as git printed it otherwise.
    pub path: PathBuf,
    pub head: Option<String>,
    /// Without `refs/heads/`.
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

/// Every worktree of the repository at `repo` (run from any of its checkouts), main checkout first.
/// An error when git could not list them: never read as "no worktrees".
pub fn list_worktrees(git: &Git, repo: &Path) -> Result<Vec<WorktreeEntry>, Problem> {
    let out = run(git, repo, &["worktree", "list", "--porcelain", "-z"]);
    if !out.ok() {
        return Err(git_failed("worktree list", &out));
    }
    parse_worktree_list(&out.out).ok_or_else(|| {
        Problem::new(
            codes::GIT_FAILED,
            "worktree list printed something that was not understood",
        )
    })
}

/// Parses `worktree list --porcelain -z`: attributes end with NUL, entries with an empty field.
fn parse_worktree_list(out: &[u8]) -> Option<Vec<WorktreeEntry>> {
    let mut entries = Vec::new();
    let mut current: Option<WorktreeEntry> = None;
    for field in nul_fields(out) {
        if field.is_empty() {
            entries.extend(current.take());
            continue;
        }
        let (name, value) = match field.iter().position(|b| *b == b' ') {
            Some(i) => (&field[..i], Some(&field[i + 1..])),
            None => (field, None),
        };
        if name == b"worktree" {
            entries.extend(current.take());
            let printed = path_from_git(value?);
            current = Some(WorktreeEntry {
                path: paths::resolve(&printed).unwrap_or(printed),
                head: None,
                branch: None,
                detached: false,
                bare: false,
                locked: false,
                prunable: false,
            });
            continue;
        }
        let entry = current.as_mut()?;
        let text = || value.map(|v| String::from_utf8_lossy(v).into_owned());
        match name {
            b"HEAD" => entry.head = text(),
            b"branch" => {
                entry.branch = text().map(|r| {
                    r.strip_prefix("refs/heads/")
                        .map(str::to_string)
                        .unwrap_or(r)
                })
            }
            b"detached" => entry.detached = true,
            b"bare" => entry.bare = true,
            b"locked" => entry.locked = true,
            b"prunable" => entry.prunable = true,
            _ => {}
        }
    }
    entries.extend(current);
    (!entries.is_empty()).then_some(entries)
}

/// Everything about the linked worktree at `path` that a person needs before it goes: its main
/// checkout, branch, unpushed commits and uncommitted work. Always an item: whatever git can't say
/// is `None` with a problem. `in_use` and `location` are filled in later by the scan. Re-checks
/// git's version and re-reads the worktree list on every call: a scan goes through
/// [`WorktreeFinder`], which reads each once.
pub fn inspect_worktree(git: &Git, path: &Path) -> Leftover {
    let listed = git_gate(git).and_then(|()| list_worktrees(git, path));
    inspect_listed(
        git,
        path,
        listed,
        &RemoteRefChecks::default(),
        &CandidateWalks::default(),
    )
}

/// [`inspect_worktree`] with git's list (from inside `path`) already read, the remote-tracking
/// ref checks done so far in this scan, and the scan's walks over candidates.
fn inspect_listed(
    git: &Git,
    path: &Path,
    listed: Result<Vec<WorktreeEntry>, Problem>,
    checks: &RemoteRefChecks,
    walks: &CandidateWalks,
) -> Leftover {
    let mut item = blank(path, Kind::Worktree);
    match listed {
        Err(problem) => item.problems.push(problem),
        Ok(all) => {
            match all.iter().skip(1).find(|e| same(&e.path, path)) {
                Some(me) => {
                    // Stashes live in the shared repository, so removing a verified linked
                    // worktree loses none. Anything not verified keeps it unknown.
                    item.has_stash = Some(false);
                    item.project = Some(all[0].path.clone());
                    item.branch = me.branch.clone();
                    item.head = me.head.clone();
                    item.detached = me.detached;
                    if me.locked {
                        item.problems.push(Problem::new(
                            codes::LOCKED_WORKTREE,
                            "the worktree is locked (git worktree lock): someone marked it to be \
                             kept; ask the user",
                        ));
                    }
                }
                None => item.problems.push(Problem::new(
                    codes::WORKTREE_UNVERIFIED,
                    "git does not list this folder as a linked worktree; ask the user",
                )),
            }
            let facts = work_facts_with(git, path, false, false, checks);
            item.unpushed = facts.unpushed;
            item.dirty = facts.dirty;
            item.ignored_other = facts.ignored_other;
            item.problems.extend(facts.problems);
        }
    }
    item.markers = markers(path, item.branch.as_deref());
    measure(&mut item, walks);
    item
}

/// Finds which folders are worktree leftovers of the main checkouts under the scan roots. Made once
/// per scan: git's worktree list of each checkout and whether git can be asked at all are read once.
pub struct WorktreeFinder {
    git: Git,
    repos: Vec<PathBuf>,
    gate: OnceLock<Result<(), Problem>>,
    lists: Mutex<HashMap<PathBuf, Result<Vec<WorktreeEntry>, Problem>>>,
    noted: Mutex<Vec<Problem>>,
    /// The remote-tracking ref checks done so far, shared by the worktrees of one repository.
    remote_refs: RemoteRefChecks,
    /// The walks over candidates (one per candidate in a scan).
    walks: CandidateWalks,
}

impl WorktreeFinder {
    /// `repos`: the main checkouts under the scan roots.
    pub fn new(git: Git, repos: Vec<PathBuf>) -> WorktreeFinder {
        WorktreeFinder {
            git,
            repos,
            gate: OnceLock::new(),
            lists: Mutex::new(HashMap::new()),
            noted: Mutex::new(Vec::new()),
            remote_refs: RemoteRefChecks::default(),
            walks: CandidateWalks::default(),
        }
    }

    /// With the scan's walks over candidates, which also search them and walk them for changes.
    pub(crate) fn with_walks(mut self, walks: CandidateWalks) -> WorktreeFinder {
        self.walks = walks;
        self
    }

    /// The remote-tracking ref checks done so far in this scan.
    pub(crate) fn remote_refs(&self) -> &RemoteRefChecks {
        &self.remote_refs
    }

    /// The walks over this scan's candidates.
    pub(crate) fn walks(&self) -> &CandidateWalks {
        &self.walks
    }

    /// Scan-level problems met while classifying: folders git lists as worktrees of a repo but
    /// that could not be inspected, so they are not listed.
    pub fn problems(&self) -> Vec<Problem> {
        self.noted.lock().unwrap().clone()
    }

    /// [`git_gate`], asked once: whether git may be asked anything during this scan.
    pub fn gate(&self) -> Result<(), Problem> {
        self.gate.get_or_init(|| git_gate(&self.git)).clone()
    }

    /// The worktrees of the main checkout `repo`, read once.
    pub fn worktrees_of(&self, repo: &Path) -> Result<Vec<WorktreeEntry>, Problem> {
        if let Some(known) = self.lists.lock().unwrap().get(repo) {
            return known.clone();
        }
        let listed = self.gate().and_then(|()| list_worktrees(&self.git, repo));
        self.lists
            .lock()
            .unwrap()
            .insert(repo.to_path_buf(), listed.clone());
        listed
    }

    /// The worktree or orphaned worktree folder at `path`, or `None` when it is neither.
    ///
    /// A folder whose `.git` is a file is a linked worktree and nothing else: it is an item only
    /// when its main checkout is one of the repos, or when it sits in one of their worktree folders
    /// (then as an orphan, verified or not). `None` for it means it is no leftover of any kind.
    /// A folder with a `.git` folder is a checkout: `None` here (task clones are found elsewhere).
    /// Any other folder is an orphan only in a worktree folder of one of the repos.
    pub fn classify(&self, path: &Path) -> Option<Leftover> {
        let meta = fs::symlink_metadata(path).ok()?;
        if !meta.is_dir() || paths::is_link_or_reparse(path).unwrap_or(true) {
            return None;
        }
        // Followed, as git follows it: a `.git` link to a folder is a checkout.
        let mut item = match fs::metadata(path.join(".git")) {
            Ok(git) if git.is_dir() => return None,
            Ok(_) => {
                let inside = self.gate().and_then(|()| list_worktrees(&self.git, path));
                match &inside {
                    Ok(all) if self.is_worktree_of_a_repo(path, all) => {
                        // The same list as the main checkout's own, kept under the name the
                        // repos use for it.
                        let main = all.first().map(|m| &m.path);
                        if let Some(repo) =
                            self.repos.iter().find(|r| main.is_some_and(|m| same(r, m)))
                        {
                            let mut lists = self.lists.lock().unwrap();
                            lists.entry(repo.clone()).or_insert(Ok(all.clone()));
                        }
                        inspect_listed(&self.git, path, inside, &self.remote_refs, &self.walks)
                    }
                    _ => match self.orphan_item(path, Some(inside.is_ok())) {
                        Some(item) => item,
                        None => {
                            let why = match &inside {
                                Err(why) => {
                                    format!("git could not be asked about it ({})", why.text)
                                }
                                Ok(_) => "git, asked from inside it, names another main checkout \
                                          or one outside the scan"
                                    .to_string(),
                            };
                            self.note_uninspectable(path, &why);
                            return None;
                        }
                    },
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.orphan_item(path, None)?,
            // Can't tell what `.git` is: treated as a `.git` file git doesn't work with, which
            // can never be a verified orphan.
            Err(_) => self.orphan_item(path, Some(false))?,
        };
        if let Err(problem) = self.gate()
            && !item.problems.contains(&problem)
        {
            item.problems.push(problem);
        }
        Some(item)
    }

    /// When a repo's own worktree list names `path`, but the folder can't be inspected as that
    /// repo's worktree (`why`): a scan problem, so it isn't silently left out. A folder no list
    /// names stays nothing.
    fn note_uninspectable(&self, path: &Path, why: &str) {
        let Some(repo) = self.repos.iter().find(|repo| {
            self.worktrees_of(repo)
                .is_ok_and(|all| all.iter().skip(1).any(|e| same(&e.path, path)))
        }) else {
            return;
        };
        let problem = Problem::new(
            codes::WORKTREE_UNVERIFIED,
            format!(
                "{} is listed by git as a worktree of {}, but {why}; it is not listed; ask the \
                 user",
                paths::display(path),
                paths::display(repo),
            ),
        );
        let mut noted = self.noted.lock().unwrap();
        if !noted.contains(&problem) {
            noted.push(problem);
        }
    }

    /// True when git's list (read from inside `path`) has a main checkout among the repos and
    /// lists `path` as one of its linked worktrees.
    fn is_worktree_of_a_repo(&self, path: &Path, all: &[WorktreeEntry]) -> bool {
        let Some((main, linked)) = all.split_first() else {
            return false;
        };
        self.repos.iter().any(|r| same(r, &main.path)) && linked.iter().any(|e| same(&e.path, path))
    }

    /// A folder inside a repo's worktree folders that git no longer lists. It is a verified orphan
    /// (no problem) only when the containing repo's `worktree list` was read and doesn't list it,
    /// and `orphan_problem` finds nothing that ties it to a git admin entry. Otherwise its state is
    /// unknown and it carries a problem. `git_works_inside` is `None` for a folder without a `.git`.
    fn orphan_item(&self, path: &Path, git_works_inside: Option<bool>) -> Option<Leftover> {
        let parent = path.parent()?;
        for repo in &self.repos {
            if !WORKTREE_DIRS.iter().any(|d| same(parent, &repo.join(d))) {
                continue;
            }
            let listed = self.worktrees_of(repo);
            let listed_here = listed
                .as_ref()
                .is_ok_and(|all| all.iter().any(|e| same(&e.path, path)));
            // A plain folder git lists is a live worktree missing its `.git` file: not an orphan.
            if git_works_inside.is_none() && listed_here {
                return None;
            }
            let mut item = blank(path, Kind::OrphanWorktree);
            item.project = Some(repo.clone());
            let problem = if let Err(why) = &listed {
                item.problems.push(why.clone());
                Some(unverified())
            } else if listed_here || git_works_inside == Some(true) {
                Some(unverified())
            } else {
                orphan_problem(path, git_works_inside.is_some(), repo, &self.repos)
            };
            item.markers = markers(path, None);
            match problem {
                Some(problem) => {
                    measure(&mut item, &self.walks);
                    item.problems.push(problem);
                }
                None => {
                    // One walk gives both the size and the files.
                    let skip = |name: &OsStr| is_rebuildable_name(name.as_encoded_bytes());
                    let (size, files) = self.walks.measure(path, item.kind, Some(&skip));
                    let files = files.unwrap_or_default();
                    measured(&mut item, size);
                    record_files_without_repo(&mut item, files, &self.repos);
                }
            }
            return Some(item);
        }
        None
    }
}

/// R17 and R18b: the facts of a folder with no repository of its own (a verified orphan, a task
/// folder that is not a clone), from the files one walk listed. Nothing tracks those files, so
/// every one is uncommitted work, and there are no commits, stashes or ignored files of its own,
/// unless a git repository sits inside it: a `.git` below its top (listed once, as itself, in
/// `dirty`), or one of `repos` inside it. Then its commits, stashes and ignored files are unknown.
/// Build output and tool caches are not looked into (their files aren't listed).
pub(crate) fn record_files_without_repo(
    item: &mut Leftover,
    files: paths::FileList,
    repos: &[PathBuf],
) {
    let (listed, mut nested) = fold_nested_git(files.files);
    nested.extend(
        repos
            .iter()
            .filter_map(|repo| repo.strip_prefix(&item.path).ok())
            .filter(|rel| !rel.as_os_str().is_empty())
            .map(Path::to_path_buf),
    );
    nested.sort();
    nested.dedup();
    match nested.first() {
        // Something unread may be a repository (a `.git` that can't be listed): then nothing is
        // known by construction; `unreadable_entries` below says why.
        None if !files.unreadable.is_empty() => {}
        None => {
            item.unpushed = Some(0);
            item.has_stash = Some(false);
            item.ignored_other = Some(Vec::new());
        }
        Some(first) => {
            let more = match nested.len() - 1 {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            item.problems.push(Problem::new(
                codes::NESTED_REPOSITORY,
                format!(
                    "a git repository is inside this folder ({}{more}); its commits, stashes and \
                     ignored files are unknown; ask the user",
                    paths::display(&item.path.join(first))
                ),
            ));
        }
    }
    if files.unreadable.is_empty() {
        item.dirty = Some(listed);
    } else if !item.has_problem(codes::UNREADABLE_ENTRIES) {
        item.problems.push(Problem::new(
            codes::UNREADABLE_ENTRIES,
            format!(
                "{} entries could not be read (first: {}); its files are unknown",
                files.unreadable.len(),
                paths::display(&item.path.join(&files.unreadable[0]))
            ),
        ));
    }
}

/// Files with every `.git` below the top folded into that `.git` itself, and the folders (relative)
/// that hold such a `.git`. A top-level `.git` is left as it is.
fn fold_nested_git(files: Vec<PathBuf>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut listed = Vec::with_capacity(files.len());
    let mut nested = Vec::new();
    for file in files {
        let parts: Vec<Component> = file.components().collect();
        let at = parts.iter().skip(1).position(|c| {
            c.as_os_str()
                .as_encoded_bytes()
                .eq_ignore_ascii_case(b".git")
        });
        match at {
            Some(i) => {
                let i = i + 1;
                nested.push(parts[..i].iter().collect());
                listed.push(parts[..=i].iter().collect());
            }
            None => listed.push(file),
        }
    }
    listed.sort();
    listed.dedup();
    (listed, nested)
}

fn unverified() -> Problem {
    Problem::new(
        codes::WORKTREE_UNVERIFIED,
        "worktree state could not be verified; ask the user",
    )
}

fn unreadable_entry(path: &Path) -> Problem {
    Problem::new(
        codes::WORKTREE_ENTRY_UNREADABLE,
        format!(
            "worktree state could not be verified (unreadable entry: {}); ask the user",
            paths::display(path)
        ),
    )
}

/// `None` when nothing ties the worktree folder `path` to a git admin entry; otherwise the problem
/// to report. With a `.git` file (R17, R18): the file must be readable and name a gitdir (absolute,
/// or relative to the folder) that does not exist, that lies directly in the containing repo's own
/// common `worktrees/` folder, and whose id has no entry there. In every case (R17 cross-repo): no
/// entry of any scanned repo, the containing one included, may have a `gitdir` naming this folder
/// (a worktree of another project can sit in this one's worktree folder, and that project may have
/// been renamed). Relative `gitdir` paths are resolved against their entry folder. A path counts as
/// naming this folder when it does in any spelling, ignoring case. Read failures refuse.
fn orphan_problem(
    path: &Path,
    has_git_file: bool,
    repo: &Path,
    repos: &[PathBuf],
) -> Option<Problem> {
    let Some(commons) = common_dirs(repo) else {
        return Some(unreadable_entry(&repo.join(".git").join("commondir")));
    };
    if has_git_file {
        let Ok(text) = read_small_file(&path.join(".git"), 64 * 1024) else {
            return Some(unverified());
        };
        let text = String::from_utf8_lossy(&text);
        let line = text.lines().next().unwrap_or("");
        let Some(named) = line.strip_prefix("gitdir:").map(str::trim) else {
            return Some(unverified());
        };
        if named.is_empty() {
            return Some(unverified());
        }
        let named = path.join(named);
        match fs::symlink_metadata(&named) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Some(unverified()),
        }
        // R18: the admin folder it names must be one of the containing repo's own entries.
        // Every step that can't be taken refuses: `None` here would mean "verified".
        let named = lexical(&named);
        let Some(named_parent) = named.parent() else {
            return Some(unverified());
        };
        let named_parent = folded(&lenient_resolve(named_parent));
        let own = commons
            .iter()
            .any(|c| folded(&lenient_resolve(&c.join("worktrees"))) == named_parent);
        if !own {
            return Some(unverified());
        }
        let Some(id) = named.file_name() else {
            return Some(unverified());
        };
        if id.is_empty() || id.as_encoded_bytes().starts_with(b".") {
            return Some(unverified());
        }
        for common in &commons {
            match fs::symlink_metadata(common.join("worktrees").join(id)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                _ => return Some(unverified()),
            }
        }
    }

    let mine: HashSet<String> = [lexical(path), lenient_resolve(path), physical(path)]
        .iter()
        .map(|p| folded(p))
        .collect();
    let mut seen = HashSet::new();
    for r in std::iter::once(repo).chain(repos.iter().map(PathBuf::as_path)) {
        let Some(r_commons) = common_dirs(r) else {
            return Some(unreadable_entry(&r.join(".git").join("commondir")));
        };
        for common in r_commons {
            if !seen.insert(folded(&common)) {
                continue;
            }
            match entries_name(&mine, &common) {
                EntryMatch::None => {}
                EntryMatch::Match => return Some(unverified()),
                EntryMatch::Unreadable(path) => return Some(unreadable_entry(&path)),
            }
        }
    }
    None
}

/// The git folder of a main checkout, with links resolved, plus the common folder its `commondir`
/// file names, if any. `None` when that file can't be read.
fn common_dirs(repo: &Path) -> Option<Vec<PathBuf>> {
    let git_dir = repo.join(".git");
    let mut dirs = vec![lenient_resolve(&git_dir)];
    let file = git_dir.join("commondir");
    match fs::symlink_metadata(&file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(dirs),
        Err(_) => return None,
        Ok(_) => {}
    }
    let raw = read_small_file(&file, 64 * 1024).ok()?;
    let named = String::from_utf8(raw).ok()?;
    let named = named.trim();
    if named.is_empty() {
        return None;
    }
    dirs.push(lenient_resolve(&git_dir.join(named)));
    Some(dirs)
}

enum EntryMatch {
    None,
    Match,
    Unreadable(PathBuf),
}

/// Whether an entry in `<common>/worktrees` has a `gitdir` naming one of `mine` (folder paths,
/// folded) or its `.git`; `Unreadable` names what couldn't be read.
fn entries_name(mine: &HashSet<String>, common: &Path) -> EntryMatch {
    match entries_naming(mine, common, true) {
        Ok(found) if found.is_empty() => EntryMatch::None,
        Ok(_) => EntryMatch::Match,
        Err(path) => EntryMatch::Unreadable(path),
    }
}

/// The entries in `<common>/worktrees` whose `gitdir` names one of `mine` (folder paths, folded)
/// or its `.git`; only the first when `first_only`. `Err` names what couldn't be read.
fn entries_naming(
    mine: &HashSet<String>,
    common: &Path,
    first_only: bool,
) -> Result<Vec<PathBuf>, PathBuf> {
    let entries = common.join("worktrees");
    match fs::symlink_metadata(&entries) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(meta) if meta.is_dir() => {}
        _ => return Err(entries),
    }
    let Ok(ids) = fs::read_dir(&entries) else {
        return Err(entries);
    };
    let mut found = Vec::new();
    for id in ids {
        let Ok(id) = id else {
            return Err(entries);
        };
        let entry = id.path();
        // Only folders are entries; a stray file there is nothing git reads.
        match fs::metadata(&entry) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => continue,
            Err(_) => return Err(entry),
        }
        let gitdir_file = entry.join("gitdir");
        match fs::symlink_metadata(&gitdir_file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Err(gitdir_file),
            Ok(_) => {}
        }
        let Ok(raw) = read_small_file(&gitdir_file, 64 * 1024) else {
            return Err(gitdir_file);
        };
        let raw = String::from_utf8_lossy(&raw);
        let named = raw.trim();
        if named.is_empty() {
            return Err(gitdir_file);
        }
        // Relative: against the entry folder.
        let git_file = entry.join(named);
        let folders = [
            git_file.parent().map(lexical),
            git_file.parent().map(lenient_resolve),
            git_file.parent().map(physical),
            lenient_resolve(&git_file).parent().map(Path::to_path_buf),
            physical(&git_file).parent().map(Path::to_path_buf),
        ];
        if folders.iter().flatten().any(|f| mine.contains(&folded(f))) {
            found.push(entry);
            if first_only {
                break;
            }
        }
    }
    Ok(found)
}

/// The admin folder `<common>/worktrees/<id>` of the linked worktree at `path`, whose main
/// checkout is `repo`: the one entry of git's records whose `gitdir` points back to it (found from
/// git's side, never from the worktree's own `.git` text). An error, saying why, when the records
/// can't be read or not exactly one entry names it.
pub(crate) fn admin_folder(path: &Path, repo: &Path) -> Result<PathBuf, String> {
    let Some(commons) = common_dirs(repo) else {
        return Err(format!(
            "{} could not be read",
            paths::display(&repo.join(".git").join("commondir"))
        ));
    };
    let mine: HashSet<String> = [lexical(path), lenient_resolve(path), physical(path)]
        .iter()
        .map(|p| folded(p))
        .collect();
    let mut seen = HashSet::new();
    let mut found: Vec<PathBuf> = Vec::new();
    for common in commons {
        if !seen.insert(folded(&common)) {
            continue;
        }
        match entries_naming(&mine, &common, false) {
            Ok(entries) => found.extend(entries),
            Err(unread) => {
                return Err(format!(
                    "git's worktree record {} could not be read",
                    paths::display(&unread)
                ));
            }
        }
    }
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err("no worktree record of its main checkout names it".to_string()),
        many => Err(format!("{} worktree records name it", many.len())),
    }
}

/// `path` with links resolved; when it doesn't exist, its nearest existing ancestor resolved plus
/// the rest, so a pruned `worktrees/<id>` still compares equal to the same path spelled through a
/// link (`/var` and `/private/var`). `..` is resolved lexically in the part that doesn't exist.
fn lenient_resolve(path: &Path) -> PathBuf {
    let path = lexical(path);
    let mut base = path.as_path();
    let mut rest = Vec::new();
    loop {
        if let Ok(resolved) = paths::resolve(base) {
            return rest
                .iter()
                .rev()
                .fold(resolved, |acc: PathBuf, name: &&OsStr| acc.join(name));
        }
        match (base.parent(), base.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name);
                base = parent;
            }
            _ => return path,
        }
    }
}

/// `path` with links resolved as the system does (`..` after a link goes up from the link's
/// target): its longest existing leading part resolved, plus the rest resolved by text. Swift's
/// `physical()` variant.
fn physical(path: &Path) -> PathBuf {
    let parts: Vec<Component> = path.components().collect();
    for end in (1..=parts.len()).rev() {
        let head: PathBuf = parts[..end].iter().collect();
        if let Ok(resolved) = paths::resolve(&head) {
            let rest: PathBuf = parts[end..].iter().collect();
            return lexical(&resolved.join(rest));
        }
    }
    lexical(path)
}

/// `path` with `.` and `..` resolved by text (Swift's `standardizedFileURL`). `..` at the root
/// stays at the root, as the system reads it.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(component),
            },
            other => out.push(other),
        }
    }
    out
}

/// A path's text, lowercased, for "does any spelling name this folder" checks: folding makes more
/// paths match, which only ever adds a problem.
fn folded(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// True when both paths exist and are the same object.
fn same(a: &Path, b: &Path) -> bool {
    same_path(a, b).unwrap_or(false)
}

/// An item with nothing known yet.
pub(crate) fn blank(path: &Path, kind: Kind) -> Leftover {
    Leftover::new(path, kind)
}

/// Size and newest modification time; what couldn't be read is a problem.
fn measure(item: &mut Leftover, walks: &CandidateWalks) {
    let size = walks.size(&item.path, item.kind);
    measured(item, size);
}

/// [`measure`] with the walk already done. The size follows [`record_size`], as for every other
/// item: known only when nothing was unreadable, else `None` with `unreadable_entries`.
fn measured(item: &mut Leftover, size: paths::SizeResult) {
    item.modified = size.newest;
    record_size(item, &size);
}

/// Which agent the path, branch or marker files point to: `codex/` branches and
/// `.codex-worktrees` folders, `.claude/worktrees` folders, and bb's `.bb-env-*.sh` files.
fn markers(path: &Path, branch: Option<&str>) -> Vec<AgentTag> {
    let names: Vec<&OsStr> = path.components().map(|c| c.as_os_str()).collect();
    // Folders holding the item, not the item itself.
    let holders = &names[..names.len().saturating_sub(1)];
    let mut tags = Vec::new();
    if branch.is_some_and(|b| b.starts_with("codex/"))
        || holders.contains(&OsStr::new(".codex-worktrees"))
    {
        tags.push(AgentTag::Codex);
    }
    if holders
        .windows(2)
        .any(|w| w[0] == ".claude" && w[1] == "worktrees")
    {
        tags.push(AgentTag::Claude);
    }
    if has_bb_marker(path) {
        tags.push(AgentTag::Bb);
    }
    tags
}

/// A `.bb-env-*.sh` file directly inside `path`.
pub(crate) fn has_bb_marker(path: &Path) -> bool {
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    entries.flatten().any(|e| is_bb_marker(&e.file_name()))
}

fn is_bb_marker(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b".bb-env-") && name.ends_with(b".sh")
}

/// Whether a `.bb-env-*.sh` file is directly inside `path`; an error when it can't be listed.
pub(crate) fn bb_marker(path: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(path)? {
        if is_bb_marker(&entry?.file_name()) {
            return Ok(true);
        }
    }
    Ok(false)
}

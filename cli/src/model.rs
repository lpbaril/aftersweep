//! What a scan finds. The rule for every optional field: `None` means "not known", and an item with
//! a `None` always carries a [`Problem`] saying why. Unknown is never read as clean.

use crate::location::Location;
use crate::paths;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What kind of leftover an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A linked worktree git still lists, whose main checkout is under the scan roots.
    Worktree,
    /// A folder in a repository's worktree folders that git no longer lists.
    OrphanWorktree,
    /// An agent's task folder in a scan root.
    TaskFolder,
    /// An agent's task folder that is a clone of its own.
    TaskClone,
    /// Ignored build output in an idle main checkout.
    Regenerable,
}

/// Which agent left an item, going by its path, branch or marker files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTag {
    Codex,
    Claude,
    Bb,
}

/// Something that could not be checked, or that needs a person to look. `code` is a short stable
/// snake_case name (listed in `cli/PORTING.md`); `text` is for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub code: String,
    pub text: String,
}

/// The problem codes. Each says what kind of thing could not be checked or needs a person.
pub mod codes {
    /// git's version check failed (timed out, couldn't start, no version): nothing was asked.
    pub const GIT_UNAVAILABLE: &str = "git_unavailable";
    /// git is older than 2.40 (no `--attr-source`), so it can't be run safely: nothing was asked.
    pub const GIT_TOO_OLD: &str = "git_too_old";
    /// A git command failed, timed out or printed something that wasn't understood.
    pub const GIT_FAILED: &str = "git_failed";
    /// The repository config couldn't be read.
    pub const CONFIG_UNREADABLE: &str = "config_unreadable";
    /// The repository config includes other files, so what it says can't be pinned down.
    pub const CONFIG_INCLUDES: &str = "config_includes";
    /// The repository config defines filter or textconv commands.
    pub const CONFIG_FILTERS: &str = "config_filters";
    /// The repository config names other programs git may start.
    pub const CONFIG_COMMANDS: &str = "config_commands";
    /// The repository has an `info/attributes` file, which can select filters.
    pub const INFO_ATTRIBUTES: &str = "info_attributes";
    /// An assume-unchanged or skip-worktree index entry, which hides changes from git.
    pub const HIDDEN_INDEX_ENTRY: &str = "hidden_index_entry";
    /// A `.gitignore` was added or changed locally, or ignores itself: it can hide new files.
    pub const GITIGNORE_CHANGED: &str = "gitignore_changed";
    /// A `.gitignore` was changed in commits that no remote holds.
    pub const GITIGNORE_UNPUSHED: &str = "gitignore_unpushed";
    /// A rebase, merge, cherry-pick, revert or bisect is in progress.
    pub const OPERATION_IN_PROGRESS: &str = "operation_in_progress";
    /// A worktree folder's state could not be verified against git's own records.
    pub const WORKTREE_UNVERIFIED: &str = "worktree_unverified";
    /// The checkout's own config points git at another folder (`core.worktree`, or a `core.bare`
    /// that is not plainly false, in the repository's config or the worktree's `config.worktree`),
    /// or `git rev-parse --show-toplevel` names a folder other than the one inspected: what git
    /// would say about uncommitted files describes another folder, so its work facts are unknown.
    pub const WORKTREE_REDIRECTED: &str = "worktree_redirected";
    /// An entry in git's worktree records could not be read.
    pub const WORKTREE_ENTRY_UNREADABLE: &str = "worktree_entry_unreadable";
    /// Something inside the item could not be read: its size and contents are incomplete.
    pub const UNREADABLE_ENTRIES: &str = "unreadable_entries";
    /// The repository's `info/exclude`, or a local or worktree setting
    /// (`status.showUntrackedFiles`, `core.excludesFile`), can hide new files from git.
    pub const HIDDEN_BY_SETTINGS: &str = "hidden_by_settings";
    /// A remote-tracking ref used to count unpushed commits has a reflog whose newest entry was
    /// not written by a fetch, pull, push or clone, or doesn't set the ref's current value (or
    /// can't be read), so it may not match the remote. A ref with no reflog (packed by `clone`) is
    /// accepted. Also when how the refs are stored can't be told, or a worktree's own config sets
    /// an `extensions.*` key.
    pub const UNVERIFIED_REMOTE_REF: &str = "unverified_remote_ref";
    /// The worktree is locked (`git worktree lock`): someone marked it as kept.
    pub const LOCKED_WORKTREE: &str = "locked_worktree";
    /// A folder could not be read. Scan-level: a folder the scan looks in, or a candidate, so
    /// leftovers in it, if any, are not listed. Item-level: the item's own folder could not be
    /// listed (e.g. to look for an agent marker).
    pub const UNREADABLE_FOLDER: &str = "unreadable_folder";
    /// A root given with `--root` doesn't exist, isn't a folder or can't be resolved. A
    /// scan-level problem.
    pub const ROOT_UNUSABLE: &str = "root_unusable";
    /// A folder named like build output holds files git tracks (design rule 3): it is not
    /// regenerable.
    pub const TRACKED_IN_BUILD_OUTPUT: &str = "tracked_in_build_output";
    /// A git repository sits below the item's top (a `.git` there, in build output too, a bare
    /// repository's folder, or a main checkout of the scan inside it): its commits, stashes and ignored files are unknown (R18b).
    /// The item is refused (design rule 6).
    pub const NESTED_REPOSITORY: &str = "nested_repository";
    /// A project's own files name the item, something inside it, or a folder holding it as data
    /// (or a link inside it leads to such data). The item is refused (design rule 6).
    pub const PROTECTED_DATA: &str = "protected_data";
    /// A worktree or clone has a `.gitmodules` or a gitlink (mode `160000`) in its index. The item
    /// is refused (design rule 6).
    pub const SUBMODULE: &str = "submodule";
    /// A clone's git folder keeps worktree records for worktrees outside the clone. The item is
    /// refused (design rule 6).
    pub const SERVES_WORKTREES: &str = "serves_worktrees";
    /// A design rule 6 check could not finish: the search for repositories inside it stopped (a
    /// depth or entry limit, an entry that couldn't be read, a folder on another volume, a link
    /// that couldn't be resolved), git couldn't list its gitlinks or wasn't asked, `.gitmodules`
    /// or a clone's worktree records couldn't be examined, or files of its main checkout couldn't
    /// be read. The item needs a person: it stays listed in its group (Ruling R19b).
    pub const CANNOT_CHECK: &str = "cannot_check";
    /// Whether something is working in the item could not be established (design rule 9): the
    /// process list, git's records, a change time or (Windows) the Restart Manager could not
    /// answer. The text says which. The item is never read as idle.
    pub const IN_USE_UNKNOWN: &str = "in_use_unknown";
    /// Scan-level: a process's working folder could not be read (Linux `/proc/<pid>/cwd`); the
    /// text names the pid. Processes that ended during the listing are not reported. Reported
    /// only: it doesn't make `in_use` unknown. `classify` also puts it on its one item.
    pub const PROCESS_UNREADABLE: &str = "process_unreadable";
    /// Scan-level: an agent history file or folder could not be read, so an item's author may be
    /// missing.
    pub const HISTORY_UNREADABLE: &str = "history_unreadable";
}

impl Problem {
    pub fn new(code: &str, text: impl Into<String>) -> Problem {
        Problem {
            code: code.to_string(),
            text: text.into(),
        }
    }
}

/// Who made an item, going by the agents' histories (design rule 12). Informational only: it is
/// never a safety fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Author {
    pub agent: AgentTag,
    /// "Codex", "Claude Code" or "bb".
    pub agent_name: String,
    /// The conversation, when one was found; always valid for its agent (design rule 11).
    pub conversation_id: Option<String>,
    /// True when a conversation mentioning the item was found; false when the author is only
    /// inferred from a marker (a path, branch or marker file).
    pub matched: bool,
}

/// Whether something is working in an item now. `Unknown` is never read as `No`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum InUse {
    No,
    Yes { why: String },
    Unknown { why: String },
}

/// One leftover. Paths in `dirty` and `ignored_other` are relative to `path`. Paths serialize as
/// [`paths::lossless`] (`{"utf8": …}` or base64 of the native bytes), so no path makes JSON fail.
///
/// An orphaned worktree folder and a task folder that is not a clone have no repository: their
/// `unpushed` is `Some(0)` and `has_stash` `Some(false)` by construction, `ignored_other` is
/// `Some([])` (nothing is ignored without a repository), and `dirty` lists every file in them
/// (outside folders named like build output or tool caches), since nothing tracks any of them.
/// When a git repository sits inside one (a `.git` below its top, or a main checkout of the scan
/// inside it), those three are `None` with `nested_repository`, and `dirty` lists that `.git`
/// once, as itself, not what is in it (R18b).
///
/// Regenerable output is ignored as a whole and holds no tracked file (else it has a problem):
/// `unpushed` `Some(0)`, `has_stash` `Some(false)`, `dirty` and `ignored_other` `Some([])`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Leftover {
    #[serde(serialize_with = "lossless::path")]
    pub path: PathBuf,
    pub kind: Kind,
    /// The main checkout this belongs to; `None` for loose home folders, or when it could not be
    /// read (then with a problem).
    #[serde(serialize_with = "lossless::opt_path")]
    pub project: Option<PathBuf>,
    /// Bytes on disk.
    pub size: Option<u64>,
    /// Newest modification time of the item or anything in it.
    pub modified: Option<SystemTime>,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub detached: bool,
    /// Commits that no remote-tracking ref holds.
    pub unpushed: Option<u32>,
    /// Every changed tracked file and every new file a `.gitignore` doesn't ignore (no limit).
    #[serde(serialize_with = "lossless::opt_paths")]
    pub dirty: Option<Vec<PathBuf>>,
    /// Ignored files and folders that are not known build output or tool caches (a `.env`, say):
    /// kept like uncommitted work.
    #[serde(serialize_with = "lossless::opt_paths")]
    pub ignored_other: Option<Vec<PathBuf>>,
    /// Stashes that removing the item would lose (stashes belong to the repository, so a linked
    /// worktree git lists as one reports `Some(false)`: removing it loses none).
    pub has_stash: Option<bool>,
    pub in_use: InUse,
    pub markers: Vec<AgentTag>,
    /// Who made it, when that could be found (no problem when it couldn't: see [`Author`]).
    pub author: Option<Author>,
    pub location: Location,
    pub problems: Vec<Problem>,
}

/// Leftovers that belong to one main checkout (`project`), or to none (`None`: the home folder
/// group). `items` are sorted by path. Groups have no total: an item's size can be unknown, and
/// the outputs say so in their own totals (`output::json`, `output::text`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Group {
    #[serde(serialize_with = "lossless::opt_path")]
    pub project: Option<PathBuf>,
    pub items: Vec<Leftover>,
    /// Only for ordering the groups (largest first): the known sizes, leaving out items inside
    /// another listed item (see [`enclosing`]). An unknown size counts 0 here, so this is not a
    /// total and is never shown.
    #[doc(hidden)]
    #[serde(skip)]
    pub sort_bytes: u64,
}

/// Kept data (design rule 6), shown for information only: either a candidate the scan refused
/// (`refused` is `Some`), or a path a project's own files name that no refused candidate is, is
/// inside or holds (`refused` is `None`; it may not exist on this computer, a Windows path on Unix
/// say).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Protected {
    #[serde(serialize_with = "lossless::path")]
    pub path: PathBuf,
    /// The files that name it, or the data it is, is inside or holds (absolute). Empty for a
    /// candidate refused only for what it holds (a nested repository, say).
    #[serde(serialize_with = "lossless::paths")]
    pub named_in: Vec<PathBuf>,
    /// The named paths that make it protected data: for a refused candidate, those it is, is
    /// inside or holds (empty when it is refused only for what it holds); for a path only named
    /// in docs, that path.
    #[serde(serialize_with = "lossless::paths")]
    pub named: Vec<PathBuf>,
    /// The candidate as the scan classified it; its `problems` say why it is refused
    /// (`protected_data`, `nested_repository`, `submodule`, `serves_worktrees`).
    pub refused: Option<Leftover>,
}

/// What one scan found. `problems` are about the scan itself (a folder that couldn't be read, a
/// `--root` that can't be used, a repository whose worktrees couldn't be listed): somewhere,
/// leftovers may be missing from `groups`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Scan {
    pub groups: Vec<Group>,
    pub protected: Vec<Protected>,
    pub problems: Vec<Problem>,
}

impl Leftover {
    /// An item at `path` with nothing known yet: every fact unknown, `in_use` not checked.
    pub fn new(path: &Path, kind: Kind) -> Leftover {
        Leftover {
            path: path.to_path_buf(),
            kind,
            project: None,
            size: None,
            modified: None,
            branch: None,
            head: None,
            detached: false,
            unpushed: None,
            dirty: None,
            ignored_other: None,
            has_stash: None,
            in_use: InUse::Unknown {
                why: "not checked yet".to_string(),
            },
            markers: Vec::new(),
            author: None,
            location: Location::Unknown {
                reason: "not classified yet".to_string(),
            },
            problems: Vec::new(),
        }
    }

    /// True when `problems` has one with this code.
    pub fn has_problem(&self, code: &str) -> bool {
        self.problems.iter().any(|p| p.code == code)
    }

    /// True when a person must look before this item could go: it has any problem, something may
    /// be working in it (`in_use` is not `No`), it is not known to be on a local disk (design rule
    /// 10: anything else is report-only), or it holds (or may hold) work: unpushed commits,
    /// uncommitted files, stashes or other ignored files, unknown or not none. Stage 1 never calls
    /// anything safe to remove; stage 2 builds on this.
    pub fn needs_person(&self) -> bool {
        !self.problems.is_empty()
            || self.in_use != InUse::No
            || self.location != Location::Local
            || self.unpushed != Some(0)
            || self.has_stash != Some(false)
            || !self.dirty.as_ref().is_some_and(Vec::is_empty)
            || !self.ignored_other.as_ref().is_some_and(Vec::is_empty)
    }
}

/// The nearest of `listed` that `path` is strictly inside, by path components (the scan's paths
/// have their links resolved). An item inside another listed item is counted in that item's size,
/// so totals leave it out.
pub fn enclosing<'a>(path: &Path, listed: impl IntoIterator<Item = &'a Path>) -> Option<&'a Path> {
    listed
        .into_iter()
        .filter(|outer| *outer != path && path.starts_with(outer))
        .max_by_key(|outer| outer.components().count())
}

/// Paths as [`paths::lossless`] for serde's `serialize_with`: never an error on non-UTF-8.
mod lossless {
    use super::paths;
    use serde::{Serialize, Serializer};
    use std::path::PathBuf;

    // serde's `serialize_with` hands over the field's own type, so these can't take `&Path`.
    #[allow(clippy::ptr_arg)]
    pub fn path<S: Serializer>(p: &PathBuf, s: S) -> Result<S::Ok, S::Error> {
        paths::lossless(p).serialize(s)
    }

    pub fn opt_path<S: Serializer>(p: &Option<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
        p.as_deref().map(paths::lossless).serialize(s)
    }

    #[allow(clippy::ptr_arg)]
    pub fn paths<S: Serializer>(p: &Vec<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
        p.iter()
            .map(|p| paths::lossless(p))
            .collect::<Vec<_>>()
            .serialize(s)
    }

    pub fn opt_paths<S: Serializer>(p: &Option<Vec<PathBuf>>, s: S) -> Result<S::Ok, S::Error> {
        p.as_ref()
            .map(|v| v.iter().map(|p| paths::lossless(p)).collect::<Vec<_>>())
            .serialize(s)
    }
}

//! What a scan finds. The rule for every optional field: `None` means "not known", and an item with
//! a `None` always carries a [`Problem`] saying why. Unknown is never read as clean.

use crate::location::Location;
use serde::Serialize;
use std::path::PathBuf;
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
    /// An entry in git's worktree records could not be read.
    pub const WORKTREE_ENTRY_UNREADABLE: &str = "worktree_entry_unreadable";
    /// Something inside the item could not be read: its size and contents are incomplete.
    pub const UNREADABLE_ENTRIES: &str = "unreadable_entries";
}

impl Problem {
    pub fn new(code: &str, text: impl Into<String>) -> Problem {
        Problem {
            code: code.to_string(),
            text: text.into(),
        }
    }
}

/// Whether something is working in an item now. `Unknown` is never read as `No`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum InUse {
    No,
    Yes { why: String },
    Unknown { why: String },
}

/// One leftover. Paths in `dirty` and `ignored_other` are relative to `path`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Leftover {
    pub path: PathBuf,
    pub kind: Kind,
    /// The main checkout this belongs to; `None` for loose home folders, or when it could not be
    /// read (then with a problem).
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
    pub dirty: Option<Vec<PathBuf>>,
    /// Ignored files and folders that are not known build output or tool caches (a `.env`, say):
    /// kept like uncommitted work.
    pub ignored_other: Option<Vec<PathBuf>>,
    /// Stashes that removing the item would lose.
    pub has_stash: Option<bool>,
    pub in_use: InUse,
    pub markers: Vec<AgentTag>,
    pub location: Location,
    pub problems: Vec<Problem>,
}

impl Leftover {
    /// True when `problems` has one with this code.
    pub fn has_problem(&self, code: &str) -> bool {
        self.problems.iter().any(|p| p.code == code)
    }
}

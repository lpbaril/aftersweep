//! Where a scan looks (port of `scanRoots`, `repos(under:)`, `visibleChildren` and the folder rules
//! in `AgentLeftovers.swift`): the home folder, each top-level home folder that holds a main
//! checkout within two levels, and the `--root` folders.

use super::Problems;
use super::tasks::is_task_folder;
use crate::model::{Problem, codes};
use crate::paths::{self, Identity};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Top-level home folders that are never scan roots, never searched for repositories and never
/// candidates (Swift's `standardHomeFolders`). Compared without ASCII case, which only ever leaves
/// more out. Windows also leaves out `AppData`.
pub const STANDARD_HOME_FOLDERS: [&str; 9] = [
    "Applications",
    "Desktop",
    "Documents",
    "Downloads",
    "Library",
    "Movies",
    "Music",
    "Pictures",
    "Public",
];

/// Agents' own history folders, relative to the home folder: nothing inside them is ever a
/// candidate, whatever the roots.
pub const HISTORY_FOLDERS: [&str; 7] = [
    ".codex",
    ".claude",
    ".gemini",
    ".cursor",
    ".opencode",
    ".local/share/opencode",
    ".bb",
];

/// True for a name that, directly inside the home folder, is a standard folder.
pub(super) fn is_standard_home_folder(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    STANDARD_HOME_FOLDERS
        .iter()
        .any(|s| s.eq_ignore_ascii_case(name))
        || (cfg!(windows) && name.eq_ignore_ascii_case("AppData"))
}

/// `base` joined with a `/`-separated relative path, one component at a time.
pub(super) fn join_rel(base: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(base.to_path_buf(), |p, part| p.join(part))
}

/// What a folder's `.git` is, followed as git follows it.
pub(super) enum GitMarker {
    /// A `.git` folder: a checkout of its own.
    Folder,
    /// A `.git` file (or anything else that isn't a folder): a linked worktree, if anything.
    File,
    Missing,
}

pub(super) fn git_marker(path: &Path) -> io::Result<GitMarker> {
    match fs::metadata(path.join(".git")) {
        Ok(meta) if meta.is_dir() => Ok(GitMarker::Folder),
        Ok(_) => Ok(GitMarker::File),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(GitMarker::Missing),
        Err(e) => Err(e),
    }
}

/// The folders directly inside `dir` whose names don't start with `.`, that are not links or
/// reparse points, sorted by path. A missing `dir` has none; one that can't be listed (or an entry
/// that can't be examined) is a problem.
pub(super) fn visible_children(dir: &Path, problems: &Problems) -> Vec<PathBuf> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Vec::new();
        }
        Err(e) => {
            problems.unreadable(dir, &e);
            return Vec::new();
        }
    };
    let mut children = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                // The listing broke off: whatever is left of it is not known.
                problems.unreadable(dir, &e);
                break;
            }
        };
        if entry.file_name().as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let path = entry.path();
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => match paths::is_link_or_reparse(&path) {
                Ok(false) => children.push(path),
                Ok(true) => {}
                Err(e) => problems.unreadable(&path, &e),
            },
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => problems.unreadable(&path, &e),
        }
    }
    children.sort_by(|a, b| by_bytes(a, b));
    children
}

/// Paths in the order of their bytes.
pub(super) fn by_bytes(a: &Path, b: &Path) -> std::cmp::Ordering {
    a.as_os_str()
        .as_encoded_bytes()
        .cmp(b.as_os_str().as_encoded_bytes())
}

/// Main checkouts (folders with a `.git` folder) directly inside `folder` or one level deeper.
/// `at_home`: `folder` is the home folder, whose standard folders are left out.
pub(super) fn repos_under(folder: &Path, at_home: bool, problems: &Problems) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for child in visible_children(folder, problems) {
        if at_home && child.file_name().is_some_and(is_standard_home_folder) {
            continue;
        }
        match git_marker(&child) {
            Ok(GitMarker::Folder) => {
                found.push(child);
                continue;
            }
            Ok(_) => {}
            Err(e) => {
                problems.unreadable(&child, &e);
                continue;
            }
        }
        for grand in visible_children(&child, problems) {
            match git_marker(&grand) {
                Ok(GitMarker::Folder) => found.push(grand),
                Ok(_) => {}
                Err(e) => problems.unreadable(&grand, &e),
            }
        }
    }
    found
}

/// The scan roots: `home`, then each top-level home folder (not a standard one) that holds a main
/// checkout within two levels, then `extra` (`--root`). A checkout, a task-named folder or a
/// folder with an agent marker is never a default root. An extra root must resolve to a folder;
/// one that doesn't is a problem. Roots are listed once each; the second value is how many of
/// them are default roots (the rest are extra roots).
pub(super) fn find_roots(
    home: &Path,
    extra: &[PathBuf],
    problems: &Problems,
) -> (Vec<PathBuf>, usize) {
    let mut roots = vec![home.to_path_buf()];
    for child in visible_children(home, problems) {
        if child.file_name().is_some_and(is_standard_home_folder) {
            continue;
        }
        match git_marker(&child) {
            Ok(GitMarker::Folder) => continue,
            Ok(_) => {}
            Err(e) => {
                problems.unreadable(&child, &e);
                continue;
            }
        }
        match is_task_folder(&child) {
            Ok(false) => {}
            Ok(true) => continue,
            Err(e) => {
                problems.unreadable(&child, &e);
                continue;
            }
        }
        if !repos_under(&child, false, problems).is_empty() {
            roots.push(child);
        }
    }
    let defaults = roots.len();
    let mut ids: Vec<Identity> = roots.iter().flat_map(|r| Identity::of(r).ok()).collect();
    for root in extra {
        let unusable = |why: String| {
            problems.add(Problem::new(
                codes::ROOT_UNUSABLE,
                format!("the root {} can't be used: {why}", paths::display(root)),
            ))
        };
        let resolved = match paths::resolve(root) {
            Ok(resolved) => resolved,
            Err(e) => {
                unusable(e.to_string());
                continue;
            }
        };
        match fs::metadata(&resolved) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                unusable("it is not a folder".to_string());
                continue;
            }
            Err(e) => {
                unusable(e.to_string());
                continue;
            }
        }
        match Identity::of(&resolved) {
            Ok(id) if ids.contains(&id) => {}
            Ok(id) => {
                ids.push(id);
                roots.push(resolved);
            }
            Err(e) => unusable(e.to_string()),
        }
    }
    (roots, defaults)
}

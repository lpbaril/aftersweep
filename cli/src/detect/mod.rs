//! Finding agent leftovers (port of `AgentLeftovers.swift`). Everything here only reads.

pub mod dirty;
pub mod worktrees;

use crate::git::{Git, GitOutput, TOO_OLD};
use crate::model::{Problem, codes};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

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

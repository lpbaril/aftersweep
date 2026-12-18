//! What could be lost in a checkout: unpushed commits, uncommitted files, ignored files that are
//! not build output, stashes (port of `gitFacts`, `configBlock` and `dirtyFacts` in
//! `AgentLeftovers.swift`; design rules 2 and 3).
//!
//! Any git failure becomes a problem and leaves the fact `None`: never read as "clean".

use super::{
    REGENERABLE_NAMES, TOOL_CACHE_IGNORES, git_failed, git_gate, is_gitignore_path, normalise_crlf,
    path_from_git, read_small_file, run,
};
use crate::git::{Git, GitOutput, nul_fields};
use crate::model::{Problem, codes};
use crate::paths;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

/// What [`work_facts`] found. `None` means unknown, and then `problems` says why.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkFacts {
    pub unpushed: Option<u32>,
    /// Relative to the checkout.
    pub dirty: Option<Vec<PathBuf>>,
    /// Relative to the checkout.
    pub ignored_other: Option<Vec<PathBuf>>,
    /// Only asked when `stash` is passed to [`work_facts`]; `None` otherwise.
    pub has_stash: Option<bool>,
    pub problems: Vec<Problem>,
}

/// Every changed tracked file and every new file a `.gitignore` doesn't ignore, relative to `dir`.
/// An error whenever git could not answer completely (see [`work_facts`], whose first problem this
/// returns; use that to see them all).
pub fn dirty_files(git: &Git, dir: &Path) -> Result<Vec<PathBuf>, Problem> {
    let facts = work_facts(git, dir, false, false);
    match (facts.problems.into_iter().next(), facts.dirty) {
        (None, Some(dirty)) => Ok(dirty),
        (Some(problem), _) => Err(problem),
        (None, None) => Err(Problem::new(codes::GIT_FAILED, "uncommitted files unknown")),
    }
}

/// Reads what could be lost in the checkout at `dir`: commits no remote holds (`all_branches`:
/// from every branch, else from `HEAD`), uncommitted files, ignored files that are not build
/// output, and (when `stash`) whether there are stashes.
///
/// Steps, as in Swift: `rev-list`; the `.gitignore` check over unpushed commits; the config check
/// (`config_block`), which when it refuses stops everything that could start a program
/// (`status`, stash listing); then the uncommitted-file checks. A git run that times out stops the
/// rest, so a git that blocks costs one timeout per item, not one per command.
pub fn work_facts(git: &Git, dir: &Path, all_branches: bool, stash: bool) -> WorkFacts {
    let mut f = WorkFacts::default();
    if let Err(problem) = git_gate(git) {
        f.problems.push(problem);
        return f;
    }
    let _ = facts(git, dir, all_branches, stash, &mut f);
    f
}

/// Returned once a git run timed out: everything after it is left unknown.
struct TimedOut;

/// Runs git; a run that timed out is a problem and stops the caller.
fn checked(
    git: &Git,
    dir: &Path,
    args: &[&str],
    what: &str,
    f: &mut WorkFacts,
) -> Result<GitOutput, TimedOut> {
    let out = run(git, dir, args);
    if out.timed_out {
        f.problems.push(git_failed(what, &out));
        return Err(TimedOut);
    }
    Ok(out)
}

fn facts(
    git: &Git,
    dir: &Path,
    all_branches: bool,
    stash: bool,
    f: &mut WorkFacts,
) -> Result<(), TimedOut> {
    let which = if all_branches { "--all" } else { "HEAD" };
    let rev = checked(
        git,
        dir,
        &["rev-list", "--count", which, "--not", "--remotes"],
        "rev-list",
        f,
    )?;
    match std::str::from_utf8(&rev.out)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
    {
        Some(n) if rev.ok() => f.unpushed = Some(n),
        _ => f.problems.push(git_failed("rev-list", &rev)),
    }

    // S18/S19: committed ignore rules are trusted only once a remote-tracking ref holds them. Any
    // commit reachable from HEAD but from no `refs/remotes/*` that touches a .gitignore counts;
    // without a remote every commit counts (fails closed). Merges are diffed against every parent
    // and root commits are diffed too. Only names are listed: no content diff, no textconv.
    let log = checked(
        git,
        dir,
        &[
            "log",
            "--diff-merges=separate",
            "--root",
            "--format=",
            "--name-only",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "HEAD",
            "--not",
            "--remotes",
        ],
        "log",
        f,
    )?;
    if !log.ok() {
        f.problems.push(git_failed("log", &log));
    } else if log
        .out
        .split(|b| *b == 0 || *b == b'\n')
        .any(is_gitignore_path)
    {
        f.problems.push(Problem::new(
            codes::GITIGNORE_UNPUSHED,
            "this branch changed .gitignore in commits no remote holds; ask the user",
        ));
    }

    // `status` (filters) and the stash listing could run the repository's commands: neither runs
    // when the config check refuses.
    let dirs = match config_block(git, dir) {
        Ok(dirs) => dirs,
        Err(problem) => {
            f.problems.push(problem);
            return Ok(());
        }
    };
    operations_in_progress(&dirs.git_dir, f);
    uncommitted(git, dir, f)?;
    if stash {
        // Lists the ref only: no reflog walk, so nothing is diffed or verified.
        let refs = checked(
            git,
            dir,
            &["for-each-ref", "--format=%(refname)", "refs/stash"],
            "for-each-ref",
            f,
        )?;
        if refs.ok() {
            f.has_stash = Some(!refs.out.trim_ascii().is_empty());
        } else {
            f.problems.push(git_failed("for-each-ref", &refs));
        }
    }
    Ok(())
}

/// What the config check learnt on the way: the checkout's own git folder.
struct GitDirs {
    git_dir: PathBuf,
}

/// Config keys that include other files: `include.path` and `includeIf.<condition>.path` (git
/// lowercases section names before matching).
const INCLUDE_KEYS: &str = "^(include|includeif)\\.";

/// Refuses (with the problem to report) when `status` must not run here: the config includes other
/// files, defines filter or textconv commands, names other programs git may start, or can't be
/// read; or a git folder has `info/attributes`. Reading config executes nothing. Any include at all
/// is refused, since its target can change between this check and `status`, and
/// `includeIf "onbranch:"` can make the shared `.git/config` mean something different in each
/// worktree. So only the files themselves are listed, never with includes resolved. Nothing is
/// cached.
fn config_block(git: &Git, dir: &Path) -> Result<GitDirs, Problem> {
    let unreadable = |out: &GitOutput| {
        let why = git_failed("reading the repository config", out).text;
        Problem::new(codes::CONFIG_UNREADABLE, format!("{why}; not inspected"))
    };
    let includes = || {
        Problem::new(
            codes::CONFIG_INCLUDES,
            "repository config uses includes; not inspected",
        )
    };
    // Includes first, listed by git itself without opening any: any include at all is refused
    // before anything resolves one. Exit 1 means no such key. An include git would block on (a
    // FIFO, say) blocks every git command that reads config; the runner's timeout turns that into
    // a failure here.
    let local = run(
        git,
        dir,
        &[
            "config",
            "--no-includes",
            "--local",
            "-z",
            "--get-regexp",
            INCLUDE_KEYS,
        ],
    );
    match local.status {
        _ if local.timed_out => return Err(unreadable(&local)),
        Some(0) => return Err(includes()),
        Some(1) => {}
        _ => return Err(unreadable(&local)),
    }
    // `--worktree` fails when the repo has several worktrees and no worktree config: that just
    // means none. A run that didn't finish is not "none".
    let worktree = run(
        git,
        dir,
        &[
            "config",
            "--no-includes",
            "--worktree",
            "-z",
            "--get-regexp",
            INCLUDE_KEYS,
        ],
    );
    if worktree.ok() {
        return Err(includes());
    }
    if worktree.status.is_none() {
        return Err(unreadable(&worktree));
    }
    let local = run(
        git,
        dir,
        &["config", "--list", "--local", "--no-includes", "-z"],
    );
    if !local.ok() {
        return Err(unreadable(&local));
    }
    config_programs(&local.out)?;
    let worktree = run(
        git,
        dir,
        &["config", "--list", "--worktree", "--no-includes", "-z"],
    );
    if worktree.status.is_none() {
        return Err(unreadable(&worktree));
    }
    if worktree.ok() {
        config_programs(&worktree.out)?;
    }
    // `--attr-source` keeps `.gitattributes` out, but git always reads `info/attributes` in the
    // git folders.
    let out = run(
        git,
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
        ],
    );
    let lines: Vec<&[u8]> = out
        .out
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .collect();
    if !out.ok() || lines.len() != 2 {
        return Err(unreadable(&out));
    }
    let dirs: Vec<PathBuf> = lines.iter().map(|l| path_from_git(l)).collect();
    for d in &dirs {
        let file = d.join("info").join("attributes");
        match std::fs::symlink_metadata(&file) {
            // An empty regular file selects nothing.
            Ok(meta) if meta.file_type().is_file() && meta.len() == 0 => {}
            Ok(_) => {
                return Err(Problem::new(
                    codes::INFO_ATTRIBUTES,
                    "repository has info/attributes; not inspected",
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(Problem::new(
                    codes::CONFIG_UNREADABLE,
                    format!(
                        "{} could not be read: {e}; not inspected",
                        paths::display(&file)
                    ),
                ));
            }
        }
    }
    Ok(GitDirs {
        git_dir: dirs[0].clone(),
    })
}

/// Refuses config (`key\nvalue\0` entries) that defines filter or textconv commands, or names
/// another program git may start: gpg (signature checks), pagers, ssh, askpass, credential
/// helpers, editors and upload-pack hooks. `core.hooksPath` and `core.fsmonitor` are left alone:
/// every run overrides them, so husky and scalar repos still pass.
fn config_programs(entries: &[u8]) -> Result<(), Problem> {
    for entry in nul_fields(entries) {
        let key = entry.split(|b| *b == b'\n').next().unwrap_or(entry);
        let key = String::from_utf8_lossy(key).to_ascii_lowercase();
        let filter = key.starts_with("filter.")
            || (key.starts_with("diff.")
                && (key.ends_with(".textconv") || key.ends_with(".command")));
        if filter {
            return Err(Problem::new(
                codes::CONFIG_FILTERS,
                "repository config defines filter commands; not inspected",
            ));
        }
        let program = (key.starts_with("gpg.") && key.ends_with(".program"))
            || [
                "log.showsignature",
                "core.pager",
                "core.sshcommand",
                "core.askpass",
                "core.editor",
                "sequence.editor",
            ]
            .contains(&key.as_str())
            || key.starts_with("pager.")
            || key.starts_with("credential.")
            || key.starts_with("uploadpack.");
        if program {
            return Err(Problem::new(
                codes::CONFIG_COMMANDS,
                "repository config can run commands; not inspected",
            ));
        }
    }
    Ok(())
}

/// A rebase, merge, cherry-pick, revert or bisect left half done holds state that lives only in
/// this checkout's git folder.
fn operations_in_progress(git_dir: &Path, f: &mut WorkFacts) {
    let markers = [
        ("rebase-merge", "a rebase"),
        ("rebase-apply", "a rebase or am"),
        ("MERGE_HEAD", "a merge"),
        ("CHERRY_PICK_HEAD", "a cherry-pick"),
        ("REVERT_HEAD", "a revert"),
        ("BISECT_LOG", "a bisect"),
    ];
    for (name, what) in markers {
        let path = git_dir.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(_) => f.problems.push(Problem::new(
                codes::OPERATION_IN_PROGRESS,
                format!("{what} is in progress; ask the user"),
            )),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => f.problems.push(Problem::new(
                codes::OPERATION_IN_PROGRESS,
                format!("{} could not be checked: {e}", paths::display(&path)),
            )),
        }
    }
}

/// One entry of `status --porcelain=v2`: its `XY` (`None` for an untracked file) and its path.
struct Change<'a> {
    xy: Option<&'a [u8]>,
    path: &'a [u8],
}

/// Parses `status --porcelain=v2 -z`; `None` when a line isn't understood.
fn parse_status(out: &[u8]) -> Option<Vec<Change<'_>>> {
    let mut changes = Vec::new();
    let mut fields = nul_fields(out).into_iter();
    while let Some(field) = fields.next() {
        // Ordinary (1), renamed or copied (2, followed by the original path), unmerged (u):
        // the path follows this many space-separated fields.
        let before_path = match field.first()? {
            b'1' => 8,
            b'2' => 9,
            b'u' => 10,
            b'?' => {
                changes.push(Change {
                    xy: None,
                    path: field.get(2..)?,
                });
                continue;
            }
            b'#' | b'!' => continue,
            _ => return None,
        };
        let mut parts = field.splitn(before_path + 1, |b| *b == b' ');
        let xy = parts.nth(1)?;
        let path = parts.nth(before_path - 2)?;
        changes.push(Change { xy: Some(xy), path });
        if field[0] == b'2' {
            changes.push(Change {
                xy: Some(xy),
                path: fields.next()?,
            });
        }
    }
    Some(changes)
}

/// Fills `dirty` with every changed tracked file and every new file (`ls-files --others
/// --exclude-per-directory=.gitignore`, the rule saving uses too), and `ignored_other` with ignored
/// files that are not build output; adds a problem when git could hide work from that list:
/// - an assume-unchanged (lowercase `ls-files -v` tag) or skip-worktree (`S`) entry, which
///   `status` and `diff HEAD` both skip;
/// - ignore rules that aren't the committed ones: a `.gitignore` that is new or edited (beyond
///   line endings), or one git ignores (it hides itself and whatever it names), except the exact
///   cache `.gitignore` Ruff, pytest or mypy writes.
///
/// `status` runs with `--untracked-files=all` (and the runner's `status.showUntrackedFiles=all`
/// and `core.excludesFile`); its new files are a subset of the `ls-files` list, which also ignores
/// `info/exclude`. Known limit (as in Swift): `status` trusts the stat data stored in the index, so
/// an index forged by hand to pair the old blob with an edited file's stat data hides a same-size
/// edit.
fn uncommitted(git: &Git, dir: &Path, f: &mut WorkFacts) -> Result<(), TimedOut> {
    let status = checked(
        git,
        dir,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--untracked-files=all",
            "--no-renames",
            "--ignore-submodules=all",
        ],
        "status",
        f,
    )?;
    let others = checked(
        git,
        dir,
        &[
            "ls-files",
            "--others",
            "--exclude-per-directory=.gitignore",
            "-z",
        ],
        "ls-files",
        f,
    )?;
    let index = checked(git, dir, &["ls-files", "-v", "-z"], "ls-files", f)?;
    let ignored = checked(
        git,
        dir,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-per-directory=.gitignore",
            "--directory",
            "-z",
        ],
        "ls-files",
        f,
    )?;
    for (what, out) in [
        ("status", &status),
        ("ls-files", &others),
        ("ls-files", &index),
        ("ls-files", &ignored),
    ] {
        if !out.ok() {
            f.problems.push(git_failed(what, out));
            return Ok(());
        }
    }
    let Some(changes) = parse_status(&status.out) else {
        f.problems.push(Problem::new(
            codes::GIT_FAILED,
            "status printed something that was not understood",
        ));
        return Ok(());
    };
    let new_files = nul_fields(&others.out);
    let ignored = nul_fields(&ignored.out);

    let mut dirty = Vec::new();
    let mut seen = HashSet::new();
    for path in changes
        .iter()
        .map(|c| c.path)
        .chain(new_files.iter().copied())
    {
        if seen.insert(path) {
            dirty.push(path_from_git(path));
        }
    }

    let hidden = nul_fields(&index.out)
        .iter()
        .any(|entry| match entry.first() {
            Some(tag) => *tag == b'S' || tag.is_ascii_lowercase(),
            None => false,
        });
    if hidden {
        f.problems.push(Problem::new(
            codes::HIDDEN_INDEX_ENTRY,
            "the index hides changes (assume-unchanged or skip-worktree); ask the user",
        ));
    }

    let mut rules_changed = new_files.iter().any(|p| is_gitignore_path(p))
        || ignored
            .iter()
            .any(|p| is_gitignore_path(p) && !is_standard_tool_cache_ignore(p, dir));
    for change in &changes {
        if rules_changed {
            break;
        }
        if !is_gitignore_path(change.path) {
            continue;
        }
        let Some(xy) = change.xy else {
            rules_changed = true;
            break;
        };
        // A deleted .gitignore can't hide anything.
        let code: Vec<u8> = xy.iter().copied().filter(|b| *b != b'.').collect();
        if code == b"D" || code == b"DD" {
            continue;
        }
        let modified_only = xy.iter().all(|b| *b == b'.' || *b == b'M');
        if !(modified_only && line_endings_only(git, dir, change.path, f)?) {
            rules_changed = true;
        }
    }
    if rules_changed {
        f.problems.push(Problem::new(
            codes::GITIGNORE_CHANGED,
            "a .gitignore was added or changed, or ignores itself, so it can hide new files; \
             ask the user",
        ));
    }

    f.ignored_other = Some(
        ignored
            .iter()
            .filter(|p| !is_rebuildable(p))
            .map(|p| {
                (
                    p.ends_with(b"/"),
                    path_from_git(p.strip_suffix(b"/").unwrap_or(p)),
                )
            })
            .filter(|(folder, p)| !folder || holds_more_than_build_output(&dir.join(p)))
            .map(|(_, p)| p)
            .collect(),
    );
    f.dirty = Some(dirty);
    Ok(())
}

/// True when the tracked `.gitignore` at `path` differs from `HEAD` only in line endings: the
/// committed, staged and working copies are the same once CRLF is read as LF. Anything that can't
/// be read counts as a real change.
fn line_endings_only(
    git: &Git,
    dir: &Path,
    path: &[u8],
    f: &mut WorkFacts,
) -> Result<bool, TimedOut> {
    let Ok(text) = std::str::from_utf8(path) else {
        return Ok(false);
    };
    let mut blobs = Vec::new();
    for spec in [format!("HEAD:{text}"), format!(":0:{text}")] {
        let args = [
            OsStr::new("cat-file"),
            OsStr::new("blob"),
            OsStr::new(&spec),
        ];
        let out = git.run(&args, dir);
        if out.timed_out {
            f.problems.push(git_failed("cat-file", &out));
            return Err(TimedOut);
        }
        if !out.ok() {
            return Ok(false);
        }
        blobs.push(normalise_crlf(&out.out));
    }
    let Ok(work) = read_small_file(&dir.join(path_from_git(path)), 1 << 20) else {
        return Ok(false);
    };
    Ok(blobs[0] == blobs[1] && blobs[0] == normalise_crlf(&work))
}

/// True for an ignored entry that is known build output or a tool cache (design rule 3): one of
/// its folders is named like one. Every other ignored file (a `.env`, say) is kept like work.
fn is_rebuildable(entry: &[u8]) -> bool {
    let is_dir = entry.ends_with(b"/");
    let entry = entry.strip_suffix(b"/").unwrap_or(entry);
    let parts: Vec<&[u8]> = entry.split(|b| *b == b'/').collect();
    let folders = if is_dir {
        &parts[..]
    } else {
        &parts[..parts.len().saturating_sub(1)]
    };
    folders.iter().any(|name| {
        REGENERABLE_NAMES.iter().any(|r| r.as_bytes() == *name)
            || TOOL_CACHE_IGNORES
                .iter()
                .any(|(r, _)| r.as_bytes() == *name)
    })
}

/// For a folder git lists as wholly ignored: true when it holds anything but folders named like
/// build output or tool caches (and empty folders). Links count as something; a folder that can't
/// be read counts as holding something. Stops at the first thing found.
fn holds_more_than_build_output(folder: &Path) -> bool {
    let mut pending = vec![folder.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return true;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return true;
            };
            let Ok(kind) = entry.file_type() else {
                return true;
            };
            if !kind.is_dir() || paths::is_link_or_reparse(&entry.path()).unwrap_or(true) {
                return true;
            }
            if !is_rebuildable(&[entry.file_name().as_encoded_bytes(), b"/"].concat()) {
                pending.push(entry.path());
            }
        }
    }
    false
}

/// True only for a tool's own cache `.gitignore`: named exactly `.gitignore`, directly inside a
/// folder named exactly as that tool names its cache, a regular file (not a link) whose text is
/// exactly what the tool writes, CRLF read as LF. It ignores only that cache folder, so it can't
/// hide work elsewhere.
fn is_standard_tool_cache_ignore(path: &[u8], root: &Path) -> bool {
    let parts: Vec<&[u8]> = path.split(|b| *b == b'/').collect();
    if parts.len() < 2
        || parts.last() != Some(&&b".gitignore"[..])
        || parts
            .iter()
            .any(|p| p.is_empty() || *p == b"." || *p == b"..")
    {
        return false;
    }
    let folder = parts[parts.len() - 2];
    let Some((_, expected)) = TOOL_CACHE_IGNORES
        .iter()
        .find(|(name, _)| name.as_bytes() == folder)
    else {
        return false;
    };
    // CRLF adds at most one byte per line.
    let limit = 2 * expected.len() as u64;
    match read_small_file(&root.join(path_from_git(path)), limit) {
        Ok(data) => normalise_crlf(&data) == expected.as_bytes(),
        Err(_) => false,
    }
}

//! What could be lost in a checkout: unpushed commits, uncommitted files, ignored files that are
//! not build output, stashes (port of `gitFacts`, `configBlock` and `dirtyFacts` in
//! `AgentLeftovers.swift`; design rules 2 and 3).
//!
//! Any git failure becomes a problem and leaves the fact `None`: never read as "clean".

use super::{
    TOOL_CACHE_IGNORES, git_failed, git_gate, is_gitignore_path, is_rebuildable_name,
    normalise_crlf, path_from_git, read_file_tail, read_small_file, run,
};
use crate::git::{Git, GitOutput, nul_fields};
use crate::model::{Problem, codes};
use crate::paths;
use std::collections::{HashMap, HashSet};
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
    /// Only asked when `stash` is passed to [`work_facts`]. `None` without a problem only when it
    /// was not asked; when asked and unknown, `problems` says why.
    pub has_stash: Option<bool>,
    pub problems: Vec<Problem>,
}

/// Every changed tracked file and every new file a `.gitignore` doesn't ignore, relative to `dir`.
/// An error whenever git could not answer completely (see [`work_facts`], whose first problem this
/// returns; use that to see them all). Re-checks git's version on every call: a scan goes through
/// [`WorktreeFinder`](super::worktrees::WorktreeFinder), which asks once.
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
/// Steps: the repository's own config and git folders are read (`repo_info`; nothing runs
/// without them); settings that can hide new files are reported; `rev-list` and the `.gitignore`
/// check over unpushed commits, against trusted remote-tracking refs only; then, unless the config
/// check refuses (which stops everything that could start a program: `status`, stash listing),
/// the uncommitted-file checks. A git run that times out stops the rest, so a git that blocks
/// costs one timeout per item, not one per command. Re-checks git's version on every call: a scan
/// goes through [`WorktreeFinder`](super::worktrees::WorktreeFinder), which asks once.
pub fn work_facts(git: &Git, dir: &Path, all_branches: bool, stash: bool) -> WorkFacts {
    work_facts_with(git, dir, all_branches, stash, &RemoteRefChecks::default())
}

/// [`work_facts`], with the remote-tracking ref checks already done in this scan taken from
/// `checks` (and new ones kept there).
pub(crate) fn work_facts_with(
    git: &Git,
    dir: &Path,
    all_branches: bool,
    stash: bool,
    checks: &RemoteRefChecks,
) -> WorkFacts {
    let mut f = WorkFacts::default();
    if let Err(problem) = git_gate(git) {
        f.problems.push(problem);
        return f;
    }
    let _ = facts(git, dir, all_branches, stash, checks, &mut f);
    f
}

/// What [`verify_remote_refs`] found for each repository in one scan: the problems it added. The
/// remote-tracking refs and their reflogs live in the repository's shared git folder, so every
/// worktree of it gets the same answer. Keyed by that folder's identity, the remotes used and how
/// the refs are stored; a check a timeout stopped is never kept.
#[derive(Default)]
pub(crate) struct RemoteRefChecks {
    done: std::sync::Mutex<HashMap<RemoteRefKey, Vec<Problem>>>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct RemoteRefKey {
    common_dir: paths::Identity,
    remotes: Vec<String>,
    reftable: bool,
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
    checks: &RemoteRefChecks,
    f: &mut WorkFacts,
) -> Result<(), TimedOut> {
    // Reading config and the git folders' names executes nothing; everything after needs them.
    let info = match repo_info(git, dir) {
        Ok(info) => info,
        Err(problem) => {
            f.problems.push(problem);
            return Ok(());
        }
    };
    f.problems.extend(info.hidden.iter().cloned());
    unpushed(git, dir, &info, all_branches, checks, f)?;

    // `status` (filters) and the stash listing could run the repository's commands: neither runs
    // when the config check refuses.
    if let Some(problem) = &info.block {
        f.problems.push(problem.clone());
        return Ok(());
    }
    operations_in_progress(&info.git_dir, f);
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

/// Commits no trusted remote-tracking ref holds, and whether any of them touches a `.gitignore`.
///
/// R16: only the remote-tracking refs of remotes configured with a URL count
/// (`--not --remotes=<name>` for each); with none, every commit counts (fails closed). A remote
/// whose name has glob characters is left out, so its refs hold nothing back. Each ref used must
/// have been last set by git talking to the remote (see [`verify_remote_refs`]).
fn unpushed(
    git: &Git,
    dir: &Path,
    info: &RepoInfo,
    all_branches: bool,
    checks: &RemoteRefChecks,
    f: &mut WorkFacts,
) -> Result<(), TimedOut> {
    let remotes: Vec<&String> = info
        .remotes
        .iter()
        .filter(|name| !name.contains(['*', '?', '[', '\\']))
        .collect();
    let excluded: Vec<String> = remotes.iter().map(|r| format!("--remotes={r}")).collect();
    let not: Vec<&str> = if excluded.is_empty() {
        Vec::new()
    } else {
        std::iter::once("--not")
            .chain(excluded.iter().map(String::as_str))
            .collect()
    };

    let which = if all_branches { "--all" } else { "HEAD" };
    let mut args = vec!["rev-list", "--count", which];
    args.extend(&not);
    let rev = checked(git, dir, &args, "rev-list", f)?;
    match std::str::from_utf8(&rev.out)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
    {
        Some(n) if rev.ok() => f.unpushed = Some(n),
        _ => f.problems.push(git_failed("rev-list", &rev)),
    }

    // S18/S19: committed ignore rules are trusted only once a trusted remote-tracking ref holds
    // them. Any commit reachable from HEAD but from none of those refs that touches a .gitignore
    // counts. Merges are diffed against every parent and root commits are diffed too. Only names
    // are listed: no content diff, no textconv, no signature check.
    let mut args = vec![
        "log",
        "--no-show-signature",
        "--diff-merges=separate",
        "--root",
        "--format=",
        "--name-only",
        "-z",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "HEAD",
    ];
    args.extend(&not);
    let log = checked(git, dir, &args, "log", f)?;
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

    if !remotes.is_empty() {
        verify_remote_refs_once(git, dir, info, &remotes, checks, f)?;
    }
    Ok(())
}

/// [`verify_remote_refs`], or the problems it gave for the same repository, remotes and ref store
/// earlier in this scan. The check of this worktree's own config (R16e) is never skipped.
fn verify_remote_refs_once(
    git: &Git,
    dir: &Path,
    info: &RepoInfo,
    remotes: &[&String],
    checks: &RemoteRefChecks,
    f: &mut WorkFacts,
) -> Result<(), TimedOut> {
    let key = match (&info.worktree_extension, &info.ref_storage) {
        (None, Ok(reftable)) => paths::Identity::of(&info.common_dir)
            .ok()
            .map(|common_dir| RemoteRefKey {
                common_dir,
                remotes: remotes.iter().map(|r| r.to_string()).collect(),
                reftable: *reftable,
            }),
        _ => None,
    };
    let Some(key) = key else {
        return verify_remote_refs(git, dir, info, remotes, f);
    };
    let done = |checks: &RemoteRefChecks| {
        checks
            .done
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
            .cloned()
    };
    if let Some(problems) = done(checks) {
        f.problems.extend(problems);
        return Ok(());
    }
    let before = f.problems.len();
    verify_remote_refs(git, dir, info, remotes, f)?;
    checks
        .done
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(key, f.problems[before..].to_vec());
    Ok(())
}

/// The newest reflog messages that show git itself set a remote-tracking ref from the remote.
const REMOTE_REF_UPDATES: [&str; 5] = ["fetch", "pull", "push", "clone", "update by push"];

/// R16b-d: every ref under `refs/remotes/<name>/` of the `remotes` used that has a reflog must have
/// been last set by a fetch, pull, push or clone, to what it holds now: a ref moved with
/// `update-ref` (empty or custom message), a ref changed by hand after its newest entry (R16c), or
/// a reflog that can't be read or parsed is an `unverified_remote_ref` problem. A ref with no
/// reflog at all is accepted: `clone` writes remote-tracking refs to `packed-refs` without one.
/// With the files ref store the log is read directly from the common git folder (no git command);
/// with reftable (R16d), which keeps reflogs inside the table, the newest entry is asked of git;
/// any other ref store refuses. A symbolic ref must point inside those same refs. Known limits: a
/// ref whose reflog was deleted, or that was created with `core.logAllRefUpdates=false` or by
/// writing a ref file directly, is accepted, and a forged message (`update-ref -m fetch`) is not
/// caught; proving a push would need the network, which the scan never uses.
fn verify_remote_refs(
    git: &Git,
    dir: &Path,
    info: &RepoInfo,
    remotes: &[&String],
    f: &mut WorkFacts,
) -> Result<(), TimedOut> {
    // R16e: git reads extensions only from the shared config; one set for this worktree alone
    // could make the scan read the refs as git doesn't.
    if let Some(key) = &info.worktree_extension {
        f.problems.push(Problem::new(
            codes::UNVERIFIED_REMOTE_REF,
            format!(
                "this worktree's own config sets {key}, so its remote-tracking refs can't be \
                 checked; unpushed commits may be missed; ask the user"
            ),
        ));
        return Ok(());
    }
    let reftable = match &info.ref_storage {
        Ok(reftable) => *reftable,
        Err(why) => {
            f.problems.push(Problem::new(
                codes::UNVERIFIED_REMOTE_REF,
                format!(
                    "how the repository stores its refs is not known ({why}), so its \
                     remote-tracking refs can't be checked; unpushed commits may be missed; ask \
                     the user"
                ),
            ));
            return Ok(());
        }
    };
    let patterns: Vec<String> = remotes
        .iter()
        .map(|r| format!("refs/remotes/{r}"))
        .collect();
    let prefixes: Vec<String> = patterns.iter().map(|p| format!("{p}/")).collect();
    let mut args = vec![
        "for-each-ref",
        "--format=%(refname)%00%(objectname)%00%(symref)",
    ];
    args.extend(patterns.iter().map(String::as_str));
    let refs = checked(git, dir, &args, "for-each-ref", f)?;
    if !refs.ok() {
        f.problems.push(git_failed("for-each-ref", &refs));
        return Ok(());
    }
    for line in refs.out.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let fields: Vec<&[u8]> = line.split(|b| *b == 0).collect();
        let [name, object, symref] = fields[..] else {
            f.problems.push(Problem::new(
                codes::GIT_FAILED,
                "for-each-ref printed something that was not understood",
            ));
            return Ok(());
        };
        let name_text = String::from_utf8_lossy(name);
        let trusted = if !symref.is_empty() {
            let target = String::from_utf8_lossy(symref);
            prefixes.iter().any(|p| target.starts_with(p.as_str()))
        } else if reftable {
            reftable_reflog_from_remote(git, dir, name, object, f)?
        } else {
            reflog_from_remote(&info.common_dir, name, object)
        };
        if !trusted {
            f.problems.push(Problem::new(
                codes::UNVERIFIED_REMOTE_REF,
                format!(
                    "{name_text} was not last set by a fetch, pull, push or clone, so it may not \
                     match the remote; unpushed commits may be missed; ask the user"
                ),
            ));
            return Ok(());
        }
    }
    Ok(())
}

/// True when a reflog entry setting a ref to `new` with `message` was written by git talking to
/// the remote, and the ref still holds that value (`object`).
fn entry_from_remote(new: &[u8], message: &[u8], object: &[u8]) -> bool {
    is_object_id(new)
        && new == object
        && REMOTE_REF_UPDATES
            .iter()
            .any(|m| message.starts_with(m.as_bytes()))
}

fn is_object_id(field: &[u8]) -> bool {
    matches!(field.len(), 40 | 64) && field.iter().all(u8::is_ascii_hexdigit)
}

/// True when `<common>/logs/<name>` doesn't exist, or its newest entry passes
/// [`entry_from_remote`]. Reads at most the last 64 KiB; a log that can't be read or parsed is
/// false.
fn reflog_from_remote(common_dir: &Path, name: &[u8], object: &[u8]) -> bool {
    let tail = match read_file_tail(
        &common_dir.join("logs").join(path_from_git(name)),
        64 * 1024,
    ) {
        Ok(tail) => tail,
        Err(e) => return e.kind() == io::ErrorKind::NotFound,
    };
    let Some(last) = tail.split(|b| *b == b'\n').rev().find(|l| !l.is_empty()) else {
        return false;
    };
    // `<old> <new> <who> <when> <zone>[\t<message>]`: no tab means an empty message.
    let (head, message) = match last.iter().position(|b| *b == b'\t') {
        Some(tab) => (&last[..tab], &last[tab + 1..]),
        None => (last, &b""[..]),
    };
    let mut fields = head.split(|b| *b == b' ');
    let old_is_id = fields.next().is_some_and(is_object_id);
    old_is_id
        && fields
            .next()
            .is_some_and(|new| entry_from_remote(new, message, object))
}

/// [`reflog_from_remote`] for a reftable repository: the ref's newest reflog entry, asked of git
/// (`log -g -1`: names only, no pager, no signature check, no diff). No entry is accepted; a git
/// run that fails or prints something not understood is false.
fn reftable_reflog_from_remote(
    git: &Git,
    dir: &Path,
    name: &[u8],
    object: &[u8],
    f: &mut WorkFacts,
) -> Result<bool, TimedOut> {
    let refname = path_from_git(name);
    let args = [
        OsStr::new("log"),
        OsStr::new("-g"),
        OsStr::new("-1"),
        OsStr::new("--no-show-signature"),
        OsStr::new("--no-ext-diff"),
        OsStr::new("--no-textconv"),
        OsStr::new("--format=%H%x00%gs"),
        refname.as_os_str(),
        OsStr::new("--"),
    ];
    let out = git.run(&args, dir);
    if out.timed_out {
        f.problems.push(git_failed("log -g", &out));
        return Err(TimedOut);
    }
    if !out.ok() {
        return Ok(false);
    }
    let text = out.out.strip_suffix(b"\n").unwrap_or(&out.out);
    if text.is_empty() {
        return Ok(true);
    }
    let Some(nul) = text.iter().position(|b| *b == 0) else {
        return Ok(false);
    };
    let (new, message) = (&text[..nul], &text[nul + 1..]);
    Ok(!message.contains(&b'\n') && entry_from_remote(new, message, object))
}

/// What is read about the repository before anything else runs.
struct RepoInfo {
    /// The checkout's own git folder.
    git_dir: PathBuf,
    /// The repository's shared git folder (the same as `git_dir` in a main checkout).
    common_dir: PathBuf,
    /// Remotes configured (locally or for this worktree) with a non-empty `url`.
    remotes: Vec<String>,
    /// Whether refs are kept in a reftable (`Ok(true)`) or as files (`Ok(false)`); why that is
    /// not known otherwise. See [`ref_storage`].
    ref_storage: Result<bool, String>,
    /// An `extensions.*` key set in this worktree's own config (`config.worktree`), if any.
    worktree_extension: Option<String>,
    /// Why `status` and the stash listing must not run here, if they must not.
    block: Option<Problem>,
    /// Settings that can hide new files from git (design rule 2).
    hidden: Option<Problem>,
}

/// Config keys that include other files: `include.path` and `includeIf.<condition>.path` (git
/// lowercases section names before matching).
const INCLUDE_KEYS: &str = "^(include|includeif)\\.";

/// Reads the repository's own config files (never with includes resolved) and its git folders.
/// An error when they can't be read, and a `worktree_redirected` error when git would describe
/// another folder than `dir` (see [`redirected`] and [`toplevel_is`]): then every fact is
/// unknown. `block` is set when `status` must not run here: the config includes other files,
/// defines filter or textconv commands, names other programs git may start, or a git folder has
/// `info/attributes`. Reading config executes nothing. Any include at all is refused, since its
/// target can change between this check and `status`, and `includeIf "onbranch:"` can make the
/// shared `.git/config` mean something different in each worktree. So only the files themselves
/// are listed. Nothing is cached.
fn repo_info(git: &Git, dir: &Path) -> Result<RepoInfo, Problem> {
    let unreadable = |out: &GitOutput| {
        let why = git_failed("reading the repository config", out).text;
        Problem::new(codes::CONFIG_UNREADABLE, format!("{why}; not inspected"))
    };
    let mut block = None;
    // Includes first, listed by git itself without opening any. Exit 1 means no such key. An
    // include git would block on (a FIFO, say) blocks every git command that reads config; the
    // runner's timeout turns that into a failure here.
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
        Some(0) => block = Some(includes_problem()),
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
    if worktree.status.is_none() {
        return Err(unreadable(&worktree));
    }
    if worktree.ok() {
        block.get_or_insert_with(includes_problem);
    }
    let config = own_config(git, dir)?;
    if let Some(problem) = redirected(&config) {
        return Err(problem);
    }
    let OwnConfig {
        local: mut entries,
        worktree: own,
        worktree_config,
        git_dir,
        common_dir,
    } = config;
    let common_storage = entries
        .iter()
        .rfind(|e| e.key.eq_ignore_ascii_case("extensions.refstorage"))
        .map(|e| e.value.as_deref().unwrap_or("").to_ascii_lowercase());
    let worktree_extension = if worktree_config {
        own.iter()
            .find(|e| e.key.to_ascii_lowercase().starts_with("extensions."))
            .map(|e| e.key.clone())
    } else {
        None
    };
    entries.extend(own);
    if block.is_none() {
        block = config_programs(&entries).err();
    }
    let remotes = configured_remotes(&entries);
    let mut hidden = hiding_settings(&entries);

    // `--attr-source` keeps `.gitattributes` out, but git always reads `info/attributes` in the
    // git folders.
    for d in [&git_dir, &common_dir] {
        let file = d.join("info").join("attributes");
        match std::fs::symlink_metadata(&file) {
            // An empty regular file selects nothing.
            Ok(meta) if meta.file_type().is_file() && meta.len() == 0 => {}
            Ok(_) => {
                block.get_or_insert_with(|| {
                    Problem::new(
                        codes::INFO_ATTRIBUTES,
                        "repository has info/attributes; not inspected",
                    )
                });
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                block.get_or_insert_with(|| {
                    Problem::new(
                        codes::CONFIG_UNREADABLE,
                        format!(
                            "{} could not be read: {e}; not inspected",
                            paths::display(&file)
                        ),
                    )
                });
            }
        }
        if hidden.is_none() {
            hidden = info_exclude(&d.join("info").join("exclude"));
        }
    }
    // Whatever the config says, git itself must name this folder as the one it reads.
    toplevel_is(git, dir)?;
    let ref_storage = ref_storage(git, dir, &common_dir, common_storage.as_deref());
    Ok(RepoInfo {
        git_dir,
        common_dir,
        remotes,
        ref_storage,
        worktree_extension,
        block,
        hidden,
    })
}

/// The checkout's own config files as git lists them (never with includes resolved), and its git
/// folders. See [`own_config`].
struct OwnConfig {
    /// `config --list --local`: the repository's shared `config`.
    local: Vec<ConfigEntry>,
    /// `config --list --worktree`: with `extensions.worktreeConfig` on, this checkout's own
    /// `config.worktree`; without it, the shared config again (or nothing, when git refuses).
    worktree: Vec<ConfigEntry>,
    /// Whether `extensions.worktreeConfig` is on (any value not plainly false).
    worktree_config: bool,
    /// The checkout's own git folder.
    git_dir: PathBuf,
    /// The repository's shared git folder (the same as `git_dir` in a main checkout or clone).
    common_dir: PathBuf,
}

impl OwnConfig {
    /// A linked worktree: its git folder is not the shared one.
    fn linked(&self) -> bool {
        // Unknown counts as not linked, which checks more.
        self.git_dir != self.common_dir
            && !paths::same_path(&self.git_dir, &self.common_dir).unwrap_or(true)
    }
}

/// Reads [`OwnConfig`] for the checkout at `dir`: `config_unreadable` when git can't list it or
/// name the git folders. Reading config executes nothing.
fn own_config(git: &Git, dir: &Path) -> Result<OwnConfig, Problem> {
    let unreadable = |out: &GitOutput| {
        let why = git_failed("reading the repository config", out).text;
        Problem::new(codes::CONFIG_UNREADABLE, format!("{why}; not inspected"))
    };
    let local = run(
        git,
        dir,
        &["config", "--list", "--local", "--no-includes", "-z"],
    );
    if !local.ok() {
        return Err(unreadable(&local));
    }
    // `--worktree` fails when the repo has several worktrees and no worktree config: that just
    // means none. A run that didn't finish is not "none".
    let worktree = run(
        git,
        dir,
        &["config", "--list", "--worktree", "--no-includes", "-z"],
    );
    if worktree.status.is_none() {
        return Err(unreadable(&worktree));
    }
    let local_entries = config_entries(&local.out);
    // Without `extensions.worktreeConfig`, `--worktree` reads the shared config itself (or fails
    // with several worktrees); with it (any value not plainly false counts), it reads
    // `config.worktree`, whose `extensions.*` git ignores.
    let worktree_config = local_entries
        .iter()
        .rfind(|e| e.key.eq_ignore_ascii_case("extensions.worktreeconfig"))
        .is_some_and(|e| {
            !matches!(
                e.value.as_deref().map(str::to_ascii_lowercase).as_deref(),
                Some("false" | "no" | "off" | "0" | "")
            )
        });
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
    let [git_dir, common_dir] = lines.as_slice() else {
        return Err(unreadable(&out));
    };
    if !out.ok() {
        return Err(unreadable(&out));
    }
    let (git_dir, common_dir) = (path_from_git(git_dir), path_from_git(common_dir));
    // With the extension on, git reads `<git folder>/config.worktree` and fails when that file is
    // missing, which means no entries. Any other failure is not "none".
    if worktree_config && !worktree.ok() {
        let missing = matches!(
            std::fs::symlink_metadata(git_dir.join("config.worktree")),
            Err(e) if e.kind() == io::ErrorKind::NotFound
        );
        if !missing {
            return Err(unreadable(&worktree));
        }
    }
    Ok(OwnConfig {
        local: local_entries,
        worktree: if worktree.ok() {
            config_entries(&worktree.out)
        } else {
            Vec::new()
        },
        worktree_config,
        git_dir,
        common_dir,
    })
}

/// [`redirect_settings`] in the config git applies to this checkout. A main checkout or clone:
/// its local config and `config.worktree`. A linked worktree: only its own `config.worktree` (with
/// the extension on); git ignores a shared `core.bare` or `core.worktree` there (the
/// `git clone --bare` + `git worktree add` layout sets `core.bare = true` in the shared config),
/// and [`toplevel_is`] still catches any git that does honour them.
fn redirected(config: &OwnConfig) -> Option<Problem> {
    if !config.linked() {
        let all: Vec<&ConfigEntry> = config.local.iter().chain(&config.worktree).collect();
        return redirect_settings(&all);
    }
    if config.worktree_config {
        return redirect_settings(&config.worktree.iter().collect::<Vec<_>>());
    }
    None
}

/// Whether git reads the checkout at `dir` itself, before anything trusts git's answers about its
/// files (`status`, `ls-files`, `check-ignore`): no redirecting setting in its own config (see
/// [`redirected`]) and `rev-parse --show-toplevel` names `dir` ([`toplevel_is`]). The error is
/// `worktree_redirected`, or `config_unreadable` / `git_failed` when git can't say.
pub(super) fn checkout_reads_itself(git: &Git, dir: &Path) -> Result<(), Problem> {
    let config = own_config(git, dir)?;
    if let Some(problem) = redirected(&config) {
        return Err(problem);
    }
    toplevel_is(git, dir)
}

/// R16e: whether refs are kept in a reftable, from git and the disk, never from config git
/// doesn't read. Reftable when `rev-parse --show-ref-format` says so or `<common>/reftable`
/// exists; files only when git says `files`, or, on a git too old to say (before 2.45, which
/// can't read reftables either), when there is no reftable folder and the shared config names
/// files or nothing. Anything else is unknown.
fn ref_storage(
    git: &Git,
    dir: &Path,
    common_dir: &Path,
    common_storage: Option<&str>,
) -> Result<bool, String> {
    let folder = common_dir.join("reftable");
    let has_folder = match std::fs::symlink_metadata(&folder) {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => {
            return Err(format!(
                "{} could not be checked: {e}",
                paths::display(&folder)
            ));
        }
    };
    // With the folder there, git isn't asked.
    let answer = (!has_folder).then(|| run(git, dir, &["rev-parse", "--show-ref-format"]));
    ref_store_from(has_folder, answer.as_ref(), common_storage)
}

/// The decision of [`ref_storage`], from what was read: whether `<common>/reftable` exists, what
/// `rev-parse --show-ref-format` did (not run when the folder exists), and
/// `extensions.refStorage` in the shared config, lowercased. A run that timed out, could not
/// start or exited non-zero, and an answer that is neither format, are unknown.
fn ref_store_from(
    has_folder: bool,
    answer: Option<&GitOutput>,
    common_storage: Option<&str>,
) -> Result<bool, String> {
    if has_folder {
        return Ok(true);
    }
    let Some(out) = answer else {
        return Err("git was not asked for the ref format".to_owned());
    };
    if !out.ok() {
        return Err(git_failed("rev-parse --show-ref-format", out).text);
    }
    match out.out.trim_ascii() {
        b"reftable" => Ok(true),
        b"files" => Ok(false),
        // A git too old for the option echoes it back, as rev-parse does with flags it doesn't
        // know.
        b"--show-ref-format" => match common_storage {
            None | Some("files") => Ok(false),
            Some(other) => Err(format!("extensions.refStorage = {other}")),
        },
        other => Err(format!(
            "git names the format {}",
            String::from_utf8_lossy(other)
        )),
    }
}

fn includes_problem() -> Problem {
    Problem::new(
        codes::CONFIG_INCLUDES,
        "repository config uses includes; not inspected",
    )
}

/// One config entry: the key (section and variable lowercased by git, subsection as written) and
/// its value (`None` for a bare boolean key).
struct ConfigEntry {
    key: String,
    value: Option<String>,
}

/// Splits `config --list -z` output (`key\nvalue\0`, or `key\0` for a bare key).
fn config_entries(out: &[u8]) -> Vec<ConfigEntry> {
    nul_fields(out)
        .iter()
        .filter(|e| !e.is_empty())
        .map(|entry| {
            let mut parts = entry.splitn(2, |b| *b == b'\n');
            let key = String::from_utf8_lossy(parts.next().unwrap_or(entry)).into_owned();
            let value = parts
                .next()
                .map(|v| String::from_utf8_lossy(v).into_owned());
            ConfigEntry { key, value }
        })
        .collect()
}

/// Names of remotes with a non-empty `remote.<name>.url`.
fn configured_remotes(entries: &[ConfigEntry]) -> Vec<String> {
    let mut names = Vec::new();
    for e in entries {
        let lower = e.key.to_ascii_lowercase();
        if !(lower.starts_with("remote.") && lower.ends_with(".url")) || lower.len() <= 11 {
            continue;
        }
        if e.value.as_deref().is_none_or(str::is_empty) {
            continue;
        }
        let name = e.key[7..e.key.len() - 4].to_string();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// Settings that make git read another folder than the checkout's own: `core.worktree` (any
/// value), or `core.bare` whose last value is not plainly false (a bare key is true), in the
/// repository's local config or the worktree's own `config.worktree`. `status` and `ls-files` would
/// then describe that other folder, so a checkout full of work could read as clean.
fn redirect_settings(entries: &[&ConfigEntry]) -> Option<Problem> {
    let key_is = |e: &&ConfigEntry, key: &str| e.key.eq_ignore_ascii_case(key);
    let setting = if entries.iter().any(|e| key_is(e, "core.worktree")) {
        "core.worktree"
    } else if entries
        .iter()
        .rfind(|e| key_is(e, "core.bare"))
        .is_some_and(|e| {
            !matches!(
                e.value.as_deref().map(str::to_ascii_lowercase).as_deref(),
                Some("false" | "no" | "off" | "0" | "")
            )
        })
    {
        "core.bare"
    } else {
        return None;
    };
    Some(Problem::new(
        codes::WORKTREE_REDIRECTED,
        format!(
            "the checkout's own config sets {setting}, so git would describe another folder; \
             its commits, uncommitted and ignored files are unknown; ask the user"
        ),
    ))
}

/// Requires `git rev-parse --show-toplevel`, asked from `dir` through the hardened runner, to name
/// `dir` itself (the same object, links resolved): anything else means `status` would describe
/// another folder. A run that fails is `git_failed`; another folder, or one that can't be compared,
/// is `worktree_redirected`.
fn toplevel_is(git: &Git, dir: &Path) -> Result<(), Problem> {
    let out = run(git, dir, &["rev-parse", "--show-toplevel"]);
    if !out.ok() {
        return Err(git_failed("rev-parse --show-toplevel", &out));
    }
    let printed = out.out.strip_suffix(b"\n").unwrap_or(&out.out);
    let printed = printed.strip_suffix(b"\r").unwrap_or(printed);
    let top = path_from_git(printed);
    let same = !printed.is_empty()
        && match (paths::resolve(&top), paths::resolve(dir)) {
            (Ok(top), Ok(dir)) => paths::same_path(&top, &dir),
            (Err(e), _) | (_, Err(e)) => Err(e),
        }
        .unwrap_or(false);
    if same {
        return Ok(());
    }
    Err(Problem::new(
        codes::WORKTREE_REDIRECTED,
        format!(
            "git reads {} as this checkout's files, not this folder; its commits, uncommitted \
             and ignored files are unknown; ask the user",
            paths::display(&top)
        ),
    ))
}

/// Design rule 2: local or worktree settings that change which new files git shows.
fn hiding_settings(entries: &[ConfigEntry]) -> Option<Problem> {
    let key = entries
        .iter()
        .map(|e| e.key.to_ascii_lowercase())
        .find(|k| k == "status.showuntrackedfiles" || k == "core.excludesfile")?;
    let setting = match key.as_str() {
        "status.showuntrackedfiles" => "status.showUntrackedFiles",
        _ => "core.excludesFile",
    };
    Some(Problem::new(
        codes::HIDDEN_BY_SETTINGS,
        format!("the repository sets {setting}, which can hide new files; ask the user"),
    ))
}

/// Design rule 2: an `info/exclude` with any rule (a line that is not blank or a comment) can hide
/// new files. One that can't be read counts as having rules.
fn info_exclude(file: &Path) -> Option<Problem> {
    let text = match read_small_file(file, 1 << 20) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            return Some(Problem::new(
                codes::HIDDEN_BY_SETTINGS,
                format!(
                    "{} could not be read ({e}), so it may hide new files; ask the user",
                    paths::display(file)
                ),
            ));
        }
    };
    // As git reads it: `#` starts a comment only in the first column (`  #x` is a pattern), and
    // only a line of nothing but spaces is blank. Anything else (a tab, a CR) counts as a rule.
    let has_rule = text
        .split(|b| *b == b'\n')
        .any(|line| !line.iter().all(|b| *b == b' ') && !line.starts_with(b"#"));
    has_rule.then(|| {
        Problem::new(
            codes::HIDDEN_BY_SETTINGS,
            "the repository's info/exclude ignores files, which can hide new files; ask the user",
        )
    })
}

/// Refuses config (`key\nvalue\0` entries) that defines filter, textconv or external diff
/// commands (`diff.external` too: every diff, log and show here passes `--no-ext-diff`, which the
/// runner enforces, but nothing that names a program is trusted), or names another program git may
/// start: gpg (signature checks), pagers, ssh, askpass, credential helpers, editors and
/// upload-pack hooks. `core.hooksPath` and `core.fsmonitor` are left alone:
/// every run overrides them, so husky and scalar repos still pass.
fn config_programs(entries: &[ConfigEntry]) -> Result<(), Problem> {
    for entry in entries {
        let key = entry.key.to_ascii_lowercase();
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
                "diff.external",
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
/// edit. Runs only once [`repo_info`] has confirmed that git reads `dir` itself (no
/// `core.worktree` or `core.bare`, and `--show-toplevel` names `dir`).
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

    // Build output and tool caches git reports as wholly ignored (see [`regenerable_folders`]):
    // they, and whatever git also lists inside a tool cache, are left out. Nothing else is.
    let regenerable = regenerable_folders(&ignored, dir);
    f.ignored_other = Some(
        ignored
            .iter()
            .filter(|p| !regenerable.iter().any(|folder| p.starts_with(folder)))
            .filter(|p| match p.strip_suffix(b"/") {
                Some(folder) => holds_more_than_build_output(dir, folder, &regenerable),
                None => true,
            })
            .map(|p| path_from_git(p.strip_suffix(b"/").unwrap_or(p)))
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

/// The entries of `ignored` (`ls-files --others --ignored --directory`, relative to `dir`) that
/// are known build output or a tool cache (design rule 3): a folder (printed with a trailing `/`)
/// whose own name is one of those, and either
/// - git lists nothing inside it: an ignore rule excludes the folder itself (`node_modules/`,
///   `target`, `/build`), so git never looked in; or
/// - it is a tool cache holding the exact `.gitignore` that tool writes (see
///   [`is_standard_tool_cache_ignore`]): that file ignores everything in the folder, so git lists
///   the folder and its contents, all the tool's.
///
/// A folder git lists the contents of for any other reason (an untracked `build/` whose files are
/// all ignored by name patterns like `*.env`, or a `dist/.gitignore` of `*`) is not: each of its
/// files is listed like uncommitted work. Order of git's output doesn't matter. A file git lists
/// by name (`build/prod.env` next to a tracked `build/Makefile`) is never one of these.
fn regenerable_folders<'a>(ignored: &[&'a [u8]], dir: &Path) -> Vec<&'a [u8]> {
    ignored
        .iter()
        .copied()
        .filter(|entry| {
            let Some(folder) = entry.strip_suffix(b"/") else {
                return false;
            };
            let name = folder.rsplit(|b| *b == b'/').next().unwrap_or(folder);
            if !is_rebuildable_name(name) {
                return false;
            }
            let lists_inside = ignored
                .iter()
                .any(|other| other.len() > entry.len() && other.starts_with(entry));
            !lists_inside || is_standard_tool_cache_ignore(&[*entry, b".gitignore"].concat(), dir)
        })
        .collect()
}

/// For `folder` (relative to `dir`, as git prints it without the `/`), which git lists as wholly
/// ignored but is not itself regenerable: true when it holds anything but empty folders and the
/// folders git listed as regenerable (`regenerable`, from [`regenerable_folders`]). A folder named
/// like build output that git did not list as such counts as something: git never judged it.
/// Links count as something; a folder that can't be read counts as holding something. Stops at
/// the first thing found.
fn holds_more_than_build_output(dir: &Path, folder: &[u8], regenerable: &[&[u8]]) -> bool {
    let mut pending = vec![(dir.join(path_from_git(folder)), folder.to_vec())];
    while let Some((path, rel)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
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
            let sub = [&rel[..], b"/", entry.file_name().as_encoded_bytes()].concat();
            let listed = [&sub[..], b"/"].concat();
            if !regenerable.contains(&listed.as_slice()) {
                pending.push((entry.path(), sub));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: Option<i32>, out: &str, timed_out: bool) -> GitOutput {
        GitOutput {
            status,
            out: out.as_bytes().to_vec(),
            err: String::new(),
            timed_out,
        }
    }

    #[test]
    fn ref_store_is_decided_from_folder_git_and_shared_config() {
        let said = |text: &str| answer(Some(0), text, false);
        let echo = said("--show-ref-format\n");

        // The folder wins, whatever else is known (git isn't asked then).
        assert_eq!(ref_store_from(true, None, None), Ok(true));
        assert_eq!(ref_store_from(true, None, Some("files")), Ok(true));
        assert_eq!(ref_store_from(true, Some(&said("files\n")), None), Ok(true));

        // Git's own answer.
        assert_eq!(
            ref_store_from(false, Some(&said("reftable\n")), None),
            Ok(true)
        );
        assert_eq!(
            ref_store_from(false, Some(&said("files\n")), None),
            Ok(false)
        );
        assert_eq!(
            ref_store_from(false, Some(&said("files\n")), Some("reftable")),
            Ok(false)
        );

        // A git too old to say: files only when the shared config names files or nothing.
        assert_eq!(ref_store_from(false, Some(&echo), None), Ok(false));
        assert_eq!(ref_store_from(false, Some(&echo), Some("files")), Ok(false));
        assert!(ref_store_from(false, Some(&echo), Some("reftable")).is_err());
        assert!(ref_store_from(false, Some(&echo), Some("")).is_err());

        // Unknown is never files: a failed run, whatever it printed, and an odd answer.
        let failures = [
            answer(Some(128), "", false),
            answer(Some(1), "files\n", false),
            answer(Some(129), "--show-ref-format\n", false),
            answer(None, "", false),
            answer(None, "", true),
            answer(Some(0), "files\n", true),
        ];
        for failed in &failures {
            for config in [None, Some("files")] {
                assert!(
                    ref_store_from(false, Some(failed), config).is_err(),
                    "{failed:?} {config:?}"
                );
            }
        }
        for odd in ["", "\n", "tables-of-the-future\n", "files\nreftable\n"] {
            assert!(
                ref_store_from(false, Some(&said(odd)), None).is_err(),
                "{odd:?}"
            );
        }
        assert!(ref_store_from(false, None, None).is_err());
    }
}

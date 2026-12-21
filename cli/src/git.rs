//! The one hardened runner for every git command (port of `Git.swift`).
//!
//! Repositories here were made by agents, so their config, hooks and attributes must never run a
//! program during a read: hooks, fsmonitor, filters, textconv, pagers, gpg, credential helpers and
//! background maintenance are switched off on the command line, which beats any repository config.
//! `--attr-source=<empty tree>` means no `.gitattributes` in the folder is read, so no filter or
//! textconv driver can be selected by one. That option needs git 2.40+: an older git is refused
//! (see [`Git::run`]). `.git/info/attributes` is still read (no option turns it off): callers refuse
//! repositories that have one. Nothing is ever fetched: lazy fetching and every transport are off.
//! Every run has a hard timeout, since an agent can make git block (an include naming a FIFO, say):
//! a run that takes longer is killed with everything it started and reported as failed, never as
//! an empty answer.

use crate::paths::Identity;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long one git command may take before it is killed.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);

/// What `run` answers, without running anything, when this git has no `--attr-source`.
pub const TOO_OLD: &str = "git too old to run safely (needs 2.40+)";

/// git's well-known empty tree, in SHA-1 and SHA-256 repositories.
const EMPTY_TREE_SHA1: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const EMPTY_TREE_SHA256: &str = "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321";

/// A git executable plus the private folder its runs use. Cheap to clone; clones share the folder,
/// which is removed when the last one is dropped.
#[derive(Clone)]
pub struct Git {
    executable: PathBuf,
    timeout: Duration,
    private: Arc<PrivateFolder>,
    caps: Arc<OnceLock<GitCaps>>,
    /// Object formats already read in one scan (see [`Git::for_scan`]); `None`: each run asks.
    formats: Option<Arc<Mutex<HashMap<FormatKey, &'static str>>>>,
}

/// Which repository an object-format answer was for: the folder git ran in, by identity (a
/// folder deleted and made again is another one), and the options that chose the repository.
#[derive(Clone, PartialEq, Eq, Hash)]
struct FormatKey {
    dir: Identity,
    options: Vec<OsString>,
}

/// What one git run produced. `status` is `None` when git was not run, could not be started, was
/// killed or died by a signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOutput {
    pub status: Option<i32>,
    pub out: Vec<u8>,
    pub err: String,
    pub timed_out: bool,
}

impl GitOutput {
    /// True only when git exited with status 0 within the timeout.
    pub fn ok(&self) -> bool {
        self.status == Some(0) && !self.timed_out
    }

    /// A run that was refused before git was started.
    fn refused(why: &str) -> GitOutput {
        GitOutput {
            status: None,
            out: Vec::new(),
            err: format!("{why}\n"),
            timed_out: false,
        }
    }
}

/// What this git can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitCaps {
    /// `(major, minor, patch)` from `git version`.
    pub version: (u32, u32, u32),
    /// False when this git rejects `--attr-source` (older than 2.40): every `run` is then refused.
    pub attr_source: bool,
}

#[derive(Debug)]
pub enum GitError {
    /// No usable git executable was found.
    NotFound,
    /// The git executable was given as a relative path, which would depend on the current folder.
    NotAbsolute(PathBuf),
    /// The private folder for git's empty config could not be made.
    PrivateFolder(io::Error),
    /// `git version` timed out, could not be started or gave no version: what this git can do is
    /// unknown. Holds what it said.
    VersionCheck(String),
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitError::NotFound => write!(f, "git was not found"),
            GitError::NotAbsolute(path) => {
                write!(f, "git must be an absolute path: {}", path.display())
            }
            GitError::PrivateFolder(e) => {
                write!(f, "could not make a private temp folder for git: {e}")
            }
            GitError::VersionCheck(detail) if detail.is_empty() => {
                write!(f, "git did not answer the version check")
            }
            GitError::VersionCheck(detail) => {
                write!(f, "git did not answer the version check\n{detail}")
            }
        }
    }
}

impl std::error::Error for GitError {}

impl Git {
    /// Finds git once, outside any project folder. Unix: `PATH`, skipping entries that are relative or
    /// inside the current folder. Windows: Git for Windows' install locations first, then `PATH` with
    /// the same rule. Never the current folder.
    pub fn find() -> Result<Git, GitError> {
        let cwd = std::env::current_dir().ok();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut found = None;
        if cfg!(windows) {
            let installs = [
                ("ProgramFiles", r"Git\cmd\git.exe"),
                ("LOCALAPPDATA", r"Programs\Git\cmd\git.exe"),
            ];
            found = installs.iter().find_map(|(var, rel)| {
                let base = PathBuf::from(std::env::var_os(var)?);
                let candidate = base.join(rel);
                (base.is_absolute() && is_executable(&candidate)).then_some(candidate)
            });
        }
        if found.is_none() {
            found = find_on_path(&path, cwd.as_deref());
        }
        Git::at(&found.ok_or(GitError::NotFound)?, DEFAULT_TIMEOUT)
    }

    /// The runner for a specific git executable (an absolute path) and timeout; used by `find` and
    /// by tests.
    pub fn at(executable: &Path, timeout: Duration) -> Result<Git, GitError> {
        if !executable.is_absolute() {
            return Err(GitError::NotAbsolute(executable.to_path_buf()));
        }
        Ok(Git {
            executable: executable.to_path_buf(),
            timeout,
            private: Arc::new(PrivateFolder::new().map_err(GitError::PrivateFolder)?),
            caps: Arc::new(OnceLock::new()),
            formats: None,
        })
    }

    /// The same runner for one scan: it remembers each repository's object format (see
    /// `empty_tree`) once read, for the folder and options it was read for, as long as this
    /// runner or a clone of it lives. A scan asks git about the same checkout a dozen times, and
    /// the format was read before each. What that accepts: an agent that converts a repository
    /// to the other format during the scan makes git read the remembered empty tree as a ref, as
    /// the same change made between the format question and the command always could. A failed
    /// or unknown answer is never remembered, nor is one for a folder whose identity can't be read.
    pub fn for_scan(&self) -> Git {
        Git {
            formats: Some(Arc::new(Mutex::new(HashMap::new()))),
            ..self.clone()
        }
    }

    /// Tests only: the same runner, reporting `caps` instead of asking git. Only what `caps()`
    /// reports changes, and with it whether `run` refuses to run.
    #[doc(hidden)]
    pub fn with_caps(mut self, caps: GitCaps) -> Git {
        self.caps = Arc::new(OnceLock::from(caps));
        self
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    /// What this git can do, asked by running `git version` and remembered once known. A version
    /// check that times out or can't start is an error and is not remembered: the next call asks
    /// again.
    pub fn caps(&self) -> Result<GitCaps, GitError> {
        if let Some(caps) = self.caps.get() {
            return Ok(*caps);
        }
        let caps = self.probe()?;
        Ok(*self.caps.get_or_init(|| caps))
    }

    /// Old means: git ran, rejected `--attr-source` as an option, and answered plain `version`.
    fn probe(&self) -> Result<GitCaps, GitError> {
        let dir = &self.private.path;
        let version = [OsStr::new("version")];
        let unknown = |out: &GitOutput| GitError::VersionCheck(out.err.trim().to_string());
        let with_attr = self.launch(Some(EMPTY_TREE_SHA1), &version, dir);
        if with_attr.ok() {
            let version = parse_version(&with_attr.out).ok_or_else(|| unknown(&with_attr))?;
            return Ok(GitCaps {
                version,
                attr_source: true,
            });
        }
        // A timeout, a failed start or a signal says nothing about the option.
        if with_attr.status.is_none() || !with_attr.err.contains("--attr-source") {
            return Err(unknown(&with_attr));
        }
        let plain = self.launch(None, &version, dir);
        match parse_version(&plain.out).filter(|_| plain.ok()) {
            Some(version) => Ok(GitCaps {
                version,
                attr_source: false,
            }),
            None => Err(unknown(&plain)),
        }
    }

    /// Runs git in `dir` with the fixed options and a clean environment. Fails closed: when this
    /// git has no `--attr-source` (older than 2.40) or its version check failed, nothing is run and
    /// the result is failed, with [`TOO_OLD`] or "git did not answer the version check" in `err`.
    /// The repository's object format is checked first (see `empty_tree`); if it can't be read, or
    /// is neither SHA-1 nor SHA-256, the command is not run either.
    /// After the timeout git and everything it started are killed and the result is failed and
    /// `timed_out`, with "git timed out" in `err`. A command that can show a diff (`log`, `show`,
    /// `diff`…) without `--no-ext-diff` is refused without running: an external diff is a program
    /// the repository names.
    pub fn run(&self, args: &[&OsStr], dir: &Path) -> GitOutput {
        if let Some(command) = missing_no_ext_diff(args) {
            return GitOutput::refused(&format!("git {command} must be run with --no-ext-diff"));
        }
        match self.caps() {
            Err(e) => GitOutput::refused(&e.to_string()),
            Ok(caps) if !caps.attr_source => GitOutput::refused(TOO_OLD),
            Ok(_) => match self.empty_tree(args, dir) {
                Ok(tree) => self.launch(Some(tree), args, dir),
                Err(failed) => failed,
            },
        }
    }

    /// The full-length empty tree id for the repository `args` and `dir` select. git reads an
    /// `--attr-source` value as an object id only at the repository's full hash length; anything
    /// shorter is looked up as a ref first, which the repository controls (a branch named like
    /// the other format's empty tree would become the attribute source). So the object format is
    /// asked first, without `--attr-source` (`rev-parse` reads no attributes), and anything but
    /// `sha1` or `sha256`, or any failure, refuses the run. Each run asks again, except in a
    /// runner made by [`for_scan`](Git::for_scan), which keeps the answers it got.
    fn empty_tree(&self, args: &[&OsStr], dir: &Path) -> Result<&'static str, GitOutput> {
        let mut probe = repo_options(args);
        let key = self.formats.as_ref().and_then(|_| {
            Some(FormatKey {
                dir: Identity::of(dir).ok()?,
                options: probe.iter().map(|o| o.to_os_string()).collect(),
            })
        });
        if let (Some(formats), Some(key)) = (&self.formats, &key)
            && let Some(tree) = lock(formats).get(key)
        {
            return Ok(tree);
        }
        probe.extend([OsStr::new("rev-parse"), OsStr::new("--show-object-format")]);
        let mut out = self.launch(None, &probe, dir);
        if !out.ok() {
            out.err = format!("could not read the repository's object format\n{}", out.err);
            out.out.clear();
            return Err(out);
        }
        let tree = match out.out.trim_ascii() {
            b"sha1" => EMPTY_TREE_SHA1,
            b"sha256" => EMPTY_TREE_SHA256,
            other => {
                return Err(GitOutput::refused(&format!(
                    "unknown repository object format: {}",
                    String::from_utf8_lossy(other)
                )));
            }
        };
        if let (Some(formats), Some(key)) = (&self.formats, key) {
            lock(formats).insert(key, tree);
        }
        Ok(tree)
    }

    /// Options that come before every command. Command-line `-c` beats the repository's own config.
    /// `status.showUntrackedFiles=all` and `core.excludesFile=/dev/null` keep repo settings from
    /// hiding new files. Order as in `Git.swift`, then no transport, no credential helper, no
    /// background maintenance (and `core.longpaths` on Windows), then `--attr-source`.
    fn fixed_options(&self, attr_tree: Option<&str>) -> Vec<OsString> {
        let p = &self.private;
        let (hooks, no_program): (OsString, OsString) = if cfg!(windows) {
            (p.hooks.clone().into(), p.no_program.clone().into())
        } else {
            ("/dev/null".into(), "/usr/bin/false".into())
        };
        let c = |key: &str, value: &OsStr| {
            let mut kv = OsString::from(format!("{key}="));
            kv.push(value);
            [OsString::from("-c"), kv]
        };
        let s = |value: &str| OsString::from(value);
        let mut o: Vec<OsString> = vec![s("--no-optional-locks"), s("--no-pager")];
        o.extend(c("core.fsmonitor", OsStr::new("false")));
        o.extend(c("core.hooksPath", &hooks));
        o.extend(c("core.untrackedCache", OsStr::new("false")));
        o.extend(c("core.attributesFile", OsStr::new("/dev/null")));
        o.extend(c("status.showUntrackedFiles", OsStr::new("all")));
        o.extend(c("core.excludesFile", OsStr::new("/dev/null")));
        o.extend(c("safe.bareRepository", OsStr::new("explicit")));
        // Repo config must not switch these checks off: stat checks stay on, merges and root
        // commits are always diffed, replace refs are ignored.
        o.extend(c("core.trustctime", OsStr::new("true")));
        o.extend(c("core.checkStat", OsStr::new("default")));
        o.extend(c("core.ignoreStat", OsStr::new("false")));
        o.extend(c("log.diffMerges", OsStr::new("separate")));
        o.extend(c("log.showRoot", OsStr::new("true")));
        o.push(s("--no-replace-objects"));
        o.extend(c("log.showSignature", OsStr::new("false")));
        o.extend(c("gpg.program", &no_program));
        o.extend(c("gpg.openpgp.program", &no_program));
        o.extend(c("gpg.ssh.program", &no_program));
        o.extend(c("gpg.x509.program", &no_program));
        o.extend(c("core.pager", OsStr::new("cat")));
        o.extend(c("protocol.allow", OsStr::new("never")));
        // An empty value resets the list of helpers.
        o.extend(c("credential.helper", OsStr::new("")));
        o.extend(c("maintenance.auto", OsStr::new("false")));
        o.extend(c("gc.auto", OsStr::new("0")));
        if cfg!(windows) {
            o.extend(c("core.longpaths", OsStr::new("true")));
        }
        if let Some(tree) = attr_tree {
            o.push(s(&format!("--attr-source={tree}")));
        }
        o
    }

    /// The parent's environment without any `GIT_*` variable, plus the fixed settings. Only the
    /// repository itself is consulted: no user or system config or attributes, no prompts, no pager,
    /// no lazy fetching and no transport.
    fn environment(&self) -> Vec<(OsString, OsString)> {
        let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
            .filter(|(key, _)| {
                // Case-insensitive: Windows environment names are.
                !key.to_string_lossy()
                    .to_ascii_uppercase()
                    .starts_with("GIT_")
            })
            .collect();
        let fixed: [(&str, &OsStr); 7] = [
            ("GIT_TERMINAL_PROMPT", OsStr::new("0")),
            ("GIT_CONFIG_NOSYSTEM", OsStr::new("1")),
            ("GIT_ATTR_NOSYSTEM", OsStr::new("1")),
            ("GIT_PAGER", OsStr::new("cat")),
            ("GIT_NO_LAZY_FETCH", OsStr::new("1")),
            ("GIT_ALLOW_PROTOCOL", OsStr::new("")),
            ("GIT_CONFIG_GLOBAL", self.private.empty_config.as_os_str()),
        ];
        env.extend(
            fixed
                .iter()
                .map(|(k, v)| (OsString::from(k), v.to_os_string())),
        );
        env
    }

    fn launch(&self, attr_tree: Option<&str>, args: &[&OsStr], dir: &Path) -> GitOutput {
        let mut command = Command::new(&self.executable);
        command
            .args(self.fixed_options(attr_tree))
            .args(args)
            .current_dir(dir)
            .env_clear()
            .envs(self.environment());
        run_bounded(command, self.timeout, "git")
    }
}

/// Runs `command` with no input and both outputs read, for at most `timeout`. After the timeout the
/// program and everything it started are killed and the result is failed and `timed_out`, never an
/// empty answer; so is a run whose pipes a process it started keeps open. `name` is the program's
/// name in the messages added to `err`. Used for git and for the other programs the scan asks
/// (`lsof`, `bb`).
pub(crate) fn run_bounded(mut command: Command, timeout: Duration, name: &str) -> GitOutput {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    ProcessTree::prepare(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            let program = Path::new(command.get_program()).display().to_string();
            return GitOutput::refused(&format!("could not start {program}: {e}"));
        }
    };
    let tree = ProcessTree::attach(&child);
    let out = Drain::start(child.stdout.take());
    let err = Drain::start(child.stderr.take());
    let deadline = Instant::now() + timeout;
    // The program is not reaped until the end, so while it is a zombie its pid and process group
    // id stay taken and killing the group can't reach an unrelated process.
    let drained = match wait_until(&mut child, deadline) {
        Waited::Exited => {
            // It exited, but a process it started may still hold the pipes open: that counts
            // as a timeout too.
            let pipes = deadline.max(Instant::now() + Duration::from_secs(1));
            let drained = out.wait_until(pipes) && err.wait_until(pipes);
            if !drained {
                tree.kill(&mut child);
            }
            drained
        }
        Waited::Running => {
            tree.kill(&mut child);
            let _ = wait_until(&mut child, Instant::now() + Duration::from_secs(5));
            let pipes = Instant::now() + Duration::from_secs(1);
            out.wait_until(pipes);
            err.wait_until(pipes);
            false
        }
        Waited::Unknown => {
            // Can't tell whether it was reaped: kill only the program, never its group.
            let _ = child.kill();
            let pipes = Instant::now() + Duration::from_secs(1);
            out.wait_until(pipes);
            err.wait_until(pipes);
            false
        }
    };
    // Reap it now, unless it is still running (it can't be waited for without blocking).
    let reaped = match wait_until(&mut child, Instant::now()) {
        Waited::Exited => child.wait().ok(),
        Waited::Running | Waited::Unknown => None,
    };
    let exited = if drained { reaped } else { None };
    let mut result = GitOutput {
        status: exited.and_then(|s| s.code()),
        out: out.collected(),
        err: String::from_utf8_lossy(&err.collected()).into_owned(),
        timed_out: !drained,
    };
    match exited {
        None if drained => result
            .err
            .push_str(&format!("{name}'s exit status could not be read\n")),
        None => {
            let secs = timeout.as_secs_f64();
            result
                .err
                .push_str(&format!("{name} timed out after {secs} s\n"));
        }
        Some(status) => {
            if let Some(signal) = killed_by(status) {
                result
                    .err
                    .push_str(&format!("{name} was killed by signal {signal}\n"));
            }
        }
    }
    result
}

/// The guarded value, also after a thread panicked holding it: a map of answers git gave is never
/// half-written by a panic.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The global options at the start of `args` (`-C`, `--git-dir`, `-c` and the like, with their
/// values): they choose the repository, so the object-format check must see them too.
fn repo_options<'a>(args: &[&'a OsStr]) -> Vec<&'a OsStr> {
    const WITH_VALUE: [&str; 6] = [
        "-C",
        "-c",
        "--git-dir",
        "--work-tree",
        "--namespace",
        "--config-env",
    ];
    let mut options = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if !arg.as_encoded_bytes().starts_with(b"-") {
            break;
        }
        options.push(*arg);
        if WITH_VALUE.iter().any(|o| OsStr::new(o) == *arg) {
            match rest.next() {
                Some(value) => options.push(*value),
                None => break,
            }
        }
    }
    options
}

/// Commands that can show a diff, so would run `diff.external` or a `diff=<driver>` command.
const DIFF_COMMANDS: [&str; 10] = [
    "log",
    "show",
    "diff",
    "diff-tree",
    "diff-index",
    "diff-files",
    "whatchanged",
    "reflog",
    "format-patch",
    "range-diff",
];

/// The command, when `args` run one of [`DIFF_COMMANDS`] without `--no-ext-diff` among its
/// options (before any `--`). [`Git::run`] refuses those, so no caller can forget it.
fn missing_no_ext_diff(args: &[&OsStr]) -> Option<String> {
    let mut rest = args[repo_options(args).len()..].iter();
    let command = rest.next()?.to_str()?;
    if !DIFF_COMMANDS.contains(&command) {
        return None;
    }
    let switched_off = rest
        .map(|a| a.as_encoded_bytes())
        .take_while(|a| *a != b"--")
        .any(|a| a == b"--no-ext-diff");
    (!switched_off).then(|| command.to_string())
}

/// The signal that ended the process, if one did.
fn killed_by(status: ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

/// Splits NUL-separated porcelain output into fields; the NUL after the last field is optional.
pub fn nul_fields(out: &[u8]) -> Vec<&[u8]> {
    if out.is_empty() {
        return Vec::new();
    }
    let out = out.strip_suffix(&[0]).unwrap_or(out);
    out.split(|b| *b == 0).collect()
}

/// `git version 2.45.1.windows.1` → `(2, 45, 1)`.
fn parse_version(out: &[u8]) -> Option<(u32, u32, u32)> {
    let text = String::from_utf8_lossy(out);
    let word = text
        .trim()
        .strip_prefix("git version ")?
        .split_whitespace()
        .next()?;
    let mut parts = word.split('.').map(|p| p.parse::<u32>().ok());
    Some((
        parts.next()??,
        parts.next()??,
        parts.next().flatten().unwrap_or(0),
    ))
}

/// The first `git` on `path` whose folder is absolute and not inside `cwd` (which could be a
/// project an agent controls). When `cwd` is a filesystem root (`/`, `C:\`), only the root itself
/// is skipped: everything is inside a root.
fn find_on_path(path: &OsStr, cwd: Option<&Path>) -> Option<PathBuf> {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    let cwd_real = cwd.and_then(|c| fs::canonicalize(c).ok());
    let inside_one = |dir: &Path, cwd: &Path| {
        if cwd.parent().is_none() {
            dir == cwd
        } else {
            dir.starts_with(cwd)
        }
    };
    let inside = |dir: &Path| {
        cwd.is_some_and(|c| inside_one(dir, c))
            || cwd_real.as_deref().is_some_and(|c| inside_one(dir, c))
    };
    std::env::split_paths(path).find_map(|dir| {
        if !dir.is_absolute() {
            return None;
        }
        if inside(&dir) || fs::canonicalize(&dir).is_ok_and(|real| inside(&real)) {
            return None;
        }
        let candidate = dir.join(name);
        is_executable(&candidate).then_some(candidate)
    })
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

enum Waited {
    Exited,
    Running,
    /// The system could not say (which on Unix could mean it was already reaped).
    Unknown,
}

/// Waits for `child` to exit until `deadline`, without reaping it. Looks every millisecond for
/// the first 100 ms (most git runs of a scan take a few milliseconds, and a longer sleep is time
/// the scan only waits), then less and less often, down to every 50 ms.
fn wait_until(child: &mut Child, deadline: Instant) -> Waited {
    let started = Instant::now();
    let mut step = Duration::from_millis(1);
    loop {
        match has_exited(child) {
            Ok(true) => return Waited::Exited,
            Ok(false) => {}
            Err(_) => return Waited::Unknown,
        }
        let now = Instant::now();
        if now >= deadline {
            return Waited::Running;
        }
        thread::sleep(step.min(deadline - now));
        if now - started >= Duration::from_millis(100) {
            step = (step * 2).min(Duration::from_millis(50));
        }
    }
}

/// Unix: `waitid` with `WNOWAIT` sees the exit but leaves the zombie, so its pid and group id
/// can't be reused before `Child::wait` reaps it.
#[cfg(unix)]
fn has_exited(child: &mut Child) -> io::Result<bool> {
    loop {
        // SAFETY: an all-zero siginfo_t is a valid value; waitid only writes into it.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: plain system call on our own unreaped child, with a valid out pointer.
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                child.id() as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            )
        };
        if r == 0 {
            // With WNOHANG and nothing to report, the zeroed siginfo stays zero.
            return Ok(info.si_signo == libc::SIGCHLD);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// Windows: `child` holds the process handle, so the process can't be confused with another.
#[cfg(not(unix))]
fn has_exited(child: &mut Child) -> io::Result<bool> {
    Ok(child.try_wait()?.is_some())
}

/// Everything git starts, so a timeout kills the whole tree, not only git: git leads its own
/// process group on Unix, and sits in a job object on Windows (where Git for Windows'
/// `cmd\git.exe` is a launcher for the real git). On Windows the job also kills whatever is left
/// when the run ends. Not covered on Unix: a descendant that called `setsid` (or otherwise left
/// git's process group).
struct ProcessTree {
    #[cfg(windows)]
    job: Option<windows_sys::Win32::Foundation::HANDLE>,
}

impl ProcessTree {
    fn prepare(command: &mut Command) {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(not(unix))]
        let _ = command;
    }

    #[cfg(not(windows))]
    fn attach(_child: &Child) -> ProcessTree {
        ProcessTree {}
    }

    /// Puts the new process in a job that is killed when closed. A process git starts in the
    /// moment before this call is not in the job (std can't start a process suspended); the run is
    /// still bounded, since the pipe wait is.
    #[cfg(windows)]
    fn attach(child: &Child) -> ProcessTree {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        // SAFETY: plain Win32 calls with a job handle this function owns (closed on failure, else
        // by Drop) and the child's process handle, which is alive while `child` is.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return ProcessTree { job: None };
            }
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if set == 0 || AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) == 0 {
                CloseHandle(job);
                return ProcessTree { job: None };
            }
            ProcessTree { job: Some(job) }
        }
    }

    /// Kills git and everything it started; falls back to git alone.
    fn kill(&self, child: &mut Child) {
        #[cfg(unix)]
        {
            // SAFETY: killpg only sends a signal. git leads its own group and is never reaped before
            // this call, so the group id is still taken by git (alive or a zombie).
            if unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) } == 0 {
                return;
            }
        }
        #[cfg(windows)]
        if let Some(job) = self.job {
            // SAFETY: `job` is a live job handle owned by `self`.
            if unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(job, 1) } != 0 {
                return;
            }
        }
        let _ = child.kill();
    }
}

#[cfg(windows)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        if let Some(job) = self.job {
            // SAFETY: `job` is a live job handle owned by `self`, closed once here.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(job) };
        }
    }
}

/// Reads one pipe to its end on its own thread, so a chatty git can't fill a pipe and hang, and
/// what was read so far is still there if the pipe never closes.
struct Drain {
    data: Arc<Mutex<Vec<u8>>>,
    done: Receiver<()>,
}

impl Drain {
    fn start(pipe: Option<impl Read + Send + 'static>) -> Drain {
        let data = Arc::new(Mutex::new(Vec::new()));
        let (tx, done) = mpsc::channel();
        let sink = Arc::clone(&data);
        thread::spawn(move || {
            if let Some(mut pipe) = pipe {
                let mut buf = [0u8; 64 * 1024];
                loop {
                    match pipe.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => sink.lock().unwrap().extend_from_slice(&buf[..n]),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            }
            let _ = tx.send(());
        });
        Drain { data, done }
    }

    /// True once the pipe was read to its end, false if it is still open at `deadline`.
    fn wait_until(&self, deadline: Instant) -> bool {
        let left = deadline.saturating_duration_since(Instant::now());
        !matches!(self.done.recv_timeout(left), Err(RecvTimeoutError::Timeout))
    }

    fn collected(&self) -> Vec<u8> {
        self.data.lock().map(|d| d.clone()).unwrap_or_default()
    }
}

/// A folder only this process uses, holding the empty file used as git's global config and, on
/// Windows, the empty hooks folder and the program path that does not exist. Removed on drop.
struct PrivateFolder {
    path: PathBuf,
    empty_config: PathBuf,
    hooks: PathBuf,
    no_program: PathBuf,
}

impl PrivateFolder {
    fn new() -> io::Result<PrivateFolder> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir();
        let mut attempt = 0;
        let path = loop {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("aftersweep-{}-{n}-{nanos}", std::process::id()));
            match private_dir_builder().create(&path) {
                Ok(()) => break path,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 100 => attempt += 1,
                Err(e) => return Err(e),
            }
        };
        let folder = PrivateFolder {
            empty_config: path.join("empty-gitconfig"),
            hooks: path.join("hooks"),
            no_program: path.join("no-such-program"),
            path,
        };
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&folder.empty_config)?;
        if cfg!(windows) {
            fs::create_dir(&folder.hooks)?;
        }
        Ok(folder)
    }
}

/// Unix: readable by this user only. Windows: the user's temp folder is already private to them.
fn private_dir_builder() -> fs::DirBuilder {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    }
    #[cfg(not(unix))]
    {
        fs::DirBuilder::new()
    }
}

impl Drop for PrivateFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_git(dir: &Path) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let name = if cfg!(windows) { "git.exe" } else { "git" };
        let path = dir.join(name);
        fs::write(&path, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[test]
    fn find_skips_relative_and_current_folder_path_entries() {
        let temp = tempfile::TempDir::new().unwrap();
        let project = temp.path().join("project");
        fake_git(&project);
        fake_git(&project.join("bin"));
        let outside = fake_git(&temp.path().join("tools"));
        let path = std::env::join_paths([
            PathBuf::from("bin"),
            PathBuf::from("."),
            project.clone(),
            project.join("bin"),
            temp.path().join("tools"),
        ])
        .unwrap();
        assert_eq!(find_on_path(&path, Some(&project)), Some(outside));
        let only_inside = std::env::join_paths([project.clone()]).unwrap();
        assert_eq!(find_on_path(&only_inside, Some(&project)), None);
    }

    #[test]
    fn find_from_a_filesystem_root_skips_only_the_root() {
        let temp = tempfile::TempDir::new().unwrap();
        let tools = fake_git(&temp.path().join("tools"));
        let root = temp.path().ancestors().last().unwrap();
        assert!(root.parent().is_none(), "{root:?}");
        let path = std::env::join_paths([root.to_path_buf(), temp.path().join("tools")]).unwrap();
        assert_eq!(find_on_path(&path, Some(root)), Some(tools));
    }

    #[test]
    fn diff_producing_commands_must_switch_external_diff_off() {
        fn args(list: &[&'static str]) -> Vec<&'static OsStr> {
            list.iter().map(|a| OsStr::new(*a)).collect()
        }
        for refused in [
            &["log", "--name-only", "HEAD"][..],
            &["show", "HEAD"],
            &["diff", "HEAD"],
            &["diff-tree", "-r", "HEAD"],
            &["diff-index", "HEAD"],
            &["diff-files"],
            &["whatchanged"],
            &["reflog", "show"],
            &["-C", "dir", "log", "HEAD"],
            &["log", "HEAD", "--", "--no-ext-diff"],
        ] {
            assert!(missing_no_ext_diff(&args(refused)).is_some(), "{refused:?}");
        }
        for allowed in [
            &["log", "--no-ext-diff", "HEAD"][..],
            &["-c", "x=y", "show", "--no-ext-diff", "HEAD"],
            &["status", "--porcelain=v2"],
            &["ls-files", "-z"],
            &["rev-parse", "--show-toplevel"],
            &["config", "--list"],
        ] {
            assert!(missing_no_ext_diff(&args(allowed)).is_none(), "{allowed:?}");
        }
    }

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version(b"git version 2.53.0\n"), Some((2, 53, 0)));
        assert_eq!(
            parse_version(b"git version 2.39.5 (Apple Git-154)\n"),
            Some((2, 39, 5))
        );
        assert_eq!(
            parse_version(b"git version 2.45.1.windows.1\n"),
            Some((2, 45, 1))
        );
        assert_eq!(parse_version(b"nonsense"), None);
    }
}

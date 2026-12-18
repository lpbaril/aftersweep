//! The one hardened runner for every git command (port of `Git.swift`).
//!
//! Repositories here were made by agents, so their config, hooks and attributes must never run a
//! program during a read: hooks, fsmonitor, filters, textconv, pagers and gpg are switched off on
//! the command line, which beats any repository config. `--attr-source=<empty tree>` means no
//! `.gitattributes` in the folder is read, so no filter or textconv driver can be selected by one
//! (git 2.40+; see [`GitCaps::attr_source`]). `.git/info/attributes` is still read (no option turns it
//! off): callers refuse repositories that have one. Nothing is ever fetched: lazy fetching and every
//! transport are off. Every run has a hard timeout, since an agent can make git block (an include
//! naming a FIFO, say): a run that takes longer is killed and reported as failed, never as an empty
//! answer.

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

/// git's well-known empty tree.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// A git executable plus the private folder its runs use. Cheap to clone; clones share the folder,
/// which is removed when the last one is dropped.
#[derive(Clone)]
pub struct Git {
    executable: PathBuf,
    timeout: Duration,
    private: Arc<PrivateFolder>,
    caps: Arc<OnceLock<GitCaps>>,
}

/// What one git run produced. `status` is `None` when git could not be started or was killed.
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
}

/// What this git can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitCaps {
    /// `(major, minor, patch)` from `git version`; `(0, 0, 0)` when it could not be read.
    pub version: (u32, u32, u32),
    /// False when this git rejects `--attr-source` (older than 2.40). Its runs then go without it,
    /// so a `.gitattributes` in the folder could select a filter: callers must treat every git fact
    /// from such a git as unknown.
    pub attr_source: bool,
}

#[derive(Debug)]
pub enum GitError {
    /// No usable git executable was found.
    NotFound,
    /// The private folder for git's empty config could not be made.
    PrivateFolder(io::Error),
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitError::NotFound => write!(f, "git was not found"),
            GitError::PrivateFolder(e) => {
                write!(f, "could not make a private temp folder for git: {e}")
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

    /// The runner for a specific git executable and timeout (used by `find` and by tests).
    pub fn at(executable: &Path, timeout: Duration) -> Result<Git, GitError> {
        Ok(Git {
            executable: executable.to_path_buf(),
            timeout,
            private: Arc::new(PrivateFolder::new().map_err(GitError::PrivateFolder)?),
            caps: Arc::new(OnceLock::new()),
        })
    }

    /// Test hook: the same runner, reporting `caps` instead of what this git can do. Only what
    /// `caps()` reports changes (and with it whether `run` passes `--attr-source`).
    pub fn with_caps(mut self, caps: GitCaps) -> Git {
        self.caps = Arc::new(OnceLock::from(caps));
        self
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    /// What this git can do; asked once (by running `git version`) and remembered.
    pub fn caps(&self) -> GitCaps {
        *self.caps.get_or_init(|| {
            let dir = &self.private.path;
            let with_attr = self.launch(true, &[OsStr::new("version")], dir);
            let (version_out, attr_source) = if with_attr.ok() {
                (with_attr, true)
            } else {
                (self.launch(false, &[OsStr::new("version")], dir), false)
            };
            let version = if version_out.ok() {
                parse_version(&version_out.out)
            } else {
                None
            };
            GitCaps {
                version: version.unwrap_or((0, 0, 0)),
                attr_source,
            }
        })
    }

    /// Runs git in `dir` with the fixed options and a clean environment. After the timeout git is
    /// killed and the result is failed and `timed_out`, with "git timed out" in `err`.
    pub fn run(&self, args: &[&OsStr], dir: &Path) -> GitOutput {
        let attr_source = self.caps().attr_source;
        self.launch(attr_source, args, dir)
    }

    /// Options that come before every command. Command-line `-c` beats the repository's own config.
    /// `status.showUntrackedFiles=all` and `core.excludesFile=/dev/null` keep repo settings from
    /// hiding new files. Order as in `Git.swift`, plus `protocol.allow=never` (and `core.longpaths`
    /// on Windows).
    fn fixed_options(&self, attr_source: bool) -> Vec<OsString> {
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
        if cfg!(windows) {
            o.extend(c("core.longpaths", OsStr::new("true")));
        }
        if attr_source {
            o.push(s(&format!("--attr-source={EMPTY_TREE}")));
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

    fn launch(&self, attr_source: bool, args: &[&OsStr], dir: &Path) -> GitOutput {
        let mut command = Command::new(&self.executable);
        command
            .args(self.fixed_options(attr_source))
            .args(args)
            .current_dir(dir)
            .env_clear()
            .envs(self.environment())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => {
                return GitOutput {
                    status: None,
                    out: Vec::new(),
                    err: format!("could not start {}: {e}\n", self.executable.display()),
                    timed_out: false,
                };
            }
        };
        let out = Drain::start(child.stdout.take());
        let err = Drain::start(child.stderr.take());
        let deadline = Instant::now() + self.timeout;
        let exited = match wait_until(&mut child, deadline) {
            Some(status) => {
                // It exited, but a child it started may still hold the pipes open: that counts as a
                // timeout too.
                let pipes = deadline.max(Instant::now() + Duration::from_secs(1));
                let drained = out.wait_until(pipes) && err.wait_until(pipes);
                drained.then_some(status)
            }
            None => {
                let _ = child.kill();
                let _ = wait_until(&mut child, Instant::now() + Duration::from_secs(5));
                let pipes = Instant::now() + Duration::from_secs(1);
                out.wait_until(pipes);
                err.wait_until(pipes);
                None
            }
        };
        let mut result = GitOutput {
            status: exited.and_then(|s| s.code()),
            out: out.collected(),
            err: String::from_utf8_lossy(&err.collected()).into_owned(),
            timed_out: exited.is_none(),
        };
        if result.timed_out {
            result.status = None;
            let secs = self.timeout.as_secs_f64();
            result
                .err
                .push_str(&format!("git timed out after {secs} s\n"));
        }
        result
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
/// project an agent controls).
fn find_on_path(path: &OsStr, cwd: Option<&Path>) -> Option<PathBuf> {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    let cwd_real = cwd.and_then(|c| fs::canonicalize(c).ok());
    std::env::split_paths(path).find_map(|dir| {
        if !dir.is_absolute() {
            return None;
        }
        let inside = |d: &Path| {
            cwd.is_some_and(|c| d.starts_with(c))
                || cwd_real.as_deref().is_some_and(|c| d.starts_with(c))
        };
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

/// Waits for `child` to exit until `deadline`; `None` if it is still running (or can't be asked).
fn wait_until(child: &mut Child, deadline: Instant) -> Option<ExitStatus> {
    let mut step = Duration::from_millis(1);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        thread::sleep(step.min(deadline - now));
        step = (step * 2).min(Duration::from_millis(50));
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

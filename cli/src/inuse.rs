//! Whether something is working in an item now (design rule 9; port of `liveProcessDirectories`,
//! `processDirectories`, `inUse` and `recentlyChanged` in `AgentLeftovers.swift`). Only reads.
//!
//! An item is in use when a process works in it (its working folder is the item or inside it),
//! git holds a lock in the item's real admin folder, it changed within the last 24 hours, or (on
//! Windows) the Restart Manager finds a file directly under it open. It is idle only when every
//! check that applies on this system ran and found nothing: anything that can't be checked makes
//! it unknown, never idle.

use crate::clock::Clock;
use crate::detect::REGENERABLE_NAMES;
use crate::detect::roots::join_rel;
use crate::git::run_bounded;
use crate::model::{InUse, Problem, codes};
use crate::paths::{self, Identity};
use crate::protect::NESTED_SEARCH_ENTRIES;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

/// Changed within this long before now: in use.
pub const IN_USE_WINDOW: Duration = Duration::from_secs(24 * 60 * 60);

/// Where macOS keeps `lsof`, and how long it may take (as Swift).
pub const LSOF: &str = "/usr/sbin/lsof";
pub const LSOF_TIMEOUT: Duration = Duration::from_secs(30);

/// Lock files agents keep inside the folders they work in, relative to the item. Swift lists none;
/// git's own `index.lock` is read from the real admin folder (see [`in_use`]).
pub const AGENT_LOCK_FILES: &[&str] = &[];

/// At most this many files directly under an item are asked about (Windows Restart Manager); an
/// item with more can't be shown idle that way.
pub const MAX_OPEN_FILE_CHECKS: usize = 1000;

/// The working folders of the running processes, or why they can't be known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessDirs {
    Known(Vec<PathBuf>),
    /// Listed, but some folders' names couldn't be read back from `lsof`'s text (shown escaped):
    /// an item none of `dirs` is in may still have one of these processes in it.
    Partial {
        dirs: Vec<PathBuf>,
        unreadable: Vec<String>,
    },
    Unknown(String),
}

/// At most this many readings of one `lsof` name are tried (each `^` that may stand for a control
/// character starts another); a name with more can't be read back.
const MAX_LSOF_READINGS: usize = 64;

/// The working folders of this user's processes on this system, plus scan-level problems for
/// single processes that couldn't be read (Linux). macOS: `lsof`; Linux: `/proc/<pid>/cwd` of the
/// processes this user owns; Windows: none (a process sitting in a folder can't be seen there; the
/// Restart Manager, git's locks and the 24-hour rule are used instead, see [`in_use`]).
pub fn process_dirs() -> (ProcessDirs, Vec<Problem>) {
    #[cfg(target_os = "macos")]
    {
        (lsof_dirs(Path::new(LSOF), LSOF_TIMEOUT), Vec::new())
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: geteuid has no preconditions and can't fail.
        let uid = unsafe { libc::geteuid() };
        proc_dirs(Path::new("/proc"), uid)
    }
    #[cfg(windows)]
    {
        (ProcessDirs::Known(Vec::new()), Vec::new())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        (
            ProcessDirs::Unknown("processes can't be listed on this system".to_string()),
            Vec::new(),
        )
    }
}

/// `lsof -a -d cwd -Fn` (as Swift, with `LC_ALL=C`): the `n` lines are the working folders, with
/// lsof's escapes read back (`lsof_readings`). Unknown when it couldn't start, failed, took
/// longer than `timeout` (then it is killed with everything it started) or listed nothing (lsof
/// itself has a working folder, so none means it didn't work). A name that can't be read back
/// makes the result [`ProcessDirs::Partial`].
pub fn lsof_dirs(lsof: &Path, timeout: Duration) -> ProcessDirs {
    let mut command = Command::new(lsof);
    command.args(["-a", "-d", "cwd", "-Fn"]).env("LC_ALL", "C");
    let out = run_bounded(command, timeout, "lsof");
    if !out.ok() {
        let why = out.err.lines().last().unwrap_or("").trim().to_string();
        let why = match (why.is_empty(), out.status) {
            (false, _) => why,
            (true, Some(code)) => format!("exit status {code}"),
            (true, None) => "it did not finish".to_string(),
        };
        return ProcessDirs::Unknown(format!("lsof failed: {why}"));
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    for name in out
        .out
        .split(|b| *b == b'\n')
        .filter_map(|line| line.strip_prefix(b"n"))
        .filter(|name| !name.is_empty())
    {
        match lsof_readings(name) {
            Some(readings) => dirs.extend(readings.iter().map(|r| path_from_bytes(r))),
            None => unreadable.push(paths::display(&path_from_bytes(name))),
        }
    }
    if dirs.is_empty() && unreadable.is_empty() {
        return ProcessDirs::Unknown("lsof listed no process".to_string());
    }
    dirs.sort();
    dirs.dedup();
    if unreadable.is_empty() {
        ProcessDirs::Known(dirs)
    } else {
        unreadable.sort();
        unreadable.dedup();
        ProcessDirs::Partial { dirs, unreadable }
    }
}

/// The names one `lsof` name can stand for. lsof (with `LC_ALL=C`) prints `\\` for `\`, `\n`,
/// `\t`, `\r`, `\b` and `\f` for those characters, `\xNN` for every other byte it won't print
/// (0x7f, and from 0x80 but 0xff), `^@` to `^_` for the other control characters and `^?` for 0xff
/// (`safepup` in lsof's `lib/misc.c`), but a literal `^` as itself. So `^c` is either that byte
/// (and decoding goes on after `c`) or a literal `^` (and decoding goes on at `c`, which may start
/// an escape: `^\\` is `^` and `\`). Every reading is followed to the end; one that meets an
/// escape lsof doesn't write is not a reading. `None` when no reading is left, or there would be
/// more than [`MAX_LSOF_READINGS`].
fn lsof_readings(text: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut readings = Vec::new();
    let mut started = 1;
    let mut pending: Vec<(usize, Vec<u8>)> = vec![(0, Vec::new())];
    'reading: while let Some((mut i, mut bytes)) = pending.pop() {
        while i < text.len() {
            match text[i] {
                b'\\' => {
                    let escaped = match text.get(i + 1) {
                        Some(b'\\') => Some((b'\\', 2)),
                        Some(b'n') => Some((b'\n', 2)),
                        Some(b't') => Some((b'\t', 2)),
                        Some(b'r') => Some((b'\r', 2)),
                        Some(b'b') => Some((0x08, 2)),
                        Some(b'f') => Some((0x0c, 2)),
                        Some(b'x') => text
                            .get(i + 2..i + 4)
                            .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))
                            .and_then(|hex| std::str::from_utf8(hex).ok())
                            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                            .map(|byte| (byte, 4)),
                        _ => None,
                    };
                    let Some((byte, used)) = escaped else {
                        // lsof never writes this: not a reading.
                        continue 'reading;
                    };
                    bytes.push(byte);
                    i += used;
                }
                b'^' if text
                    .get(i + 1)
                    .is_some_and(|c| (b'@'..=b'_').contains(c) || *c == b'?') =>
                {
                    started += 1;
                    if started > MAX_LSOF_READINGS {
                        return None;
                    }
                    let c = text[i + 1];
                    let mut control = bytes.clone();
                    control.push(if c == b'?' { 0xff } else { c - 0x40 });
                    pending.push((i + 2, control));
                    bytes.push(b'^');
                    i += 1;
                }
                byte => {
                    bytes.push(byte);
                    i += 1;
                }
            }
        }
        readings.push(bytes);
    }
    if readings.is_empty() {
        None
    } else {
        Some(readings)
    }
}

/// The working folders of the processes `uid` owns, from a `/proc`-like folder (`proc_root` is
/// injectable for tests). A process that ended while listing is ignored; one whose working folder
/// can't be read for another reason is a problem naming its pid, unless it is one of the login
/// services every login has (`login_service`). Unknown when `proc_root` can't be listed, or no
/// process could be read.
#[cfg(unix)]
pub fn proc_dirs(proc_root: &Path, uid: u32) -> (ProcessDirs, Vec<Problem>) {
    use std::os::unix::fs::MetadataExt;
    let mut problems = Vec::new();
    let entries = match fs::read_dir(proc_root) {
        Ok(entries) => entries,
        Err(e) => {
            let why = format!("{} could not be listed: {e}", paths::display(proc_root));
            return (ProcessDirs::Unknown(why), problems);
        }
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                let why = format!("{} could not be listed: {e}", paths::display(proc_root));
                return (ProcessDirs::Unknown(why), problems);
            }
        };
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        let unreadable = |what: &str, e: &io::Error| {
            Problem::new(
                codes::PROCESS_UNREADABLE,
                format!(
                    "the working folder of process {pid} could not be read ({what}: {e}); items \
                     it may be working in are not known to be in use"
                ),
            )
        };
        match fs::symlink_metadata(entry.path()) {
            Ok(meta) if meta.uid() != uid => continue,
            Ok(_) => {}
            Err(e) if vanished(&e) => continue,
            Err(e) => {
                problems.push(unreadable("owner", &e));
                continue;
            }
        }
        match fs::read_link(entry.path().join("cwd")) {
            Ok(cwd) => dirs.push(cwd),
            Err(e) if vanished(&e) => {}
            Err(_) if login_service(proc_root, pid, uid) => {}
            Err(e) => problems.push(unreadable("cwd", &e)),
        }
    }
    if dirs.is_empty() {
        let why = format!(
            "no process's working folder could be read in {}",
            paths::display(proc_root)
        );
        return (ProcessDirs::Unknown(why), problems);
    }
    dirs.sort();
    dirs.dedup();
    (ProcessDirs::Known(dirs), problems)
}

/// Whether `pid` (a process of `uid` whose working folder can't be read) is a service that comes
/// with the login itself. Linux hides these processes' folders even from their owner, and they
/// never work in a project:
///
/// - `systemd --user` and its helper `(sd-pam)`: alone in the user manager's own control group,
///   `…/user@<uid>.service/init.scope` (everything the manager starts is in another one);
/// - the unprivileged half of an ssh login: `sshd-session` (`sshd` before OpenSSH 9.8), started by
///   the ssh server's half that runs as root.
///
/// A name alone proves nothing. When any of this can't be read or doesn't fit, the answer is no
/// and the process is reported.
#[cfg(unix)]
fn login_service(proc_root: &Path, pid: &str, uid: u32) -> bool {
    let read = |pid: &str, file: &str| fs::read_to_string(proc_root.join(pid).join(file)).ok();
    let ssh = |name: &str| matches!(name, "sshd-session" | "sshd");
    let Some(name) = read(pid, "comm") else {
        return false;
    };
    match name.trim_end_matches('\n') {
        "systemd" | "(sd-pam)" => {
            let manager = format!("/user@{uid}.service/init.scope");
            read(pid, "cgroup").is_some_and(|groups| {
                // `<id>:<controllers>:<path>`: systemd's own hierarchy is `0::` (cgroup v2) or
                // `name=systemd` (v1).
                groups.lines().any(|line| {
                    let mut parts = line.splitn(3, ':').skip(1);
                    matches!(parts.next(), Some("" | "name=systemd"))
                        && parts.next().is_some_and(|path| path.ends_with(&manager))
                })
            })
        }
        name if ssh(name) => {
            let field = |status: &str, key: &str, column: usize| {
                let line = status.lines().find_map(|line| line.strip_prefix(key))?;
                line.split_whitespace().nth(column).map(str::to_string)
            };
            let Some(parent) = read(pid, "status").and_then(|s| field(&s, "PPid:", 0)) else {
                return false;
            };
            // The second `Uid:` column is the effective user.
            read(&parent, "status").and_then(|s| field(&s, "Uid:", 1)) == Some("0".to_string())
                && read(&parent, "comm").is_some_and(|name| ssh(name.trim_end_matches('\n')))
        }
        _ => false,
    }
}

/// A process that ended: its `/proc` entry is gone (`ENOENT`) or no longer has one (`ESRCH`).
#[cfg(unix)]
fn vanished(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH)
}

/// Whether something is working in the item at `path` (with links resolved): `Yes` when any check
/// says so; otherwise `Unknown` (with every reason) when any check couldn't run; `No` only when
/// every check ran and found nothing.
///
/// - `git_admin`: the folder where git keeps the item's index (a linked worktree's
///   `<common>/worktrees/<id>`, a main checkout's or clone's git folder): an `index.lock` there is
///   in use, and a folder that can't be read is unknown. `None` for items without one.
/// - The agents' own lock files ([`AGENT_LOCK_FILES`]) inside the item.
/// - `dirs`: a process working in the item or anywhere inside it, matched by identity.
/// - Windows: a file directly under the item open in any process (Restart Manager).
/// - A change within [`IN_USE_WINDOW`] of `clock`, by Swift's walk (see [`ChangeWalk`]): build
///   output directly in the item and git's internals other than `index`, `HEAD`, `logs/HEAD` and
///   `FETCH_HEAD` don't count. A walk that couldn't go everywhere can show the item in use, never
///   idle.
pub fn in_use(
    path: &Path,
    dirs: &ProcessDirs,
    clock: &dyn Clock,
    git_admin: Option<&Path>,
) -> InUse {
    in_use_with(path, dirs, clock, git_admin, ChangeWalk::default())
}

/// How the change-time walk goes over an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeWalk {
    /// Entries looked at before the walk stops (then it can't show the item idle).
    pub max_entries: usize,
    /// The item is build output: folders in it named like build output are walked too (they are
    /// skipped only directly in a checkout).
    pub build_output: bool,
}

impl Default for ChangeWalk {
    fn default() -> ChangeWalk {
        ChangeWalk {
            max_entries: NESTED_SEARCH_ENTRIES,
            build_output: false,
        }
    }
}

/// [`in_use`], with the change-time walk set by `walk`.
pub fn in_use_with(
    path: &Path,
    dirs: &ProcessDirs,
    clock: &dyn Clock,
    git_admin: Option<&Path>,
    walk: ChangeWalk,
) -> InUse {
    in_use_given(path, dirs, clock, git_admin, walk, None)
}

/// [`in_use_with`], given the change-time walk's outcome when a walk over the item already ran it
/// ([`ChangeWalker`], with the same `walk`).
pub(crate) fn in_use_given(
    path: &Path,
    dirs: &ProcessDirs,
    clock: &dyn Clock,
    git_admin: Option<&Path>,
    walk: ChangeWalk,
    changed: Option<Result<Option<String>, String>>,
) -> InUse {
    let mut unknown: Vec<String> = Vec::new();
    let mut check = |result: Result<Option<String>, String>| -> Option<InUse> {
        match result {
            Ok(Some(why)) => Some(InUse::Yes { why }),
            Ok(None) => None,
            Err(why) => {
                unknown.push(why);
                None
            }
        }
    };
    if let Some(admin) = git_admin
        && let Some(yes) = check(git_lock(admin))
    {
        return yes;
    }
    for name in AGENT_LOCK_FILES {
        let lock = path.join(name);
        let found = match fs::symlink_metadata(&lock) {
            Ok(_) => Ok(Some(format!("{} is present", paths::display(&lock)))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{} could not be read: {e}", paths::display(&lock))),
        };
        if let Some(yes) = check(found) {
            return yes;
        }
    }
    if let Some(yes) = check(process_inside(path, dirs)) {
        return yes;
    }
    #[cfg(windows)]
    if let Some(yes) = check(open_files::open_file_under(path)) {
        return yes;
    }
    let changed = changed.unwrap_or_else(|| changed_recently(path, clock.now(), walk));
    if let Some(yes) = check(changed) {
        return yes;
    }
    if unknown.is_empty() {
        InUse::No
    } else {
        InUse::Unknown {
            why: unknown.join("; "),
        }
    }
}

/// The problem an item carries when `state` is unknown.
pub fn unknown_problem(state: &InUse) -> Option<Problem> {
    match state {
        InUse::Unknown { why } => Some(Problem::new(
            codes::IN_USE_UNKNOWN,
            format!("whether something is working in it is unknown ({why}); ask the user"),
        )),
        _ => None,
    }
}

/// `index.lock` in git's admin folder for the item.
fn git_lock(admin: &Path) -> Result<Option<String>, String> {
    let unreadable = |e: &dyn std::fmt::Display| {
        format!(
            "git's admin folder {} could not be read ({e})",
            paths::display(admin)
        )
    };
    match fs::symlink_metadata(admin) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(unreadable(&"not a folder")),
        Err(e) => return Err(unreadable(&e)),
    }
    fs::read_dir(admin).map_err(|e| unreadable(&e))?;
    let lock = admin.join("index.lock");
    match fs::symlink_metadata(&lock) {
        Ok(_) => Ok(Some(format!(
            "git is changing it ({} is present)",
            paths::display(&lock)
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{} could not be read ({e})", paths::display(&lock))),
    }
}

/// A process whose working folder is `path` (links resolved) or inside it: by path components
/// first, then with the folder's links resolved and its ancestors compared by identity (so a
/// spelling through a link, or in another case, still matches).
fn process_inside(path: &Path, dirs: &ProcessDirs) -> Result<Option<String>, String> {
    let (dirs, unreadable) = match dirs {
        ProcessDirs::Known(dirs) => (dirs, &[][..]),
        ProcessDirs::Partial { dirs, unreadable } => (dirs, &unreadable[..]),
        ProcessDirs::Unknown(why) => return Err(format!("processes could not be listed: {why}")),
    };
    let found = |dir: &Path| {
        Ok(Some(format!(
            "a process is working in {}",
            paths::display(dir)
        )))
    };
    if let Some(dir) = dirs.iter().find(|d| d.starts_with(path)) {
        return found(dir);
    }
    let id = Identity::of(path).map_err(|e| {
        format!(
            "{} could not be identified to compare with the processes' folders ({e})",
            paths::display(path)
        )
    })?;
    for dir in dirs {
        // With links resolved, so a folder spelled through a link to the item counts; one that
        // can't be resolved is compared as it is.
        let real = paths::resolve(dir).unwrap_or_else(|_| dir.clone());
        if real.starts_with(path)
            || real
                .ancestors()
                .any(|a| Identity::of(a).is_ok_and(|other| other == id))
        {
            return found(dir);
        }
    }
    if !unreadable.is_empty() {
        return Err(format!(
            "lsof printed working folders whose names can't be read back: {}",
            unreadable.join(", ")
        ));
    }
    Ok(None)
}

/// A change within [`IN_USE_WINDOW`] before `now`, by Swift's change-time walk over `path`
/// (`repoIdleSince`, applied to the item): the item itself and everything in it, except entries
/// named like build output directly in it (unless it is build output itself), and of a `.git`
/// folder directly in it only [`GIT_FILES`]. Links are not followed. The walk stops at the first
/// recent change; a folder on another volume (its own entry counts), an entry that can't be read,
/// or reaching `walk.max_entries` leaves it incomplete, which can't show the item idle.
fn changed_recently(
    path: &Path,
    now: SystemTime,
    options: ChangeWalk,
) -> Result<Option<String>, String> {
    let mut walk = ChangeWalker::new(now, options);
    paths::walk_together(path, &mut [&mut walk]);
    walk.outcome()
}

/// The files of a `.git` folder that change on commit, checkout, staging and fetch (Swift's
/// `repoIdleSince`); the rest of git's internals don't count.
const GIT_FILES: [&str; 4] = ["index", "HEAD", "logs/HEAD", "FETCH_HEAD"];

/// One change-time walk ([`changed_recently`]), to run alone or with others
/// ([`paths::walk_together`]): what counts as recent, and what couldn't be walked.
pub(crate) struct ChangeWalker {
    /// Changed after this: recent (`None`: everything is).
    limit: Option<SystemTime>,
    options: ChangeWalk,
    seen: usize,
    missed: usize,
    first_missed: Option<String>,
    found: Option<PathBuf>,
    volume: u64,
}

impl ChangeWalker {
    /// A walk for changes within [`IN_USE_WINDOW`] before `now`.
    pub(crate) fn new(now: SystemTime, options: ChangeWalk) -> ChangeWalker {
        ChangeWalker {
            limit: now.checked_sub(IN_USE_WINDOW),
            options,
            seen: 0,
            missed: 0,
            first_missed: None,
            found: None,
            volume: 0,
        }
    }

    /// What [`changed_recently`] says: the first recent change, else whether the walk went
    /// everywhere.
    pub(crate) fn outcome(self) -> Result<Option<String>, String> {
        if let Some(recent) = self.found {
            return Ok(Some(format!(
                "it changed within the last 24 hours ({})",
                paths::display(&recent)
            )));
        }
        match self.first_missed {
            Some(first) => Err(format!(
                "its change time could not be read completely ({} parts not walked; first: {first})",
                self.missed
            )),
            None => Ok(None),
        }
    }

    fn miss(&mut self, what: String) {
        self.missed += 1;
        if self.first_missed.is_none() {
            self.first_missed = Some(what);
        }
    }

    /// True when `meta` (of `path`) changed recently; a change time that can't be read is missed.
    fn recent(&mut self, path: &Path, meta: &fs::Metadata) -> bool {
        match meta.modified() {
            Ok(time) => self.limit.is_none_or(|limit| time > limit),
            Err(e) => {
                self.miss(format!("{} ({e})", paths::display(path)));
                false
            }
        }
    }

    /// True for a folder that is not a link or reparse point; one that can't be told is missed.
    /// `meta` is the folder's own `symlink_metadata`, which on Unix already says it; Windows asks
    /// the folder again, as the walk alone always did.
    fn can_enter(&mut self, dir: &Path, meta: &fs::Metadata) -> bool {
        let link = if cfg!(unix) {
            Ok(paths::link_or_reparse(meta))
        } else {
            paths::is_link_or_reparse(dir)
        };
        match link {
            Ok(link) => !link,
            Err(e) => {
                self.miss(format!("{} ({e})", paths::display(dir)));
                false
            }
        }
    }
}

impl paths::Walk for ChangeWalker {
    fn start(&mut self, root: &paths::Seen) -> Option<paths::DirState> {
        let path = root.path();
        let meta = match root.meta() {
            Ok(meta) => meta,
            Err(e) => {
                self.miss(format!("{} ({e})", paths::display(path)));
                return None;
            }
        };
        if self.recent(path, meta) {
            self.found = Some(path.to_path_buf());
            return None;
        }
        if !meta.is_dir() || !self.can_enter(path, meta) {
            return None;
        }
        self.volume = volume_of(meta);
        Some(paths::DirState::top())
    }

    fn unlistable(&mut self, dir: &Path, _state: &paths::DirState, error: &io::Error) {
        self.miss(format!("{} ({error})", paths::display(dir)));
    }

    fn entry(
        &mut self,
        dir: &Path,
        state: &paths::DirState,
        entry: Result<&paths::Seen, &io::Error>,
    ) -> paths::Step {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                self.miss(format!("{} ({e})", paths::display(dir)));
                return paths::Step::Break;
            }
        };
        self.seen += 1;
        if self.seen > self.options.max_entries {
            let max = self.options.max_entries;
            self.miss(format!("the walk stopped after {max} entries"));
            return paths::Step::Stop;
        }
        let top = state.depth == 0;
        let child = entry.path();
        let name = entry.name();
        if top && !self.options.build_output && is_regenerable_name(name) {
            return paths::Step::Next;
        }
        // Its own `symlink_metadata`: on Unix that is the listing's lstat, read once for every
        // walk; on Windows the listing's record can hold stale times, so the entry is asked.
        let asked;
        let meta = if cfg!(unix) {
            entry.meta()
        } else {
            asked = fs::symlink_metadata(child);
            &asked
        };
        let meta = match meta {
            Ok(meta) => meta,
            Err(e) => {
                self.miss(format!("{} ({e})", paths::display(child)));
                return paths::Step::Next;
            }
        };
        if top && name == ".git" && meta.is_dir() {
            for file in GIT_FILES {
                let inner = join_rel(child, file);
                match fs::symlink_metadata(&inner) {
                    Ok(meta) if self.recent(&inner, &meta) => {
                        self.found = Some(inner);
                        return paths::Step::Stop;
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => self.miss(format!("{} ({e})", paths::display(&inner))),
                }
            }
            return paths::Step::Next;
        }
        if self.recent(child, meta) {
            self.found = Some(child.to_path_buf());
            return paths::Step::Stop;
        }
        if meta.is_dir() && self.can_enter(child, meta) {
            if volume_of(meta) == self.volume {
                return paths::Step::Enter(state.below());
            }
            self.miss(format!("{} is on another volume", paths::display(child)));
        }
        paths::Step::Next
    }
}

/// The volume an entry is on, where the system says it cheaply (Unix device); Windows volume
/// mount points are reparse points, which the walk doesn't enter anyway.
fn volume_of(meta: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.dev()
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0
    }
}

fn is_regenerable_name(name: &std::ffi::OsStr) -> bool {
    REGENERABLE_NAMES
        .iter()
        .any(|r| r.as_bytes() == name.as_encoded_bytes())
}

/// A process path printed as bytes (Unix keeps them; elsewhere UTF-8).
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// Files open in other processes, through the Restart Manager (Windows only).
#[cfg(windows)]
mod open_files {
    use super::MAX_OPEN_FILE_CHECKS;
    use crate::paths;
    use std::fs;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::System::RestartManager::{
        CCH_RM_SESSION_KEY, RmEndSession, RmGetList, RmRegisterResources, RmStartSession,
    };

    /// A file directly under `path` that some process has open. The files are asked about in one
    /// Restart Manager session; more than [`MAX_OPEN_FILE_CHECKS`] can't be asked about, and a
    /// session that fails is unknown.
    pub(super) fn open_file_under(path: &Path) -> Result<Option<String>, String> {
        let mut files = Vec::new();
        let entries = fs::read_dir(path).map_err(|e| {
            format!(
                "{} could not be listed for open files ({e})",
                paths::display(path)
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| {
                format!(
                    "{} could not be listed for open files ({e})",
                    paths::display(path)
                )
            })?;
            let meta = entry.metadata().map_err(|e| {
                format!(
                    "{} could not be read for open files ({e})",
                    paths::display(&entry.path())
                )
            })?;
            if meta.is_file() {
                files.push(entry.path());
            }
        }
        if files.is_empty() {
            return Ok(None);
        }
        if files.len() > MAX_OPEN_FILE_CHECKS {
            return Err(format!(
                "it has {} files at its top, more than the {MAX_OPEN_FILE_CHECKS} that can be \
                 checked for open handles",
                files.len()
            ));
        }
        let wide: Vec<Vec<u16>> = files
            .iter()
            .map(|f| f.as_os_str().encode_wide().chain(Some(0)).collect())
            .collect();
        let names: Vec<*const u16> = wide.iter().map(|w| w.as_ptr()).collect();
        let failed = |what: &str, code: u32| {
            format!(
                "the Restart Manager could not check its open files ({what} failed: error {code})"
            )
        };
        let mut session = 0u32;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        // SAFETY: the out pointers are valid for the call; the key buffer has the documented size.
        let started = unsafe { RmStartSession(&mut session, 0, key.as_mut_ptr()) };
        if started != ERROR_SUCCESS {
            return Err(failed("RmStartSession", started));
        }
        let result = (|| {
            // SAFETY: `names` holds `names.len()` pointers to NUL-terminated strings in `wide`,
            // which outlives the session.
            let registered = unsafe {
                RmRegisterResources(
                    session,
                    names.len() as u32,
                    names.as_ptr(),
                    0,
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                )
            };
            if registered != ERROR_SUCCESS {
                return Err(failed("RmRegisterResources", registered));
            }
            let mut needed = 0u32;
            let mut count = 0u32;
            let mut reasons = 0u32;
            // SAFETY: with a count of 0 and no array, RmGetList only writes the counts and reasons.
            let listed = unsafe {
                RmGetList(
                    session,
                    &mut needed,
                    &mut count,
                    std::ptr::null_mut(),
                    &mut reasons,
                )
            };
            match listed {
                ERROR_SUCCESS if needed == 0 => Ok(None),
                ERROR_SUCCESS | ERROR_MORE_DATA => Ok(Some(format!(
                    "{needed} process(es) have files at its top open"
                ))),
                code => Err(failed("RmGetList", code)),
            }
        })();
        // SAFETY: ends the session this function started.
        unsafe { RmEndSession(session) };
        result
    }
}

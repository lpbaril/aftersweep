//! Protected project data (port of `ProjectDataGuard.swift`; design rule 6). A project's own files
//! (`.gitignore`, READMEs, agent notes, `eval/` and `docs/` notes) can name data that lives outside
//! git: recordings, consent forms. Every path they name is protected, and so is every candidate
//! that is, is inside, or holds one. Candidates are also refused for what they hold: a nested
//! repository, a submodule or gitlink, a clone serving worktrees elsewhere. A check that can't
//! finish adds `cannot_check`: the candidate stays listed and needs a person (Ruling R19b).
//! Nothing here changes anything; docs are only read, with Swift's limits.

use crate::detect::{git_failed, path_from_git, read_small_file, run};
use crate::git::{Git, nul_fields};
use crate::model::{Kind, Leftover, Problem, Protected, codes};
use crate::paths::{self, Identity, Visit};
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

/// Files read per project (`maxFilesPerProject`, `ProjectDataGuard.swift` line 9).
pub const MAX_FILES_PER_PROJECT: usize = 200;
/// Bytes read from the start of each file (`maxBytesPerFile`, line 10).
pub const MAX_BYTES_PER_FILE: u64 = 512 * 1024;
/// Markdown files collected under `eval/` or `docs/` before the walk stops (line 143).
const MAX_MARKDOWN_FILES: usize = 5_000;
/// Folders the Markdown walk never enters, besides hidden ones (line 11).
const SKIPPED_DIRECTORIES: [&str; 6] = ["node_modules", ".git", "target", "build", "dist", ".venv"];
/// How many levels below a candidate's top the search for nested repositories goes. A folder
/// deeper than that is not searched: the candidate can't be checked (`cannot_check`).
pub const NESTED_SEARCH_DEPTH: usize = 64;
/// How many entries the search inside one candidate looks at before it stops (`cannot_check`).
/// Far above Swift's largest walk limit (5,000 Markdown files), so that ordinary build output
/// (a large `node_modules` holds a few hundred thousand entries) is searched to the end.
pub const NESTED_SEARCH_ENTRIES: usize = 2_000_000;
/// How many links in a row are followed to where a link to nothing points (as the systems' own
/// limits, about 40). A longer chain can't be told: `cannot_check`.
pub const MAX_LINK_HOPS: usize = 40;

/// How far the search inside a candidate goes before it stops with `cannot_check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchLimits {
    /// Entries looked at ([`NESTED_SEARCH_ENTRIES`]).
    pub entries: usize,
    /// Links in a row followed for a link to nothing ([`MAX_LINK_HOPS`]).
    pub link_hops: usize,
}

impl Default for SearchLimits {
    fn default() -> SearchLimits {
        SearchLimits {
            entries: NESTED_SEARCH_ENTRIES,
            link_hops: MAX_LINK_HOPS,
        }
    }
}
/// The longest quoted path looked for (characters) before its quote counts as not closed.
const MAX_QUOTED: usize = 4096;

/// The paths a set of projects' own files name, and the files that name each.
#[derive(Debug)]
pub struct ProjectDataGuard {
    entries: Vec<Entry>,
    listing: Vec<Protected>,
    problems: Vec<Problem>,
    /// Main checkouts some of whose files couldn't be read, with the first such problem.
    unread: Vec<(PathBuf, Option<Identity>, Problem)>,
}

#[derive(Debug)]
struct Entry {
    key: Key,
    named: Vec<NamedBy>,
}

/// A file (relative to `project`) that names a path.
#[derive(Debug, Clone)]
struct NamedBy {
    project: PathBuf,
    project_id: Option<Identity>,
    file: PathBuf,
}

/// What the guard says about one path.
#[derive(Debug, Default)]
pub(crate) struct Matched {
    /// The files naming what the path is, is inside or holds (after R22), absolute.
    pub named_in: Vec<PathBuf>,
    /// Indexes of the named paths the path is, is inside or holds through at least one file
    /// R22 leaves (the ones that protect it).
    pub touched: Vec<usize>,
}

impl ProjectDataGuard {
    /// Reads every project's files and collects the paths they name. `home` is where `~/…`,
    /// `<home>/…`, `$HOME/…` and `%USERPROFILE%\…` point (with links resolved). What couldn't be
    /// read is in [`problems`](ProjectDataGuard::problems).
    pub fn read(home: &Path, projects: &[PathBuf]) -> ProjectDataGuard {
        let mut problems = Vec::new();
        let mut unread = Vec::new();
        let home = paths::resolve(home).unwrap_or_else(|_| home.to_path_buf());
        let mut order: Vec<PathBuf> = Vec::new();
        let mut by: HashMap<PathBuf, Vec<NamedBy>> = HashMap::new();
        for project in projects {
            let owner = paths::resolve(project).unwrap_or_else(|_| project.clone());
            let project_id = Identity::of(&owner).ok();
            let before = problems.len();
            let texts = project_texts(&owner, &mut problems);
            if let Some(first) = problems.get(before) {
                unread.push((owner.clone(), project_id, first.clone()));
            }
            for (file, text) in texts {
                for path in named_paths(&text, &home) {
                    let list = by.entry(path.clone()).or_insert_with(|| {
                        order.push(path);
                        Vec::new()
                    });
                    list.push(NamedBy {
                        project: owner.clone(),
                        project_id,
                        file: file.clone(),
                    });
                }
            }
        }
        order.sort_by(|a, b| bytes(a).cmp(bytes(b)));
        let home_key = Key::of(&home, None);
        let mut entries = Vec::new();
        for path in order {
            let key = Key::of(&path, Some(&mut problems));
            // A bare home names nothing (Swift), nor does a folder holding it.
            if in_subtree(&key, &home_key) {
                continue;
            }
            let mut named = by.remove(&path).unwrap_or_default();
            sort_named(&mut named);
            entries.push((path, Entry { key, named }));
        }
        let listing = entries
            .iter()
            .map(|(path, e)| Protected {
                path: path.clone(),
                named: vec![path.clone()],
                named_in: e.named.iter().map(|n| n.project.join(&n.file)).collect(),
                refused: None,
            })
            .collect();
        ProjectDataGuard {
            entries: entries.into_iter().map(|(_, e)| e).collect(),
            listing,
            problems,
            unread,
        }
    }

    /// True when `path` is one of the protected paths, is inside one, or holds one (removing it
    /// would remove the named data). Compared by identity where the paths exist, by name with the
    /// folder's own case rules below the part that exists.
    pub fn is_protected(&self, path: &Path) -> bool {
        !self.matched(path, None).named_in.is_empty()
    }

    /// Every path the projects' files name (sorted by path), with the files that name it.
    pub fn protected_paths(&self) -> &[Protected] {
        &self.listing
    }

    /// Files and folders that couldn't be read, and folders whose case rules couldn't be read.
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    /// The named paths `path` is, is inside or holds. `project` is the candidate's main checkout,
    /// when it has one: a named path that is that checkout or a folder above it doesn't protect
    /// what is strictly inside it through files of that same checkout (R22: a project naming
    /// itself, or a folder holding it, is not naming data). Another project's files still do, and
    /// equality and "holds" always do.
    pub(crate) fn matched(&self, path: &Path, project: Option<&Path>) -> Matched {
        let mut matched = Matched::default();
        if self.entries.is_empty() {
            return matched;
        }
        let c = Key::of(path, None);
        let project = project.map(|p| (Key::of(p, None), Identity::of(p).ok()));
        let mut files: Vec<&NamedBy> = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            let holds_c = in_subtree(&e.key, &c);
            let in_c = in_subtree(&c, &e.key);
            if !holds_c && !in_c {
                continue;
            }
            let exempt = holds_c
                && !in_c
                && project
                    .as_ref()
                    .is_some_and(|(root, _)| in_subtree(&e.key, root));
            let own = |n: &NamedBy| match (&project, n.project_id) {
                (Some((_, Some(root))), Some(id)) => *root == id,
                _ => false,
            };
            let before = files.len();
            files.extend(e.named.iter().filter(|n| !(exempt && own(n))));
            if files.len() > before {
                matched.touched.push(i);
            }
        }
        let mut named: Vec<NamedBy> = files.into_iter().cloned().collect();
        sort_named(&mut named);
        matched.named_in = named.iter().map(|n| n.project.join(&n.file)).collect();
        matched.named_in.dedup();
        matched
    }

    /// The named path with index `i` (from [`Matched::touched`]).
    pub(crate) fn named_path(&self, i: usize) -> &Path {
        &self.listing[i].path
    }

    /// The problem reading the files of `project` (a main checkout), if some couldn't be read.
    pub(crate) fn unread_problem(&self, project: &Path) -> Option<&Problem> {
        let id = Identity::of(project).ok();
        self.unread
            .iter()
            .find(|(path, pid, _)| path == project || (id.is_some() && *pid == id))
            .map(|(_, _, problem)| problem)
    }

    /// The named paths no refused candidate was, was inside or held, listed as themselves.
    pub(crate) fn untouched(&self, touched: &HashSet<usize>) -> Vec<Protected> {
        (0..self.listing.len())
            .filter(|i| !touched.contains(i))
            .map(|i| self.listing[i].clone())
            .collect()
    }
}

/// Sorted by file, then project (Swift's `NamedBy` order), each once.
fn sort_named(named: &mut Vec<NamedBy>) {
    named.sort_by(|a, b| {
        bytes(&a.file)
            .cmp(bytes(&b.file))
            .then_with(|| bytes(&a.project).cmp(bytes(&b.project)))
    });
    named.dedup_by(|a, b| a.file == b.file && a.project == b.project);
}

fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_encoded_bytes()
}

// MARK: Comparing paths

/// How a path is compared: by identity for the part that exists, by name below it.
#[derive(Debug, Clone, Default)]
struct Key {
    /// The object itself when it exists: as named (a final link not followed) and resolved.
    own: Vec<Identity>,
    /// The object and every existing folder holding it, as named and with links resolved.
    chain: HashSet<Identity>,
    /// When it doesn't exist: its nearest existing ancestor (links resolved) and the names below.
    base: Option<Identity>,
    rest: Vec<OsString>,
    /// Whether names in `base` are case-sensitive (the safe `false` when that can't be read).
    case_sensitive: bool,
    /// A Windows UNC path: server, share and names, compared as text without case. It is never
    /// looked up: that would reach the network.
    unc: Option<Vec<OsString>>,
}

impl Key {
    /// `problems` gets a problem when the case rules of a folder can't be read.
    fn of(path: &Path, problems: Option<&mut Vec<Problem>>) -> Key {
        let mut key = Key::default();
        if let Some(names) = unc_names(path) {
            key.unc = Some(names);
            return key;
        }
        if !path.is_absolute() {
            return key;
        }
        // `..` is never taken lexically: `a/link/..` is the folder holding the link's target.
        let normalized = without_dots(path);
        let path = normalized.as_path();
        let mut base: Option<&Path> = None;
        let mut rest = Vec::new();
        for a in path.ancestors() {
            match Identity::of(a) {
                Ok(id) => {
                    base.get_or_insert(a);
                    key.chain.insert(id);
                    if a == path {
                        key.own.push(id);
                    }
                }
                Err(_) if base.is_none() => {
                    if let Some(last) = a.components().next_back() {
                        rest.push(last.as_os_str().to_os_string());
                    }
                }
                Err(_) => {}
            }
        }
        let Some(base) = base else {
            return key;
        };
        rest.reverse();
        match paths::resolve(base) {
            Ok(real) => {
                for a in real.ancestors() {
                    if let Ok(id) = Identity::of(a) {
                        key.chain.insert(id);
                    }
                }
                key.base = Identity::of(&real).ok();
                if rest.is_empty() {
                    key.own.extend(key.base);
                } else {
                    key.case_sensitive = match paths::dir_is_case_sensitive(&real) {
                        Ok(sensitive) => sensitive,
                        Err(e) => {
                            if let Some(problems) = problems {
                                problems.push(Problem::new(
                                    codes::CANNOT_CHECK,
                                    format!(
                                        "whether names in {} are case-sensitive could not be read \
                                         ({e}); they are compared without case",
                                        paths::display(&real)
                                    ),
                                ));
                            }
                            false
                        }
                    };
                }
            }
            Err(_) => key.base = Identity::of(base).ok(),
        }
        key.rest = rest;
        key
    }
}

/// `path` with `.` and `..` taken out: each `..` goes up from the part before it with its links
/// resolved, where that part exists, and by name where it doesn't.
pub(crate) fn without_dots(path: &Path) -> PathBuf {
    if !path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return path.to_path_buf();
    }
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if let Ok(real) = paths::resolve(&out) {
                    out = real;
                }
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// True when `a` is `x` or a folder holding it.
fn in_subtree(a: &Key, x: &Key) -> bool {
    if a.unc.is_some() || x.unc.is_some() {
        return match (&a.unc, &x.unc) {
            (Some(a), Some(x)) => {
                a.len() <= x.len() && a.iter().zip(x).all(|(a, x)| same_name(a, x, false))
            }
            _ => false,
        };
    }
    if !a.own.is_empty() {
        return a.own.iter().any(|id| x.chain.contains(id));
    }
    match (a.base, x.base) {
        (Some(ab), Some(xb)) if ab == xb && !a.rest.is_empty() => {
            a.rest.len() <= x.rest.len()
                && a.rest
                    .iter()
                    .zip(&x.rest)
                    .all(|(n, m)| same_name(n, m, a.case_sensitive))
        }
        _ => false,
    }
}

/// Two names of entries that don't exist, by the case rules of the folder they would be in. Names
/// that aren't valid Unicode are compared exactly.
fn same_name(a: &OsStr, b: &OsStr, case_sensitive: bool) -> bool {
    a == b
        || (!case_sensitive
            && matches!((a.to_str(), b.to_str()), (Some(a), Some(b)) if a.to_lowercase() == b.to_lowercase()))
}

/// Server, share and names of a Windows UNC path (`\\server\share\…`, `\\?\UNC\server\share\…`);
/// `None` for any other path (and always on Unix, where no path has a prefix).
fn unc_names(path: &Path) -> Option<Vec<OsString>> {
    let mut components = path.components();
    let (server, share) = match components.next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => (server, share),
            _ => return None,
        },
        _ => return None,
    };
    let mut names = vec![server.to_os_string(), share.to_os_string()];
    names.extend(components.filter_map(|c| match c {
        Component::Normal(name) => Some(name.to_os_string()),
        _ => None,
    }));
    Some(names)
}

/// True when the folder `outer` is `inner` or holds it (by identity, or by name below what exists).
pub(crate) fn holds(outer: &Path, inner: &Path) -> bool {
    in_subtree(&Key::of(outer, None), &Key::of(inner, None))
}

// MARK: Reading a project's files

/// The project's files that can name data, most specific first so the per-project cap only ever
/// drops docs (Swift's order, lines 112-121): `.gitignore`, `README*`, `AGENTS.md`, `CLAUDE.md`,
/// `eval/**/*.md`, `eval/*.toml`, `docs/**/*.md`. Each is read up to 512 KB as UTF-8 (invalid
/// bytes replaced); at most 200 files that could be read.
fn project_texts(project: &Path, problems: &mut Vec<Problem>) -> Vec<(PathBuf, String)> {
    let mut relatives: Vec<PathBuf> = Vec::new();
    let mut add = |rel: PathBuf| {
        if !relatives.contains(&rel) {
            relatives.push(rel);
        }
    };
    add(PathBuf::from(".gitignore"));
    for name in names_in(project, problems, |n| n.starts_with(b"README")) {
        add(PathBuf::from(name));
    }
    add(PathBuf::from("AGENTS.md"));
    add(PathBuf::from("CLAUDE.md"));
    let eval = project.join("eval");
    for rel in markdown_files(&eval, Path::new("eval"), problems) {
        add(rel);
    }
    for name in names_in(&eval, problems, |n| has_suffix(n, b".toml")) {
        add(Path::new("eval").join(name));
    }
    for rel in markdown_files(&project.join("docs"), Path::new("docs"), problems) {
        add(rel);
    }
    let mut texts = Vec::new();
    for rel in relatives {
        if texts.len() >= MAX_FILES_PER_PROJECT {
            break;
        }
        let path = project.join(&rel);
        match read_prefix(&path) {
            Ok(Some(data)) => texts.push((rel, String::from_utf8_lossy(&data).into_owned())),
            Ok(None) => {}
            Err(e) => problems.push(unread(&path, &e)),
        }
    }
    texts
}

/// Names in `dir` (any type) that `pick` accepts, sorted by bytes. A folder that doesn't exist has
/// none; one that can't be read is a problem.
fn names_in(
    dir: &Path,
    problems: &mut Vec<Problem>,
    pick: impl Fn(&[u8]) -> bool,
) -> Vec<OsString> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        // Not a folder (a link is not followed): nothing in it.
        Ok(_) => return Vec::new(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            problems.push(unread(dir, &e));
            return Vec::new();
        }
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            problems.push(unread(dir, &e));
            return Vec::new();
        }
    };
    let mut names = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) if pick(entry.file_name().as_encoded_bytes()) => {
                names.push(entry.file_name())
            }
            Ok(_) => {}
            Err(e) => {
                problems.push(unread(dir, &e));
                break;
            }
        }
    }
    names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
    names
}

/// Every `.md` file (any case) under `dir`, as `prefix/<relative path>`, sorted by bytes. Hidden
/// folders and build output are not entered, links are never followed, and the walk stops once
/// more than 5,000 files are found (`markdownFiles`, lines 131-146).
fn markdown_files(dir: &Path, prefix: &Path, problems: &mut Vec<Problem>) -> Vec<PathBuf> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Vec::new(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            problems.push(unread(dir, &e));
            return Vec::new();
        }
    }
    let mut found = Vec::new();
    let mut pending = vec![(dir.to_path_buf(), prefix.to_path_buf())];
    'walk: while let Some((folder, rel)) = pending.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(e) => {
                problems.push(unread(&folder, &e));
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    problems.push(unread(&folder, &e));
                    break;
                }
            };
            let name = entry.file_name();
            let child = rel.join(&name);
            match entry.file_type() {
                Ok(t) if t.is_dir() => {
                    let skip = name.as_encoded_bytes().starts_with(b".")
                        || SKIPPED_DIRECTORIES
                            .iter()
                            .any(|s| s.as_bytes() == name.as_encoded_bytes());
                    if !skip {
                        pending.push((entry.path(), child));
                    }
                }
                Ok(t) if t.is_file() => {
                    if has_suffix(name.as_encoded_bytes(), b".md") {
                        found.push(child);
                    }
                }
                // Links and anything else are never followed.
                Ok(_) => {}
                Err(e) => problems.push(unread(&entry.path(), &e)),
            }
            if found.len() > MAX_MARKDOWN_FILES {
                break 'walk;
            }
        }
    }
    found.sort_by(|a, b| bytes(a).cmp(bytes(b)));
    found
}

fn has_suffix(name: &[u8], suffix: &[u8]) -> bool {
    name.len() >= suffix.len() && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The first 512 KB of a regular file (never through a link, never a FIFO or device); `None` when
/// there is no such file there.
fn read_prefix(path: &Path) -> io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Ok(None);
    }
    let mut data = Vec::new();
    file.take(MAX_BYTES_PER_FILE).read_to_end(&mut data)?;
    Ok(Some(data))
}

fn unread(path: &Path, e: &io::Error) -> Problem {
    Problem::new(
        codes::CANNOT_CHECK,
        format!(
            "{} could not be read ({e}); paths a project names there, if any, are not protected",
            paths::display(path)
        ),
    )
}

// MARK: Finding paths in text

/// Characters that end an unquoted path (Swift's `terminators`, line 160).
const TERMINATORS: [char; 10] = ['`', '"', '\'', '(', ')', '[', ']', ',', ';', '|'];
/// Characters that, just before a path's start, mean it is not a path's start (line 161).
const BLOCKERS: [char; 7] = ['/', '~', '_', '-', '.', '>', '<'];
/// Quotes that let a path hold spaces, up to the same quote on the same line.
const QUOTES: [char; 3] = ['"', '\'', '`'];

/// How a named path starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// `~/`, `<home>/`, `$HOME/`, `${HOME}/` (names split on `/`) or `%USERPROFILE%\` (on `\`
    /// and `/`).
    Home { windows: bool },
    /// An absolute POSIX path.
    Posix,
    /// `D:\…` or `D:/…`.
    Drive(char),
    /// `\\server\share\…`.
    Unc,
}

/// Every path `text` names in one of the forms of design rule 6, as a path of this computer for
/// the home forms and as written (with its own separators) for the others: a Windows path on Unix
/// is kept, it just never matches anything. A name containing `<`, `{` or `*` ends the path, as
/// do `.` and `..`, and trailing `.,:;!?` is sentence punctuation that ends it too; a path with no
/// name (`~/`, `D:\`, `\\server\share`) names nothing. A quoted path runs to its closing quote,
/// a quoted variable (`"$HOME"/x`) is the home form, and Markdown emphasis around a path
/// (`**~/x**`) is taken off. Text only: works the same on every system and for any text.
pub fn named_paths(text: &str, home: &Path) -> Vec<PathBuf> {
    let chars: Vec<char> = text.chars().collect();
    let mut result = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (prev, emphasis) = before_start(&chars, i);
        if prev.is_some_and(|p| p.is_alphanumeric() || BLOCKERS.contains(&p)) {
            i += 1;
            continue;
        }
        let Some((form, body, quote_closed)) = path_start(&chars, i, prev) else {
            i += 1;
            continue;
        };
        let quoted = prev.filter(|p| QUOTES.contains(p) && !quote_closed);
        let end = quoted
            .and_then(|quote| closing_quote(&chars, body, quote))
            .unwrap_or_else(|| unquoted_end(&chars, body));
        let end = match emphasis {
            Some((mark, run)) => without_emphasis(&chars, body, end, mark, run),
            None => end,
        };
        if let Some(path) = build(form, &chars[body..end], home) {
            result.push(path);
        }
        i = end.max(i + 1);
    }
    result
}

/// The character that counts as being just before a path starting at `i`, and the Markdown
/// emphasis (`*` or `_`, and how many) opening right before it. `**~/x**` and `_~/x_` are emphasis
/// when the marks follow the start of the text, a space, a quote or an opening bracket; the
/// character before the marks then counts instead of them.
fn before_start(chars: &[char], i: usize) -> (Option<char>, Option<(char, usize)>) {
    let Some(&mark) = i.checked_sub(1).map(|p| &chars[p]) else {
        return (None, None);
    };
    if !matches!(mark, '*' | '_') {
        return (Some(mark), None);
    }
    let run = chars[..i].iter().rev().take_while(|c| **c == mark).count();
    let before = (i - run).checked_sub(1).map(|p| chars[p]);
    let opens =
        before.is_none_or(|c| c.is_whitespace() || QUOTES.contains(&c) || matches!(c, '(' | '['));
    if opens {
        (before, Some((mark, run)))
    } else {
        (Some(mark), None)
    }
}

/// `end` moved back over the closing emphasis (up to `run` marks), which may be followed by
/// sentence punctuation: `**~/x**.` ends before the first `*`.
fn without_emphasis(chars: &[char], body: usize, end: usize, mark: char, run: usize) -> usize {
    let mut e = end;
    while e > body && matches!(chars[e - 1], '.' | ',' | ':' | ';' | '!' | '?') {
        e -= 1;
    }
    let marks = chars[body..e]
        .iter()
        .rev()
        .take_while(|c| **c == mark)
        .count();
    if marks == 0 {
        return end;
    }
    e - marks.min(run)
}

/// The form of a path starting at `i`, where its names start, and whether a quote right before
/// it was already closed (`"$HOME"/x`: the rest is not quoted).
fn path_start(chars: &[char], i: usize, prev: Option<char>) -> Option<(Form, usize, bool)> {
    let at = |s: &str, from: usize| {
        let mut j = from;
        s.chars().all(|c| {
            let ok = chars.get(j) == Some(&c);
            j += 1;
            ok
        })
    };
    let quote = prev.filter(|p| QUOTES.contains(p));
    // An environment variable naming the home folder: `$HOME`, `${HOME}`, `%USERPROFILE%` (any
    // ASCII case), maybe closing the quote before it, then a separator.
    let variable = |name: &str, ignore_case: bool, separators: &[char]| {
        let len = name.chars().count();
        let same = chars.len() >= i + len
            && chars[i..i + len].iter().zip(name.chars()).all(|(c, n)| {
                if ignore_case {
                    c.eq_ignore_ascii_case(&n)
                } else {
                    *c == n
                }
            });
        if !same {
            return None;
        }
        let mut j = i + len;
        let closed = quote.is_some_and(|q| chars.get(j) == Some(&q));
        if closed {
            j += 1;
        }
        chars
            .get(j)
            .filter(|c| separators.contains(c))
            .map(|_| (j + 1, closed))
    };
    let home =
        |windows: bool, (body, closed): (usize, bool)| (Form::Home { windows }, body, closed);
    match chars[i] {
        '~' if at("~/", i) => Some((Form::Home { windows: false }, i + 2, false)),
        '<' if at("<home>/", i) => Some((Form::Home { windows: false }, i + 7, false)),
        '$' => variable("${HOME}", false, &['/'])
            .or_else(|| variable("$HOME", false, &['/']))
            .map(|found| home(false, found)),
        '%' => variable("%USERPROFILE%", true, &['\\', '/']).map(|found| home(true, found)),
        // Not after `:`, so `https://host/x` is not one.
        '/' if prev != Some(':') => Some((Form::Posix, i + 1, false)),
        '\\' if prev != Some('\\') && at("\\\\", i) => Some((Form::Unc, i + 2, false)),
        c if c.is_ascii_alphabetic()
            && chars.get(i + 1) == Some(&':')
            && matches!(chars.get(i + 2), Some('\\' | '/')) =>
        {
            Some((Form::Drive(c), i + 3, false))
        }
        _ => None,
    }
}

/// The index of the closing `quote` after `from` on the same line, if it is near enough.
fn closing_quote(chars: &[char], from: usize, quote: char) -> Option<usize> {
    let limit = chars.len().min(from.saturating_add(MAX_QUOTED));
    (from..limit)
        .take_while(|&j| !matches!(chars[j], '\n' | '\r'))
        .find(|&j| chars[j] == quote)
}

fn unquoted_end(chars: &[char], from: usize) -> usize {
    let mut j = from;
    while j < chars.len() && !chars[j].is_whitespace() && !TERMINATORS.contains(&chars[j]) {
        j += 1;
    }
    j
}

/// The path named by `body` (what follows the form's start), or `None` when it names nothing
/// (`absolutePath`, lines 188-200, for every form).
fn build(form: Form, body: &[char], home: &Path) -> Option<PathBuf> {
    let body: String = body.iter().collect();
    let windows_separators = !matches!(form, Form::Home { windows: false } | Form::Posix);
    let mut parts: Vec<&str> = Vec::new();
    let raws = body
        .split(|c| c == '/' || (windows_separators && c == '\\'))
        .filter(|s| !s.is_empty());
    for raw in raws {
        if raw.contains(['<', '{', '*']) {
            break;
        }
        let name = raw.trim_end_matches(['.', ',', ':', ';', '!', '?']);
        if name.is_empty() || name == "." || name == ".." {
            break;
        }
        parts.push(name);
        if name != raw {
            // Trailing sentence punctuation ends the path.
            break;
        }
    }
    match form {
        Form::Home { .. } if !parts.is_empty() => {
            Some(parts.iter().fold(home.to_path_buf(), |p, n| p.join(n)))
        }
        Form::Posix if !parts.is_empty() => Some(PathBuf::from(format!("/{}", parts.join("/")))),
        Form::Drive(letter) if !parts.is_empty() => {
            Some(PathBuf::from(format!("{letter}:\\{}", parts.join("\\"))))
        }
        // A server, a share and at least one name.
        Form::Unc if parts.len() > 2 => Some(PathBuf::from(format!("\\\\{}", parts.join("\\")))),
        _ => None,
    }
}

// MARK: Checking a candidate

/// What design rule 6 says about one candidate.
#[derive(Debug, Default)]
pub(crate) struct Verdict {
    /// True when it is refused: it moves to the scan's protected data.
    pub refused: bool,
    /// The files naming data it is, is inside or holds (directly or through a link inside it).
    pub named_in: Vec<PathBuf>,
    /// The named paths it is, is inside or holds (directly or through a link inside it).
    pub named: Vec<PathBuf>,
    /// Indexes of those named paths.
    pub touched: Vec<usize>,
}

/// The problem codes that refuse a candidate. `cannot_check` is not one: an item whose check
/// couldn't finish stays listed and needs a person (Ruling R19b).
pub const REFUSING: [&str; 4] = [
    codes::PROTECTED_DATA,
    codes::NESTED_REPOSITORY,
    codes::SUBMODULE,
    codes::SERVES_WORKTREES,
];

/// Checks a classified candidate against design rule 6 and adds a problem for each reason it is
/// refused: data a project's files name (`protected_data`), a repository below its top, in build
/// output too (`nested_repository`; the search inside goes as far as `limits`), a `.gitmodules`
/// or gitlink in a worktree or clone (`submodule`), a clone whose git folder serves worktrees outside it (`serves_worktrees`). Each
/// check that can't finish adds `cannot_check`, which doesn't refuse. `gate` says whether git may
/// be asked; when it may not, the gitlink check is not run and that is a `cannot_check`.
/// `searched`: the search inside the item, when the walk that measured it already did it (with
/// [`search_visit`] for its kind, [`NESTED_SEARCH_DEPTH`] and `limits`); else it is walked here.
pub(crate) fn check_candidate(
    guard: &ProjectDataGuard,
    limits: &SearchLimits,
    git: &Git,
    gate: Result<(), Problem>,
    searched: Option<paths::TreeSearch>,
    item: &mut Leftover,
) -> Verdict {
    let mut verdict = Verdict::default();
    if let Some(project) = item.project.as_deref()
        && let Some(problem) = guard.unread_problem(project)
    {
        item.problems.push(Problem::new(
            codes::CANNOT_CHECK,
            format!(
                "files of its main checkout {} that may name protected data couldn't be read \
                 ({}); ask the user",
                paths::display(project),
                problem.text
            ),
        ));
    }
    let matched = guard.matched(&item.path, item.project.as_deref());
    verdict.touched.extend(matched.touched);
    if !matched.named_in.is_empty() {
        item.problems.push(Problem::new(
            codes::PROTECTED_DATA,
            format!(
                "a project's own files name it, something in it or a folder holding it as data \
                 ({}); it is kept",
                shown(&matched.named_in)
            ),
        ));
        verdict.named_in.extend(matched.named_in);
    }
    search_inside(guard, limits, searched, item, &mut verdict);
    if matches!(item.kind, Kind::Worktree | Kind::TaskClone) {
        submodules(git, gate, item);
    }
    if item.kind == Kind::TaskClone {
        served_worktrees(item);
    }
    verdict.named_in.sort_by(|a, b| bytes(a).cmp(bytes(b)));
    verdict.named_in.dedup();
    verdict.touched.sort_unstable();
    verdict.touched.dedup();
    verdict.named = verdict
        .touched
        .iter()
        .map(|i| guard.named_path(*i).to_path_buf())
        .collect();
    verdict.refused = item
        .problems
        .iter()
        .any(|p| REFUSING.contains(&p.code.as_str()));
    verdict
}

fn shown(files: &[PathBuf]) -> String {
    files
        .iter()
        .map(|f| paths::display(f))
        .collect::<Vec<_>>()
        .join(", ")
}

fn cannot_check(item: &mut Leftover, text: String) {
    item.problems.push(Problem::new(
        codes::CANNOT_CHECK,
        format!("{text}; ask the user"),
    ));
}

/// Whether an item of this kind has a top-level `.git` of its own.
fn has_own_git(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Worktree | Kind::TaskClone | Kind::OrphanWorktree
    )
}

/// What the search inside an item of `kind` reports. A worktree's, clone's or orphan's own
/// top-level `.git` is its own: walked (links in it are checked) but not a repository inside it.
/// Any other `.git` is reported and not entered: it is a repository inside the item. Every `HEAD`
/// is reported and walked like any other entry; only one in a bare repository's folder (`HEAD`,
/// `objects/`, `refs/`) makes that folder a repository inside the item.
pub(crate) fn search_visit(kind: Kind) -> impl Fn(&OsStr, usize) -> Visit {
    let own_git = has_own_git(kind);
    move |name: &OsStr, depth: usize| {
        let name = name.as_encoded_bytes();
        if name.eq_ignore_ascii_case(b".git") {
            if depth == 1 && own_git {
                Visit::Walk
            } else {
                Visit::Found
            }
        } else if name.eq_ignore_ascii_case(b"HEAD") {
            Visit::Report
        } else {
            Visit::Walk
        }
    }
}

/// One walk through everything in the item, build output included: a `.git`, or a bare
/// repository's folder (`HEAD`, `objects/`, `refs/`), below its top is a nested repository; a link
/// that leads to named data protects the item. Whatever stopped the walk somewhere is a
/// `cannot_check`: nothing is left out silently.
fn search_inside(
    guard: &ProjectDataGuard,
    limits: &SearchLimits,
    searched: Option<paths::TreeSearch>,
    item: &mut Leftover,
    verdict: &mut Verdict,
) {
    let own_git = has_own_git(item.kind);
    let search = searched.unwrap_or_else(|| {
        paths::search_tree(
            &item.path,
            NESTED_SEARCH_DEPTH,
            limits.entries,
            &search_visit(item.kind),
        )
    });
    // The item's own `.git`, in any case, as the walk matched it.
    let is_own_git = |folder: &Path| {
        own_git
            && folder.parent() == Some(item.path.as_path())
            && folder
                .file_name()
                .is_some_and(|n| n.as_encoded_bytes().eq_ignore_ascii_case(b".git"))
    };
    let repositories: Vec<&Path> = search
        .found
        .iter()
        .filter_map(|found| {
            let name = found.file_name()?.as_encoded_bytes();
            let holder = found.parent()?;
            if name.eq_ignore_ascii_case(b".git") {
                Some(holder)
            } else {
                (!is_own_git(holder) && is_bare_repository(holder)).then_some(holder)
            }
        })
        .collect();
    if let Some(first) = repositories.first()
        && !item.has_problem(codes::NESTED_REPOSITORY)
    {
        item.problems.push(Problem::new(
            codes::NESTED_REPOSITORY,
            format!(
                "a git repository is inside it ({}{}); its commits, stashes and ignored files \
                 are unknown; ask the user",
                paths::display(first),
                more(repositories.len())
            ),
        ));
        if matches!(
            item.kind,
            Kind::TaskFolder | Kind::OrphanWorktree | Kind::Regenerable
        ) {
            item.unpushed = None;
            item.has_stash = None;
            item.ignored_other = None;
        }
    }
    let stops = [
        (
            &search.too_deep,
            format!("it is {NESTED_SEARCH_DEPTH} levels down"),
        ),
        (&search.unreadable, "it couldn't be read".to_string()),
        (&search.other_volumes, "it is on another volume".to_string()),
    ];
    for (paths_met, why) in stops {
        if let Some(first) = paths_met.first() {
            cannot_check(
                item,
                format!(
                    "the search for repositories and protected data inside it didn't look in {} \
                     ({why}){}",
                    paths::display(first),
                    more(paths_met.len())
                ),
            );
        }
    }
    if search.too_many {
        cannot_check(
            item,
            format!(
                "the search for repositories and protected data inside it stopped after {} \
                 entries",
                limits.entries
            ),
        );
    }
    if let Some(first) = search.unreadable.first()
        && !item.has_problem(codes::UNREADABLE_ENTRIES)
    {
        item.problems.push(Problem::new(
            codes::UNREADABLE_ENTRIES,
            format!(
                "{} entries could not be searched for repositories (first: {}); what they hold \
                 is unknown",
                search.unreadable.len(),
                paths::display(first)
            ),
        ));
    }
    if guard.entries.is_empty() {
        return;
    }
    let mut via: Vec<&PathBuf> = Vec::new();
    let mut unresolved: Vec<String> = Vec::new();
    for link in &search.links {
        let targets = match link_targets(link, limits.link_hops) {
            Ok(targets) => targets,
            Err(why) => {
                unresolved.push(format!("{} ({why})", paths::display(link)));
                continue;
            }
        };
        let mut leads_to_data = false;
        for target in &targets {
            let matched = guard.matched(target, None);
            verdict.touched.extend(matched.touched);
            if !matched.named_in.is_empty() {
                leads_to_data = true;
                verdict.named_in.extend(matched.named_in);
            }
        }
        if leads_to_data {
            via.push(link);
        }
    }
    if let Some(first) = via.first() {
        item.problems.push(Problem::new(
            codes::PROTECTED_DATA,
            format!(
                "a link inside it ({}{}) leads to data a project's own files name; it is kept",
                paths::display(first),
                more(via.len())
            ),
        ));
    }
    if let Some(first) = unresolved.first() {
        cannot_check(
            item,
            format!(
                "where a link inside it leads couldn't be told: {first}{}",
                more(unresolved.len())
            ),
        );
    }
}

/// Where `link` leads: its target with every link resolved, or, for a link to nothing, each place
/// the chain of links points to in turn, the last one missing. A link anywhere on the way counts,
/// not only the last name (`~/hop/takes` with `~/hop` a link to nothing). At most `max_hops` links
/// are followed. An error says why it couldn't be told.
fn link_targets(link: &Path, max_hops: usize) -> Result<Vec<PathBuf>, String> {
    match paths::resolve(link) {
        Ok(target) => return Ok(vec![target]),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    // A link to nothing: where it points may still be named (data not there yet).
    let mut targets = Vec::new();
    let mut current = link.to_path_buf();
    let mut hops = 0;
    loop {
        let Some((at, rest)) = first_link(&current)? else {
            // A name on the way is missing before any link: the end of the chain.
            return Ok(targets);
        };
        if hops == max_hops {
            return Err(format!("more than {max_hops} links in a row"));
        }
        hops += 1;
        let to = fs::read_link(&at).map_err(|e| e.to_string())?;
        let mut next = without_dots(&at.parent().unwrap_or(&at).join(to));
        if !rest.as_os_str().is_empty() {
            // (Pushing nothing would add a trailing separator.)
            next.push(rest);
        }
        targets.push(next.clone());
        match paths::resolve(&next) {
            Ok(real) => {
                targets.push(real);
                return Ok(targets);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => current = next,
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// The first link on the way to `path` (from the top) and the names after it; `None` when a name
/// on the way is missing before any link.
fn first_link(path: &Path) -> Result<Option<(PathBuf, PathBuf)>, String> {
    let components: Vec<Component> = path.components().collect();
    let mut prefix = PathBuf::new();
    for (n, component) in components.iter().enumerate() {
        prefix.push(component.as_os_str());
        if matches!(component, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        match paths::is_link_or_reparse(&prefix) {
            Ok(true) => {
                let rest = components[n + 1..].iter().map(|c| c.as_os_str()).collect();
                return Ok(Some((prefix, rest)));
            }
            Ok(false) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(None)
}

/// git's own test for a repository folder: `HEAD`, `objects/` and `refs/` (not through links).
fn is_bare_repository(dir: &Path) -> bool {
    let is_dir = |name: &str| fs::symlink_metadata(dir.join(name)).is_ok_and(|m| m.is_dir());
    // Old repositories may keep `HEAD` as a link.
    fs::symlink_metadata(dir.join("HEAD")).is_ok_and(|m| !m.is_dir())
        && is_dir("objects")
        && is_dir("refs")
}

fn more(count: usize) -> String {
    match count {
        0 | 1 => String::new(),
        n => format!(" and {} more", n - 1),
    }
}

/// A `.gitmodules` at the top, or a gitlink (mode `160000`) in the index: `submodule`. git's
/// status ignores submodules, so this is where they are caught.
fn submodules(git: &Git, gate: Result<(), Problem>, item: &mut Leftover) {
    let modules = item.path.join(".gitmodules");
    match fs::symlink_metadata(&modules) {
        Ok(_) => item.problems.push(Problem::new(
            codes::SUBMODULE,
            format!(
                "{} is there: it may use submodules; ask the user",
                paths::display(&modules)
            ),
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => cannot_check(
            item,
            format!(
                "whether {} is there could not be told ({e})",
                paths::display(&modules)
            ),
        ),
    }
    if let Err(problem) = gate {
        cannot_check(
            item,
            format!(
                "its gitlinks (submodules) were not listed: git can't be asked ({})",
                problem.text
            ),
        );
        return;
    }
    let out = run(git, &item.path, &["ls-files", "--stage", "-z"]);
    if !out.ok() {
        let failed = git_failed("ls-files --stage", &out);
        cannot_check(
            item,
            format!(
                "its gitlinks (submodules) could not be listed: {}",
                failed.text
            ),
        );
        return;
    }
    let links: Vec<&[u8]> = nul_fields(&out.out)
        .into_iter()
        .filter(|record| record.starts_with(b"160000 "))
        .collect();
    if let Some(first) = links.first() {
        let name = first
            .iter()
            .position(|b| *b == b'\t')
            .map_or(&b""[..], |tab| &first[tab + 1..]);
        item.problems.push(Problem::new(
            codes::SUBMODULE,
            format!(
                "its index has a gitlink (a submodule) at {}{}; ask the user",
                paths::display(&path_from_git(name)),
                more(links.len())
            ),
        ));
    }
}

/// A clone's `.git/worktrees/<id>` records whose worktree is outside the clone: moving the clone
/// would cut those worktrees off from their repository. A record that can't be read is a
/// `cannot_check`.
fn served_worktrees(item: &mut Leftover) {
    let admin = item.path.join(".git").join("worktrees");
    let entries = match fs::read_dir(&admin) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return,
        Err(e) => {
            cannot_check(
                item,
                format!(
                    "{} could not be read ({e}); whether it serves worktrees elsewhere is unknown",
                    paths::display(&admin)
                ),
            );
            return;
        }
    };
    let mut served: Vec<String> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                unknown.push(format!("{} ({e})", paths::display(&admin)));
                break;
            }
        };
        let record = entry.path();
        match entry.file_type() {
            // git skips anything in `worktrees/` that is not a folder.
            Ok(t) if !t.is_dir() && !t.is_symlink() => continue,
            Ok(t) if t.is_dir() => {}
            Ok(_) => {
                unknown.push(format!("{} (a link)", paths::display(&record)));
                continue;
            }
            Err(e) => {
                unknown.push(format!("{} ({e})", paths::display(&record)));
                continue;
            }
        }
        let gitdir = match read_small_file(&record.join("gitdir"), 64 * 1024) {
            Ok(data) => {
                let line = data.split(|b| *b == b'\n').next().unwrap_or(&[]);
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                // Relative to the record with `worktree.useRelativePaths` (git 2.48 and later).
                (!line.is_empty()).then(|| record.join(path_from_git(line)))
            }
            Err(_) => None,
        };
        let Some(folder) = gitdir.as_deref().and_then(Path::parent) else {
            unknown.push(format!(
                "{} (its gitdir can't be read)",
                paths::display(&record)
            ));
            continue;
        };
        // `..` is taken with links resolved, never by name: a relative gitdir starts inside the
        // clone, and its lexical ancestors would say the worktree is in it.
        let folder = paths::resolve(folder).unwrap_or_else(|_| without_dots(folder));
        if !holds(&item.path, &folder) {
            served.push(paths::display(&folder));
        }
    }
    if let Some(first) = served.first() {
        item.problems.push(Problem::new(
            codes::SERVES_WORKTREES,
            format!(
                "its git folder serves a worktree outside it ({first}{}); moving it would cut \
                 that worktree off; ask the user",
                more(served.len())
            ),
        ));
    }
    if let Some(first) = unknown.first() {
        cannot_check(
            item,
            format!(
                "whether it serves worktrees elsewhere couldn't be told: {first}{}",
                more(unknown.len())
            ),
        );
    }
}

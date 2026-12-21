//! Who made a leftover (port of `LeftoverAuthors.swift`; design rules 11 and 12). Only reads.
//!
//! The agents' histories are searched for the item's absolute path as plain bytes: Codex's SQLite
//! files (never opened with SQLite), Claude Code's session files, and bb's own search. History text
//! is untrusted: reads are bounded, any bytes are fine, conversation ids are checked against each
//! agent's id pattern (anything else is dropped, never shown), and a history file that can't be
//! read is a scan-level problem. Aftersweep's own review conversations (R24) are never an item's
//! author: every brief starts with one of [`BRIEF_SIGNATURES`] and names every item's path.

use crate::git::run_bounded;
use crate::model::{AgentTag, Author, Leftover, Problem, codes};
use crate::paths;
use aho_corasick::{AhoCorasick, MatchKind};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// The first line of every brief Aftersweep writes (Swift's `AgentBrief.signature`). Plain ASCII
/// with no quote, slash or backslash, so JSON and SQLite histories store it byte for byte.
pub const BRIEF_SIGNATURE: &str = "This is an Aftersweep brief: Aftersweep, the Mac cleanup app, wrote it to ask an agent for help.";
/// The same line in briefs written before the app was renamed (`AgentBrief.legacySignature`).
pub const LEGACY_BRIEF_SIGNATURE: &str =
    "This is a MacSweep brief: MacSweep, the Mac cleanup app, wrote it to ask an agent for help.";
/// Every brief signature: a history holding one is a review, never an author.
pub const BRIEF_SIGNATURES: [&str; 2] = [BRIEF_SIGNATURE, LEGACY_BRIEF_SIGNATURE];

/// At most this much of each history file is searched (as Swift).
pub const MAX_BYTES_PER_FILE: u64 = 256 << 20;
/// History files are read this much at a time (as Swift).
pub const CHUNK_SIZE: usize = 4 << 20;
/// How far around a Codex match its conversation id is looked for.
const ID_WINDOW: u64 = 4096;
/// How far around a Codex match a brief signature is looked for: a review brief's paths sit a few
/// KB after its first line, and one SQLite history holds every conversation, so the whole file
/// can't be skipped.
const SIGNATURE_WINDOW: u64 = 64 << 10;
/// How long `bb thread search` may take.
const BB_TIMEOUT: Duration = Duration::from_secs(3);
/// How long bb's searches may take in all in one scan (or classification): items left when it is
/// spent are not looked up in bb (a `history_unreadable` problem says so), since a bb that is slow
/// to answer would otherwise add up to [`BB_TIMEOUT`] for each item.
pub const BB_BUDGET: Duration = Duration::from_secs(15);

/// Returns the ids of bb threads whose conversation mentions the text, best match first; empty
/// when bb isn't running or finds nothing.
pub type BbSearch = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;

/// Where the agents keep their histories.
#[derive(Clone)]
pub struct HistorySources {
    codex_files: Vec<PathBuf>,
    claude_projects: PathBuf,
    bb_search: Option<BbSearch>,
    /// Folders that could not be listed while finding the files.
    problems: Vec<Problem>,
}

impl HistorySources {
    pub fn new(
        codex_files: Vec<PathBuf>,
        claude_projects: PathBuf,
        bb_search: Option<BbSearch>,
    ) -> HistorySources {
        HistorySources {
            codex_files,
            claude_projects,
            bb_search,
            problems: Vec::new(),
        }
    }

    /// The standard locations under `home`, and nothing else. Only lists file names (nothing is
    /// read here): `~/.codex/state_*.sqlite`, `~/.codex/thread_history_*.sqlite`, the files directly in
    /// `~/.codex/archived_sessions` (compressed `.jsonl.zst` files a byte search can't see into:
    /// they won't match), `~/.claude/projects`, and bb's search when `~/.local/bin/bb` is an
    /// executable file.
    pub fn live(home: &Path) -> HistorySources {
        let mut problems = Vec::new();
        let codex = home.join(".codex");
        let top = sorted_entries(&codex, &mut problems)
            .into_iter()
            .filter(|p| {
                let name = p.file_name().unwrap_or_default().as_encoded_bytes();
                name.ends_with(b".sqlite")
                    && (name.starts_with(b"state_") || name.starts_with(b"thread_history_"))
            });
        let mut codex_files: Vec<PathBuf> = top.collect();
        // Only the files directly in it, as Swift (which can't read a folder as a file): folders
        // there are skipped without a problem.
        codex_files.extend(
            sorted_entries(&codex.join("archived_sessions"), &mut problems)
                .into_iter()
                .filter(|p| !fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())),
        );
        let bb = home.join(".local").join("bin").join(bb_program_name());
        let bb_search: Option<BbSearch> = is_executable(&bb)
            .then(|| Arc::new(move |text: &str| run_bb_search(&bb, text)) as BbSearch);
        HistorySources {
            codex_files,
            claude_projects: home.join(".claude").join("projects"),
            bb_search,
            problems,
        }
    }
}

/// `bb thread search <text> --json --limit 50`, with no shell, no input and a 3 second limit;
/// empty when it fails.
pub fn run_bb_search(bb: &Path, text: &str) -> Vec<String> {
    let mut command = Command::new(bb);
    command.args(["thread", "search", text, "--json", "--limit", "50"]);
    let out = run_bounded(command, BB_TIMEOUT, "bb");
    if !out.ok() {
        return Vec::new();
    }
    parse_bb_search(&out.out)
}

/// Thread ids in `bb thread search --json` output, `{active: {results}, archived: {results}}`,
/// active first. bb's docs don't show the shape of one result, so `id` and `threadId` are both
/// accepted (as Swift). Anything else gives nothing.
pub fn parse_bb_search(data: &[u8]) -> Vec<String> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(data) else {
        return Vec::new();
    };
    ["active", "archived"]
        .iter()
        .filter_map(|group| value.get(group)?.get("results")?.as_array())
        .flatten()
        .filter_map(|r| r.get("id").or_else(|| r.get("threadId"))?.as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect()
}

/// True when `id` has the form of a conversation id of `agent` (design rule 11): a lowercase UUID
/// for Codex and Claude Code; for bb, Swift's `isValidConversationID` (1 to 128 of `A-Z a-z 0-9 .
/// _ : -`, not starting with `-`).
pub fn is_valid_conversation_id(agent: AgentTag, id: &str) -> bool {
    match agent {
        AgentTag::Codex | AgentTag::Claude => is_uuid(id.as_bytes()),
        AgentTag::Bb => {
            (1..=128).contains(&id.len())
                && !id.starts_with('-')
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))
        }
    }
}

/// Finds who made items, from one set of histories. Problems reading them are collected (see
/// [`problems`](AuthorFinder::problems)), each once.
pub struct AuthorFinder {
    sources: HistorySources,
    max_bytes_per_file: u64,
    chunk_size: usize,
    /// bb threads that hold a brief signature, asked once; `None` when the time bb may take ran
    /// out before they were all asked (then bb is not used: a review could pass for an author).
    reviews: OnceCell<Option<HashSet<String>>>,
    /// How long bb's searches may take in all, and how long they took so far.
    bb_budget: Duration,
    bb_spent: Cell<Duration>,
    problems: RefCell<Vec<Problem>>,
}

impl AuthorFinder {
    pub fn new(sources: HistorySources) -> AuthorFinder {
        let problems = RefCell::new(sources.problems.clone());
        AuthorFinder {
            sources,
            max_bytes_per_file: MAX_BYTES_PER_FILE,
            chunk_size: CHUNK_SIZE,
            reviews: OnceCell::new(),
            bb_budget: BB_BUDGET,
            bb_spent: Cell::new(Duration::ZERO),
            problems,
        }
    }

    /// Tests only: the same finder searching at most `max_bytes_per_file` of each file,
    /// `chunk_size` bytes at a time (tests put matches on chunk edges).
    #[doc(hidden)]
    pub fn with_limits(mut self, max_bytes_per_file: u64, chunk_size: usize) -> AuthorFinder {
        self.max_bytes_per_file = max_bytes_per_file;
        self.chunk_size = chunk_size.max(1);
        self
    }

    /// Tests only: the same finder letting bb's searches take `budget` in all instead of
    /// [`BB_BUDGET`].
    #[doc(hidden)]
    pub fn with_bb_budget(mut self, budget: Duration) -> AuthorFinder {
        self.bb_budget = budget;
        self
    }

    /// Problems met so far (`history_unreadable`), each once.
    pub fn problems(&self) -> Vec<Problem> {
        self.problems.borrow().clone()
    }

    /// Who made `item`: the first Codex history with a conversation near its path, else the newest
    /// Claude Code session that mentions it, else bb's search; reviews and invalid ids skipped.
    /// Without a conversation, its markers give the author in the same order (`matched: false`).
    pub fn author(&self, item: &Leftover) -> Option<Author> {
        self.authors(&[item]).pop().flatten()
    }

    /// [`author`](AuthorFinder::author) of each item, in order: the same answers, with each
    /// history file read once for all the items that still need it instead of once per item.
    /// Each source is searched only for the items the ones before it left without an author, as
    /// for one item, so the same files are read and the same problems met. One known difference:
    /// a file that fails partway through a read (an I/O error) may hide a match found just
    /// before the failing part when searched for one item; it is `history_unreadable` either way.
    pub fn authors(&self, items: &[&Leftover]) -> Vec<Option<Author>> {
        let needles: Vec<Vec<Vec<u8>>> = items
            .iter()
            .map(|item| spellings(item.path.as_os_str().as_encoded_bytes()))
            .collect();
        let mut found: Vec<Option<Author>> = vec![None; items.len()];
        let mut pending: Vec<usize> = (0..items.len())
            .filter(|&i| !needles[i].is_empty())
            .collect();
        for file in &self.sources.codex_files {
            if pending.is_empty() {
                break;
            }
            let ids = self.codex_ids(file, &pending, &needles);
            for (&i, id) in pending.iter().zip(ids) {
                found[i] = id.map(|id| author(AgentTag::Codex, Some(id)));
            }
            pending.retain(|&i| found[i].is_none());
        }
        if !pending.is_empty() {
            let mut sessions = ClaudeSessions::new(&pending, &needles);
            for &i in &pending {
                found[i] = self
                    .claude_session(items[i], &needles[i], &mut sessions)
                    .map(|id| author(AgentTag::Claude, Some(id)));
            }
            pending.retain(|&i| found[i].is_none());
        }
        if let Some(search) = &self.sources.bb_search {
            for &i in &pending {
                let Some(text) = items[i].path.to_str() else {
                    continue;
                };
                found[i] = self
                    .bb_thread(search, text)
                    .map(|id| author(AgentTag::Bb, Some(id)));
            }
            pending.retain(|&i| found[i].is_none());
        }
        for i in pending {
            found[i] = [AgentTag::Codex, AgentTag::Claude, AgentTag::Bb]
                .into_iter()
                .find(|tag| items[i].markers.contains(tag))
                .map(|tag| author(tag, None));
        }
        found
    }

    fn problem(&self, path: &Path, e: &io::Error) {
        self.add_problem(unreadable(path, e));
    }

    fn add_problem(&self, problem: Problem) {
        let mut problems = self.problems.borrow_mut();
        if !problems.contains(&problem) {
            problems.push(problem);
        }
    }

    /// Opens a history file; `None` (with a problem, unless it no longer exists) when it can't be.
    fn open(&self, path: &Path) -> Option<File> {
        match open_history(path) {
            Ok(file) => Some(file),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                self.problem(path, &e);
                None
            }
        }
    }

    // bb

    /// The first bb thread that mentions `text`, is no review and has a valid id. Nothing once
    /// bb's searches took [`BB_BUDGET`] in all; the first search left out is a problem.
    fn bb_thread(&self, search: &BbSearch, text: &str) -> Option<String> {
        let reviews = self.reviews.get_or_init(|| {
            let mut reviews = HashSet::new();
            for signature in BRIEF_SIGNATURES {
                reviews.extend(self.bb_search(search, signature)?);
            }
            Some(reviews)
        });
        let reviews = reviews.as_ref()?;
        self.bb_search(search, text)?
            .into_iter()
            .find(|id| !reviews.contains(id) && is_valid_conversation_id(AgentTag::Bb, id))
    }

    /// One bb search, timed against the budget; `None` (and a problem) once it is spent.
    fn bb_search(&self, search: &BbSearch, text: &str) -> Option<Vec<String>> {
        if self.bb_spent.get() >= self.bb_budget {
            self.add_problem(Problem::new(
                codes::HISTORY_UNREADABLE,
                format!(
                    "bb's history search took {} s in all, so the other items' authors were not \
                     looked up in bb",
                    self.bb_budget.as_secs_f64()
                ),
            ));
            return None;
        }
        let started = Instant::now();
        let ids = search(text);
        self.bb_spent.set(self.bb_spent.get() + started.elapsed());
        Some(ids)
    }

    // Codex

    /// For each of the `pending` items, the UUID closest to the first match in `path` of any
    /// spelling of its path (in the order of [`spellings`]) that is followed by one and has no
    /// brief signature within `SIGNATURE_WINDOW` bytes. The file is read once for all of them.
    fn codex_ids(
        &self,
        path: &Path,
        pending: &[usize],
        needles: &[Vec<Vec<u8>>],
    ) -> Vec<Option<String>> {
        let Some(file) = self.open(path) else {
            return vec![None; pending.len()];
        };
        let wanted = Patterns::of(pending.iter().flat_map(|&i| needles[i].iter()), &[]);
        let hits = self.matches(&file, &wanted);
        pending
            .iter()
            .map(
                |&i| match self.codex_id(&file, &needles[i], &wanted, &hits) {
                    Ok(id) => id,
                    Err(e) => {
                        self.problem(path, &e);
                        None
                    }
                },
            )
            .collect()
    }

    /// One item's answer from the matches of all: each spelling's matches in order, as a search
    /// for that spelling alone would meet them; a read that failed ends that search.
    fn codex_id(
        &self,
        file: &File,
        spellings: &[Vec<u8>],
        wanted: &Patterns,
        hits: &Hits,
    ) -> io::Result<Option<String>> {
        for needle in spellings {
            let len = needle.len() as u64;
            for &hit in hits.of(wanted.index(needle)) {
                if signature_near(file, hit, len)? {
                    continue;
                }
                if let Some(id) = nearest_uuid(file, hit, len)? {
                    return Ok(Some(id));
                }
            }
            hits.error()?;
        }
        Ok(None)
    }

    /// Every occurrence of every pattern in `file`, in order for each. Reads `chunk_size` bytes at
    /// a time (plus the longest pattern's length less one, so a match starting in the chunk is
    /// whole in the read), and never past `max_bytes_per_file` (but for the one byte after a
    /// match). A path pattern must not run on into more path characters ("/a/b" vs "/a/bc"):
    /// only that next byte is checked, as Swift. A read that fails ends the search; the matches
    /// before it are kept with the error.
    fn matches(&self, file: &File, patterns: &Patterns) -> Hits {
        let mut hits = Hits {
            at: vec![Vec::new(); patterns.list.len()],
            error: None,
        };
        if let Err(e) = self.collect(file, patterns, &mut hits.at) {
            hits.error = Some(e);
        }
        hits
    }

    fn collect(&self, file: &File, patterns: &Patterns, at: &mut [Vec<u64>]) -> io::Result<()> {
        let (Some(shortest), Some(longest)) = (patterns.shortest(), patterns.longest()) else {
            return Ok(());
        };
        let limit = self.max_bytes_per_file;
        let step = self.chunk_size as u64;
        let mut offset = 0;
        while offset < limit {
            let want = (step + longest as u64 - 1).min(limit - offset) as usize;
            let chunk = read_at(file, offset, want)?;
            if chunk.len() < shortest {
                return Ok(());
            }
            // A match starting in the overlap is the next read's, unless there is none.
            let last = chunk.len() < want || offset + step >= limit;
            for (index, i) in patterns.find_all(&chunk) {
                if !last && i as u64 >= step {
                    continue;
                }
                if patterns.whole_path[index] {
                    let end = i + patterns.list[index].len();
                    let next = match chunk.get(end) {
                        Some(b) => Some(*b),
                        None => read_at(file, offset + end as u64, 1)?.first().copied(),
                    };
                    if next.is_some_and(is_path_char) {
                        continue;
                    }
                }
                at[index].push(offset + i as u64);
            }
            if last {
                return Ok(());
            }
            offset += step;
        }
        Ok(())
    }

    // Claude Code

    /// The newest session file (by modification time, then name) that mentions the path in any
    /// spelling, holds no brief signature and is named with a valid id; its name is the id. The
    /// project folders named after the item or its main checkout are searched first, as Swift;
    /// when they give nothing (or there are none), the other folders are. Listings and what each
    /// file holds come from `sessions`, read the first time an item needs them.
    fn claude_session(
        &self,
        item: &Leftover,
        needles: &[Vec<u8>],
        sessions: &mut ClaudeSessions,
    ) -> Option<String> {
        let folders = sessions.folders(self)?.to_vec();
        let encoded: HashSet<String> = [Some(item.path.as_path()), item.project.as_deref()]
            .into_iter()
            .flatten()
            .flat_map(|p| {
                let text = p.to_string_lossy();
                [encode(&text, "/ \\:"), encode(&text, "/ .\\:")]
            })
            .collect();
        let (matching, others): (Vec<PathBuf>, Vec<PathBuf>) = folders.into_iter().partition(|f| {
            let name = f.file_name().unwrap_or_default().to_string_lossy();
            encoded.iter().any(|e| name.contains(e.as_str()))
        });
        [matching, others]
            .iter()
            .find_map(|group| self.newest_session(group, needles, sessions))
    }

    /// [`claude_session`](AuthorFinder::claude_session) among the sessions in `folders`.
    fn newest_session(
        &self,
        folders: &[PathBuf],
        needles: &[Vec<u8>],
        sessions: &mut ClaudeSessions,
    ) -> Option<String> {
        let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();
        for folder in folders {
            candidates.extend(sessions.files_in(self, folder).iter().cloned());
        }
        candidates
            .sort_by(|(da, a), (db, b)| db.cmp(da).then_with(|| name_bytes(a).cmp(name_bytes(b))));
        for (_, path) in candidates {
            let Some(scanned) = sessions.scanned(self, &path) else {
                continue;
            };
            match scanned.is_session_of(needles, &sessions.wanted) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    self.problem(&path, &e);
                    continue;
                }
            }
            let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if is_valid_conversation_id(AgentTag::Claude, id) {
                return Some(id.to_string());
            }
        }
        None
    }
}

/// What the Claude Code search of one [`AuthorFinder::authors`] call has read so far: the
/// project folders, each folder's session files, and each file's matches of every item's
/// spellings and of the brief signatures. Each is read when an item first needs it, so files
/// are read in the same order as for one item at a time, and problems are met in that order.
struct ClaudeSessions {
    /// Every spelling of the items searched here, then the brief signatures.
    wanted: Patterns,
    folders: Option<Option<Vec<PathBuf>>>,
    files: HashMap<PathBuf, Vec<(SystemTime, PathBuf)>>,
    scanned: HashMap<PathBuf, Option<Rc<Hits>>>,
}

impl ClaudeSessions {
    fn new(pending: &[usize], needles: &[Vec<Vec<u8>>]) -> ClaudeSessions {
        let signatures: Vec<&[u8]> = BRIEF_SIGNATURES.iter().map(|s| s.as_bytes()).collect();
        ClaudeSessions {
            wanted: Patterns::of(pending.iter().flat_map(|&i| needles[i].iter()), &signatures),
            folders: None,
            files: HashMap::new(),
            scanned: HashMap::new(),
        }
    }

    /// The project folders, sorted by name; `None` when there are none to read.
    fn folders(&mut self, finder: &AuthorFinder) -> Option<&[PathBuf]> {
        self.folders
            .get_or_insert_with(|| project_folders(finder))
            .as_deref()
    }

    /// The `.jsonl` files directly in `folder`, with their modification times.
    fn files_in(&mut self, finder: &AuthorFinder, folder: &Path) -> &[(SystemTime, PathBuf)] {
        self.files
            .entry(folder.to_path_buf())
            .or_insert_with(|| session_files(finder, folder))
    }

    /// The matches in the session file `path`, read once; `None` when it can't be opened.
    fn scanned(&mut self, finder: &AuthorFinder, path: &Path) -> Option<Rc<Hits>> {
        let wanted = &self.wanted;
        self.scanned
            .entry(path.to_path_buf())
            .or_insert_with(|| {
                let file = finder.open(path)?;
                Some(Rc::new(finder.matches(&file, wanted)))
            })
            .clone()
    }
}

/// The folders in Claude Code's projects folder, sorted by name; `None` when it doesn't exist or
/// can't be listed (a problem).
fn project_folders(finder: &AuthorFinder) -> Option<Vec<PathBuf>> {
    let root = &finder.sources.claude_projects;
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            finder.problem(root, &e);
            return None;
        }
    };
    let mut folders = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                finder.problem(root, &e);
                break;
            }
        };
        match fs::symlink_metadata(entry.path()) {
            Ok(meta) if meta.is_dir() => folders.push(entry.path()),
            Ok(_) => {}
            Err(e) => finder.problem(&entry.path(), &e),
        }
    }
    folders.sort_by(|a, b| name_bytes(a).cmp(name_bytes(b)));
    Some(folders)
}

/// The `.jsonl` files in `folder` with their modification times (the epoch when unreadable); a
/// folder that can't be listed is a problem.
fn session_files(finder: &AuthorFinder, folder: &Path) -> Vec<(SystemTime, PathBuf)> {
    let mut files = Vec::new();
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) => {
            finder.problem(folder, &e);
            return files;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                finder.problem(folder, &e);
                break;
            }
        };
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "jsonl") {
            let date = fs::symlink_metadata(&path)
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            files.push((date, path));
        }
    }
    files
}

/// The byte strings one history read looks for, each once, with whether each must match a whole
/// path.
struct Patterns {
    list: Vec<Vec<u8>>,
    whole_path: Vec<bool>,
    index: HashMap<Vec<u8>, usize>,
    automaton: Option<AhoCorasick>,
}

impl Patterns {
    /// `paths` (whole-path matches) and `plain` strings; an empty one is never looked for (it
    /// would match nowhere, as a search for it alone).
    fn of<'a>(paths: impl Iterator<Item = &'a Vec<u8>>, plain: &[&[u8]]) -> Patterns {
        let mut patterns = Patterns {
            list: Vec::new(),
            whole_path: Vec::new(),
            index: HashMap::new(),
            automaton: None,
        };
        let all = paths
            .map(|p| (p.as_slice(), true))
            .chain(plain.iter().map(|p| (*p, false)));
        for (pattern, whole_path) in all {
            if pattern.is_empty() || patterns.index.contains_key(pattern) {
                continue;
            }
            patterns.index.insert(pattern.to_vec(), patterns.list.len());
            patterns.list.push(pattern.to_vec());
            patterns.whole_path.push(whole_path);
        }
        // Without it (it can't be built), each pattern is looked for on its own.
        patterns.automaton = AhoCorasick::builder()
            .match_kind(MatchKind::Standard)
            .build(&patterns.list)
            .ok();
        patterns
    }

    /// Where `pattern` is in the list; `None` for one never looked for.
    fn index(&self, pattern: &[u8]) -> Option<usize> {
        self.index.get(pattern).copied()
    }

    fn shortest(&self) -> Option<usize> {
        self.list.iter().map(Vec::len).min()
    }

    fn longest(&self) -> Option<usize> {
        self.list.iter().map(Vec::len).max()
    }

    /// Every occurrence of every pattern in `haystack`, overlapping ones too, as (pattern, start).
    fn find_all(&self, haystack: &[u8]) -> Vec<(usize, usize)> {
        match &self.automaton {
            Some(automaton) => automaton
                .find_overlapping_iter(haystack)
                .map(|m| (m.pattern().as_usize(), m.start()))
                .collect(),
            None => {
                let mut all = Vec::new();
                for (index, pattern) in self.list.iter().enumerate() {
                    let mut from = 0;
                    while let Some(i) = find(&haystack[from..], pattern).map(|i| i + from) {
                        all.push((index, i));
                        from = i + 1;
                    }
                }
                all
            }
        }
    }
}

/// What one read of a history file found: each pattern's offsets, in order, and the error that
/// ended the read early, if one did.
struct Hits {
    at: Vec<Vec<u64>>,
    error: Option<io::Error>,
}

impl Hits {
    /// The offsets of the pattern at `index` (none for a pattern not looked for).
    fn of(&self, index: Option<usize>) -> &[u64] {
        index
            .and_then(|i| self.at.get(i))
            .map_or(&[], Vec::as_slice)
    }

    /// The read's error, if it ended early: a search for one pattern that met no answer before it
    /// would have failed there.
    fn error(&self) -> io::Result<()> {
        match &self.error {
            None => Ok(()),
            Some(e) => Err(io::Error::new(e.kind(), e.to_string())),
        }
    }

    /// True when the session mentions the path in any of `spellings` and holds no brief
    /// signature, as searching for each in turn would answer: the first spelling found (in
    /// order) mentions it, and a read error before an answer fails the check.
    fn is_session_of(&self, spellings: &[Vec<u8>], wanted: &Patterns) -> io::Result<bool> {
        let mut mentioned = false;
        for needle in spellings {
            if !self.of(wanted.index(needle)).is_empty() {
                mentioned = true;
                break;
            }
            self.error()?;
        }
        if !mentioned {
            return Ok(false);
        }
        for signature in BRIEF_SIGNATURES {
            if !self.of(wanted.index(signature.as_bytes())).is_empty() {
                return Ok(false);
            }
            self.error()?;
        }
        Ok(true)
    }
}

/// Who made `item`, with the problems met reading the histories (`history_unreadable`). For many
/// items, use one [`AuthorFinder`].
pub fn find_author(item: &Leftover, sources: &HistorySources) -> (Option<Author>, Vec<Problem>) {
    let finder = AuthorFinder::new(sources.clone());
    let found = finder.author(item);
    (found, finder.problems())
}

/// The Terminal agents a review can be handed to (bb isn't one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentKind {
    Codex,
    Claude,
}

/// The fallback when the Mac app's settings can't be read: ties pick Claude Code (design rule 12).
pub const NO_SETTINGS_FALLBACK: AgentKind = AgentKind::Claude;

/// The installed agent that authored the most items (Swift's `suggestedAgent`). bb doesn't count.
/// Ties, and items without a usable author, give `fallback` if it is installed.
pub fn suggested_agent(
    items: &[Leftover],
    installed: &[AgentKind],
    fallback: AgentKind,
) -> Option<AgentKind> {
    let count = |kind: AgentKind, tag: AgentTag| {
        if !installed.contains(&kind) {
            return 0;
        }
        items
            .iter()
            .filter(|i| i.author.as_ref().is_some_and(|a| a.agent == tag))
            .count()
    };
    let counts = [
        (AgentKind::Codex, count(AgentKind::Codex, AgentTag::Codex)),
        (
            AgentKind::Claude,
            count(AgentKind::Claude, AgentTag::Claude),
        ),
    ];
    let top = counts.iter().map(|(_, n)| *n).max().unwrap_or(0);
    let winners: Vec<AgentKind> = counts
        .iter()
        .filter(|(_, n)| *n == top)
        .map(|(k, _)| *k)
        .collect();
    let kind = if top > 0 && winners.len() == 1 {
        winners[0]
    } else {
        fallback
    };
    installed.contains(&kind).then_some(kind)
}

fn author(agent: AgentTag, conversation_id: Option<String>) -> Author {
    let agent_name = match agent {
        AgentTag::Codex => "Codex",
        AgentTag::Claude => "Claude Code",
        AgentTag::Bb => "bb",
    };
    Author {
        agent,
        agent_name: agent_name.to_string(),
        matched: conversation_id.is_some(),
        conversation_id,
    }
}

/// The ways a history may spell `path`: as it is; for a Windows path (`C:\…`, `\\server\…`) also
/// with `/` for `\`, JSON-escaped (`\\` for `\`), and without a `\\?\` prefix.
fn spellings(path: &[u8]) -> Vec<Vec<u8>> {
    if path.is_empty() {
        return Vec::new();
    }
    let mut bases = vec![path.to_vec()];
    if let Some(plain) = path.strip_prefix(br"\\?\") {
        bases.push(plain.to_vec());
    }
    let mut out: Vec<Vec<u8>> = Vec::new();
    for base in bases {
        let windows = (base.len() >= 3
            && base[0].is_ascii_alphabetic()
            && base[1] == b':'
            && base[2] == b'\\')
            || base.starts_with(br"\\");
        let slashed: Vec<u8> = base
            .iter()
            .map(|b| if *b == b'\\' { b'/' } else { *b })
            .collect();
        let escaped: Vec<u8> = base
            .iter()
            .flat_map(|b| {
                if *b == b'\\' {
                    vec![b'\\'; 2]
                } else {
                    vec![*b]
                }
            })
            .collect();
        out.push(base);
        if windows {
            out.push(slashed);
            out.push(escaped);
        }
    }
    let mut seen = HashSet::new();
    out.retain(|s| !s.is_empty() && seen.insert(s.clone()));
    out
}

/// Claude Code names a project folder after its path with these characters turned into `-`.
fn encode(path: &str, chars: &str) -> String {
    path.chars()
        .map(|c| if chars.contains(c) { '-' } else { c })
        .collect()
}

/// True when Aftersweep's brief signature is within `SIGNATURE_WINDOW` bytes of the match.
fn signature_near(file: &File, hit: u64, len: u64) -> io::Result<bool> {
    let lo = hit.saturating_sub(SIGNATURE_WINDOW);
    let window = read_at(file, lo, ((hit - lo) + len + SIGNATURE_WINDOW) as usize)?;
    Ok(BRIEF_SIGNATURES
        .iter()
        .any(|s| find(&window, s.as_bytes()).is_some()))
}

/// The lowercase UUID nearest to the match within `ID_WINDOW` bytes on either side.
fn nearest_uuid(file: &File, hit: u64, len: u64) -> io::Result<Option<String>> {
    let lo = hit.saturating_sub(ID_WINDOW);
    let window = read_at(file, lo, ((hit - lo) + len + ID_WINDOW) as usize)?;
    let start = (hit - lo) as usize;
    let end = start + len as usize;
    let mut best: Option<(usize, &[u8])> = None;
    let mut i = 0;
    while i + 36 <= window.len() {
        let candidate = &window[i..i + 36];
        if !is_uuid(candidate) {
            i += 1;
            continue;
        }
        let r_end = i + 36;
        // After the match, before it, or overlapping it (0).
        let distance = if i >= end {
            i - end
        } else {
            start.saturating_sub(r_end)
        };
        if best.is_none_or(|(d, _)| distance < d) {
            best = Some((distance, candidate));
        }
        i = r_end;
    }
    Ok(best.map(|(_, id)| String::from_utf8_lossy(id).into_owned()))
}

/// `8-4-4-4-12` lowercase hex digits.
fn is_uuid(id: &[u8]) -> bool {
    id.len() == 36
        && id.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(b),
        })
}

fn is_path_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.'
}

/// The first occurrence of `needle` in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let (&first, rest) = needle.split_first()?;
    let mut i = 0;
    while i + needle.len() <= haystack.len() {
        let p = haystack[i..=haystack.len() - needle.len()]
            .iter()
            .position(|b| *b == first)?;
        i += p;
        if &haystack[i + 1..i + needle.len()] == rest {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Up to `len` bytes from `offset` (fewer at the end of the file).
fn read_at(mut file: &File, offset: u64, len: usize) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut data = Vec::with_capacity(len.min(CHUNK_SIZE));
    file.take(len as u64).read_to_end(&mut data)?;
    Ok(data)
}

/// Opens a regular file for reading, never through a link on Unix and never blocking on a FIFO.
fn open_history(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

fn unreadable(path: &Path, e: &io::Error) -> Problem {
    Problem::new(
        codes::HISTORY_UNREADABLE,
        format!(
            "agent history {} could not be read ({e}); authors recorded there are not shown",
            paths::display(path)
        ),
    )
}

/// The entries of `dir`, sorted by name; a folder that exists but can't be listed is a problem.
fn sorted_entries(dir: &Path, problems: &mut Vec<Problem>) -> Vec<PathBuf> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            problems.push(unreadable(dir, &e));
            return Vec::new();
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => paths.push(entry.path()),
            Err(e) => {
                problems.push(unreadable(dir, &e));
                break;
            }
        }
    }
    paths.sort_by(|a, b| name_bytes(a).cmp(name_bytes(b)));
    paths
}

fn name_bytes(path: &Path) -> &[u8] {
    path.file_name().unwrap_or_default().as_encoded_bytes()
}

fn bb_program_name() -> &'static str {
    if cfg!(windows) { "bb.exe" } else { "bb" }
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

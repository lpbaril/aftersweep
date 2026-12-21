//! The path layer every path decision goes through (design rule 7, scan part).
//!
//! Paths stay in their native form: bytes on Unix, UTF-16 on Windows. They are never round-tripped
//! through lossy Unicode or lowercased to decide anything. Two paths are the same object when their
//! [`Identity`] (Unix device + inode, Windows volume serial + file ID) is the same, never by
//! comparing text. Case rules are read from the directory itself, not assumed per system. People
//! see [`display`], which escapes control characters and invalid Unicode; JSON carries
//! [`lossless`], which keeps the exact native string.

use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Which object a path names: device + inode on Unix, volume serial + 128-bit file ID on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Identity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    volume: u64,
    #[cfg(windows)]
    file_id: [u8; 16],
}

impl Identity {
    /// The identity of the object at `path`. A final link or reparse point is not followed: its
    /// identity is the link's own.
    pub fn of(path: &Path) -> io::Result<Identity> {
        sys::identity(path)
    }
}

/// `path` with every link resolved, absolute. On Windows the `\\?\` prefix is removed only when the
/// plain form means exactly the same path (see `plain_form`); otherwise it is kept.
pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    let full = fs::canonicalize(path)?;
    #[cfg(windows)]
    let full = match full.to_str().and_then(plain_form) {
        Some(plain) => PathBuf::from(plain),
        None => full,
    };
    Ok(full)
}

/// True when `path` itself is a symbolic link, or on Windows any reparse point (junctions, mount
/// points, cloud placeholders and the like).
pub fn is_link_or_reparse(path: &Path) -> io::Result<bool> {
    Ok(link_or_reparse(&fs::symlink_metadata(path)?))
}

/// Whether names inside `dir` are case-sensitive, as that directory's file system says (links on
/// the way to `dir` are followed). macOS asks `pathconf(_PC_CASE_SENSITIVE)`. Linux goes by the
/// file system type: known case-insensitive ones (vfat, exfat, SMB, NTFS, HFS, WSL's `/mnt/c`) are
/// insensitive, known case-sensitive ones are unless the folder has the casefold attribute, and any
/// other type is an error. Windows reads the per-directory flag. An error means "not known":
/// callers should then compare names as case-insensitive (the safe direction, and the Windows
/// default) and keep the error as a problem.
pub fn dir_is_case_sensitive(dir: &Path) -> io::Result<bool> {
    sys::dir_is_case_sensitive(dir)
}

/// True when `a` and `b` name the same object (by [`Identity`]; final links are not followed).
pub fn same_path(a: &Path, b: &Path) -> io::Result<bool> {
    Ok(Identity::of(a)? == Identity::of(b)?)
}

/// `path` for people, one-to-one (two different paths never look the same), with nothing that
/// can move the cursor, change colours or reorder text. Characters in `UntrustedText.isControl`
/// (Unicode Cc, Cf, Zl, Zp) become `<E>u{1b}`, and the escape introducer `<E>` itself is doubled:
/// - Unix: `<E>` is `\`, as in Swift's `UntrustedText.escape`, so a literal `\` shows as `\\`.
///   Bytes that aren't UTF-8 become `\xff`.
/// - Windows: `\` is the separator (it can't occur inside a name), so `<E>` is `^`: a literal `^`
///   shows as `^^`, an unpaired surrogate as `^u{d800}`.
///
/// Never used to find the path again: that is what [`lossless`] is for.
pub fn display(path: &Path) -> String {
    let mut out = String::new();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        for chunk in path.as_os_str().as_bytes().utf8_chunks() {
            for c in chunk.valid().chars() {
                push_shown(&mut out, c);
            }
            for b in chunk.invalid() {
                out.push_str(&format!("{ESCAPE}x{b:02x}"));
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        for unit in char::decode_utf16(path.as_os_str().encode_wide()) {
            match unit {
                Ok(c) => push_shown(&mut out, c),
                Err(e) => out.push_str(&format!("{ESCAPE}u{{{:x}}}", e.unpaired_surrogate())),
            }
        }
    }
    out
}

/// The escape introducer of [`display`]; see there.
#[cfg(unix)]
const ESCAPE: char = '\\';
#[cfg(windows)]
const ESCAPE: char = '^';

fn push_shown(out: &mut String, c: char) {
    if c == ESCAPE {
        out.push(ESCAPE);
        out.push(ESCAPE);
    } else if is_control(c) {
        out.push_str(&format!("{ESCAPE}u{{{:x}}}", c as u32));
    } else {
        out.push(c);
    }
}

/// Unicode general categories Cc, Cf, Zl and Zp: the same set as `UntrustedText.isControl` in
/// `UntrustedText.swift` (Unicode 16; checked against Swift's own answer for every scalar).
pub fn is_control(c: char) -> bool {
    matches!(
        c as u32,
        0x0000..=0x001F
            | 0x007F..=0x009F
            | 0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x2028..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

/// A path exactly as the system spells it, for JSON: `{"utf8": "..."}` when it is valid Unicode,
/// else `{"bytes_b64": "..."}` (Unix bytes) or `{"utf16_b64": "..."}` (Windows UTF-16 code units,
/// little-endian), base64 with padding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LosslessPath {
    #[serde(rename = "utf8")]
    Utf8(String),
    #[cfg(unix)]
    #[serde(rename = "bytes_b64")]
    Bytes(#[serde(with = "b64_bytes")] Vec<u8>),
    #[cfg(windows)]
    #[serde(rename = "utf16_b64")]
    Utf16(#[serde(with = "b64_utf16")] Vec<u16>),
}

impl LosslessPath {
    /// The native string again, exactly as it was.
    pub fn to_os_string(&self) -> OsString {
        match self {
            LosslessPath::Utf8(s) => OsString::from(s),
            #[cfg(unix)]
            LosslessPath::Bytes(bytes) => {
                use std::os::unix::ffi::OsStringExt;
                OsString::from_vec(bytes.clone())
            }
            #[cfg(windows)]
            LosslessPath::Utf16(units) => {
                use std::os::windows::ffi::OsStringExt;
                OsString::from_wide(units)
            }
        }
    }
}

/// `path` in the form JSON carries; see [`LosslessPath`].
pub fn lossless(path: &Path) -> LosslessPath {
    if let Some(s) = path.to_str() {
        return LosslessPath::Utf8(s.to_owned());
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        LosslessPath::Bytes(path.as_os_str().as_bytes().to_vec())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        LosslessPath::Utf16(path.as_os_str().encode_wide().collect())
    }
}

#[cfg(unix)]
mod b64_bytes {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        STANDARD
            .decode(String::deserialize(d)?)
            .map_err(D::Error::custom)
    }
}

#[cfg(windows)]
mod b64_utf16 {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(units: &[u16], s: S) -> Result<S::Ok, S::Error> {
        let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u16>, D::Error> {
        let bytes = STANDARD
            .decode(String::deserialize(d)?)
            .map_err(D::Error::custom)?;
        if bytes.len() % 2 != 0 {
            return Err(D::Error::custom("UTF-16 bytes have odd length"));
        }
        Ok(bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect())
    }
}

/// What [`dir_size`] found. Nothing is left out silently: whatever is not in `bytes` is listed in
/// `unreadable` or `skipped`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SizeResult {
    /// Bytes on disk of everything counted: allocated blocks on Unix (so sparse files count what
    /// they really use, as the Mac app does), file length on Windows.
    pub bytes: u64,
    /// Folders and entries that could not be read; their contents are not in `bytes`.
    pub unreadable: Vec<PathBuf>,
    /// What was not entered or counted on purpose: links, junctions, mount points and every other
    /// reparse point (cloud placeholders, deduplicated files, WSL links), and anything on another
    /// volume. A link or reparse point given as the root is listed here itself.
    pub skipped: Vec<PathBuf>,
    /// Newest modification time of `path` itself and of everything read under it (links and
    /// skipped entries included, as their own entries); `None` only when `path` can't be read.
    pub newest: Option<SystemTime>,
}

/// Size of everything under `path`. Links and reparse points are never followed and never counted;
/// folders and files on another volume (device on Unix, volume serial on Windows) are not entered;
/// both kinds are listed in `skipped`. Folders themselves count 0 bytes; hard-linked files count
/// once per name, as in the Mac app. An entry that can't be read goes into `unreadable` and the walk
/// goes on; a `path` that can't be read is the only entry there, with 0 bytes.
pub fn dir_size(path: &Path) -> SizeResult {
    let mut size = SizeWalk::new(None);
    walk_together(path, &mut [&mut size]);
    size.finish().0
}

/// What [`dir_size_and_files`] listed, relative to the folder it was given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileList {
    /// Every file, plus every link, reparse point and entry on another volume (listed as itself,
    /// never followed or entered).
    pub files: Vec<PathBuf>,
    /// What could not be read outside the folders left out; its contents are not in `files`. The
    /// empty path means the folder itself.
    pub unreadable: Vec<PathBuf>,
}

/// [`dir_size`], and in the same walk every file under the folder `path`, by the same rules: links
/// and reparse points are never followed, and folders on another volume are not entered (both are
/// listed as entries themselves). A folder on the same volume for which `skip_folder` says true
/// (given the folder's name) is walked and counted in the size, but nothing in it is listed; one
/// on another volume is listed as an entry like any other, and one whose volume can't be read is
/// in `unreadable`, whatever its name. Empty folders list nothing. When `path` is a link, a
/// reparse point or not a folder, `unreadable` holds the empty path: there is no listing.
pub fn dir_size_and_files(
    path: &Path,
    skip_folder: &dyn Fn(&std::ffi::OsStr) -> bool,
) -> (SizeResult, FileList) {
    let mut size = SizeWalk::new(Some(skip_folder));
    walk_together(path, &mut [&mut size]);
    let (size, files) = size.finish();
    (size, files.unwrap_or_default())
}

/// What [`search_tree`] should do with an entry, given its name and depth (1 for the entries
/// directly in the folder searched).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visit {
    /// Report it in [`TreeSearch::found`]; a folder is not entered. The caller answers for what
    /// is in it.
    Found,
    /// Report it in [`TreeSearch::found`] and treat it like any other entry.
    Report,
    /// Treat it like any other entry: enter it when it is a folder on the same volume.
    Walk,
}

/// What [`search_tree`] met. Nothing it could not look at is left out silently.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeSearch {
    /// Entries `visit` reported.
    pub found: Vec<PathBuf>,
    /// Links and reparse points met (never followed).
    pub links: Vec<PathBuf>,
    /// Folders and entries that could not be read; what is in them was not searched.
    pub unreadable: Vec<PathBuf>,
    /// Folders not entered because they are `max_depth` levels below the top.
    pub too_deep: Vec<PathBuf>,
    /// Folders not entered because they are on another volume (a mount point inside the tree).
    pub other_volumes: Vec<PathBuf>,
    /// The search stopped after looking at `max_entries` entries: the rest was not looked at.
    pub too_many: bool,
}

/// Looks at the name of every entry under the folder `path`, by the rules of [`dir_size`]: links
/// and reparse points are never followed (they are listed in `links`), and folders on another
/// volume are not entered (`other_volumes`). Folders `max_depth` levels down are not entered
/// either (`too_deep`), and the search stops after `max_entries` entries (`too_many`). `visit`
/// decides, by name and depth, what is reported, and an entry it reports as [`Visit::Found`] is
/// not entered. Nothing else is left out: every entry not entered is in one of the lists. When
/// `path` is not a folder that can be listed, it is in `unreadable`.
pub fn search_tree(
    path: &Path,
    max_depth: usize,
    max_entries: usize,
    visit: &dyn Fn(&std::ffi::OsStr, usize) -> Visit,
) -> TreeSearch {
    let mut search = SearchWalk::new(max_depth, max_entries, visit);
    walk_together(path, &mut [&mut search]);
    search.finish()
}

/// One entry met by [`walk_together`] (or the folder it starts at), read at most once for all the
/// walks that look at it: its name, its own metadata (links not followed) and its volume.
pub(crate) struct Seen<'a> {
    path: PathBuf,
    name: std::ffi::OsString,
    entry: Option<&'a fs::DirEntry>,
    meta: std::cell::OnceCell<io::Result<fs::Metadata>>,
    volume: std::cell::OnceCell<Option<u64>>,
}

impl<'a> Seen<'a> {
    fn root(path: &Path) -> Seen<'a> {
        Seen {
            path: path.to_path_buf(),
            name: path.file_name().unwrap_or_default().to_os_string(),
            entry: None,
            meta: std::cell::OnceCell::new(),
            volume: std::cell::OnceCell::new(),
        }
    }

    fn entry(entry: &'a fs::DirEntry) -> Seen<'a> {
        Seen {
            path: entry.path(),
            name: entry.file_name(),
            entry: Some(entry),
            meta: std::cell::OnceCell::new(),
            volume: std::cell::OnceCell::new(),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn name(&self) -> &std::ffi::OsStr {
        &self.name
    }

    /// Without following links: the folder's `symlink_metadata` for the start, and for an entry
    /// its directory listing's own data (lstat on Unix, the listing's record on Windows).
    pub(crate) fn meta(&self) -> &io::Result<fs::Metadata> {
        self.meta.get_or_init(|| match self.entry {
            Some(entry) => entry.metadata(),
            None => fs::symlink_metadata(&self.path),
        })
    }

    /// The volume it is on ([`sys::volume`], from [`meta`](Seen::meta)); `None` when it can't be
    /// read.
    fn volume(&self) -> Option<u64> {
        *self.volume.get_or_init(|| match self.meta() {
            Ok(meta) => sys::volume(&self.path, meta).ok(),
            Err(_) => None,
        })
    }
}

/// Where one of the walks of [`walk_together`] is, in a folder it entered.
#[derive(Debug, Clone)]
pub(crate) struct DirState {
    /// 0 for the folder the walk started at.
    pub(crate) depth: usize,
    /// The folder's path relative to the start while files are listed in it.
    rel: Option<PathBuf>,
}

impl DirState {
    /// The folder a walk starts at, with no files listed.
    pub(crate) fn top() -> DirState {
        DirState {
            depth: 0,
            rel: None,
        }
    }

    /// A folder inside this one, with no files listed.
    pub(crate) fn below(&self) -> DirState {
        DirState {
            depth: self.depth + 1,
            rel: None,
        }
    }
}

/// What a walk does after looking at an entry.
pub(crate) enum Step {
    /// Go on with the next entry.
    Next,
    /// Enter this entry (a folder) and go on.
    Enter(DirState),
    /// Look at nothing more in this folder.
    Break,
    /// Look at nothing more at all.
    Stop,
}

/// One of the walks [`walk_together`] runs over a tree. Each keeps its own counts and records.
pub(crate) trait Walk {
    /// Given the folder the walks start at: the state to enter it with, or `None`.
    fn start(&mut self, root: &Seen) -> Option<DirState>;
    /// `dir`, which this walk entered, could not be listed.
    fn unlistable(&mut self, dir: &Path, state: &DirState, error: &io::Error);
    /// The next entry of `dir`, or the error that broke its listing off.
    fn entry(&mut self, dir: &Path, state: &DirState, entry: Result<&Seen, &io::Error>) -> Step;
}

/// Runs several walks over the tree at `path` in one pass: each folder is listed once, and each
/// entry's metadata and volume read once, for all the walks that entered the folder. A folder is
/// entered when any walk enters it, and each walk sees exactly the folders and entries it would
/// see alone, in the same order: every walk goes depth first, from a stack its subfolders are
/// pushed onto in listing order, and a stack walk of the shared tree restricted to the folders
/// one walk entered is that walk's own.
pub(crate) fn walk_together(path: &Path, walks: &mut [&mut dyn Walk]) {
    const MAX: usize = 3;
    assert!(
        walks.len() <= MAX,
        "walk_together takes at most {MAX} walks"
    );
    let root = Seen::root(path);
    let mut first: [Option<DirState>; MAX] = Default::default();
    for (state, walk) in first.iter_mut().zip(walks.iter_mut()) {
        *state = walk.start(&root);
    }
    let mut live = [true; MAX];
    let mut pending = vec![(path.to_path_buf(), first)];
    while let Some((dir, mut states)) = pending.pop() {
        for (state, live) in states.iter_mut().zip(live) {
            if !live {
                *state = None;
            }
        }
        if states.iter().all(Option::is_none) {
            continue;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                for (walk, state) in walks.iter_mut().zip(&states) {
                    if let Some(state) = state {
                        walk.unlistable(&dir, state, &e);
                    }
                }
                continue;
            }
        };
        for entry in entries {
            let seen = entry.as_ref().map(Seen::entry);
            let seen = seen.as_ref().map_err(|e| *e);
            let mut enter: [Option<DirState>; MAX] = Default::default();
            for (i, walk) in walks.iter_mut().enumerate() {
                let Some(state) = &states[i] else { continue };
                match walk.entry(&dir, state, seen) {
                    Step::Next => {}
                    Step::Enter(inner) => enter[i] = Some(inner),
                    Step::Break => states[i] = None,
                    Step::Stop => {
                        states[i] = None;
                        live[i] = false;
                    }
                }
            }
            if let Ok(seen) = seen
                && enter.iter().any(Option::is_some)
            {
                pending.push((seen.path.clone(), enter));
            }
            if states.iter().all(Option::is_none) {
                break;
            }
        }
    }
}

/// The walk behind [`dir_size`] and [`dir_size_and_files`]; files are listed only when `listing`
/// is given, and only outside the folders it leaves out.
pub(crate) struct SizeWalk<'a> {
    listing: Option<&'a dyn Fn(&std::ffi::OsStr) -> bool>,
    result: SizeResult,
    list: Option<FileList>,
    volume: u64,
}

impl<'a> SizeWalk<'a> {
    pub(crate) fn new(listing: Option<&'a dyn Fn(&std::ffi::OsStr) -> bool>) -> SizeWalk<'a> {
        SizeWalk {
            listing,
            result: SizeResult::default(),
            list: listing.map(|_| FileList::default()),
            volume: 0,
        }
    }

    /// The size, and the files when they were listed.
    pub(crate) fn finish(self) -> (SizeResult, Option<FileList>) {
        let mut list = self.list;
        if let Some(list) = list.as_mut() {
            list.files.sort();
        }
        (self.result, list)
    }

    /// The empty path while files are listed: the start folder's own place in the list.
    fn here(&self) -> Option<PathBuf> {
        self.listing.map(|_| PathBuf::new())
    }
}

impl Walk for SizeWalk<'_> {
    fn start(&mut self, root: &Seen) -> Option<DirState> {
        let path = root.path();
        let here = self.here();
        let meta = match root.meta() {
            Ok(meta) => meta,
            Err(_) => {
                self.result.unreadable.push(path.to_path_buf());
                list_unreadable(&mut self.list, &here);
                return None;
            }
        };
        note_modified(&mut self.result, meta);
        if link_or_reparse(meta) {
            self.result.skipped.push(path.to_path_buf());
            // Not a folder that can be listed: its files are unknown, never "none".
            list_unreadable(&mut self.list, &here);
            return None;
        }
        if !meta.is_dir() {
            self.result.bytes = on_disk(meta);
            list_unreadable(&mut self.list, &here);
            return None;
        }
        let Some(volume) = root.volume() else {
            self.result.unreadable.push(path.to_path_buf());
            list_unreadable(&mut self.list, &here);
            return None;
        };
        self.volume = volume;
        Some(DirState {
            depth: 0,
            rel: here,
        })
    }

    fn unlistable(&mut self, dir: &Path, state: &DirState, _error: &io::Error) {
        list_unreadable(&mut self.list, &state.rel);
        self.result.unreadable.push(dir.to_path_buf());
    }

    fn entry(&mut self, dir: &Path, state: &DirState, entry: Result<&Seen, &io::Error>) -> Step {
        let Ok(entry) = entry else {
            // The listing broke off: what is left of this folder is not known.
            list_unreadable(&mut self.list, &state.rel);
            self.result.unreadable.push(dir.to_path_buf());
            return Step::Break;
        };
        let child = entry.path();
        let child_rel = state.rel.as_ref().map(|r| r.join(entry.name()));
        let Ok(meta) = entry.meta() else {
            list_unreadable(&mut self.list, &child_rel);
            self.result.unreadable.push(child.to_path_buf());
            return Step::Next;
        };
        note_modified(&mut self.result, meta);
        if link_or_reparse(meta) {
            list_file(&mut self.list, &child_rel);
            self.result.skipped.push(child.to_path_buf());
        } else if meta.is_dir() {
            match entry.volume() {
                Some(v) if v == self.volume => {
                    let skip = self.listing.is_some_and(|skip| skip(entry.name()));
                    return Step::Enter(DirState {
                        depth: state.depth + 1,
                        rel: child_rel.filter(|_| !skip),
                    });
                }
                Some(_) => {
                    list_file(&mut self.list, &child_rel);
                    self.result.skipped.push(child.to_path_buf());
                }
                None => {
                    list_unreadable(&mut self.list, &child_rel);
                    self.result.unreadable.push(child.to_path_buf());
                }
            }
        } else if sys::file_on_volume(meta, self.volume) {
            list_file(&mut self.list, &child_rel);
            self.result.bytes = self.result.bytes.saturating_add(on_disk(meta));
        } else {
            list_file(&mut self.list, &child_rel);
            self.result.skipped.push(child.to_path_buf());
        }
        Step::Next
    }
}

/// The walk behind [`search_tree`].
pub(crate) struct SearchWalk<'a> {
    max_depth: usize,
    max_entries: usize,
    visit: &'a dyn Fn(&std::ffi::OsStr, usize) -> Visit,
    seen: usize,
    volume: u64,
    result: TreeSearch,
}

impl<'a> SearchWalk<'a> {
    pub(crate) fn new(
        max_depth: usize,
        max_entries: usize,
        visit: &'a dyn Fn(&std::ffi::OsStr, usize) -> Visit,
    ) -> SearchWalk<'a> {
        SearchWalk {
            max_depth,
            max_entries,
            visit,
            seen: 0,
            volume: 0,
            result: TreeSearch::default(),
        }
    }

    pub(crate) fn finish(self) -> TreeSearch {
        let mut result = self.result;
        result.found.sort();
        result.links.sort();
        result.too_deep.sort();
        result.other_volumes.sort();
        result.unreadable.sort();
        result
    }
}

impl Walk for SearchWalk<'_> {
    fn start(&mut self, root: &Seen) -> Option<DirState> {
        let volume = match root.meta() {
            Ok(meta) if meta.is_dir() && !link_or_reparse(meta) => root.volume(),
            _ => None,
        };
        let Some(volume) = volume else {
            self.result.unreadable.push(root.path().to_path_buf());
            return None;
        };
        self.volume = volume;
        Some(DirState {
            depth: 0,
            rel: None,
        })
    }

    fn unlistable(&mut self, dir: &Path, _state: &DirState, _error: &io::Error) {
        self.result.unreadable.push(dir.to_path_buf());
    }

    fn entry(&mut self, dir: &Path, state: &DirState, entry: Result<&Seen, &io::Error>) -> Step {
        if self.seen >= self.max_entries {
            self.result.too_many = true;
            return Step::Stop;
        }
        self.seen += 1;
        let Ok(entry) = entry else {
            // The listing broke off: what is left of this folder is not known.
            self.result.unreadable.push(dir.to_path_buf());
            return Step::Break;
        };
        let child = entry.path();
        let depth = state.depth;
        match (self.visit)(entry.name(), depth + 1) {
            Visit::Found => {
                self.result.found.push(child.to_path_buf());
                return Step::Next;
            }
            Visit::Report => self.result.found.push(child.to_path_buf()),
            Visit::Walk => {}
        }
        let Ok(meta) = entry.meta() else {
            self.result.unreadable.push(child.to_path_buf());
            return Step::Next;
        };
        if link_or_reparse(meta) {
            self.result.links.push(child.to_path_buf());
        } else if meta.is_dir() {
            match entry.volume() {
                Some(v) if v == self.volume && depth + 1 >= self.max_depth => {
                    self.result.too_deep.push(child.to_path_buf())
                }
                Some(v) if v == self.volume => return Step::Enter(state.below()),
                Some(_) => self.result.other_volumes.push(child.to_path_buf()),
                None => self.result.unreadable.push(child.to_path_buf()),
            }
        }
        Step::Next
    }
}

/// Records `rel` (when files are being listed there) as unreadable.
fn list_unreadable(list: &mut Option<FileList>, rel: &Option<PathBuf>) {
    if let (Some(list), Some(rel)) = (list.as_mut(), rel) {
        list.unreadable.push(rel.clone());
    }
}

/// Records `rel` (when files are being listed there) as a file.
fn list_file(list: &mut Option<FileList>, rel: &Option<PathBuf>) {
    if let (Some(list), Some(rel)) = (list.as_mut(), rel) {
        list.files.push(rel.clone());
    }
}

fn note_modified(result: &mut SizeResult, meta: &fs::Metadata) {
    if let Ok(modified) = meta.modified() {
        result.newest = result.newest.max(Some(modified));
    }
}

pub(crate) fn link_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn on_disk(meta: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.blocks().saturating_mul(512)
    }
    #[cfg(windows)]
    {
        meta.len()
    }
}

/// The plain form of a verbatim (`\\?\`) path when it names exactly the same path, else `None`.
/// `\\?\C:\x` → `C:\x` and `\\?\UNC\server\share\x` → `\\server\share\x`, only when the result is
/// shorter than `MAX_PATH` and no component is changed by Win32 path parsing: no `.` or `..`, no
/// trailing dot or space, no reserved device name (`CON`, `NUL.txt`, `COM1`...), no character Win32
/// treats specially.
#[cfg(any(windows, test))]
fn plain_form(verbatim: &str) -> Option<String> {
    let (plain, rest) = if let Some(rest) = verbatim.strip_prefix(r"\\?\UNC\") {
        // At least a server and a share.
        if rest.split('\\').count() < 2 {
            return None;
        }
        (format!(r"\\{rest}"), rest)
    } else {
        let rest = verbatim.strip_prefix(r"\\?\")?;
        let drive = rest.as_bytes();
        if drive.len() < 3
            || !drive[0].is_ascii_alphabetic()
            || drive[1] != b':'
            || drive[2] != b'\\'
        {
            return None;
        }
        (rest.to_owned(), &rest[3..])
    };
    const MAX_PATH: usize = 260;
    if plain.encode_utf16().count() >= MAX_PATH {
        return None;
    }
    if !rest.is_empty() && !rest.split('\\').all(plain_component) {
        return None;
    }
    Some(plain)
}

#[cfg(any(windows, test))]
fn plain_component(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.ends_with(['.', ' '])
        && !name.chars().any(|c| {
            (c as u32) < 0x20 || matches!(c, '<' | '>' | ':' | '"' | '/' | '|' | '?' | '*')
        })
        && !reserved_device_name(name)
}

/// `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM0`–`COM9`, `LPT0`–`LPT9` (and the
/// superscript-digit forms), in any case, with or without an extension or trailing spaces.
#[cfg(any(windows, test))]
fn reserved_device_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    let upper = base.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let mut chars = upper.chars();
    let prefix: String = chars.by_ref().take(3).collect();
    let digit = chars.next();
    (prefix == "COM" || prefix == "LPT")
        && matches!(digit, Some('0'..='9' | '¹' | '²' | '³'))
        && chars.next().is_none()
}

/// How a Linux file system compares names.
#[cfg(any(target_os = "linux", target_os = "android", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinuxFsCase {
    /// Case-sensitive, unless the folder has the casefold attribute (ext4, f2fs, tmpfs, bcachefs).
    SensitiveUnlessCasefold,
    Insensitive,
}

/// The case rule of a Linux file system from its `statfs` magic number (`linux/magic.h`); `None`
/// when it is not known. 9p is WSL's `/mnt/c` (drvfs) only when running under WSL.
#[cfg(any(target_os = "linux", target_os = "android", test))]
pub(crate) fn linux_fs_case(magic: u64, wsl: bool) -> Option<LinuxFsCase> {
    const V9FS: u64 = 0x0102_1997;
    match magic {
        0xEF53 // ext2, ext3, ext4
        | 0x5846_5342 // xfs
        | 0x9123_683E // btrfs
        | 0x0102_1994 // tmpfs
        | 0x8584_58F6 // ramfs
        | 0xF2F5_2010 // f2fs
        | 0x2FC1_2FC1 // zfs
        | 0x794C_7630 // overlayfs
        | 0xCA45_1A4E // bcachefs
        | 0x5265_4973 // reiserfs
        | 0x3153_464A // jfs
        | 0x3434 // nilfs2
        | 0xF15F // ecryptfs
        | 0x7371_7368 // squashfs
        => Some(LinuxFsCase::SensitiveUnlessCasefold),
        0x4D44 // vfat, msdos
        | 0x2011_BAB0 // exfat
        | 0xFF53_4D42 // cifs
        | 0xFE53_4D42 // smb2
        | 0x517B // smb
        | 0x7366_746E // ntfs3 (also loaded for the "ntfs" type since Linux 6.9)
        | 0x5346_544E // the old read-only ntfs driver
        | 0x482B // hfsplus
        | 0x4244 // hfs
        => Some(LinuxFsCase::Insensitive),
        V9FS if wsl => Some(LinuxFsCase::Insensitive),
        _ => None,
    }
}

/// True when running under WSL (its interop entry is registered with binfmt_misc).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn running_under_wsl() -> bool {
    ["WSLInterop", "WSLInterop-late"]
        .iter()
        .any(|name| Path::new("/proc/sys/fs/binfmt_misc").join(name).exists())
}

/// `statfs` of the file system holding `path`, links followed. Nothing is opened.
#[cfg(unix)]
pub(crate) fn statfs(path: &Path) -> io::Result<libc::statfs> {
    sys::statfs(path)
}

/// The file system magic number in `info` (`linux/magic.h`).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn statfs_magic(info: &libc::statfs) -> u64 {
    // `f_type` is a signed word on glibc (32 bits on 32-bit systems) and unsigned on musl.
    // Every magic fits in 32 bits, so going through `u32` never sign-extends one.
    #[allow(clippy::unnecessary_cast)]
    let magic = info.f_type as u32 as u64;
    magic
}

#[cfg(unix)]
mod sys {
    use super::Identity;
    use std::ffi::CString;
    use std::fs;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    pub fn identity(path: &Path) -> io::Result<Identity> {
        let meta = fs::symlink_metadata(path)?;
        Ok(Identity {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }

    /// The device a folder is on.
    pub fn volume(_path: &Path, meta: &fs::Metadata) -> io::Result<u64> {
        Ok(meta.dev())
    }

    /// A file can sit on another device (a bind mount), so files are checked too.
    pub fn file_on_volume(meta: &fs::Metadata, volume: u64) -> bool {
        meta.dev() == volume
    }

    fn c_path(path: &Path) -> io::Result<CString> {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))
    }

    pub fn statfs(path: &Path) -> io::Result<libc::statfs> {
        let c = c_path(path)?;
        // SAFETY: `statfs` is a plain C struct, for which all zero bytes are a valid value.
        let mut info: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c` is a NUL-terminated string that outlives the call; `info` is writable.
        if unsafe { libc::statfs(c.as_ptr(), &mut info) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info)
    }

    #[cfg(target_os = "macos")]
    pub fn dir_is_case_sensitive(dir: &Path) -> io::Result<bool> {
        let c = c_path(dir)?;
        // SAFETY: `__error` returns this thread's errno location, which is always valid to write.
        unsafe { *libc::__error() = 0 };
        // SAFETY: `c` is a NUL-terminated string that outlives the call.
        let answer = unsafe { libc::pathconf(c.as_ptr(), libc::_PC_CASE_SENSITIVE) };
        match answer {
            1 => Ok(true),
            0 => Ok(false),
            _ => {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(0) {
                    Err(io::Error::other(format!(
                        "pathconf(_PC_CASE_SENSITIVE) gave {answer}"
                    )))
                } else {
                    Err(err)
                }
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub fn dir_is_case_sensitive(dir: &Path) -> io::Result<bool> {
        use super::{LinuxFsCase, linux_fs_case};
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        /// `FS_CASEFOLD_FL` from `linux/fs.h`.
        const FS_CASEFOLD_FL: libc::c_int = 0x4000_0000;

        let c = c_path(dir)?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NONBLOCK;
        // SAFETY: `c` is a NUL-terminated string that outlives the call.
        let fd = unsafe { libc::open(c.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just opened here and nothing else owns it.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };

        // SAFETY: `statfs` is a plain C struct, for which all zero bytes are a valid value.
        let mut fs_info: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: `fd` is open; `fs_info` is a writable `statfs`.
        if unsafe { libc::fstatfs(fd.as_raw_fd(), &mut fs_info) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let magic = super::statfs_magic(&fs_info);
        match linux_fs_case(magic, super::running_under_wsl()) {
            Some(LinuxFsCase::Insensitive) => return Ok(false),
            Some(LinuxFsCase::SensitiveUnlessCasefold) => {}
            None => {
                return Err(io::Error::other(format!(
                    "case rules of file system type {magic:#x} are not known"
                )));
            }
        }

        let mut attrs: libc::c_int = 0;
        // SAFETY: FS_IOC_GETFLAGS writes one int through the pointer, which points at `attrs`.
        let r = unsafe { libc::ioctl(fd.as_raw_fd(), libc::FS_IOC_GETFLAGS, &mut attrs) };
        if r == -1 {
            let err = io::Error::last_os_error();
            // No attribute flags on this file system at all, so no casefold either.
            return match err.raw_os_error() {
                Some(libc::ENOTTY | libc::EOPNOTSUPP | libc::EINVAL | libc::ENOSYS) => Ok(true),
                _ => Err(err),
            };
        }
        Ok(attrs & FS_CASEFOLD_FL == 0)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android")))]
    pub fn dir_is_case_sensitive(dir: &Path) -> io::Result<bool> {
        let _ = c_path(dir)?;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "case sensitivity is not known on this system",
        ))
    }
}

#[cfg(windows)]
mod sys {
    use super::Identity;
    use std::ffi::c_void;
    use std::fs;
    use std::io;
    use std::mem::size_of;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_CASE_SENSITIVE_INFORMATION, FileCaseSensitiveInformation, NtQueryInformationFile,
    };
    use windows_sys::Win32::Foundation::RtlNtStatusToDosError;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo,
        GetFileInformationByHandleEx,
    };
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
    use windows_sys::Win32::System::SystemServices::FILE_CS_FLAG_CASE_SENSITIVE_DIR;

    /// Opens `path` to read its attributes only (files and folders alike). With `follow` false a
    /// final reparse point is opened itself, never its target. std opens it, so paths longer than
    /// `MAX_PATH` work (std adds the `\\?\` prefix where needed).
    fn open(path: &Path, follow: bool) -> io::Result<fs::File> {
        let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
        if !follow {
            flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(flags)
            .open(path)
    }

    pub fn identity(path: &Path) -> io::Result<Identity> {
        let handle = open(path, false)?;
        let mut info = FILE_ID_INFO::default();
        // SAFETY: `handle` is open for the whole call; `info` is a writable FILE_ID_INFO whose
        // exact size is passed.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle.as_raw_handle(),
                FileIdInfo,
                (&mut info as *mut FILE_ID_INFO).cast::<c_void>(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Identity {
            volume: info.VolumeSerialNumber,
            file_id: info.FileId.Identifier,
        })
    }

    /// The volume serial a folder is on (std does not give it on stable, so the folder is opened).
    pub fn volume(path: &Path, _meta: &fs::Metadata) -> io::Result<u64> {
        identity(path).map(|id| id.volume)
    }

    /// A file can only be on another volume through a reparse point, and those are skipped before.
    pub fn file_on_volume(_meta: &fs::Metadata, _volume: u64) -> bool {
        true
    }

    pub fn dir_is_case_sensitive(dir: &Path) -> io::Result<bool> {
        let handle = open(dir, true)?;
        let mut status_block = IO_STATUS_BLOCK::default();
        let mut info = FILE_CASE_SENSITIVE_INFORMATION::default();
        // SAFETY: `handle` is open for the whole call; `status_block` and `info` are writable
        // and `info`'s exact size is passed.
        let status = unsafe {
            NtQueryInformationFile(
                handle.as_raw_handle(),
                &mut status_block,
                (&mut info as *mut FILE_CASE_SENSITIVE_INFORMATION).cast::<c_void>(),
                size_of::<FILE_CASE_SENSITIVE_INFORMATION>() as u32,
                FileCaseSensitiveInformation,
            )
        };
        if status < 0 {
            // SAFETY: only maps one status number to another.
            let code = unsafe { RtlNtStatusToDosError(status) };
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        Ok(info.Flags & FILE_CS_FLAG_CASE_SENSITIVE_DIR != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_prefix_is_dropped_only_when_lossless() {
        assert_eq!(
            plain_form(r"\\?\C:\Users\me\x").as_deref(),
            Some(r"C:\Users\me\x")
        );
        assert_eq!(plain_form(r"\\?\C:\").as_deref(), Some(r"C:\"));
        assert_eq!(
            plain_form(r"\\?\UNC\server\share\x").as_deref(),
            Some(r"\\server\share\x")
        );
        for kept in [
            r"\\?\C:\x\trailing.",
            r"\\?\C:\x\trailing ",
            r"\\?\C:\x\..\y",
            r"\\?\C:\x\.\y",
            r"\\?\C:\x\NUL",
            r"\\?\C:\x\con.txt",
            r"\\?\C:\x\Com1 .log",
            r"\\?\C:\x\LPT²",
            r"\\?\C:\x\a:stream",
            r"\\?\C:\x\a*b",
            r"\\?\C:\x\\y",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1\x",
            r"\\?\Volume{12345678-0000-0000-0000-000000000000}\x",
            r"C:\already\plain",
            r"\\?\UNC\",
            r"\\?\UNC\server",
        ] {
            assert_eq!(plain_form(kept), None, "{kept}");
        }
        let long = format!(r"\\?\C:\{}", "a".repeat(260));
        assert_eq!(plain_form(&long), None);
        assert!(!reserved_device_name("COM10"));
        assert!(!reserved_device_name("console"));
        assert!(reserved_device_name("conout$"));
    }

    #[test]
    fn is_control_is_untrusted_text_is_control() {
        for c in [
            '\0', '\x1b', '\x7f', '\u{85}', '\u{ad}', '\u{200b}', '\u{2028}', '\u{2029}',
        ] {
            assert!(is_control(c), "{c:?}");
        }
        for c in ['a', ' ', 'é', '\u{a0}', '\u{2027}', '\u{2030}', '🙂'] {
            assert!(!is_control(c), "{c:?}");
        }
    }

    #[test]
    fn linux_case_rules_follow_the_file_system_type() {
        use LinuxFsCase::*;
        for (magic, case) in [
            (0xEF53, SensitiveUnlessCasefold),
            (0x9123_683E, SensitiveUnlessCasefold),
            (0x0102_1994, SensitiveUnlessCasefold),
            (0x794C_7630, SensitiveUnlessCasefold),
            (0x4D44, Insensitive),
            (0x2011_BAB0, Insensitive),
            (0xFF53_4D42, Insensitive),
            (0xFE53_4D42, Insensitive),
            (0x7366_746E, Insensitive),
            (0x5346_544E, Insensitive),
        ] {
            assert_eq!(linux_fs_case(magic, false), Some(case), "{magic:#x}");
            assert_eq!(
                linux_fs_case(magic, true),
                Some(case),
                "{magic:#x} under WSL"
            );
        }
        // 9p is WSL's /mnt/c under WSL, and unknown anywhere else; FUSE and NFS are unknown.
        assert_eq!(linux_fs_case(0x0102_1997, true), Some(Insensitive));
        assert_eq!(linux_fs_case(0x0102_1997, false), None);
        assert_eq!(linux_fs_case(0x6573_5546, false), None);
        assert_eq!(linux_fs_case(0x6969, false), None);
    }
}

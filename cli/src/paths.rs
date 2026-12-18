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
/// the way to `dir` are followed). macOS asks `pathconf(_PC_CASE_SENSITIVE)`; Linux is
/// case-sensitive unless the folder has the casefold attribute; Windows reads the per-directory
/// flag. An error means "not known": callers should then compare names as case-insensitive (the
/// safe direction, and the Windows default) and keep the error as a problem.
pub fn dir_is_case_sensitive(dir: &Path) -> io::Result<bool> {
    sys::dir_is_case_sensitive(dir)
}

/// True when `a` and `b` name the same object (by [`Identity`]; final links are not followed).
pub fn same_path(a: &Path, b: &Path) -> io::Result<bool> {
    Ok(Identity::of(a)? == Identity::of(b)?)
}

/// `path` for people: control and invisible formatting characters (as `UntrustedText.isControl` in
/// the Mac app) become `\u{..}`; bytes that aren't UTF-8 on Unix become `\x..`; unpaired surrogates
/// on Windows become `\u{d8..}`. Never used to find the path again: that is what [`lossless`] is for.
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
                out.push_str(&format!("\\x{b:02x}"));
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        for unit in char::decode_utf16(path.as_os_str().encode_wide()) {
            match unit {
                Ok(c) => push_shown(&mut out, c),
                Err(e) => out.push_str(&format!("\\u{{{:x}}}", e.unpaired_surrogate())),
            }
        }
    }
    out
}

fn push_shown(out: &mut String, c: char) {
    if is_control(c) {
        out.extend(c.escape_unicode());
    } else {
        out.push(c);
    }
}

/// Unicode general categories Cc, Cf, Zl and Zp: the same set as `UntrustedText.isControl` in
/// `UntrustedText.swift` (Unicode 16; checked against Swift's own answer for every scalar).
fn is_control(c: char) -> bool {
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

/// What [`dir_size`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SizeResult {
    /// Bytes on disk of everything counted: allocated blocks on Unix (so sparse files count what
    /// they really use, as the Mac app does), file length on Windows.
    pub bytes: u64,
    /// Folders and entries that could not be read; their contents are not in `bytes`.
    pub unreadable: Vec<PathBuf>,
}

/// Size of everything under `path`. Links and reparse points are never followed and count 0 bytes
/// (a link given as `path` too); folders on another volume (device on Unix, volume serial on
/// Windows) are skipped. Folders themselves count 0 bytes; hard-linked files count once per name,
/// as in the Mac app. An entry that can't be read goes into `unreadable` and the walk goes on; a
/// `path` that can't be read is the only entry there, with 0 bytes.
pub fn dir_size(path: &Path) -> SizeResult {
    let mut result = SizeResult::default();
    let root = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(_) => {
            result.unreadable.push(path.to_path_buf());
            return result;
        }
    };
    if link_or_reparse(&root) {
        return result;
    }
    if !root.is_dir() {
        result.bytes = on_disk(&root);
        return result;
    }
    let Ok(volume) = sys::volume(path, &root) else {
        result.unreadable.push(path.to_path_buf());
        return result;
    };
    let mut pending = vec![path.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            result.unreadable.push(dir);
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                // The listing broke off: what is left of this folder is not known.
                result.unreadable.push(dir.clone());
                break;
            };
            let child = entry.path();
            // Does not follow links: lstat on Unix, the directory listing's own data on Windows.
            let Ok(meta) = entry.metadata() else {
                result.unreadable.push(child);
                continue;
            };
            if link_or_reparse(&meta) {
                continue;
            }
            if meta.is_dir() {
                match sys::volume(&child, &meta) {
                    Ok(v) if v == volume => pending.push(child),
                    Ok(_) => {}
                    Err(_) => result.unreadable.push(child),
                }
            } else if sys::file_on_volume(&meta, volume) {
                result.bytes = result.bytes.saturating_add(on_disk(&meta));
            }
        }
    }
    result
}

fn link_or_reparse(meta: &fs::Metadata) -> bool {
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
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::ptr;
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_CASE_SENSITIVE_INFORMATION, FileCaseSensitiveInformation, NtQueryInformationFile,
    };
    use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, RtlNtStatusToDosError};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo,
        GetFileInformationByHandleEx, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
    use windows_sys::Win32::System::SystemServices::FILE_CS_FLAG_CASE_SENSITIVE_DIR;

    /// Opens `path` to read its attributes only (files and folders alike). With `follow` false a
    /// final reparse point is opened itself, never its target.
    fn open(path: &Path, follow: bool) -> io::Result<OwnedHandle> {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path contains a NUL character",
            ));
        }
        wide.push(0);
        let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
        if !follow {
            flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        // SAFETY: `wide` is NUL-terminated and outlives the call; the security attributes and
        // template handle may be null.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                OPEN_EXISTING,
                flags,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `handle` was just opened here and nothing else owns or closes it.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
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

    /// A file can only be on another volume through a reparse point, and those are skipped.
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
}

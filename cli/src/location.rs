//! Where an item lives (design rule 10): on a local disk, in a cloud provider's folder, on a
//! network share, or on a WSL-backed file system. Anything but [`Location::Local`] is report-only,
//! so every doubt ends in a non-local answer, [`Location::Unknown`] when nothing more is known.
//!
//! Cloud folders are found from the providers' own registrations ([`detect`]) and matched by
//! [`Identity`], never by comparing path text. Network and WSL come from the file system type.
//! Only metadata of the item's path and its ancestors is read; no file inside an item is opened,
//! so online-only files are never downloaded.

use crate::paths::{self, Identity};
use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Where an item lives. JSON: `{"kind":"local"}`, `{"kind":"cloud","provider":"OneDrive"}`, …
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Location {
    Local,
    Cloud { provider: String },
    Network,
    Wsl,
    Unknown { reason: String },
}

/// A folder a cloud provider keeps in sync, and that provider's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudRoot {
    pub path: PathBuf,
    pub provider: String,
}

/// What [`classify`] needs to know about this computer, found once by [`detect`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LocationEnv {
    pub cloud_roots: Vec<CloudRoot>,
    /// Running under WSL, where `/mnt/<drive>` and 9p/drvfs mounts are Windows drives.
    pub wsl: bool,
}

/// Finds the cloud folders registered for the user whose home is `home`, and whether this is WSL.
/// Registrations that can't be read leave fewer roots, never an error.
///
/// - Dropbox: its `info.json` (`~/.dropbox`, or `AppData\Local` / `AppData\Roaming` on Windows).
/// - macOS: `~/Library/CloudStorage` (and each provider folder in it) and iCloud Drive's
///   `~/Library/Mobile Documents`, as in `SafetyPolicy.swift`.
/// - Windows: OneDrive's `UserFolder` for every account, and every sync root registered with the
///   Cloud Files API (`SyncRootManager`: OneDrive, Dropbox, Google Drive, iCloud, …). Known folders
///   redirected into OneDrive are inside its root, so they are covered by it.
pub fn detect(home: &Path) -> LocationEnv {
    let mut cloud_roots = Vec::new();
    dropbox_roots(home, &mut cloud_roots);
    #[cfg(target_os = "macos")]
    macos_roots(home, &mut cloud_roots);
    #[cfg(windows)]
    registry::cloud_roots(&mut cloud_roots);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let wsl = paths::running_under_wsl();
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let wsl = false;
    LocationEnv { cloud_roots, wsl }
}

/// Where `path` lives. A path that can't be resolved or examined is [`Location::Unknown`].
pub fn classify(path: &Path, env: &LocationEnv) -> Location {
    #[cfg(windows)]
    if let Some(location) = classify_path_text(&path.to_string_lossy()) {
        return location;
    }
    if env.wsl && under_wsl_drive(path) {
        return Location::Wsl;
    }
    let resolved = match paths::resolve(path) {
        Ok(resolved) => resolved,
        Err(err) => return unknown(format!("the path can't be resolved: {err}")),
    };
    #[cfg(windows)]
    if let Some(location) = classify_path_text(&resolved.to_string_lossy()) {
        return location;
    }
    if env.wsl && under_wsl_drive(&resolved) {
        return Location::Wsl;
    }
    if let Some(provider) = cloud_provider(&resolved, &env.cloud_roots) {
        return Location::Cloud { provider };
    }
    #[cfg(target_os = "macos")]
    if let Some(provider) = protected_cloud_name(&resolved) {
        return Location::Cloud { provider };
    }
    sys::file_system_location(&resolved, env)
}

/// Windows path text that alone decides the location, on any system: UNC paths
/// (`\\server\share`, `\\?\UNC\server\share`) are [`Location::Network`], WSL's shares
/// (`\\wsl$`, `\\wsl.localhost`, any letter case) are [`Location::Wsl`], and device or volume
/// paths (`\\.\`, `\\?\GLOBALROOT`, `\\?\Volume{…}`, `\??\`) are [`Location::Unknown`].
/// `None` for anything else (drive paths, relative paths, Unix paths). `/` counts as `\`.
pub fn classify_path_text(path: &str) -> Option<Location> {
    let text = path.replace('/', "\\");
    if text.starts_with(r"\??\") {
        return Some(unknown("an NT object path".to_string()));
    }
    let rest = text.strip_prefix(r"\\")?;
    if rest == "." || rest.starts_with(r".\") {
        return Some(unknown("a device path".to_string()));
    }
    if rest == "?" {
        return Some(unknown("an incomplete \\\\?\\ path".to_string()));
    }
    let Some(verbatim) = rest.strip_prefix(r"?\") else {
        return Some(unc_location(rest));
    };
    let bytes = verbatim.as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || bytes[2] == b'\\')
    {
        return None;
    }
    if bytes.len() >= 4 && bytes[..4].eq_ignore_ascii_case(br"UNC\") {
        return Some(unc_location(&verbatim[4..]));
    }
    Some(unknown(
        "a \\\\?\\ path that is not on a drive letter or a share".to_string(),
    ))
}

/// `server\share\…` of a UNC path.
fn unc_location(rest: &str) -> Location {
    let server = rest.split('\\').next().unwrap_or("");
    if server.is_empty() {
        unknown("a UNC path without a server".to_string())
    } else if server.eq_ignore_ascii_case("wsl$") || server.eq_ignore_ascii_case("wsl.localhost") {
        Location::Wsl
    } else {
        Location::Network
    }
}

/// The location of a Linux mount from its file system type as `/proc/self/mountinfo` names it
/// (`ext4`, `nfs4`, `fuse.sshfs`, …). FUSE and other types not known to be local are unknown.
pub fn linux_fs_type_location(fs_type: &str, wsl: bool) -> Location {
    const LOCAL: &[&str] = &[
        "ext2", "ext3", "ext4", "xfs", "btrfs", "tmpfs", "ramfs", "devtmpfs", "f2fs", "zfs",
        "overlay", "bcachefs", "reiserfs", "jfs", "nilfs2", "ecryptfs", "squashfs", "erofs",
        "vfat", "msdos", "exfat", "ntfs", "ntfs3", "hfsplus", "hfs", "iso9660", "udf",
        // FUSE on a local block device (ntfs-3g, exfat-fuse).
        "fuseblk",
    ];
    const NETWORK: &[&str] = &[
        "nfs",
        "nfs4",
        "cifs",
        "smb3",
        "smbfs",
        "ncpfs",
        "afs",
        "ceph",
        "glusterfs",
        "lustre",
        "fuse.sshfs",
        "fuse.glusterfs",
        "fuse.cephfs",
    ];
    match fs_type {
        // WSL's Windows drives: drvfs is only ever that; 9p and virtiofs are under WSL.
        "drvfs" => Location::Wsl,
        "9p" | "virtiofs" if wsl => Location::Wsl,
        // Elsewhere 9p and virtiofs share a host's folders with a virtual machine.
        "9p" | "virtiofs" => Location::Network,
        t if NETWORK.contains(&t) => Location::Network,
        t if LOCAL.contains(&t) => Location::Local,
        t if t == "fuse" || t.starts_with("fuse.") => {
            unknown(format!("FUSE file system {t:?} is not known to be local"))
        }
        t => unknown(format!("file system type {t:?} is not known")),
    }
}

/// The file system type of the deepest mount holding `path`, from the text of
/// `/proc/self/mountinfo`. Both are raw bytes; mount points are unescaped (`\040` is a space).
/// When two mounts share a mount point, the later one is on top.
pub fn mount_fs_type(mountinfo: &[u8], path: &[u8]) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for line in mountinfo.split(|&b| b == b'\n') {
        let fields: Vec<&[u8]> = line.split(|&b| b == b' ').collect();
        // id parent major:minor root mount-point options [optional…] - type source super-options
        let Some(separator) = fields.iter().skip(6).position(|f| *f == b"-") else {
            continue;
        };
        let Some(fs_type) = fields.get(6 + separator + 1) else {
            continue;
        };
        let mount_point = unescape_mount_field(fields[4]);
        if !is_at_or_under(path, &mount_point) {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(len, _)| mount_point.len() >= *len)
        {
            let fs_type = String::from_utf8_lossy(&unescape_mount_field(fs_type)).into_owned();
            best = Some((mount_point.len(), fs_type));
        }
    }
    best.map(|(_, fs_type)| fs_type)
}

/// Undoes the kernel's `\ooo` octal escapes in a mountinfo field.
fn unescape_mount_field(field: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(field.len());
    let mut i = 0;
    while i < field.len() {
        let octal = field.get(i + 1..i + 4).filter(|d| {
            field[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)) && d[0] <= b'3'
        });
        match octal {
            Some(d) => {
                out.push((d[0] - b'0') * 64 + (d[1] - b'0') * 8 + (d[2] - b'0'));
                i += 4;
            }
            None => {
                out.push(field[i]);
                i += 1;
            }
        }
    }
    out
}

/// `path` is `dir` or inside it, comparing whole components.
fn is_at_or_under(path: &[u8], dir: &[u8]) -> bool {
    if dir == b"/" {
        return path.starts_with(b"/");
    }
    path.starts_with(dir) && (path.len() == dir.len() || path[dir.len()] == b'/')
}

/// `/mnt/<drive letter>` or below, where WSL mounts the Windows drives by default.
fn under_wsl_drive(path: &Path) -> bool {
    let mut parts = path.components();
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(Component::RootDir), Some(Component::Normal(mnt)), Some(Component::Normal(drive)))
            if mnt == "mnt" && drive.len() == 1 && drive.to_string_lossy().chars().all(|c| c.is_ascii_alphabetic())
    )
}

/// The provider of the nearest cloud root that `resolved` (a resolved path) is in or is. Roots
/// are compared by identity, after resolving their own links; roots that are gone are skipped.
fn cloud_provider(resolved: &Path, roots: &[CloudRoot]) -> Option<String> {
    let roots: Vec<(Identity, &str)> = roots
        .iter()
        .filter_map(|root| {
            let path = paths::resolve(&root.path).ok()?;
            Some((Identity::of(&path).ok()?, root.provider.as_str()))
        })
        .collect();
    if roots.is_empty() {
        return None;
    }
    resolved.ancestors().find_map(|ancestor| {
        let id = Identity::of(ancestor).ok()?;
        roots
            .iter()
            .find(|(root, _)| *root == id)
            .map(|(_, provider)| provider.to_string())
    })
}

fn unknown(reason: String) -> Location {
    Location::Unknown { reason }
}

/// Dropbox's own record of its folders: `{"personal": {"path": …}, "business": {"path": …}}`.
fn dropbox_roots(home: &Path, out: &mut Vec<CloudRoot>) {
    const MAX_INFO_SIZE: u64 = 1 << 20;
    let files = if cfg!(windows) {
        vec![
            home.join("AppData")
                .join("Local")
                .join("Dropbox")
                .join("info.json"),
            home.join("AppData")
                .join("Roaming")
                .join("Dropbox")
                .join("info.json"),
        ]
    } else {
        vec![home.join(".dropbox").join("info.json")]
    };
    for file in files {
        if !fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= MAX_INFO_SIZE) {
            continue;
        }
        let Ok(text) = fs::read(&file) else { continue };
        let Ok(serde_json::Value::Object(accounts)) = serde_json::from_slice(&text) else {
            continue;
        };
        for account in accounts.values() {
            if let Some(path) = account.get("path").and_then(serde_json::Value::as_str) {
                out.push(CloudRoot {
                    path: PathBuf::from(path),
                    provider: "Dropbox".to_string(),
                });
            }
        }
    }
}

/// The provider of a folder in `~/Library/CloudStorage`, named `<Provider>-<account>`.
#[cfg(target_os = "macos")]
fn cloud_storage_provider(folder: &std::ffi::OsStr) -> String {
    let name = folder.to_string_lossy();
    match name.split('-').next() {
        Some(provider) if !provider.is_empty() => provider.to_string(),
        _ => "CloudStorage".to_string(),
    }
}

#[cfg(target_os = "macos")]
fn macos_roots(home: &Path, out: &mut Vec<CloudRoot>) {
    let library = home.join("Library");
    let storage = library.join("CloudStorage");
    if let Ok(entries) = fs::read_dir(&storage) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                out.push(CloudRoot {
                    path: entry.path(),
                    provider: cloud_storage_provider(&entry.file_name()),
                });
            }
        }
    }
    out.push(CloudRoot {
        path: storage,
        provider: "CloudStorage".to_string(),
    });
    out.push(CloudRoot {
        path: library.join("Mobile Documents"),
        provider: "iCloud Drive".to_string(),
    });
}

/// As in `SafetyPolicy.swift`, a folder named `CloudStorage` or `Mobile Documents` (any letter
/// case) is protected wherever it is, registered or not.
#[cfg(target_os = "macos")]
fn protected_cloud_name(resolved: &Path) -> Option<String> {
    use std::os::unix::ffi::OsStrExt;
    let mut parts = resolved.components().map(|c| c.as_os_str());
    while let Some(part) = parts.next() {
        let name = part.as_bytes();
        if name.eq_ignore_ascii_case(b"Mobile Documents") {
            return Some("iCloud Drive".to_string());
        }
        if name.eq_ignore_ascii_case(b"CloudStorage") {
            return Some(
                parts
                    .next()
                    .map_or_else(|| "CloudStorage".to_string(), cloud_storage_provider),
            );
        }
    }
    None
}

/// The location of a Linux file system from its `statfs` magic number, for when
/// `/proc/self/mountinfo` can't be read. FUSE subtypes can't be told apart here: unknown.
#[cfg(any(target_os = "linux", target_os = "android", test))]
fn linux_magic_location(magic: u64, wsl: bool) -> Location {
    const NFS: u64 = 0x6969;
    const SMB: u64 = 0x517B;
    const CIFS: u64 = 0xFF53_4D42;
    const SMB2: u64 = 0xFE53_4D42;
    const V9FS: u64 = 0x0102_1997;
    const CEPH: u64 = 0x00C3_6400;
    const AFS: u64 = 0x5346_414F;
    match magic {
        V9FS if wsl => Location::Wsl,
        NFS | SMB | CIFS | SMB2 | V9FS | CEPH | AFS => Location::Network,
        _ if paths::linux_fs_case(magic, false).is_some() => Location::Local,
        _ => unknown(format!("file system type {magic:#x} is not known")),
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod sys {
    use super::{Location, LocationEnv, linux_fs_type_location, linux_magic_location, unknown};
    use crate::paths;
    use std::fs;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    /// The mount table names FUSE subtypes (`fuse.sshfs`); the `statfs` magic is the fallback.
    pub fn file_system_location(resolved: &Path, env: &LocationEnv) -> Location {
        let fs_type = fs::read("/proc/self/mountinfo")
            .ok()
            .and_then(|table| super::mount_fs_type(&table, resolved.as_os_str().as_bytes()));
        if let Some(fs_type) = fs_type {
            return linux_fs_type_location(&fs_type, env.wsl);
        }
        match paths::statfs(resolved) {
            Ok(info) => linux_magic_location(paths::statfs_magic(&info), env.wsl),
            Err(err) => unknown(format!("the file system can't be examined: {err}")),
        }
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use super::{Location, LocationEnv, unknown};
    use crate::paths;
    use std::path::Path;

    /// Anything the system doesn't mark `MNT_LOCAL` (SMB, NFS, AFP, WebDAV, …) is a network share.
    pub fn file_system_location(resolved: &Path, _env: &LocationEnv) -> Location {
        match paths::statfs(resolved) {
            Ok(info) if info.f_flags & libc::MNT_LOCAL as u32 == 0 => Location::Network,
            Ok(_) => Location::Local,
            Err(err) => unknown(format!("the file system can't be examined: {err}")),
        }
    }
}

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_os = "macos"))
))]
mod sys {
    use super::{Location, LocationEnv, unknown};
    use std::path::Path;

    pub fn file_system_location(_resolved: &Path, _env: &LocationEnv) -> Location {
        unknown("locations are not known on this system".to_string())
    }
}

#[cfg(windows)]
mod sys {
    use super::{Location, LocationEnv, unknown};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows_sys::Win32::System::WindowsProgramming::{
        DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOTE, DRIVE_REMOVABLE,
    };

    /// By the kind of drive the resolved path is on: mapped network drives are `DRIVE_REMOTE`.
    /// (UNC and WSL paths were already decided from their text.)
    pub fn file_system_location(resolved: &Path, _env: &LocationEnv) -> Location {
        let units: Vec<u16> = resolved.as_os_str().encode_wide().collect();
        let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
        let units = units.strip_prefix(verbatim.as_slice()).unwrap_or(&units);
        let letter = match units {
            [letter, colon, ..]
                if *colon == u16::from(b':')
                    && char::from_u32(u32::from(*letter))
                        .is_some_and(|c| c.is_ascii_alphabetic()) =>
            {
                *letter
            }
            _ => return unknown("the path is not on a drive letter".to_string()),
        };
        let root = [letter, u16::from(b':'), u16::from(b'\\'), 0];
        // SAFETY: `root` is a NUL-terminated UTF-16 string that outlives the call.
        match unsafe { GetDriveTypeW(root.as_ptr()) } {
            DRIVE_REMOTE => Location::Network,
            DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_CDROM | DRIVE_RAMDISK => Location::Local,
            other => unknown(format!("the drive type ({other}) is not known")),
        }
    }
}

/// Read-only access to the registry: every key is opened with `KEY_READ` and closed on drop.
#[cfg(windows)]
mod registry {
    use super::CloudRoot;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, RRF_RT_REG_SZ,
        RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegGetValueW, RegOpenKeyExW,
    };

    /// No key here has anywhere near this many subkeys or values; stops a runaway enumeration.
    const MAX_ENTRIES: u32 = 10_000;
    /// Registry strings longer than this (in UTF-16 units) are not paths; they are skipped.
    const MAX_STRING_UNITS: usize = 1 << 16;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn nul_terminated(units: &[u16]) -> Vec<u16> {
        let mut out = units.to_vec();
        out.push(0);
        out
    }

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: `self.0` was opened by `RegOpenKeyExW` and is closed exactly once, here.
            unsafe { RegCloseKey(self.0) };
        }
    }

    impl Key {
        fn open(parent: HKEY, sub: &[u16]) -> Option<Key> {
            let sub = nul_terminated(sub);
            let mut key: HKEY = null_mut();
            // SAFETY: `sub` is NUL-terminated and outlives the call; `key` is writable.
            let status = unsafe {
                RegOpenKeyExW(
                    parent,
                    sub.as_ptr(),
                    0,
                    KEY_READ | KEY_WOW64_64KEY,
                    &mut key,
                )
            };
            (status == ERROR_SUCCESS).then_some(Key(key))
        }

        fn child(&self, sub: &[u16]) -> Option<Key> {
            Key::open(self.0, sub)
        }

        /// Names of the subkeys (a key name has at most 255 characters).
        fn subkeys(&self) -> Vec<Vec<u16>> {
            let mut names = Vec::new();
            for index in 0..MAX_ENTRIES {
                let mut name = [0u16; 256];
                let mut len = name.len() as u32;
                // SAFETY: `name` is writable for `len` units; the other out-pointers may be null.
                let status = unsafe {
                    RegEnumKeyExW(
                        self.0,
                        index,
                        name.as_mut_ptr(),
                        &mut len,
                        null(),
                        null_mut(),
                        null_mut(),
                        null_mut(),
                    )
                };
                if status != ERROR_SUCCESS {
                    break;
                }
                names.push(name[..len as usize].to_vec());
            }
            names
        }

        /// Names of the values (a value name has at most 16,383 characters).
        fn value_names(&self) -> Vec<Vec<u16>> {
            let mut names = Vec::new();
            let mut name = vec![0u16; 16_384];
            for index in 0..MAX_ENTRIES {
                let mut len = name.len() as u32;
                // SAFETY: `name` is writable for `len` units; the other out-pointers may be null.
                let status = unsafe {
                    RegEnumValueW(
                        self.0,
                        index,
                        name.as_mut_ptr(),
                        &mut len,
                        null(),
                        null_mut(),
                        null_mut(),
                        null_mut(),
                    )
                };
                if status != ERROR_SUCCESS {
                    break;
                }
                names.push(name[..len as usize].to_vec());
            }
            names
        }

        /// A `REG_SZ` value (`REG_EXPAND_SZ` comes back expanded), without its terminating NUL.
        fn string(&self, name: &[u16]) -> Option<OsString> {
            let name = nul_terminated(name);
            let mut buf = vec![0u16; 512];
            loop {
                let mut bytes = (buf.len() * 2) as u32;
                // SAFETY: `name` is NUL-terminated; `buf` is writable for `bytes` bytes.
                let status = unsafe {
                    RegGetValueW(
                        self.0,
                        null(),
                        name.as_ptr(),
                        RRF_RT_REG_SZ,
                        null_mut(),
                        buf.as_mut_ptr().cast(),
                        &mut bytes,
                    )
                };
                if status == ERROR_MORE_DATA {
                    let needed = bytes as usize / 2 + 1;
                    if needed <= buf.len() || needed > MAX_STRING_UNITS {
                        return None;
                    }
                    buf.resize(needed, 0);
                    continue;
                }
                if status != ERROR_SUCCESS {
                    return None;
                }
                let mut units = &buf[..(bytes as usize / 2).min(buf.len())];
                while let [rest @ .., 0] = units {
                    units = rest;
                }
                return Some(OsString::from_wide(units));
            }
        }
    }

    pub fn cloud_roots(out: &mut Vec<CloudRoot>) {
        let mut push = |path: OsString, provider: String| {
            if !path.is_empty() {
                out.push(CloudRoot {
                    path: PathBuf::from(path),
                    provider,
                });
            }
        };
        if let Some(accounts) = Key::open(
            HKEY_CURRENT_USER,
            &wide(r"Software\Microsoft\OneDrive\Accounts"),
        ) {
            for account in accounts.subkeys() {
                if let Some(folder) = accounts
                    .child(&account)
                    .and_then(|key| key.string(&wide("UserFolder")))
                {
                    push(folder, "OneDrive".to_string());
                }
            }
        }
        if let Some(manager) = Key::open(
            HKEY_LOCAL_MACHINE,
            &wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager"),
        ) {
            // Sync root ids are `<provider>!<user SID>!<account>`.
            for id in manager.subkeys() {
                let id_text = String::from_utf16_lossy(&id);
                let provider = match id_text.split('!').next() {
                    Some(p) if !p.is_empty() => p.to_string(),
                    _ => "cloud sync".to_string(),
                };
                let Some(roots) = manager
                    .child(&id)
                    .and_then(|key| key.child(&wide("UserSyncRoots")))
                else {
                    continue;
                };
                for user in roots.value_names() {
                    if let Some(path) = roots.string(&user) {
                        push(path, provider.clone());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statfs_magic_fallback_knows_network_wsl_and_local() {
        assert_eq!(linux_magic_location(0x6969, false), Location::Network);
        assert_eq!(linux_magic_location(0xFF53_4D42, false), Location::Network);
        assert_eq!(linux_magic_location(0xFE53_4D42, false), Location::Network);
        assert_eq!(linux_magic_location(0x0102_1997, false), Location::Network);
        assert_eq!(linux_magic_location(0x0102_1997, true), Location::Wsl);
        assert_eq!(linux_magic_location(0xEF53, false), Location::Local);
        assert_eq!(linux_magic_location(0x0102_1994, true), Location::Local);
        // FUSE: the subtype can't be seen, so it is unknown.
        assert!(matches!(
            linux_magic_location(0x6573_5546, false),
            Location::Unknown { .. }
        ));
    }

    #[test]
    fn mount_field_escapes_are_undone() {
        assert_eq!(unescape_mount_field(br"a\040b\011c\134d"), b"a b\tc\\d");
        assert_eq!(unescape_mount_field(br"\0"), br"\0");
        assert_eq!(unescape_mount_field(br"\999"), br"\999");
    }
}

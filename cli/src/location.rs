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
use std::io::{self, Read};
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

/// What [`classify`] needs to know about this computer, found once by [`detect`] (or built with
/// [`LocationEnv::new`]). The roots' identities are taken once, here, and the Linux mount table is
/// read at most once per value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LocationEnv {
    cloud_roots: Vec<CloudRoot>,
    wsl: bool,
    /// What went wrong while detecting: unreadable registrations, roots that can't be examined.
    pub problems: Vec<String>,
    root_ids: Vec<(Identity, String)>,
    /// Set when a root exists but can't be examined: then no path is known to be outside it.
    root_failure: Option<String>,
    #[cfg(any(target_os = "linux", target_os = "android"))]
    mountinfo: std::sync::OnceLock<Option<Vec<u8>>>,
}

impl LocationEnv {
    /// `cloud_roots` with their identities taken now, for the user whose home is `home`. A root
    /// that doesn't exist is skipped. One that can't be examined is a problem, and makes every
    /// path unknown, unless it is a permission error outside `home` (another user's folder:
    /// nothing in it can be listed or removed by this user anyway).
    /// `wsl`: running under WSL, where `/mnt/<drive>` and 9p/drvfs mounts are Windows drives.
    pub fn new(cloud_roots: Vec<CloudRoot>, wsl: bool, home: &Path) -> LocationEnv {
        let mut env = LocationEnv {
            wsl,
            ..LocationEnv::default()
        };
        for root in &cloud_roots {
            match paths::resolve(&root.path).and_then(|path| Identity::of(&path)) {
                Ok(id) => env.root_ids.push((id, root.provider.clone())),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => {
                    let problem = format!(
                        "the {} folder {} can't be examined: {err}",
                        root.provider,
                        paths::display(&root.path)
                    );
                    let denied = err.kind() == io::ErrorKind::PermissionDenied;
                    if root_failure_blocks(denied, || may_be_under(&root.path, home)) {
                        env.root_failure.get_or_insert_with(|| problem.clone());
                    }
                    env.problems.push(problem);
                }
            }
        }
        env.cloud_roots = cloud_roots;
        env
    }

    /// The problem that makes every path unknown, if there is one.
    pub fn root_failure(&self) -> Option<&str> {
        self.root_failure.as_deref()
    }

    pub fn cloud_roots(&self) -> &[CloudRoot] {
        &self.cloud_roots
    }

    pub fn wsl(&self) -> bool {
        self.wsl
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn mountinfo(&self) -> Option<&[u8]> {
        self.mountinfo
            .get_or_init(|| fs::read("/proc/self/mountinfo").ok())
            .as_deref()
    }
}

/// Whether a root that exists but can't be examined makes every path unknown: always, except a
/// permission error on a root that is certainly not inside the home folder.
fn root_failure_blocks(permission_denied: bool, may_be_under_home: impl FnOnce() -> bool) -> bool {
    !permission_denied || may_be_under_home()
}

/// Whether `root` (which can't be resolved) may be `home` or inside it: its deepest ancestor that
/// resolves is resolved, and that path and its ancestors are compared with `home` by identity.
/// Every doubt (a relative path, `..`, nothing resolves, a link or junction on the part that
/// resolves, an identity that can't be taken) is yes.
fn may_be_under(root: &Path, home: &Path) -> bool {
    if !root.is_absolute()
        || root
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return true;
    }
    let Ok(home_id) = paths::resolve(home).and_then(|h| Identity::of(&h)) else {
        return true;
    };
    let Some((deepest, resolved)) = root
        .ancestors()
        .skip(1)
        .find_map(|a| paths::resolve(a).ok().map(|resolved| (a, resolved)))
    else {
        return true;
    };
    // A link on the way can lead somewhere else than its resolved form says, for whoever
    // reaches the rest of the path.
    if deepest
        .ancestors()
        .any(|a| paths::is_link_or_reparse(a).unwrap_or(true))
    {
        return true;
    }
    resolved
        .ancestors()
        .any(|a| Identity::of(a).map_or(true, |id| id == home_id))
}

/// Where [`detect_with`] looks, besides files under the home folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DetectSources {
    /// Windows: read the registry (OneDrive accounts, sync roots, Google Drive's mount point).
    pub registry: bool,
    /// Linux: look in `/proc` for WSL.
    pub wsl_probe: bool,
    /// Windows `%LOCALAPPDATA%` and `%APPDATA%`; `None` means `home\AppData\Local` / `Roaming`.
    pub local_app_data: Option<PathBuf>,
    pub app_data: Option<PathBuf>,
    /// `$XDG_CONFIG_HOME`; `None` means `home/.config`.
    pub config_home: Option<PathBuf>,
}

impl DetectSources {
    /// Everything this computer offers: registry, `/proc`, and the environment's folders.
    pub fn system() -> DetectSources {
        let absolute = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        DetectSources {
            registry: true,
            wsl_probe: true,
            local_app_data: absolute("LOCALAPPDATA"),
            app_data: absolute("APPDATA"),
            config_home: absolute("XDG_CONFIG_HOME"),
        }
    }
}

/// [`detect_with`] all of this computer's sources.
pub fn detect(home: &Path) -> LocationEnv {
    detect_with(home, &DetectSources::system())
}

/// Finds the cloud folders registered for the user whose home is `home`, and whether this is WSL.
/// Registrations that can't be read are listed in [`LocationEnv::problems`] (with the provider's
/// default folder as a root where there is one); detection never fails. A registry entry of this
/// user that can't be read also makes every path unknown ([`LocationEnv::root_failure`]).
///
/// - Dropbox: its `info.json` (`~/.dropbox`; `%LOCALAPPDATA%` / `%APPDATA%\Dropbox` on Windows).
/// - Unix: OneDrive (abraunegg client: `onedrive/config` `sync_dir`, and `~/OneDrive`) and
///   Nextcloud (`Nextcloud/nextcloud.cfg` `localPath` entries, and `~/Nextcloud`).
/// - macOS: `~/Library/CloudStorage` (and each provider folder in it) and iCloud Drive's
///   `~/Library/Mobile Documents`, as in `SafetyPolicy.swift`.
/// - Windows: OneDrive's `UserFolder` for every account, every sync root registered with the
///   Cloud Files API (`SyncRootManager`), Google Drive's `DefaultMountPoint` and its default
///   mirror folders `~\My Drive` and `~\Google Drive`. Known folders redirected into OneDrive are
///   inside its root, so they are covered by it.
pub fn detect_with(home: &Path, sources: &DetectSources) -> LocationEnv {
    let mut found = Found::default();
    dropbox_roots(home, sources, &mut found);
    #[cfg(unix)]
    unix_client_roots(home, sources, &mut found);
    #[cfg(target_os = "macos")]
    macos_roots(home, &mut found);
    #[cfg(windows)]
    {
        for folder in ["My Drive", "Google Drive"] {
            found.root(home.join(folder), "Google Drive");
        }
        if sources.registry {
            let me = registry::current_user_sid();
            registry_scan::cloud_roots(&registry::System, me.as_deref(), &mut found);
        }
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let wsl = sources.wsl_probe && paths::running_under_wsl();
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let wsl = false;
    found.into_env(wsl, home)
}

/// Roots and problems collected by [`detect_with`].
#[derive(Default)]
struct Found {
    roots: Vec<CloudRoot>,
    problems: Vec<String>,
    /// A registration of this user that can't be read: their roots aren't all known, so no path
    /// is known to be outside them.
    blocking: Option<String>,
}

impl Found {
    fn into_env(self, wsl: bool, home: &Path) -> LocationEnv {
        let mut env = LocationEnv::new(self.roots, wsl, home);
        env.problems.splice(0..0, self.problems);
        if let Some(blocking) = self.blocking {
            env.root_failure.get_or_insert(blocking);
        }
        env
    }

    /// `problem` hides roots of this user: recorded, and every path becomes unknown.
    #[cfg(any(windows, test))]
    fn block(&mut self, problem: String) {
        self.blocking.get_or_insert_with(|| problem.clone());
        self.problems.push(problem);
    }

    fn root(&mut self, path: PathBuf, provider: &str) {
        self.roots.push(CloudRoot {
            path,
            provider: provider.to_string(),
        });
    }

    /// A root named in a configuration file or the registry (`source` says which): only
    /// absolute paths are taken. True when it was taken.
    fn configured_root(&mut self, path: PathBuf, provider: &str, source: &str) -> bool {
        let what = if !path.is_absolute() {
            "is not an absolute path"
        } else if path.as_os_str().to_string_lossy().contains('\0') {
            "contains a NUL character"
        } else {
            self.root(path, provider);
            return true;
        };
        self.problems.push(format!(
            "{source} names a {provider} folder that {what}: {}",
            paths::display(&path)
        ));
        false
    }
}

/// Where `path` lives. A path that can't be resolved or examined is [`Location::Unknown`].
pub fn classify(path: &Path, env: &LocationEnv) -> Location {
    if let Some(failure) = &env.root_failure {
        return unknown(failure.clone());
    }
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
    match cloud_provider(&resolved, env) {
        Ok(Some(provider)) => return Location::Cloud { provider },
        Ok(None) => {}
        Err(reason) => return unknown(reason),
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

/// One line of `/proc/self/mountinfo`: the file system type and the device (`major:minor`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub fs_type: String,
    pub device: Option<(u32, u32)>,
}

/// The deepest mount holding `path`, from the text of `/proc/self/mountinfo`. Both are raw bytes;
/// mount points are unescaped (`\040` is a space). When two mounts share a mount point, the later
/// one is on top. (A later mount on a parent folder can still hide it: callers compare devices.)
pub fn mount_of(mountinfo: &[u8], path: &[u8]) -> Option<Mount> {
    let mut best: Option<(usize, Mount)> = None;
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
            let mount = Mount {
                fs_type: String::from_utf8_lossy(&unescape_mount_field(fs_type)).into_owned(),
                device: parse_device(fields[2]),
            };
            best = Some((mount_point.len(), mount));
        }
    }
    best.map(|(_, mount)| mount)
}

/// `major:minor` in decimal.
fn parse_device(field: &[u8]) -> Option<(u32, u32)> {
    let text = std::str::from_utf8(field).ok()?;
    let (major, minor) = text.split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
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

/// When the mount table's answer may not be the path's real file system (its device differs),
/// both answers count: local only if both say so, otherwise the non-local one.
#[cfg(any(target_os = "linux", target_os = "android", test))]
fn reconcile(by_mount: Location, by_magic: Location) -> Location {
    match (by_mount, by_magic) {
        (Location::Local, by_magic) => by_magic,
        (by_mount, _) => by_mount,
    }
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

/// The provider of the nearest cloud root that `resolved` (a resolved path) is in or is, compared
/// by identity. An ancestor that can't be examined makes the answer unknown (`Err`).
fn cloud_provider(resolved: &Path, env: &LocationEnv) -> Result<Option<String>, String> {
    if env.root_ids.is_empty() {
        return Ok(None);
    }
    for ancestor in resolved.ancestors() {
        let id = Identity::of(ancestor).map_err(|err| {
            format!(
                "the folder {} can't be examined: {err}",
                paths::display(ancestor)
            )
        })?;
        if let Some((_, provider)) = env.root_ids.iter().find(|(root, _)| *root == id) {
            return Ok(Some(provider.clone()));
        }
    }
    Ok(None)
}

fn unknown(reason: String) -> Location {
    Location::Unknown { reason }
}

/// Configuration files of sync clients are small; anything bigger is not one.
const MAX_CONFIG_SIZE: u64 = 1 << 20;

enum ConfigFile {
    Missing,
    Contents(Vec<u8>),
    Problem(String),
}

/// Reads a sync client's configuration file: a regular file of at most [`MAX_CONFIG_SIZE`]
/// bytes. On Unix it is opened non-blocking, so a FIFO in its place can't hang the scan.
fn read_config(path: &Path) -> ConfigFile {
    let problem = |what: String| ConfigFile::Problem(format!("{} {what}", paths::display(path)));
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return ConfigFile::Missing,
        Err(err) => return problem(format!("can't be read: {err}")),
    };
    match file.metadata() {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return problem("is not a regular file".to_string()),
        Err(err) => return problem(format!("can't be read: {err}")),
    }
    let mut contents = Vec::new();
    if let Err(err) = file.take(MAX_CONFIG_SIZE + 1).read_to_end(&mut contents) {
        return problem(format!("can't be read: {err}"));
    }
    if contents.len() as u64 > MAX_CONFIG_SIZE {
        return problem(format!("is larger than {MAX_CONFIG_SIZE} bytes"));
    }
    ConfigFile::Contents(contents)
}

/// Dropbox's own record of its folders: `{"personal": {"path": …}, "business": {"path": …}}`.
/// If a record exists but can't be used, the default `~/Dropbox` stands in for it.
fn dropbox_roots(home: &Path, sources: &DetectSources, found: &mut Found) {
    let files = if cfg!(windows) {
        let local = sources
            .local_app_data
            .clone()
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        let roaming = sources
            .app_data
            .clone()
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        vec![
            local.join("Dropbox").join("info.json"),
            roaming.join("Dropbox").join("info.json"),
        ]
    } else {
        vec![home.join(".dropbox").join("info.json")]
    };
    let mut use_default = false;
    for file in files {
        let contents = match read_config(&file) {
            ConfigFile::Missing => continue,
            ConfigFile::Contents(contents) => contents,
            ConfigFile::Problem(problem) => {
                found.problems.push(problem);
                use_default = true;
                continue;
            }
        };
        let Ok(serde_json::Value::Object(accounts)) = serde_json::from_slice(&contents) else {
            found.problems.push(format!(
                "{} is not Dropbox account data",
                paths::display(&file)
            ));
            use_default = true;
            continue;
        };
        let source = paths::display(&file);
        let mut usable = false;
        for account in accounts.values() {
            if let Some(path) = account.get("path").and_then(serde_json::Value::as_str) {
                usable |= found.configured_root(PathBuf::from(path), "Dropbox", &source);
            }
        }
        if !usable {
            found
                .problems
                .push(format!("{source} names no usable Dropbox folder"));
            use_default = true;
        }
    }
    if use_default {
        found.root(home.join("Dropbox"), "Dropbox");
    }
}

/// `value` with a leading `~`, `$HOME` or `${HOME}` meaning `home`.
#[cfg(unix)]
fn expand_home(value: &str, home: &Path) -> PathBuf {
    for prefix in ["~", "${HOME}", "$HOME"] {
        match value.strip_prefix(prefix) {
            Some("") => return home.to_path_buf(),
            Some(rest) if rest.starts_with('/') => {
                return home.join(rest.trim_start_matches('/'));
            }
            _ => {}
        }
    }
    PathBuf::from(value)
}

/// A value from a Qt `QSettings` INI file (Nextcloud's configuration): quoted parts, and the
/// escapes `\\ \" \' \? \a \b \f \n \r \t \v`, `\x` + hex digits and `\` + octal digits (each
/// one UTF-16 code unit, surrogate pairs combined), and `@@` for a leading `@`. A value that
/// can't be decoded (an unknown escape, a list, an unquoted `;`, an unclosed quote, a `@Type(…)`
/// value, broken UTF-16) is an error.
pub fn decode_qsettings_value(raw: &str) -> Result<String, String> {
    let mut text = raw.trim_matches([' ', '\t']);
    let mut units: Vec<u16> = Vec::new();
    if let Some(rest) = text.strip_prefix("@@") {
        units.push(u16::from(b'@'));
        text = rest;
    } else if text.starts_with('@') {
        return Err("is not a plain string".to_string());
    }
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    let mut buf = [0u16; 2];
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => return Err("is a list, not one path".to_string()),
            ';' if !quoted => return Err("has an unquoted ;".to_string()),
            '\\' => {
                let Some(escape) = chars.next() else {
                    return Err("ends in a lone backslash".to_string());
                };
                let simple = match escape {
                    '\\' | '"' | '\'' | '?' => Some(escape),
                    'a' => Some('\x07'),
                    'b' => Some('\x08'),
                    'f' => Some('\x0c'),
                    'n' => Some('\n'),
                    'r' => Some('\r'),
                    't' => Some('\t'),
                    'v' => Some('\x0b'),
                    _ => None,
                };
                if let Some(plain) = simple {
                    units.extend_from_slice(plain.encode_utf16(&mut buf));
                    continue;
                }
                let (radix, mut value, mut digits) = match escape {
                    'x' => (16, 0u32, 0),
                    '0'..='7' => (8, escape as u32 - u32::from(b'0'), 1),
                    other => return Err(format!("has an unknown escape \\{other}")),
                };
                while let Some(digit) = chars.peek().and_then(|d| d.to_digit(radix)) {
                    chars.next();
                    value = value * radix + digit;
                    digits += 1;
                    if value > 0xFFFF {
                        return Err("has an escape beyond one UTF-16 code unit".to_string());
                    }
                }
                if digits == 0 {
                    return Err("has a \\x escape without digits".to_string());
                }
                units.push(value as u16);
            }
            other => units.extend_from_slice(other.encode_utf16(&mut buf)),
        }
    }
    if quoted {
        return Err("has an unclosed quote".to_string());
    }
    String::from_utf16(&units).map_err(|_| "is not valid UTF-16".to_string())
}

/// `value` without one pair of surrounding double quotes.
#[cfg(unix)]
fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value)
}

/// Linux sync clients (they also run on macOS): OneDrive by abraunegg and Nextcloud.
#[cfg(unix)]
fn unix_client_roots(home: &Path, sources: &DetectSources, found: &mut Found) {
    let config = sources
        .config_home
        .clone()
        .unwrap_or_else(|| home.join(".config"));

    // abraunegg/onedrive: `sync_dir = "~/OneDrive"` in `onedrive/config`.
    let file = config.join("onedrive").join("config");
    match read_config(&file) {
        ConfigFile::Missing => {}
        ConfigFile::Problem(problem) => found.problems.push(problem),
        ConfigFile::Contents(contents) => {
            for line in String::from_utf8_lossy(&contents).lines() {
                let line = line.trim();
                if line.starts_with('#') {
                    continue;
                }
                if let Some((key, value)) = line.split_once('=')
                    && key.trim() == "sync_dir"
                {
                    let path = expand_home(unquote(value.trim()), home);
                    found.configured_root(path, "OneDrive", &paths::display(&file));
                }
            }
        }
    }
    found.root(home.join("OneDrive"), "OneDrive");

    // Nextcloud: `0\Folders\1\localPath=/home/me/Nextcloud/` in `Nextcloud/nextcloud.cfg`, for
    // the packaged client and the Flatpak one.
    let flatpak = home
        .join(".var/app/com.nextcloud.desktopclient.nextcloud/config")
        .join("Nextcloud")
        .join("nextcloud.cfg");
    for file in [config.join("Nextcloud").join("nextcloud.cfg"), flatpak] {
        let source = paths::display(&file);
        let contents = match read_config(&file) {
            ConfigFile::Missing => continue,
            ConfigFile::Problem(problem) => {
                found.problems.push(problem);
                continue;
            }
            ConfigFile::Contents(contents) => contents,
        };
        let Ok(text) = std::str::from_utf8(&contents) else {
            found.problems.push(format!("{source} is not UTF-8"));
            continue;
        };
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if key.trim().rsplit(['\\', '/']).next() != Some("localPath") {
                continue;
            }
            match decode_qsettings_value(value) {
                Ok(path) => {
                    found.configured_root(PathBuf::from(path), "Nextcloud", &source);
                }
                Err(why) => found.problems.push(format!(
                    "{source} has a Nextcloud folder that can't be read: the value {why}"
                )),
            }
        }
    }
    found.root(home.join("Nextcloud"), "Nextcloud");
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
fn macos_roots(home: &Path, found: &mut Found) {
    let library = home.join("Library");
    let storage = library.join("CloudStorage");
    if let Ok(entries) = fs::read_dir(&storage) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                found.root(entry.path(), &cloud_storage_provider(&entry.file_name()));
            }
        }
    }
    found.root(storage, "CloudStorage");
    found.root(library.join("Mobile Documents"), "iCloud Drive");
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

/// Google Drive's `DefaultMountPoint` as a folder: a bare drive letter (`G` or `G:`) is that
/// drive's root; anything else is the path itself.
#[cfg(any(windows, test))]
fn google_drive_mount_point(value: &str) -> PathBuf {
    let value = value.trim();
    let letter = value.strip_suffix(':').unwrap_or(value);
    if letter.len() == 1 && letter.chars().all(|c| c.is_ascii_alphabetic()) {
        PathBuf::from(format!("{letter}:\\"))
    } else {
        PathBuf::from(value)
    }
}

/// The location of a Linux file system from its `statfs` magic number, for when the mount table
/// can't be read or may not be the path's. FUSE subtypes can't be told apart here: unknown.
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
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    /// The mount table names FUSE subtypes (`fuse.sshfs`). Its answer is checked against the
    /// path's own device: if they differ (a later mount on a parent folder hides the mount, or a
    /// btrfs subvolume), the `statfs` magic decides too, and the non-local answer wins.
    pub fn file_system_location(resolved: &Path, env: &LocationEnv) -> Location {
        let by_magic = || match paths::statfs(resolved) {
            Ok(info) => linux_magic_location(paths::statfs_magic(&info), env.wsl),
            Err(err) => unknown(format!("the file system can't be examined: {err}")),
        };
        let Some(mount) = env
            .mountinfo()
            .and_then(|table| super::mount_of(table, resolved.as_os_str().as_bytes()))
        else {
            return by_magic();
        };
        let by_mount = linux_fs_type_location(&mount.fs_type, env.wsl);
        let same_device = match (fs::metadata(resolved), mount.device) {
            #[allow(clippy::unnecessary_cast)]
            (Ok(meta), Some((major, minor))) => libc::makedev(major, minor) as u64 == meta.dev(),
            _ => false,
        };
        if same_device {
            by_mount
        } else {
            super::reconcile(by_mount, by_magic())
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
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::null_mut;
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetVolumeInformationW, GetVolumePathNameW,
    };
    use windows_sys::Win32::System::WindowsProgramming::{
        DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOTE, DRIVE_REMOVABLE,
    };

    /// By the volume the resolved path is on (UNC and WSL paths were already decided from their
    /// text): mapped network drives are `DRIVE_REMOTE`; Google Drive's virtual drive is a fixed
    /// drive labelled "Google Drive".
    pub fn file_system_location(resolved: &Path, _env: &LocationEnv) -> Location {
        let root = match volume_root(resolved) {
            Ok(root) => root,
            Err(err) => return unknown(format!("the volume can't be found: {err}")),
        };
        // SAFETY: `root` is a NUL-terminated UTF-16 string that outlives the call.
        match unsafe { GetDriveTypeW(root.as_ptr()) } {
            DRIVE_REMOTE => return Location::Network,
            DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_CDROM | DRIVE_RAMDISK => {}
            other => return unknown(format!("the drive type ({other}) is not known")),
        }
        match volume_names(&root) {
            Ok((label, file_system))
                if label.eq_ignore_ascii_case("Google Drive")
                    || file_system.to_ascii_lowercase().contains("google") =>
            {
                Location::Cloud {
                    provider: "Google Drive".to_string(),
                }
            }
            Ok(_) => Location::Local,
            Err(err) => unknown(format!("the volume can't be examined: {err}")),
        }
    }

    /// The root of the volume holding `path` (a drive root or a mounted folder), NUL-terminated.
    fn volume_root(path: &Path) -> io::Result<Vec<u16>> {
        let mut input: Vec<u16> = path.as_os_str().encode_wide().collect();
        if let [letter, colon, ..] = input[..]
            && colon == u16::from(b':')
            && char::from_u32(u32::from(letter)).is_some_and(|c| c.is_ascii_alphabetic())
        {
            // The long-path form, so the call isn't limited to MAX_PATH.
            input.splice(0..0, r"\\?\".encode_utf16());
        }
        input.push(0);
        let mut out = vec![0u16; 32_768];
        // SAFETY: `input` is NUL-terminated; `out` is writable for its whole length.
        let ok = unsafe { GetVolumePathNameW(input.as_ptr(), out.as_mut_ptr(), out.len() as u32) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let len = out.iter().position(|&u| u == 0).unwrap_or(out.len());
        out.truncate(len);
        // `GetDriveTypeW` wants `C:\`, not `\\?\C:\`.
        let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
        if out.starts_with(&verbatim) && out.get(5) == Some(&u16::from(b':')) {
            out.drain(..4);
        }
        out.push(0);
        Ok(out)
    }

    /// The volume label and file system name of the volume whose root is `root`.
    fn volume_names(root: &[u16]) -> io::Result<(String, String)> {
        let mut label = [0u16; 261];
        let mut file_system = [0u16; 261];
        // SAFETY: `root` is NUL-terminated; both buffers are writable for the sizes passed; the
        // other out-pointers may be null.
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                null_mut(),
                null_mut(),
                null_mut(),
                file_system.as_mut_ptr(),
                file_system.len() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let text = |units: &[u16]| {
            let len = units.iter().position(|&u| u == 0).unwrap_or(units.len());
            String::from_utf16_lossy(&units[..len])
        };
        Ok((text(&label), text(&file_system)))
    }
}

/// The registry as the cloud-folder scan reads it: the Win32 registry on Windows
/// ([`registry::System`]), a fake in tests. Keys are named by hive and path, values by name; names
/// are UTF-16 as the registry keeps them.
#[cfg(any(windows, test))]
mod registry_scan {
    use super::Found;
    use std::ffi::OsString;
    use std::path::PathBuf;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Hive {
        CurrentUser,
        LocalMachine,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct KeyPath {
        pub hive: Hive,
        pub parts: Vec<Vec<u16>>,
    }

    impl KeyPath {
        pub fn new(hive: Hive, path: &str) -> KeyPath {
            KeyPath {
                hive,
                parts: path.split('\\').map(wide).collect(),
            }
        }

        pub fn child(&self, name: &[u16]) -> KeyPath {
            let mut child = self.clone();
            child.parts.push(name.to_vec());
            child
        }

        /// `HKCU\Software\…`, for problems.
        pub fn display(&self) -> String {
            let mut text = match self.hive {
                Hive::CurrentUser => "HKCU".to_string(),
                Hive::LocalMachine => "HKLM".to_string(),
            };
            for part in &self.parts {
                text.push('\\');
                text.push_str(&String::from_utf16_lossy(part));
            }
            text
        }
    }

    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// Read-only registry access. `Ok(None)`: the key (or value) isn't there. `Err`: it is there
    /// but can't be read, as a problem to report.
    pub trait Reader {
        fn subkeys(&self, key: &KeyPath) -> Result<Option<Vec<Vec<u16>>>, String>;
        fn value_names(&self, key: &KeyPath) -> Result<Option<Vec<Vec<u16>>>, String>;
        /// A string value, without its terminating NUL.
        fn string(&self, key: &KeyPath, value: &[u16]) -> Result<Option<OsString>, String>;
        /// `value` with its `%NAME%` references expanded; `None` when that fails.
        fn expand(&self, value: &OsString) -> Option<OsString>;
    }

    /// Every cloud folder the registry names for the user whose string SID is `me` (every user's
    /// when `me` is `None`). Each entry is read on its own: one that can't be read is a problem,
    /// and the entries after it are still read. One that may be this user's makes every path
    /// unknown ([`Found::block`]), since a root of theirs may be missing.
    pub fn cloud_roots(reader: &impl Reader, me: Option<&str>, found: &mut Found) {
        onedrive_accounts(reader, found);
        sync_roots(reader, me, found);
        google_drive_mount_point(reader, found);
    }

    /// `value` as a root, unless it is empty (nothing configured).
    fn take(found: &mut Found, value: OsString, provider: &str, source: &str) {
        if !value.is_empty() {
            found.configured_root(PathBuf::from(value), provider, source);
        }
    }

    /// OneDrive's `UserFolder` for every account of this user (`HKCU`).
    fn onedrive_accounts(reader: &impl Reader, found: &mut Found) {
        let accounts = KeyPath::new(Hive::CurrentUser, r"Software\Microsoft\OneDrive\Accounts");
        let names = match reader.subkeys(&accounts) {
            Ok(Some(names)) => names,
            Ok(None) => return,
            Err(problem) => return found.block(problem),
        };
        let user_folder = wide("UserFolder");
        for name in names {
            let account = accounts.child(&name);
            match reader.string(&account, &user_folder) {
                Ok(Some(folder)) => {
                    let source = format!(r"{}\UserFolder", account.display());
                    take(found, folder, "OneDrive", &source);
                }
                Ok(None) => {}
                Err(problem) => found.block(problem),
            }
        }
    }

    /// The user SID in a `SyncRootManager` key name, `<provider>!<SID>!<account>`.
    pub fn sync_root_owner(id: &str) -> Option<&str> {
        let owner = id.split('!').nth(1)?;
        owner
            .get(..4)
            .is_some_and(|start| start.eq_ignore_ascii_case("S-1-"))
            .then_some(owner)
    }

    /// Sync roots registered with the Cloud Files API. Keys are `<provider>!<SID>!<account>`,
    /// each with `UserSyncRoots` values named by user SID. Another user's keys are never opened;
    /// one whose owner can't be told is read as this user's.
    fn sync_roots(reader: &impl Reader, me: Option<&str>, found: &mut Found) {
        let manager = KeyPath::new(
            Hive::LocalMachine,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager",
        );
        let ids = match reader.subkeys(&manager) {
            Ok(Some(ids)) => ids,
            Ok(None) => return,
            Err(problem) => return found.block(problem),
        };
        let is_me = |sid: &str| me.is_none_or(|me| me.eq_ignore_ascii_case(sid));
        for id in ids {
            let id_text = String::from_utf16_lossy(&id);
            if sync_root_owner(&id_text).is_some_and(|owner| !is_me(owner)) {
                continue;
            }
            let provider = match id_text.split('!').next() {
                Some(p) if !p.is_empty() => p,
                _ => "cloud sync",
            };
            let roots = manager.child(&id).child(&wide("UserSyncRoots"));
            let users = match reader.value_names(&roots) {
                Ok(Some(users)) => users,
                Ok(None) => continue,
                Err(problem) => {
                    found.block(problem);
                    continue;
                }
            };
            for user in users {
                let user_text = String::from_utf16_lossy(&user);
                if !is_me(&user_text) {
                    continue;
                }
                match reader.string(&roots, &user) {
                    Ok(Some(path)) => {
                        let source = format!(r"{}\{user_text}", roots.display());
                        take(found, path, provider, &source);
                    }
                    Ok(None) => {}
                    Err(problem) => found.block(problem),
                }
            }
        }
    }

    /// Google Drive for desktop's `DefaultMountPoint` (a drive letter or a folder; it may use
    /// environment variables), from the scope that wins: override, then user, then host-wide. A
    /// scope that can't be read is a problem, and the next one is tried. (The mounted drive is
    /// also recognised by its volume label, so this is not this user's only record of it.)
    fn google_drive_mount_point(reader: &impl Reader, found: &mut Found) {
        let value_name = wide("DefaultMountPoint");
        for (hive, path) in [
            (Hive::LocalMachine, r"Software\Policies\Google\DriveFS"),
            (Hive::CurrentUser, r"Software\Google\DriveFS"),
            (Hive::LocalMachine, r"Software\Google\DriveFS"),
        ] {
            let key = KeyPath::new(hive, path);
            let value = match reader.string(&key, &value_name) {
                Ok(Some(value)) if !value.is_empty() => value,
                Ok(_) => continue,
                Err(problem) => {
                    found.problems.push(problem);
                    continue;
                }
            };
            let source = format!(r"{}\DefaultMountPoint", key.display());
            let Some(value) = reader.expand(&value) else {
                found.problems.push(format!("{source} can't be expanded"));
                continue;
            };
            let mount = super::google_drive_mount_point(&value.to_string_lossy());
            found.configured_root(mount, "Google Drive", &source);
            return;
        }
    }
}

/// Read-only access to the Win32 registry: every key is opened with `KEY_READ` and closed on drop.
/// A key or value that isn't there is normal; any other failure is reported to the caller.
#[cfg(windows)]
mod registry {
    use super::registry_scan::{Hive, KeyPath, Reader};
    use std::ffi::OsString;
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND,
        ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, RRF_RT_REG_SZ,
        RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegGetValueW, RegOpenKeyExW,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// No key here has anywhere near this many subkeys or values; stops a runaway enumeration.
    const MAX_ENTRIES: u32 = 10_000;
    /// Registry strings longer than this (in UTF-16 units) are not paths: an error.
    const MAX_STRING_UNITS: usize = 1 << 16;

    /// A failed registry call, as a problem naming `what` was being read.
    type Failure = String;

    fn failure(what: &str, status: u32) -> Failure {
        format!(
            "the registry entry {what} can't be read: {}",
            io::Error::from_raw_os_error(status as i32)
        )
    }

    fn absent(status: u32) -> bool {
        status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND
    }

    fn nul_terminated(units: &[u16]) -> Vec<u16> {
        let mut out = units.to_vec();
        out.push(0);
        out
    }

    /// The registry of this computer, as seen by this process.
    pub struct System;

    impl Reader for System {
        fn subkeys(&self, key: &KeyPath) -> Result<Option<Vec<Vec<u16>>>, Failure> {
            Key::open(key)?.map(|key| key.subkeys()).transpose()
        }

        fn value_names(&self, key: &KeyPath) -> Result<Option<Vec<Vec<u16>>>, Failure> {
            Key::open(key)?.map(|key| key.value_names()).transpose()
        }

        fn string(&self, key: &KeyPath, value: &[u16]) -> Result<Option<OsString>, Failure> {
            match Key::open(key)? {
                Some(key) => key.string(value),
                None => Ok(None),
            }
        }

        fn expand(&self, value: &OsString) -> Option<OsString> {
            expand_environment(value)
        }
    }

    struct Key {
        handle: HKEY,
        /// For problems: `HKCU\…` and so on.
        name: String,
    }

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: `handle` was opened by `RegOpenKeyExW` and is closed exactly once, here.
            unsafe { RegCloseKey(self.handle) };
        }
    }

    impl Key {
        /// `None` when the key isn't there.
        fn open(path: &KeyPath) -> Result<Option<Key>, Failure> {
            let name = path.display();
            let hive = match path.hive {
                Hive::CurrentUser => HKEY_CURRENT_USER,
                Hive::LocalMachine => HKEY_LOCAL_MACHINE,
            };
            // Key names can't contain `\`, so joining the parts with it is unambiguous.
            let sub = nul_terminated(&path.parts.join(&u16::from(b'\\')));
            let mut handle: HKEY = null_mut();
            // SAFETY: `sub` is NUL-terminated and outlives the call; `handle` is writable.
            let status = unsafe {
                RegOpenKeyExW(
                    hive,
                    sub.as_ptr(),
                    0,
                    KEY_READ | KEY_WOW64_64KEY,
                    &mut handle,
                )
            };
            match status {
                ERROR_SUCCESS => Ok(Some(Key { handle, name })),
                s if absent(s) => Ok(None),
                s => Err(failure(&name, s)),
            }
        }

        /// Names of the subkeys (a key name has at most 255 characters).
        fn subkeys(&self) -> Result<Vec<Vec<u16>>, Failure> {
            let mut names = Vec::new();
            for index in 0..MAX_ENTRIES {
                let mut name = [0u16; 256];
                let mut len = name.len() as u32;
                // SAFETY: `name` is writable for `len` units; the other out-pointers may be null.
                let status = unsafe {
                    RegEnumKeyExW(
                        self.handle,
                        index,
                        name.as_mut_ptr(),
                        &mut len,
                        null(),
                        null_mut(),
                        null_mut(),
                        null_mut(),
                    )
                };
                match status {
                    ERROR_SUCCESS => names.push(name[..len as usize].to_vec()),
                    ERROR_NO_MORE_ITEMS => break,
                    s => return Err(failure(&self.name, s)),
                }
            }
            Ok(names)
        }

        /// Names of the values (a value name has at most 16,383 characters).
        fn value_names(&self) -> Result<Vec<Vec<u16>>, Failure> {
            let mut names = Vec::new();
            let mut name = vec![0u16; 16_384];
            for index in 0..MAX_ENTRIES {
                let mut len = name.len() as u32;
                // SAFETY: `name` is writable for `len` units; the other out-pointers may be null.
                let status = unsafe {
                    RegEnumValueW(
                        self.handle,
                        index,
                        name.as_mut_ptr(),
                        &mut len,
                        null(),
                        null_mut(),
                        null_mut(),
                        null_mut(),
                    )
                };
                match status {
                    ERROR_SUCCESS => names.push(name[..len as usize].to_vec()),
                    ERROR_NO_MORE_ITEMS => break,
                    s => return Err(failure(&self.name, s)),
                }
            }
            Ok(names)
        }

        /// A `REG_SZ` value (`REG_EXPAND_SZ` comes back expanded), without its terminating NUL;
        /// `None` when the value isn't there.
        fn string(&self, name: &[u16]) -> Result<Option<OsString>, Failure> {
            let what = format!("{}\\{}", self.name, String::from_utf16_lossy(name));
            let name = nul_terminated(name);
            let mut buf = vec![0u16; 512];
            loop {
                let mut bytes = (buf.len() * 2) as u32;
                // SAFETY: `name` is NUL-terminated; `buf` is writable for `bytes` bytes.
                let status = unsafe {
                    RegGetValueW(
                        self.handle,
                        null(),
                        name.as_ptr(),
                        RRF_RT_REG_SZ,
                        null_mut(),
                        buf.as_mut_ptr().cast(),
                        &mut bytes,
                    )
                };
                match status {
                    ERROR_SUCCESS => {}
                    ERROR_MORE_DATA => {
                        // The value can change between calls: grow by at least double each time.
                        if buf.len() >= MAX_STRING_UNITS {
                            return Err(format!("the registry entry {what} is too long"));
                        }
                        let wanted = (bytes as usize / 2 + 1).max(buf.len() * 2);
                        buf.resize(wanted.min(MAX_STRING_UNITS), 0);
                        continue;
                    }
                    s if absent(s) => return Ok(None),
                    s => return Err(failure(&what, s)),
                }
                let mut units = &buf[..(bytes as usize / 2).min(buf.len())];
                while let [rest @ .., 0] = units {
                    units = rest;
                }
                return Ok(Some(OsString::from_wide(units)));
            }
        }
    }

    /// `%NAME%` references in `value` expanded from the environment.
    fn expand_environment(value: &OsString) -> Option<OsString> {
        let source = nul_terminated(&value.encode_wide().collect::<Vec<u16>>());
        let mut buf = vec![0u16; 1024];
        loop {
            // SAFETY: `source` is NUL-terminated; `buf` is writable for its whole length.
            let needed = unsafe {
                ExpandEnvironmentStringsW(source.as_ptr(), buf.as_mut_ptr(), buf.len() as u32)
            } as usize;
            if needed == 0 || needed > MAX_STRING_UNITS {
                return None;
            }
            if needed <= buf.len() {
                return Some(OsString::from_wide(&buf[..needed - 1]));
            }
            buf.resize(needed, 0);
        }
    }

    /// The string SID of the user this process runs as (`S-1-5-21-…`).
    pub fn current_user_sid() -> Option<String> {
        let mut token: HANDLE = null_mut();
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle; `token` is writable.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        // SAFETY: `token` was just opened and nothing else owns it; dropping closes it.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        use std::os::windows::io::AsRawHandle;
        let mut len = 0u32;
        // SAFETY: asks only for the size; no buffer is written.
        unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut len) };
        if len == 0 || len > 64 * 1024 {
            return None;
        }
        // `u64`s, so the buffer is aligned for `TOKEN_USER`.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: `buf` is writable for `len` bytes.
        let ok = unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buf.as_mut_ptr().cast(),
                len,
                &mut len,
            )
        };
        if ok == 0 {
            return None;
        }
        // SAFETY: the call filled `buf` with a `TOKEN_USER`, which it is aligned for.
        let sid = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let mut text: *mut u16 = null_mut();
        // SAFETY: `sid` points into `buf`, alive for the call; `text` is writable.
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 || text.is_null() {
            return None;
        }
        let mut len = 0;
        // SAFETY: `text` is the NUL-terminated string the call allocated.
        while unsafe { *text.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` units before the NUL are readable.
        let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
        // SAFETY: `text` was allocated by `ConvertSidToStringSidW` with `LocalAlloc`.
        unsafe { LocalFree(text as HLOCAL) };
        Some(sid)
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
    fn hidden_mount_keeps_the_non_local_answer() {
        let unknown = || unknown("x".to_string());
        assert_eq!(reconcile(Location::Local, Location::Local), Location::Local);
        // A local mount hidden by a later NFS mount on a parent folder.
        assert_eq!(
            reconcile(Location::Local, Location::Network),
            Location::Network
        );
        assert_eq!(reconcile(Location::Local, unknown()), unknown());
        assert_eq!(
            reconcile(Location::Network, Location::Local),
            Location::Network
        );
        assert_eq!(reconcile(Location::Wsl, unknown()), Location::Wsl);
    }

    #[test]
    fn mount_field_escapes_are_undone() {
        assert_eq!(unescape_mount_field(br"a\040b\011c\134d"), b"a b\tc\\d");
        assert_eq!(unescape_mount_field(br"\0"), br"\0");
        assert_eq!(unescape_mount_field(br"\999"), br"\999");
    }

    #[test]
    fn only_a_permission_error_outside_home_spares_other_paths() {
        assert!(
            root_failure_blocks(false, || false),
            "not a permission error"
        );
        assert!(root_failure_blocks(true, || true), "may be inside home");
        assert!(!root_failure_blocks(true, || false));
        // Paths that can't be placed are treated as inside home.
        assert!(may_be_under(Path::new("relative/root"), Path::new("/")));
        assert!(may_be_under(
            &std::env::temp_dir().join("../x"),
            Path::new("")
        ));
        assert!(may_be_under(&std::env::temp_dir().join("x"), Path::new("")));
    }

    #[cfg(unix)]
    #[test]
    fn link_on_the_resolved_part_of_a_root_may_lead_into_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        // Canonical, so the temp folder's own path has no link in it (macOS: `/var`).
        let base = paths::resolve(tmp.path()).unwrap();
        let home = base.join("home");
        let other = base.join("other");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&other).unwrap();
        std::os::unix::fs::symlink(&other, base.join("link")).unwrap();
        assert!(!may_be_under(&other.join("missing/OneDrive"), &home));
        assert!(may_be_under(&home.join("missing/OneDrive"), &home));
        // Same folder, reached through a link: a doubt.
        assert!(may_be_under(&base.join("link/missing/OneDrive"), &home));
    }

    /// A registry in memory. Keys that exist but can't be read fail every call on them.
    #[derive(Default)]
    struct FakeRegistry {
        /// Readable keys (`HKCU\…`) and their string values.
        keys: Vec<(String, Vec<(String, String)>)>,
        unreadable: Vec<String>,
        /// Every key a call was made on.
        touched: std::cell::RefCell<Vec<String>>,
    }

    impl FakeRegistry {
        fn key(mut self, path: &str, values: &[(&str, &str)]) -> Self {
            let values = values
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect();
            self.keys.push((path.to_string(), values));
            self
        }

        fn unreadable(mut self, path: &str) -> Self {
            self.unreadable.push(path.to_string());
            self
        }

        fn look(
            &self,
            key: &registry_scan::KeyPath,
        ) -> Result<Option<&[(String, String)]>, String> {
            let path = key.display();
            self.touched.borrow_mut().push(path.clone());
            if self.unreadable.contains(&path) {
                return Err(format!("{path} can't be read"));
            }
            let values = self.keys.iter().find(|(k, _)| *k == path);
            let parent = self
                .keys
                .iter()
                .map(|(k, _)| k)
                .chain(&self.unreadable)
                .any(|k| k.starts_with(&format!("{path}\\")));
            Ok(match values {
                Some((_, values)) => Some(values),
                None if parent => Some(&[]),
                None => None,
            })
        }
    }

    impl registry_scan::Reader for FakeRegistry {
        fn subkeys(&self, key: &registry_scan::KeyPath) -> Result<Option<Vec<Vec<u16>>>, String> {
            let Some(_) = self.look(key)? else {
                return Ok(None);
            };
            let prefix = format!("{}\\", key.display());
            let mut names: Vec<String> = Vec::new();
            for path in self.keys.iter().map(|(k, _)| k).chain(&self.unreadable) {
                if let Some(rest) = path.strip_prefix(&prefix) {
                    let name = rest.split('\\').next().unwrap().to_string();
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
            names.sort();
            Ok(Some(names.iter().map(|n| registry_scan::wide(n)).collect()))
        }

        fn value_names(
            &self,
            key: &registry_scan::KeyPath,
        ) -> Result<Option<Vec<Vec<u16>>>, String> {
            Ok(self
                .look(key)?
                .map(|values| values.iter().map(|(n, _)| registry_scan::wide(n)).collect()))
        }

        fn string(
            &self,
            key: &registry_scan::KeyPath,
            value: &[u16],
        ) -> Result<Option<std::ffi::OsString>, String> {
            let name = String::from_utf16_lossy(value);
            Ok(self.look(key)?.and_then(|values| {
                values
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| v.into())
            }))
        }

        fn expand(&self, value: &std::ffi::OsString) -> Option<std::ffi::OsString> {
            Some(value.clone())
        }
    }

    const ACCOUNTS: &str = r"HKCU\Software\Microsoft\OneDrive\Accounts";
    const SYNC_ROOTS: &str =
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager";
    const ME: &str = "S-1-5-21-1-2-3-1001";
    const OTHER: &str = "S-1-5-21-1-2-3-1002";

    /// An absolute path on this OS.
    fn abs(name: &str) -> String {
        if cfg!(windows) {
            format!(r"C:\cloud\{name}")
        } else {
            format!("/cloud/{name}")
        }
    }

    fn scan(registry: &FakeRegistry, me: Option<&str>) -> Found {
        let mut found = Found::default();
        registry_scan::cloud_roots(registry, me, &mut found);
        found
    }

    fn root_paths(found: &Found) -> Vec<String> {
        found
            .roots
            .iter()
            .map(|r| format!("{} {}", r.provider, r.path.display()))
            .collect()
    }

    #[test]
    fn failing_registry_entry_does_not_hide_the_entries_after_it() {
        let registry = FakeRegistry::default()
            .key(
                &format!(r"{ACCOUNTS}\Business1"),
                &[("UserFolder", &abs("a"))],
            )
            .unreadable(&format!(r"{ACCOUNTS}\Business2"))
            .key(
                &format!(r"{ACCOUNTS}\Personal"),
                &[("UserFolder", &abs("c"))],
            )
            .key(
                &format!(r"{SYNC_ROOTS}\P!{ME}!a\UserSyncRoots"),
                &[(ME, &abs("d"))],
            )
            .unreadable(&format!(r"{SYNC_ROOTS}\P!{ME}!b\UserSyncRoots"))
            .key(
                &format!(r"{SYNC_ROOTS}\P!{ME}!c\UserSyncRoots"),
                &[(ME, &abs("f"))],
            )
            .unreadable(r"HKLM\Software\Policies\Google\DriveFS")
            .key(
                r"HKCU\Software\Google\DriveFS",
                &[("DefaultMountPoint", &abs("g"))],
            );
        let found = scan(&registry, Some(ME));
        assert_eq!(
            root_paths(&found),
            [
                format!("OneDrive {}", abs("a")),
                format!("OneDrive {}", abs("c")),
                format!("P {}", abs("d")),
                format!("P {}", abs("f")),
                format!("Google Drive {}", abs("g")),
            ]
        );
        assert_eq!(found.problems.len(), 3, "{:?}", found.problems);
    }

    #[test]
    fn failing_registry_entry_of_this_user_blocks() {
        let account = FakeRegistry::default().unreadable(&format!(r"{ACCOUNTS}\Personal"));
        let accounts = FakeRegistry::default().unreadable(ACCOUNTS);
        let sync_root =
            FakeRegistry::default().unreadable(&format!(r"{SYNC_ROOTS}\P!{ME}!a\UserSyncRoots"));
        let value = FakeRegistry::default()
            .key(
                &format!(r"{SYNC_ROOTS}\P!{ME}!a\UserSyncRoots"),
                &[(ME, "x")],
            )
            .unreadable(&format!(r"{SYNC_ROOTS}\P!{ME}!a\UserSyncRoots"));
        let unnamed_owner =
            FakeRegistry::default().unreadable(&format!(r"{SYNC_ROOTS}\Odd\UserSyncRoots"));
        for (case, registry, me) in [
            ("account", &account, Some(ME)),
            ("accounts", &accounts, Some(ME)),
            ("sync root", &sync_root, Some(ME)),
            ("sync root value", &value, Some(ME)),
            ("owner unknown", &unnamed_owner, Some(ME)),
            ("this user unknown", &sync_root, None),
        ] {
            let found = scan(registry, me);
            assert!(found.blocking.is_some(), "{case}: {:?}", found.problems);
        }
        // Detection turns it into a failure for every path.
        let env = scan(&account, Some(ME)).into_env(false, Path::new(""));
        assert!(env.root_failure().is_some());
        assert!(matches!(
            classify(&std::env::temp_dir(), &env),
            Location::Unknown { .. }
        ));
    }

    #[test]
    fn other_users_sync_roots_are_never_opened() {
        let theirs = format!(r"{SYNC_ROOTS}\P!{OTHER}!a\UserSyncRoots");
        let registry = FakeRegistry::default()
            .unreadable(&format!(r"{SYNC_ROOTS}\P!{OTHER}!b\UserSyncRoots"))
            .key(&theirs, &[(OTHER, &abs("theirs"))])
            .key(
                &format!(r"{SYNC_ROOTS}\P!{}!a\UserSyncRoots", ME.to_lowercase()),
                &[(ME, &abs("mine")), (OTHER, &abs("not mine"))],
            )
            .unreadable(r"HKLM\Software\Policies\Google\DriveFS");
        let found = scan(&registry, Some(ME));
        assert_eq!(found.blocking, None, "{:?}", found.problems);
        assert_eq!(root_paths(&found), [format!("P {}", abs("mine"))]);
        // Only the Google Drive policy key failed: a problem, not a block.
        assert_eq!(found.problems.len(), 1, "{:?}", found.problems);
        let touched = registry.touched.borrow();
        assert!(!touched.iter().any(|k| k.contains(OTHER)), "{touched:?}");
    }

    #[test]
    fn empty_registry_strings_are_skipped_silently() {
        let registry = FakeRegistry::default()
            .key(&format!(r"{ACCOUNTS}\Personal"), &[("UserFolder", "")])
            .key(
                &format!(r"{SYNC_ROOTS}\P!{ME}!a\UserSyncRoots"),
                &[(ME, "")],
            )
            .key(
                r"HKLM\Software\Policies\Google\DriveFS",
                &[("DefaultMountPoint", "")],
            )
            .key(
                r"HKCU\Software\Google\DriveFS",
                &[("DefaultMountPoint", "relative")],
            );
        let found = scan(&registry, Some(ME));
        assert!(found.roots.is_empty());
        // The empty override is no setting: the user scope wins, and its value is refused.
        assert_eq!(found.problems.len(), 1, "{:?}", found.problems);
        assert!(found.problems[0].contains("not an absolute path"));
        assert_eq!(found.blocking, None);
    }

    #[test]
    fn sync_root_owner_is_the_sid_in_the_key_name() {
        assert_eq!(
            registry_scan::sync_root_owner(&format!("P!{ME}!a")),
            Some(ME)
        );
        assert_eq!(
            registry_scan::sync_root_owner("P!s-1-5-18!a"),
            Some("s-1-5-18")
        );
        assert_eq!(registry_scan::sync_root_owner("P!account"), None);
        assert_eq!(registry_scan::sync_root_owner("Odd"), None);
    }

    #[cfg(unix)]
    #[test]
    fn home_is_expanded_in_onedrive_paths() {
        let home = Path::new("/home/me");
        for (value, expected) in [
            ("~", "/home/me"),
            ("~/OneDrive", "/home/me/OneDrive"),
            ("$HOME/OneDrive", "/home/me/OneDrive"),
            ("${HOME}/OneDrive", "/home/me/OneDrive"),
            ("$HOME", "/home/me"),
            ("/srv/OneDrive", "/srv/OneDrive"),
            ("$HOMEX/OneDrive", "$HOMEX/OneDrive"),
        ] {
            assert_eq!(expand_home(value, home), Path::new(expected), "{value}");
        }
    }

    #[test]
    fn google_drive_mount_point_takes_a_drive_letter_or_a_folder() {
        assert_eq!(google_drive_mount_point("G"), PathBuf::from("G:\\"));
        assert_eq!(google_drive_mount_point("g:"), PathBuf::from("g:\\"));
        assert_eq!(
            google_drive_mount_point(r"C:\Users\me\GoogleDrive"),
            PathBuf::from(r"C:\Users\me\GoogleDrive")
        );
    }
}

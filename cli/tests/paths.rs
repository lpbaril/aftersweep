//! The path layer: identity, resolving, display escaping, lossless JSON and the size walk.
//! Everything happens inside temp folders.

use aftersweep_core::paths::{self, Identity, LosslessPath};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use tempfile::TempDir;

/// What `dir_size` counts for one file: allocated blocks on Unix, the file length on Windows.
fn on_disk(path: &Path) -> u64 {
    let meta = fs::symlink_metadata(path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.blocks() * 512
    }
    #[cfg(windows)]
    {
        meta.len()
    }
}

#[cfg(unix)]
fn link_dir(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(windows)]
fn link_dir(target: &Path, link: &Path) {
    std::os::windows::fs::symlink_dir(target, link).unwrap();
}

#[cfg(unix)]
fn link_file(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(windows)]
fn link_file(target: &Path, link: &Path) {
    std::os::windows::fs::symlink_file(target, link).unwrap();
}

/// A directory junction (a reparse point that is not a symbolic link).
#[cfg(windows)]
fn junction(target: &Path, link: &Path) {
    let status = std::process::Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "mklink /J failed");
}

/// The lossless JSON round trip: serialise, check the one key, read back, compare the native string.
fn assert_lossless_round_trip(path: &Path, key: &str) -> serde_json::Value {
    let json = serde_json::to_value(paths::lossless(path)).unwrap();
    let object = json.as_object().expect("lossless path is a JSON object");
    assert_eq!(object.len(), 1, "one key only: {json}");
    assert!(object.contains_key(key), "expected key {key}: {json}");
    let back: LosslessPath = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(back.to_os_string(), path.as_os_str());
    json
}

#[test]
fn identity_matches_through_different_spellings() {
    let tmp = TempDir::new().unwrap();
    let a = tmp.path().join("a");
    fs::create_dir_all(a.join("b")).unwrap();
    let spelled = a.join("b").join("..").join("..").join("a");

    assert_eq!(Identity::of(&spelled).unwrap(), Identity::of(&a).unwrap());
    assert!(paths::same_path(&spelled, &a).unwrap());
    assert_eq!(
        paths::resolve(&spelled).unwrap(),
        paths::resolve(&a).unwrap()
    );
}

#[test]
fn identity_differs_for_different_folders() {
    let tmp = TempDir::new().unwrap();
    let x = tmp.path().join("x");
    let y = tmp.path().join("y");
    fs::create_dir(&x).unwrap();
    fs::create_dir(&y).unwrap();

    assert_ne!(Identity::of(&x).unwrap(), Identity::of(&y).unwrap());
    assert!(!paths::same_path(&x, &y).unwrap());

    // A link is its own object: identity never follows the last component.
    let link = tmp.path().join("link-to-x");
    link_dir(&x, &link);
    assert_ne!(Identity::of(&link).unwrap(), Identity::of(&x).unwrap());
    assert!(!paths::same_path(&link, &x).unwrap());

    let missing = tmp.path().join("missing");
    assert_eq!(
        Identity::of(&missing).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn links_and_reparse_points_are_reported() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("dir");
    let file = tmp.path().join("file");
    fs::create_dir(&dir).unwrap();
    fs::write(&file, "x").unwrap();
    let dir_link = tmp.path().join("dir-link");
    let file_link = tmp.path().join("file-link");
    link_dir(&dir, &dir_link);
    link_file(&file, &file_link);

    assert!(!paths::is_link_or_reparse(&dir).unwrap());
    assert!(!paths::is_link_or_reparse(&file).unwrap());
    assert!(paths::is_link_or_reparse(&dir_link).unwrap());
    assert!(paths::is_link_or_reparse(&file_link).unwrap());
    #[cfg(windows)]
    {
        let j = tmp.path().join("junction");
        junction(&dir, &j);
        assert!(paths::is_link_or_reparse(&j).unwrap());
    }

    // `resolve` follows links: the link and its target resolve to the same folder.
    assert_eq!(
        paths::resolve(&dir_link).unwrap(),
        paths::resolve(&dir).unwrap()
    );
    assert!(paths::resolve(&dir).unwrap().is_absolute());
    #[cfg(windows)]
    assert!(
        !paths::resolve(&dir)
            .unwrap()
            .to_string_lossy()
            .starts_with(r"\\?\"),
        "a plain temp path resolves without the verbatim prefix"
    );
}

#[test]
fn size_does_not_follow_symlink_loop() {
    let tmp = TempDir::new().unwrap();
    let a = tmp.path().join("a");
    fs::create_dir_all(a.join("sub")).unwrap();
    fs::write(a.join("one"), vec![1u8; 10_000]).unwrap();
    fs::write(a.join("sub").join("two"), vec![2u8; 3_000]).unwrap();
    let big = tmp.path().join("big");
    fs::write(&big, vec![7u8; 1 << 20]).unwrap();

    link_dir(&a, &a.join("loop"));
    link_file(&big, &a.join("big-link"));
    #[cfg(windows)]
    junction(&a, &a.join("junction-loop"));

    let size = paths::dir_size(&a);
    assert!(
        size.unreadable.is_empty(),
        "unreadable: {:?}",
        size.unreadable
    );
    let own = on_disk(&a.join("one")) + on_disk(&a.join("sub").join("two"));
    assert!(own > 0);
    assert_eq!(size.bytes, own);
    assert!(size.bytes < 1 << 20);

    // Nothing is left out silently: every link not followed is listed.
    let mut skipped = size.skipped.clone();
    skipped.sort();
    let mut expected = vec![a.join("big-link"), a.join("loop")];
    #[cfg(windows)]
    expected.push(a.join("junction-loop"));
    expected.sort();
    assert_eq!(skipped, expected);

    // A link given as the root is not followed either, and is listed itself.
    let root_link = paths::dir_size(&a.join("loop"));
    assert_eq!(root_link.bytes, 0);
    assert!(root_link.unreadable.is_empty());
    assert_eq!(root_link.skipped, vec![a.join("loop")]);
    #[cfg(windows)]
    assert_eq!(
        paths::dir_size(&a.join("junction-loop")).skipped,
        vec![a.join("junction-loop")]
    );
}

#[test]
fn paths_longer_than_max_path_work() {
    let tmp = TempDir::new().unwrap();
    let mut deep = tmp.path().to_path_buf();
    for i in 0..6 {
        deep.push(format!("{i}-{}", "d".repeat(50)));
    }
    fs::create_dir_all(&deep).unwrap();
    let file = deep.join("file");
    fs::write(&file, vec![3u8; 5_000]).unwrap();
    assert!(deep.as_os_str().len() > 300);

    assert_eq!(Identity::of(&deep).unwrap(), Identity::of(&deep).unwrap());
    assert_ne!(Identity::of(&deep).unwrap(), Identity::of(&file).unwrap());
    assert!(paths::same_path(&deep.join("..").join(deep.file_name().unwrap()), &deep).unwrap());
    assert!(!paths::is_link_or_reparse(&deep).unwrap());
    // The long path must not break the call. On Linux a temp folder on a file system whose case
    // rules aren't known (NFS, FUSE, virtiofs) is an error naming the type, which is fine here.
    match paths::dir_is_case_sensitive(&deep) {
        Ok(_) => {}
        Err(e) if cfg!(target_os = "linux") && e.to_string().contains("file system type") => {}
        Err(e) => panic!("case check failed on a long path: {e}"),
    }
    let size = paths::dir_size(tmp.path());
    assert!(
        size.unreadable.is_empty(),
        "unreadable: {:?}",
        size.unreadable
    );
    assert!(size.skipped.is_empty(), "skipped: {:?}", size.skipped);
    assert_eq!(size.bytes, on_disk(&file));
}

#[test]
fn size_of_a_missing_folder_is_reported_unreadable() {
    let tmp = TempDir::new().unwrap();
    let missing = tmp.path().join("missing");
    let size = paths::dir_size(&missing);
    assert_eq!(size.bytes, 0);
    assert_eq!(size.unreadable, vec![missing]);
    assert!(size.skipped.is_empty());
}

#[cfg(unix)]
#[test]
fn invalid_unicode_path_is_displayed_escaped_and_kept_lossless() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let name = OsStr::from_bytes(b"bad-\xff-name");
    let path = Path::new("folder").join(name);
    assert_eq!(paths::display(&path), "folder/bad-\\xff-name");
    let json = assert_lossless_round_trip(&path, "bytes_b64");
    assert_eq!(json["bytes_b64"], "Zm9sZGVyL2JhZC3/LW5hbWU=");
    assert_eq!(
        serde_json::to_value(paths::lossless(Path::new(name))).unwrap()["bytes_b64"],
        "YmFkLf8tbmFtZQ=="
    );

    let plain = assert_lossless_round_trip(Path::new("folder/plain é"), "utf8");
    assert_eq!(plain["utf8"], "folder/plain é");

    // On disk too, where the file system allows the name (APFS refuses byte 0xFF).
    #[cfg(target_os = "linux")]
    {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join(name), "x").unwrap();
        let listed = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.file_name() == Some(name))
            .expect("the file is listed, never dropped");
        assert!(paths::display(&listed).ends_with("/bad-\\xff-name"));
        assert_lossless_round_trip(&listed, "bytes_b64");
        assert_eq!(
            paths::dir_size(tmp.path()).unreadable,
            Vec::<std::path::PathBuf>::new()
        );
    }
}

#[cfg(windows)]
#[test]
fn invalid_unicode_path_is_displayed_escaped_and_kept_lossless() {
    use std::os::windows::ffi::OsStringExt;

    let wide: Vec<u16> = "bad-"
        .encode_utf16()
        .chain([0xD800])
        .chain("-name".encode_utf16())
        .collect();
    let name = OsString::from_wide(&wide);
    assert_eq!(paths::display(Path::new(&name)), "bad-^u{d800}-name");
    let json = assert_lossless_round_trip(Path::new(&name), "utf16_b64");
    assert_eq!(json["utf16_b64"], "YgBhAGQALQAA2C0AbgBhAG0AZQA=");

    let plain = assert_lossless_round_trip(Path::new(r"folder\plain é"), "utf8");
    assert_eq!(plain["utf8"], r"folder\plain é");

    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join(&name), "x").unwrap();
    let listed = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.file_name() == Some(name.as_os_str()))
        .expect("the file is listed, never dropped");
    assert!(paths::display(&listed).ends_with("\\bad-^u{d800}-name"));
    assert_lossless_round_trip(&listed, "utf16_b64");
    assert_eq!(
        paths::dir_size(tmp.path()).unreadable,
        Vec::<std::path::PathBuf>::new()
    );
}

#[test]
fn control_characters_are_escaped_in_display() {
    // Cc (ESC, tab, DEL, C1), Cf (right-to-left override, zero-width joiner), Zl and Zp, as in
    // `UntrustedText.isControl`; ordinary non-ASCII text is kept.
    let name = "evil\x1b[31mred\u{202e}x\u{2028}y\u{2029}z é\tw\u{7f}\u{85}\u{200d}";
    let shown = paths::display(Path::new(name));
    assert_eq!(
        shown,
        r"evil\u{1b}[31mred\u{202e}x\u{2028}y\u{2029}z é\u{9}w\u{7f}\u{85}\u{200d}"
            .replace('\\', ESCAPE)
    );
    assert!(!shown.chars().any(|c| c.is_control()));

    // Windows refuses control characters in file names; Unix keeps them, so read one back from disk.
    #[cfg(unix)]
    {
        let tmp = TempDir::new().unwrap();
        fs::create_dir(tmp.path().join("evil\x1b[31mred")).unwrap();
        let listed = fs::read_dir(tmp.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let shown = paths::display(&listed);
        assert!(shown.ends_with("/evil\\u{1b}[31mred"), "{shown}");
        assert!(!shown.contains('\x1b'));
        assert_lossless_round_trip(&listed, "utf8");
    }
}

/// The escape introducer of `paths::display`: `\` on Unix, `^` on Windows (where `\` separates).
#[cfg(unix)]
const ESCAPE: &str = "\\";
#[cfg(windows)]
const ESCAPE: &str = "^";

#[test]
fn display_is_one_to_one() {
    // The escape introducer is itself escaped, so escaped text never looks like what it stands for.
    let literal = paths::display(Path::new(&format!("a{ESCAPE}u{{1b}}")));
    let real = paths::display(Path::new("a\x1b"));
    assert_ne!(literal, real);
    assert_eq!(literal, format!("a{ESCAPE}{ESCAPE}u{{1b}}"));
    assert_eq!(real, format!("a{ESCAPE}u{{1b}}"));
    assert_eq!(
        paths::display(Path::new(&format!("{ESCAPE}{ESCAPE}"))),
        ESCAPE.repeat(4)
    );

    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        // Swift's `UntrustedText.escape` doubles backslashes the same way.
        assert_eq!(paths::display(Path::new(r"a\b")), r"a\\b");
        assert_ne!(
            paths::display(Path::new(OsStr::from_bytes(b"a\xff"))),
            paths::display(Path::new(OsStr::from_bytes(b"a\\xff")))
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        // `x` + an unpaired surrogate, against a folder `x` holding a folder named `u{d800}`.
        let surrogate = OsString::from_wide(&[u16::from(b'x'), 0xD800]);
        let nested = Path::new("x").join("u{d800}");
        assert_eq!(paths::display(Path::new(&surrogate)), "x^u{d800}");
        assert_eq!(paths::display(&nested), r"x\u{d800}");
        assert_ne!(
            paths::display(Path::new(&surrogate)),
            paths::display(&nested)
        );
        // Separators are shown as they are.
        assert_eq!(paths::display(Path::new(r"C:\a\b")), r"C:\a\b");
    }
}

#[test]
fn case_sensitivity_is_read_from_the_folder() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("probe");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("A"), "upper").unwrap();
    let side_by_side = match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join("a"))
    {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
        Err(e) => panic!("probe failed: {e}"),
    };

    assert_eq!(paths::dir_is_case_sensitive(&dir).unwrap(), side_by_side);
}

#[test]
fn case_sensitivity_of_a_missing_folder_is_an_error() {
    let tmp = TempDir::new().unwrap();
    assert!(paths::dir_is_case_sensitive(&tmp.path().join("missing")).is_err());
}

#[test]
fn lossless_json_keeps_the_native_string() {
    let path = Path::new("a").join("b c");
    let json = assert_lossless_round_trip(&path, "utf8");
    assert_eq!(json["utf8"], path.to_str().unwrap());
    let from_json: LosslessPath = serde_json::from_str(r#"{"utf8":"x/y"}"#).unwrap();
    assert_eq!(from_json.to_os_string(), OsString::from("x/y"));
}

#[test]
fn file_listing_of_a_link_or_a_file_is_unknown_not_empty() {
    let tmp = TempDir::new().unwrap();
    let folder = tmp.path().join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("work.txt"), "work\n").unwrap();
    fs::create_dir_all(folder.join("node_modules/pkg")).unwrap();
    fs::write(folder.join("node_modules/pkg/index.js"), "x\n").unwrap();
    let skip = |name: &std::ffi::OsStr| name == "node_modules";

    let (size, files) = paths::dir_size_and_files(&folder, &skip);
    assert_eq!(files.files, vec![std::path::PathBuf::from("work.txt")]);
    assert!(files.unreadable.is_empty());
    assert!(size.bytes > 0);

    let file = folder.join("work.txt");
    let (_, files) = paths::dir_size_and_files(&file, &skip);
    assert!(files.files.is_empty());
    assert_eq!(files.unreadable, vec![std::path::PathBuf::new()]);

    let link = tmp.path().join("link");
    link_dir(&folder, &link);
    let (_, files) = paths::dir_size_and_files(&link, &skip);
    assert!(files.files.is_empty());
    assert_eq!(files.unreadable, vec![std::path::PathBuf::new()]);
}

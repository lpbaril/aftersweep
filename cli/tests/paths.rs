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

    // A link given as the root is not followed either.
    assert_eq!(paths::dir_size(&a.join("loop")).bytes, 0);
}

#[test]
fn size_of_a_missing_folder_is_unreadable_never_zero_and_clean() {
    let tmp = TempDir::new().unwrap();
    let missing = tmp.path().join("missing");
    let size = paths::dir_size(&missing);
    assert_eq!(size.bytes, 0);
    assert_eq!(size.unreadable, vec![missing]);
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
    assert_eq!(paths::display(Path::new(&name)), "bad-\\u{d800}-name");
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
    assert!(paths::display(&listed).ends_with("\\bad-\\u{d800}-name"));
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
        "evil\\u{1b}[31mred\\u{202e}x\\u{2028}y\\u{2029}z é\\u{9}w\\u{7f}\\u{85}\\u{200d}"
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

//! Location classes (design rule 10): cloud, network and WSL items are report-only, so anything
//! that can't be shown to be local must not come back `Local`. Everything happens inside temp
//! folders; path-text and mount-table rules are checked as text on every system.

use aftersweep_core::location::{
    CloudRoot, DetectSources, Location, LocationEnv, Mount, classify, classify_path_text,
    decode_qsettings_value, detect, detect_with, linux_fs_type_location, mount_of,
};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn cloud(provider: &str) -> Location {
    Location::Cloud {
        provider: provider.to_string(),
    }
}

fn root(path: &Path, provider: &str) -> CloudRoot {
    CloudRoot {
        path: path.to_path_buf(),
        provider: provider.to_string(),
    }
}

/// Detection from files under `home` only: no registry, no `/proc`, no environment folders.
fn detect_in(home: &Path) -> LocationEnv {
    detect_with(home, &DetectSources::default())
}

/// A home folder that doesn't exist: every root that can't be examined then counts as inside it.
fn no_home() -> &'static Path {
    Path::new("")
}

fn is_unknown(location: &Location) -> bool {
    matches!(location, Location::Unknown { .. })
}

fn make_dir(path: &Path) -> PathBuf {
    fs::create_dir_all(path).unwrap();
    path.to_path_buf()
}

#[test]
fn item_under_a_registered_cloud_root_is_cloud() {
    let tmp = TempDir::new().unwrap();
    let synced = make_dir(&tmp.path().join("Synced"));
    let item = make_dir(&synced.join("project").join("worktree"));
    let outside = make_dir(&tmp.path().join("elsewhere"));
    let roots = vec![
        root(&tmp.path().join("gone"), "Ghost"),
        root(&synced, "OneDrive"),
    ];
    let env = LocationEnv::new(roots.clone(), false, no_home());
    assert!(env.problems.is_empty(), "a root that is gone is no problem");

    assert_eq!(classify(&item, &env), cloud("OneDrive"));
    assert_eq!(
        classify(&synced, &env),
        cloud("OneDrive"),
        "the root itself"
    );
    assert_eq!(classify(&outside, &env), Location::Local);

    // The nearest registered root names the provider.
    let nested = make_dir(&synced.join("Dropbox"));
    let mut roots = roots;
    roots.push(root(&nested, "Dropbox"));
    let both = LocationEnv::new(roots, false, no_home());
    assert_eq!(classify(&nested, &both), cloud("Dropbox"));
    assert_eq!(classify(&item, &both), cloud("OneDrive"));
}

#[cfg(unix)]
#[test]
fn cloud_root_is_matched_through_links_and_letter_case() {
    let tmp = TempDir::new().unwrap();
    let synced = make_dir(&tmp.path().join("Synced"));
    make_dir(&synced.join("project"));
    let env = LocationEnv::new(vec![root(&synced, "OneDrive")], false, no_home());

    // A link from outside into the cloud folder still leads into it.
    let link = tmp.path().join("shortcut");
    std::os::unix::fs::symlink(synced.join("project"), &link).unwrap();
    assert_eq!(classify(&link, &env), cloud("OneDrive"));

    // A root registered as a link to the cloud folder still covers it.
    let root_link = tmp.path().join("root-link");
    std::os::unix::fs::symlink(&synced, &root_link).unwrap();
    let via_link = LocationEnv::new(vec![root(&root_link, "OneDrive")], false, no_home());
    assert_eq!(
        classify(&synced.join("project"), &via_link),
        cloud("OneDrive")
    );

    // On a case-insensitive file system, another spelling of the root is the same folder.
    if !aftersweep_core::paths::dir_is_case_sensitive(tmp.path()).unwrap_or(true) {
        let other_case = LocationEnv::new(
            vec![root(&tmp.path().join("SYNCED"), "OneDrive")],
            false,
            no_home(),
        );
        assert_eq!(
            classify(&synced.join("project"), &other_case),
            cloud("OneDrive")
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_cloud_storage_folders_are_cloud() {
    let tmp = TempDir::new().unwrap();
    let home = make_dir(&tmp.path().join("home"));
    let library = home.join("Library");
    let onedrive = make_dir(&library.join("CloudStorage/OneDrive-Personal/x"));
    let dropbox = make_dir(&library.join("CloudStorage/Dropbox/x"));
    let loose = library.join("CloudStorage/note.txt");
    fs::write(&loose, "x").unwrap();
    let icloud = make_dir(&library.join("Mobile Documents/com~apple~CloudDocs/x"));
    let local = make_dir(&home.join("code/x"));

    let env = detect_in(&home);
    let registered: Vec<&Path> = env.cloud_roots().iter().map(|r| r.path.as_path()).collect();
    assert!(registered.contains(&library.join("CloudStorage").as_path()));
    assert!(registered.contains(&library.join("Mobile Documents").as_path()));

    assert_eq!(classify(&onedrive, &env), cloud("OneDrive"));
    assert_eq!(classify(&dropbox, &env), cloud("Dropbox"));
    assert_eq!(classify(&loose, &env), cloud("CloudStorage"));
    assert_eq!(classify(&icloud, &env), cloud("iCloud Drive"));
    assert_eq!(classify(&local, &env), Location::Local);

    // As in SafetyPolicy.swift, those folder names are protected wherever they appear, in any case.
    let elsewhere = make_dir(&tmp.path().join("other/cloudstorage/Box-Box/x"));
    let mobile = make_dir(&tmp.path().join("other/mobile documents/x"));
    let empty = LocationEnv::default();
    assert_eq!(classify(&elsewhere, &empty), cloud("Box"));
    assert_eq!(classify(&mobile, &empty), cloud("iCloud Drive"));
}

#[test]
fn dropbox_folder_from_its_info_file_is_cloud() {
    let tmp = TempDir::new().unwrap();
    let home = make_dir(&tmp.path().join("home"));
    let personal = make_dir(&tmp.path().join("Dropbox (Personal)/x"));
    let business = make_dir(&tmp.path().join("Dropbox (Work)/x"));
    let info_dir = if cfg!(windows) {
        home.join("AppData").join("Local").join("Dropbox")
    } else {
        home.join(".dropbox")
    };
    make_dir(&info_dir);
    let json = serde_json::json!({
        "personal": {"path": personal.parent().unwrap(), "is_team": false},
        "business": {"path": business.parent().unwrap(), "is_team": true},
    });
    fs::write(info_dir.join("info.json"), json.to_string()).unwrap();

    let env = detect_in(&home);
    assert_eq!(classify(&personal, &env), cloud("Dropbox"));
    assert_eq!(classify(&business, &env), cloud("Dropbox"));
    assert!(env.problems.is_empty(), "{:?}", env.problems);

    // A broken info file is a problem, and the default ~/Dropbox stands in for it.
    let default = make_dir(&home.join("Dropbox").join("x"));
    for broken in ["{not json".to_string(), "x".repeat((1 << 20) + 1)] {
        fs::write(info_dir.join("info.json"), &broken).unwrap();
        let env = detect_in(&home);
        assert!(
            env.problems.iter().any(|p| p.contains("info.json")),
            "{:?}",
            env.problems
        );
        assert!(
            env.cloud_roots()
                .contains(&root(&home.join("Dropbox"), "Dropbox"))
        );
        assert_eq!(classify(&default, &env), cloud("Dropbox"));
        assert_eq!(classify(&personal, &env), Location::Local);
    }

    // Relative paths are never taken as roots.
    let relative = serde_json::json!({"personal": {"path": "Dropbox (Personal)"}});
    fs::write(info_dir.join("info.json"), relative.to_string()).unwrap();
    let env = detect_in(&home);
    assert!(
        !env.cloud_roots()
            .iter()
            .any(|r| r.path == Path::new("Dropbox (Personal)"))
    );
    assert!(env.problems.iter().any(|p| p.contains("absolute")));
    // A record with no usable folder is like a broken one: the default stands in.
    assert_eq!(classify(&default, &env), cloud("Dropbox"));
    fs::write(info_dir.join("info.json"), r#"{"personal": {}}"#).unwrap();
    let env = detect_in(&home);
    assert_eq!(classify(&default, &env), cloud("Dropbox"));
    assert!(env.problems.iter().any(|p| p.contains("no usable")));
}

#[cfg(unix)]
#[test]
fn onedrive_and_nextcloud_folders_from_their_configs_are_cloud() {
    let tmp = TempDir::new().unwrap();
    let home = make_dir(&tmp.path().join("home"));
    let config = make_dir(&home.join(".config"));
    let onedrive = make_dir(&home.join("Cloud/OD/x"));
    let nextcloud = make_dir(&tmp.path().join("NC data/x"));
    let default_onedrive = make_dir(&home.join("OneDrive/x"));
    let default_nextcloud = make_dir(&home.join("Nextcloud/x"));
    let commented = make_dir(&tmp.path().join("commented/x"));
    let quoted = make_dir(&tmp.path().join("a,b\\c/x"));
    let accented = make_dir(&tmp.path().join("caf\u{e9}/x"));
    let flatpak = make_dir(&tmp.path().join("flatpak/x"));

    make_dir(&config.join("onedrive"));
    fs::write(
        config.join("onedrive/config"),
        format!(
            "# sync_dir = \"{}\"\nsync_dir = \"$HOME/Cloud/OD\"\nskip_file = \"~*\"\n",
            commented.parent().unwrap().display()
        ),
    )
    .unwrap();
    make_dir(&config.join("Nextcloud"));
    fs::write(
        config.join("Nextcloud/nextcloud.cfg"),
        format!(
            "[Accounts]\n0\\Folders\\1\\localPath={}/\n0\\Folders\\2\\localPath=relative\n\
             0\\Folders\\3\\localPath=\"{t}/a,b\\\\c\"\n\
             1\\FoldersWithPlaceholders\\1\\localPath={t}/caf\\xe9\n\
             1\\Folders\\4\\localPath={t}/bad\\q\n",
            nextcloud.parent().unwrap().display(),
            t = tmp.path().display()
        ),
    )
    .unwrap();
    let flatpak_config =
        make_dir(&home.join(".var/app/com.nextcloud.desktopclient.nextcloud/config/Nextcloud"));
    fs::write(
        flatpak_config.join("nextcloud.cfg"),
        format!(
            "[Accounts]\n0\\Folders\\1\\localPath={}\n",
            flatpak.parent().unwrap().display()
        ),
    )
    .unwrap();

    let env = detect_in(&home);
    assert_eq!(classify(&onedrive, &env), cloud("OneDrive"));
    assert_eq!(classify(&default_onedrive, &env), cloud("OneDrive"));
    assert_eq!(classify(&nextcloud, &env), cloud("Nextcloud"));
    assert_eq!(classify(&default_nextcloud, &env), cloud("Nextcloud"));
    assert_eq!(classify(&commented, &env), Location::Local);
    assert!(env.problems.iter().any(|p| p.contains("relative")));
    // QSettings escapes: a quoted value with `\\`, and `\xe9` for `é`.
    assert_eq!(classify(&quoted, &env), cloud("Nextcloud"));
    assert_eq!(classify(&accented, &env), cloud("Nextcloud"));
    assert_eq!(classify(&flatpak, &env), cloud("Nextcloud"));
    // An escape that can't be decoded is a problem, never silently dropped.
    assert!(
        env.problems.iter().any(|p| p.contains("unknown escape")),
        "{:?}",
        env.problems
    );

    // `$XDG_CONFIG_HOME` is where the configs are looked for when given.
    let elsewhere = make_dir(&tmp.path().join("xdg"));
    let env = detect_with(
        &home,
        &DetectSources {
            config_home: Some(elsewhere),
            ..DetectSources::default()
        },
    );
    assert_eq!(classify(&onedrive, &env), Location::Local);
}

#[cfg(unix)]
#[test]
fn root_that_cannot_be_examined_makes_every_path_unknown() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("file.txt");
    fs::write(&file, "x").unwrap();
    let item = make_dir(&tmp.path().join("code"));
    // Not "not found": a folder can't be inside a file.
    let env = LocationEnv::new(
        vec![root(&file.join("Synced"), "OneDrive")],
        false,
        no_home(),
    );
    assert_eq!(env.problems.len(), 1, "{:?}", env.problems);
    assert!(is_unknown(&classify(&item, &env)));
}

#[cfg(windows)]
#[test]
fn google_drive_default_folders_are_cloud_on_windows() {
    let tmp = TempDir::new().unwrap();
    let home = make_dir(&tmp.path().join("home"));
    let mirror = make_dir(&home.join("My Drive").join("x"));
    let old = make_dir(&home.join("Google Drive").join("x"));
    let env = detect_in(&home);
    assert_eq!(classify(&mirror, &env), cloud("Google Drive"));
    assert_eq!(classify(&old, &env), cloud("Google Drive"));
}

#[test]
fn detecting_on_this_computer_does_not_panic() {
    let tmp = TempDir::new().unwrap();
    let _ = detect(tmp.path());
}

#[test]
fn local_folder_is_local() {
    let tmp = TempDir::new().unwrap();
    let home = make_dir(&tmp.path().join("home"));
    let item = make_dir(&tmp.path().join("code").join("x"));
    fs::write(item.join("file.txt"), "x").unwrap();

    assert_eq!(classify(&item, &LocationEnv::default()), Location::Local);
    assert_eq!(
        classify(&item.join("file.txt"), &detect_in(&home)),
        Location::Local
    );
}

#[test]
fn path_that_cannot_be_resolved_is_unknown() {
    let tmp = TempDir::new().unwrap();
    let missing = tmp.path().join("missing").join("x");
    assert!(is_unknown(&classify(&missing, &LocationEnv::default())));
}

#[test]
fn unc_and_wsl_paths_are_not_local() {
    for (text, expected) in [
        (r"\\server\share\x", Some(Location::Network)),
        (r"\\SERVER\Share", Some(Location::Network)),
        ("//server/share/x", Some(Location::Network)),
        (r"\\?\UNC\server\share\x", Some(Location::Network)),
        (r"\\?\unc\server\share\x", Some(Location::Network)),
        (r"\\wsl$\Ubuntu\x", Some(Location::Wsl)),
        (r"\\WSL$\Ubuntu\x", Some(Location::Wsl)),
        (r"\\wsl.localhost\Ubuntu\x", Some(Location::Wsl)),
        (r"\\WSL.LocalHost\Ubuntu\x", Some(Location::Wsl)),
        (r"\\?\UNC\wsl.localhost\Ubuntu\x", Some(Location::Wsl)),
        (r"\\?\UNC\wsl$\Ubuntu\x", Some(Location::Wsl)),
        // Plain drive paths are left to the disk checks.
        (r"C:\Users\me\x", None),
        (r"\\?\C:\Users\me\x", None),
        ("relative", None),
        ("/home/me/x", None),
    ] {
        assert_eq!(classify_path_text(text), expected, "{text}");
    }
    for unknown in [
        r"\\?\GLOBALROOT\Device\HarddiskVolume1\x",
        r"\\?\Volume{12345678-0000-0000-0000-000000000000}\x",
        r"\\.\C:\x",
        r"\\.\pipe\x",
        r"\??\C:\x",
        r"\\",
        r"\\?\UNC\",
    ] {
        assert!(
            matches!(classify_path_text(unknown), Some(Location::Unknown { .. })),
            "{unknown}"
        );
    }

    // On Windows `classify` decides these from the text alone, before touching the disk.
    #[cfg(windows)]
    {
        let env = LocationEnv::default();
        assert_eq!(
            classify(Path::new(r"\\server\share\x"), &env),
            Location::Network
        );
        assert_eq!(
            classify(Path::new(r"\\wsl.localhost\Ubuntu\x"), &env),
            Location::Wsl
        );
    }
}

#[test]
fn mnt_drive_inside_wsl_is_not_local() {
    let wsl = LocationEnv::new(Vec::new(), true, no_home());
    assert_eq!(classify(Path::new("/mnt/c/x"), &wsl), Location::Wsl);
    assert_eq!(classify(Path::new("/mnt/D"), &wsl), Location::Wsl);
    // Outside WSL `/mnt/c` is an ordinary folder name (and missing here).
    assert!(matches!(
        classify(Path::new("/mnt/c/x"), &LocationEnv::default()),
        Location::Unknown { .. }
    ));

    // Linux: WSL's Windows drives are 9p or drvfs mounts, whatever their mount point.
    assert_eq!(linux_fs_type_location("9p", true), Location::Wsl);
    assert_eq!(linux_fs_type_location("drvfs", true), Location::Wsl);
    assert_eq!(linux_fs_type_location("drvfs", false), Location::Wsl);
    assert_eq!(linux_fs_type_location("9p", false), Location::Network);
}

#[test]
fn linux_file_system_types_decide_the_location() {
    for fs_type in ["nfs", "nfs4", "cifs", "smb3", "smbfs", "fuse.sshfs", "ceph"] {
        assert_eq!(
            linux_fs_type_location(fs_type, false),
            Location::Network,
            "{fs_type}"
        );
    }
    for fs_type in ["ext4", "xfs", "btrfs", "tmpfs", "overlay", "zfs", "vfat"] {
        assert_eq!(
            linux_fs_type_location(fs_type, false),
            Location::Local,
            "{fs_type}"
        );
    }
    for fs_type in ["fuse", "fuse.rclone", "fuse.mystery", "somethingnew", ""] {
        assert!(
            matches!(
                linux_fs_type_location(fs_type, false),
                Location::Unknown { .. }
            ),
            "{fs_type}"
        );
    }
}

#[test]
fn mount_table_gives_the_file_system_of_the_deepest_mount() {
    let mountinfo = b"\
22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
30 22 0:25 / /home/me/remote rw,nosuid - fuse.sshfs me@host: rw
31 22 0:26 / /mnt/c rw,noatime - 9p drvfs rw,dirsync
32 22 0:27 / /mnt/with\\040space rw - nfs4 server:/x rw
33 22 0:28 / /mnt/c rw - drvfs C:\\134 rw
34 22 0:29 / /srv rw shared:5 master:2 - cifs //server/share rw
";
    let fs_type = |path: &str| mount_of(mountinfo, path.as_bytes()).map(|m| m.fs_type);
    assert_eq!(fs_type("/home/me/x").as_deref(), Some("ext4"));
    assert_eq!(fs_type("/").as_deref(), Some("ext4"));
    assert_eq!(fs_type("/home/me/remote/x").as_deref(), Some("fuse.sshfs"));
    assert_eq!(fs_type("/home/me/remote").as_deref(), Some("fuse.sshfs"));
    assert_eq!(fs_type("/home/me/remotely").as_deref(), Some("ext4"));
    assert_eq!(fs_type("/mnt/with space/x").as_deref(), Some("nfs4"));
    // The later of two mounts on the same point is the one on top.
    assert_eq!(fs_type("/mnt/c/Users").as_deref(), Some("drvfs"));
    // Optional fields before the separator are skipped.
    assert_eq!(fs_type("/srv/x").as_deref(), Some("cifs"));
    assert_eq!(mount_of(b"garbage\n", b"/x"), None);
    // The device lets callers notice a mount hidden by a later mount on a parent folder.
    assert_eq!(
        mount_of(mountinfo, b"/srv/x"),
        Some(Mount {
            fs_type: "cifs".to_string(),
            device: Some((0, 29)),
        })
    );
    assert_eq!(
        mount_of(mountinfo, b"/x").and_then(|m| m.device),
        Some((8, 1))
    );
}

#[test]
fn location_serializes_with_a_kind_tag() {
    let json = |l: Location| serde_json::to_value(l).unwrap();
    assert_eq!(json(Location::Local), serde_json::json!({"kind": "local"}));
    assert_eq!(
        json(cloud("OneDrive")),
        serde_json::json!({"kind": "cloud", "provider": "OneDrive"})
    );
    assert_eq!(
        json(Location::Network),
        serde_json::json!({"kind": "network"})
    );
    assert_eq!(json(Location::Wsl), serde_json::json!({"kind": "wsl"}));
    assert_eq!(
        json(Location::Unknown {
            reason: "x".to_string()
        }),
        serde_json::json!({"kind": "unknown", "reason": "x"})
    );
}

#[test]
fn qsettings_values_are_decoded_or_refused() {
    assert_eq!(
        decode_qsettings_value("/home/me/Nextcloud/").unwrap(),
        "/home/me/Nextcloud/"
    );
    assert_eq!(decode_qsettings_value(r#""/a,b\\c""#).unwrap(), r"/a,b\c");
    assert_eq!(decode_qsettings_value(r#""/a;b""#).unwrap(), "/a;b");
    assert_eq!(decode_qsettings_value(r"/caf\xe9").unwrap(), "/café");
    assert_eq!(decode_qsettings_value(r"/x\xd83d\xde00").unwrap(), "/x😀");
    assert_eq!(
        decode_qsettings_value(r#"/a\"b\tc\n\0"#).unwrap(),
        "/a\"b\tc\n\0"
    );
    assert_eq!(decode_qsettings_value("  /spaced  ").unwrap(), "/spaced");
    assert_eq!(decode_qsettings_value(r#"" /kept ""#).unwrap(), " /kept ");
    assert_eq!(decode_qsettings_value("@@/at").unwrap(), "@/at");
    for bad in [
        r"/bad\q",
        r"/lone\",
        r"/x\x",
        r"/x\x110000",
        r"/x\xd83d",
        "/a,b",
        "/a;b",
        "\"/open",
        "@Variant(\\0\\0)",
    ] {
        assert!(decode_qsettings_value(bad).is_err(), "{bad}");
    }
}

#[cfg(unix)]
#[test]
fn unreadable_root_outside_home_is_only_a_problem() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().unwrap();
    // Canonical: a link on the way to a root (macOS `/var`) would make it a doubt.
    let base = fs::canonicalize(tmp.path()).unwrap();
    let home = make_dir(&base.join("home"));
    let item = make_dir(&base.join("code"));
    let other = make_dir(&base.join("other-user"));
    let locked_in_home = make_dir(&home.join("locked"));
    make_dir(&other.join("OneDrive"));
    make_dir(&locked_in_home.join("OneDrive"));

    /// Restores access so the temp folder can be removed, even if an assertion fails.
    struct Unlock(Vec<PathBuf>);
    impl Drop for Unlock {
        fn drop(&mut self) {
            for dir in &self.0 {
                let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o755));
            }
        }
    }
    let _unlock = Unlock(vec![other.clone(), locked_in_home.clone()]);
    for dir in [&other, &locked_in_home] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
    }
    if fs::read_dir(&other).is_ok() {
        eprintln!("skipped: permissions are not enforced for this user (root?)");
        return;
    }

    // Another user's OneDrive: listed as a problem, but paths elsewhere are still known.
    let env = LocationEnv::new(
        vec![root(&other.join("OneDrive"), "OneDrive")],
        false,
        &home,
    );
    assert_eq!(env.problems.len(), 1, "{:?}", env.problems);
    assert_eq!(env.root_failure(), None);
    assert_eq!(classify(&item, &env), Location::Local);
    assert!(is_unknown(&classify(&other.join("OneDrive"), &env)));

    // The same failure inside this user's home makes every path unknown.
    let env = LocationEnv::new(
        vec![root(&locked_in_home.join("OneDrive"), "OneDrive")],
        false,
        &home,
    );
    assert!(env.root_failure().is_some());
    assert!(is_unknown(&classify(&item, &env)));
}

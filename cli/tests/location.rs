//! Location classes (design rule 10): cloud, network and WSL items are report-only, so anything
//! that can't be shown to be local must not come back `Local`. Everything happens inside temp
//! folders; path-text and mount-table rules are checked as text on every system.

use aftersweep_core::location::{
    CloudRoot, Location, LocationEnv, classify, classify_path_text, detect, linux_fs_type_location,
    mount_fs_type,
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
    let env = LocationEnv {
        cloud_roots: vec![
            root(&tmp.path().join("gone"), "Ghost"),
            root(&synced, "OneDrive"),
        ],
        wsl: false,
    };

    assert_eq!(classify(&item, &env), cloud("OneDrive"));
    assert_eq!(
        classify(&synced, &env),
        cloud("OneDrive"),
        "the root itself"
    );
    assert_eq!(classify(&outside, &env), Location::Local);

    // The nearest registered root names the provider.
    let nested = make_dir(&synced.join("Dropbox"));
    let mut both = env.clone();
    both.cloud_roots.push(root(&nested, "Dropbox"));
    assert_eq!(classify(&nested, &both), cloud("Dropbox"));
    assert_eq!(classify(&item, &both), cloud("OneDrive"));
}

#[cfg(unix)]
#[test]
fn cloud_root_is_matched_through_links_and_letter_case() {
    let tmp = TempDir::new().unwrap();
    let synced = make_dir(&tmp.path().join("Synced"));
    make_dir(&synced.join("project"));
    let env = LocationEnv {
        cloud_roots: vec![root(&synced, "OneDrive")],
        wsl: false,
    };

    // A link from outside into the cloud folder still leads into it.
    let link = tmp.path().join("shortcut");
    std::os::unix::fs::symlink(synced.join("project"), &link).unwrap();
    assert_eq!(classify(&link, &env), cloud("OneDrive"));

    // A root registered as a link to the cloud folder still covers it.
    let root_link = tmp.path().join("root-link");
    std::os::unix::fs::symlink(&synced, &root_link).unwrap();
    let via_link = LocationEnv {
        cloud_roots: vec![root(&root_link, "OneDrive")],
        wsl: false,
    };
    assert_eq!(
        classify(&synced.join("project"), &via_link),
        cloud("OneDrive")
    );

    // On a case-insensitive file system, another spelling of the root is the same folder.
    if !aftersweep_core::paths::dir_is_case_sensitive(tmp.path()).unwrap_or(true) {
        let other_case = LocationEnv {
            cloud_roots: vec![root(&tmp.path().join("SYNCED"), "OneDrive")],
            wsl: false,
        };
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

    let env = detect(&home);
    let registered: Vec<&Path> = env.cloud_roots.iter().map(|r| r.path.as_path()).collect();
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

    let env = detect(&home);
    assert_eq!(classify(&personal, &env), cloud("Dropbox"));
    assert_eq!(classify(&business, &env), cloud("Dropbox"));

    // A broken info file leaves fewer roots, nothing worse.
    fs::write(info_dir.join("info.json"), "{not json").unwrap();
    let broken = detect(&home);
    assert!(!broken.cloud_roots.iter().any(|r| r.provider == "Dropbox"));
}

#[test]
fn local_folder_is_local() {
    let tmp = TempDir::new().unwrap();
    let home = make_dir(&tmp.path().join("home"));
    let item = make_dir(&tmp.path().join("code").join("x"));
    fs::write(item.join("file.txt"), "x").unwrap();

    assert_eq!(classify(&item, &LocationEnv::default()), Location::Local);
    assert_eq!(
        classify(&item.join("file.txt"), &detect(&home)),
        Location::Local
    );
}

#[test]
fn path_that_cannot_be_resolved_is_unknown() {
    let tmp = TempDir::new().unwrap();
    let missing = tmp.path().join("missing").join("x");
    assert!(matches!(
        classify(&missing, &LocationEnv::default()),
        Location::Unknown { .. }
    ));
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
    let wsl = LocationEnv {
        cloud_roots: Vec::new(),
        wsl: true,
    };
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
    let fs_type = |path: &str| mount_fs_type(mountinfo, path.as_bytes());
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
    assert_eq!(mount_fs_type(b"garbage\n", b"/x"), None);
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

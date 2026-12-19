//! What `scan` prints: schema 1 JSON (checked against `golden/scan-v1.json`, which the Swift tests
//! decode too) and the text report (untrusted text never reaches the terminal raw).

mod support;

use aftersweep_core::authors::HistorySources;
use aftersweep_core::clock::FixedClock;
use aftersweep_core::commands;
use aftersweep_core::detect::Detector;
use aftersweep_core::git::Git;
use aftersweep_core::inuse::ProcessDirs;
use aftersweep_core::location::{Location, LocationEnv};
use aftersweep_core::model::{Group, InUse, Kind, Leftover, Problem, Protected, Scan, codes};
use aftersweep_core::output::{json, text};
use aftersweep_core::paths;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use support::FakeHome;

const DAY: u64 = 24 * 60 * 60;

/// A detector whose clock is 8 days ahead (task folders are idle, nothing changed in 24 hours),
/// with no process working anywhere, no cloud folders and no agent history.
fn detector(fake: &FakeHome) -> Detector {
    let now = SystemTime::now() + Duration::from_secs(8 * DAY);
    Detector::new(
        fake.home(),
        Vec::new(),
        Git::find().expect("find git"),
        Box::new(FixedClock(now)),
        LocationEnv::new(Vec::new(), false, &fake.home()),
    )
    .with_processes(Box::new(|| (ProcessDirs::Known(Vec::new()), Vec::new())))
    .with_histories(HistorySources::new(
        Vec::new(),
        fake.root().join("no-claude-history"),
        None,
    ))
}

fn scan_output(fake: &FakeHome, json: bool) -> (u8, String, String) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = commands::scan(
        &detector(fake),
        json,
        &fake.home(),
        SystemTime::now(),
        &mut out,
        &mut err,
    );
    (
        code,
        String::from_utf8(out).expect("stdout is UTF-8"),
        String::from_utf8(err).expect("stderr is UTF-8"),
    )
}

fn golden_file() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/scan-v1.json")
}

/// Replaces what changes from run to run (the temp folder, sizes, times, commit ids) with fixed
/// placeholders of the same JSON type, and Windows separators with `/`.
fn normalize(value: &mut Value, home: &str) {
    match value {
        Value::Object(map) => {
            for (key, v) in map.iter_mut() {
                match (key.as_str(), &*v) {
                    ("size_bytes" | "total_bytes" | "known_bytes", Value::Number(_)) => {
                        *v = Value::from(0)
                    }
                    ("modified", Value::String(_)) => *v = Value::from("1970-01-01T00:00:00Z"),
                    ("head", Value::String(_)) => *v = Value::from("<HEAD>"),
                    _ => normalize(v, home),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| normalize(v, home)),
        Value::String(s) if s.contains(home) => {
            let replaced = s.replace(home, "<HOME>");
            *s = if cfg!(windows) {
                replaced.replace('\\', "/")
            } else {
                replaced
            };
        }
        _ => {}
    }
}

#[test]
fn scan_json_matches_golden_shape() {
    let fake = FakeHome::new();
    let repo = fake.repo("code/app");
    fake.worktree(&repo, "code/app/.worktrees/task-1", Some("task-1"));
    let task = fake.home().join("tkt155-w20261208-d25");
    fs::create_dir_all(&task).unwrap();
    fs::write(task.join(".bb-env-setup.sh"), "# bb\n").unwrap();
    // Protected: a task folder the project's README names, and a named path nothing touches.
    fs::create_dir_all(fake.home().join("tkt200-w20261201-d1")).unwrap();
    fs::write(
        repo.join("README.md"),
        "Eval data lives in ~/tkt200-w20261201-d1 and ~/datasets/eval.\n",
    )
    .unwrap();
    fake.git(&repo, &["add", "README.md"]);
    fake.git(&repo, &["commit", "-q", "-m", "docs"]);

    let (code, out, _) = scan_output(&fake, true);
    assert_eq!(code, 0);
    let mut doc: Value = serde_json::from_str(&out).expect("one JSON document");
    let home = paths::resolve(&fake.home()).unwrap();
    normalize(&mut doc, home.to_str().unwrap());
    let golden = golden_file();
    if std::env::var_os("AFTERSWEEP_UPDATE_GOLDEN").is_some() {
        let text = serde_json::to_string_pretty(&doc).unwrap() + "\n";
        fs::write(&golden, text).unwrap();
    }
    let expected: Value =
        serde_json::from_str(&fs::read_to_string(&golden).expect("read golden file")).unwrap();
    assert_eq!(
        doc,
        expected,
        "scan JSON differs from {}:\n{}",
        golden.display(),
        serde_json::to_string_pretty(&doc).unwrap()
    );
}

#[test]
fn scan_text_escapes_control_characters() {
    let fake = FakeHome::new();
    // NTFS forbids characters below 0x20 in names, but not U+202E (right-to-left override).
    let name = if cfg!(windows) {
        "evil\u{202e}txt.exe"
    } else {
        "evil\u{1b}[31mred\u{202e}txt"
    };
    let task = fake.home().join(name);
    fs::create_dir_all(&task).unwrap();
    fs::write(task.join(".bb-env-setup.sh"), "# bb\n").unwrap();
    fs::write(task.join(format!("{name}.txt")), "x").unwrap();

    let (code, out, err) = scan_output(&fake, false);
    assert_eq!(code, 0);
    for shown in [&out, &err] {
        assert!(
            !shown.chars().any(|c| c == '\u{1b}' || c == '\u{202e}'),
            "raw control character printed: {shown:?}"
        );
    }
    assert!(out.contains("u{202e}txt"), "{out}");
    if cfg!(unix) {
        assert!(out.contains("evil\\u{1b}[31mred"), "{out}");
    }
}

#[test]
fn text_cuts_long_values_like_untrusted_text_line() {
    let long = "a".repeat(400);
    let shown = text::shown(&long);
    assert_eq!(shown.chars().count(), 300);
    assert!(shown.ends_with('…'));
    assert_eq!(text::shown("tab\there"), "tab\\u{9}here");
    assert_eq!(text::shown("back\\slash"), "back\\\\slash");
    assert_eq!(text::prose("a\\b\nc"), "a\\b\\u{a}c");
}

#[test]
fn sizes_are_shown_like_the_mac_app() {
    assert_eq!(text::size(0), "0 bytes");
    assert_eq!(text::size(999), "999 bytes");
    assert_eq!(text::size(12_345), "12 KB");
    assert_eq!(text::size(3_900_000_000), "3.9 GB");
    assert_eq!(text::size(43_000_000_000), "43 GB");
}

fn item(path: &Path, size: Option<u64>) -> Leftover {
    let mut item = Leftover::new(path, Kind::TaskFolder);
    item.size = size;
    item.modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_000_000));
    item.unpushed = Some(0);
    item.dirty = Some(Vec::new());
    item.ignored_other = Some(Vec::new());
    item.has_stash = Some(false);
    item.in_use = InUse::No;
    item.location = Location::Local;
    item
}

#[test]
fn totals_leave_out_nested_items_and_unknown_sizes_say_so() {
    let outer = item(Path::new("/h/task"), Some(1000));
    let inner = item(Path::new("/h/task/node_modules"), Some(600));
    let mut unknown = item(Path::new("/h/other"), None);
    unknown
        .problems
        .push(Problem::new(codes::UNREADABLE_ENTRIES, "x"));
    let scan = Scan {
        groups: vec![Group {
            project: None,
            items: vec![outer, inner.clone()],
            sort_bytes: 1000,
        }],
        protected: Vec::new(),
        problems: Vec::new(),
    };
    let doc: Value = serde_json::from_str(&json::render(&scan)).unwrap();
    let group = &doc["groups"][0];
    assert_eq!(group["known_bytes"], 1000);
    assert_eq!(group["total_bytes"], 1000);
    assert_eq!(group["total_excludes_nested"], true);
    assert_eq!(group["items"][1]["inside"]["display"], "/h/task");
    assert_eq!(group["items"][0]["inside"], Value::Null);

    let scan = Scan {
        groups: vec![Group {
            project: None,
            items: vec![unknown, inner],
            sort_bytes: 600,
        }],
        protected: Vec::new(),
        problems: Vec::new(),
    };
    let doc: Value = serde_json::from_str(&json::render(&scan)).unwrap();
    let group = &doc["groups"][0];
    assert_eq!(group["known_bytes"], 600);
    assert_eq!(group["total_bytes"], Value::Null);
    assert_eq!(group["sizes_unknown"], 1);
    assert_eq!(group["items"][0]["size_bytes"], Value::Null);
    assert_eq!(group["items"][0]["needs_person"], true);
    assert_eq!(group["items"][1]["needs_person"], false);
    assert_eq!(group["items"][1]["removable"], false);
}

#[test]
fn long_lists_are_truncated_and_say_so() {
    let mut big = item(Path::new("/h/task"), Some(1));
    big.dirty = Some(
        (0..json::LIST_CAP + 5)
            .map(|i| PathBuf::from(format!("f{i}")))
            .collect(),
    );
    let scan = Scan {
        groups: vec![Group {
            project: None,
            items: vec![big],
            sort_bytes: 1,
        }],
        protected: Vec::new(),
        problems: Vec::new(),
    };
    let doc: Value = serde_json::from_str(&json::render(&scan)).unwrap();
    let dirty = &doc["groups"][0]["items"][0]["dirty"];
    assert_eq!(dirty["count"], json::LIST_CAP + 5);
    assert_eq!(dirty["truncated"], true);
    assert_eq!(dirty["paths"].as_array().unwrap().len(), json::LIST_CAP);
    assert_eq!(doc["groups"][0]["items"][0]["needs_person"], true);
}

#[test]
fn needs_person_when_anything_is_unknown_or_kept() {
    let clean = item(Path::new("/h/a"), Some(1));
    assert!(!clean.needs_person());
    let mut cases: Vec<Leftover> = Vec::new();
    let mut c = clean.clone();
    c.unpushed = None;
    cases.push(c);
    let mut c = clean.clone();
    c.unpushed = Some(2);
    cases.push(c);
    let mut c = clean.clone();
    c.has_stash = None;
    cases.push(c);
    let mut c = clean.clone();
    c.has_stash = Some(true);
    cases.push(c);
    let mut c = clean.clone();
    c.dirty = Some(vec![PathBuf::from("x")]);
    cases.push(c);
    let mut c = clean.clone();
    c.ignored_other = None;
    cases.push(c);
    let mut c = clean.clone();
    c.in_use = InUse::Unknown { why: "x".into() };
    cases.push(c);
    let mut c = clean.clone();
    c.in_use = InUse::Yes { why: "x".into() };
    cases.push(c);
    let mut c = clean.clone();
    c.problems.push(Problem::new(codes::CANNOT_CHECK, "x"));
    cases.push(c);
    for location in [
        Location::Cloud {
            provider: "Dropbox".into(),
        },
        Location::Network,
        Location::Wsl,
        Location::Unknown { reason: "x".into() },
    ] {
        let mut c = clean.clone();
        c.location = location;
        cases.push(c);
    }
    for case in cases {
        assert!(case.needs_person(), "{case:#?}");
    }
}

fn kept(item: Leftover) -> Protected {
    Protected {
        path: item.path.clone(),
        named_in: Vec::new(),
        named: Vec::new(),
        refused: Some(item),
    }
}

#[test]
fn kept_total_says_at_least_and_counts_nested_once() {
    let outer = item(Path::new("/h/data"), Some(5000));
    let inner = item(Path::new("/h/data/node_modules"), Some(4000));
    let unknown = item(Path::new("/h/other"), None);
    let scan = Scan {
        groups: Vec::new(),
        protected: vec![kept(outer.clone()), kept(inner)],
        problems: Vec::new(),
    };
    let shown = text::render(&scan, Path::new("/nowhere"), SystemTime::now());
    assert!(
        shown.contains("Project data, kept (never offered for removal)    5 KB\n"),
        "{shown}"
    );
    let scan = Scan {
        groups: Vec::new(),
        protected: vec![kept(outer), kept(unknown)],
        problems: Vec::new(),
    };
    let shown = text::render(&scan, Path::new("/nowhere"), SystemTime::now());
    assert!(shown.contains("at least 5 KB (1 size unknown)"), "{shown}");
}

#[test]
fn missing_author_with_unreadable_history_is_unknown_not_none() {
    let listed = item(Path::new("/h/task"), Some(1));
    let mut scan = Scan {
        groups: vec![Group {
            project: None,
            items: vec![listed],
            sort_bytes: 1,
        }],
        protected: Vec::new(),
        problems: Vec::new(),
    };
    let shown = text::render(&scan, Path::new("/nowhere"), SystemTime::now());
    assert!(shown.contains("no conversation found"), "{shown}");
    scan.problems.push(Problem::new(
        codes::HISTORY_UNREADABLE,
        "a history can't be read",
    ));
    let shown = text::render(&scan, Path::new("/nowhere"), SystemTime::now());
    assert!(!shown.contains("no conversation found"), "{shown}");
    assert!(
        shown.contains("author unknown (some agent history could not be read)"),
        "{shown}"
    );
}

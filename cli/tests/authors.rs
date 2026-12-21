//! Who made a leftover: ported from `LeftoverAuthorTests.swift`, plus the Windows path spellings,
//! conversation id validation (design rules 11 and 12) and untrusted history bytes.
//!
//! Histories are fake files in temp folders; the real agents' histories are never read.

mod support;

use aftersweep_core::authors;
use aftersweep_core::authors::{
    AgentKind, AuthorFinder, BRIEF_SIGNATURE, BRIEF_SIGNATURES, BbSearch, HistorySources,
    LEGACY_BRIEF_SIGNATURE, NO_SETTINGS_FALLBACK, find_author, suggested_agent,
};
use aftersweep_core::clock::FixedClock;
use aftersweep_core::detect::Detector;
use aftersweep_core::git::Git;
use aftersweep_core::inuse::ProcessDirs;
use aftersweep_core::location::LocationEnv;
use aftersweep_core::model::{AgentTag, Author, Kind, Leftover, codes};
use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use support::FakeHome;
use tempfile::TempDir;

const ID: &str = "019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e6";

fn item(path: &str, markers: &[AgentTag], project: Option<&str>) -> Leftover {
    let mut item = Leftover::new(Path::new(path), Kind::Worktree);
    item.markers = markers.to_vec();
    item.project = project.map(PathBuf::from);
    item
}

fn sources(codex: Vec<PathBuf>, claude: PathBuf, bb: Option<BbSearch>) -> HistorySources {
    HistorySources::new(codex, claude, bb)
}

fn author(sources: HistorySources, item: &Leftover) -> Option<Author> {
    AuthorFinder::new(sources).author(item)
}

/// A file named `name` in `dir` holding `parts` one after the other.
fn file(dir: &Path, name: &str, parts: &[&[u8]]) -> PathBuf {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, parts.concat()).unwrap();
    path
}

fn set_mtime(path: &Path, secs: u64) {
    let time = filetime::FileTime::from_unix_time(secs as i64, 0);
    filetime::set_file_mtime(path, time).unwrap();
}

fn bb(f: impl Fn(&str) -> Vec<String> + Send + Sync + 'static) -> Option<BbSearch> {
    Some(Arc::new(f))
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// A brief like the one Aftersweep writes for a one-item review of `path`: it starts with the
/// signature and names the path.
fn review_brief(signature: &str, path: &str) -> String {
    format!(
        "{signature}\n\n# Agent leftovers review\n\n| Path | Kind |\n| --- | --- |\n| {path} | worktree |\n\n\
         ```sh\naftersweep-trash --worktree '{path}' --reason \"<why>\" --owner \"<agent name>\"\n```\n"
    )
}

/// One JSON line the way Claude Code stores a user message (slashes not escaped).
fn json_line(message: &str) -> Vec<u8> {
    let mut line =
        serde_json::to_vec(&serde_json::json!({"type": "user", "message": message})).unwrap();
    line.push(b'\n');
    line
}

#[test]
fn codex_conversation_found_near_path() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/.codex-worktrees/fix-1";
    let tail = format!("junk\"cwd\":\"{path}\"\0\u{1}{ID}\0tail");
    let state = file(
        tmp.path(),
        "codex/state_5.sqlite",
        &[&[0u8; 5000], tail.as_bytes()],
    );
    let found = author(
        sources(vec![state], tmp.path().join("none"), None),
        &item(path, &[], None),
    )
    .expect("an author");
    assert_eq!(found.agent, AgentTag::Codex);
    assert_eq!(found.agent_name, "Codex");
    assert_eq!(found.conversation_id.as_deref(), Some(ID));
    assert!(found.matched);
}

#[test]
fn claude_session_is_the_file_name() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/.claude/worktrees/a";
    let session = "6f1c9a52-3b7d-4e0a-8f21-9c4d5e6f7a8b";
    let projects = tmp.path().join("claude-projects");
    let line = format!("{{\"cwd\":\"{path}\"}}\n");
    file(
        &projects,
        &format!("-x/{session}.jsonl"),
        &[line.as_bytes()],
    );
    let found = author(sources(vec![], projects, None), &item(path, &[], None)).unwrap();
    assert_eq!(found.agent, AgentTag::Claude);
    assert_eq!(found.agent_name, "Claude Code");
    assert_eq!(found.conversation_id.as_deref(), Some(session));
    assert!(found.matched);
}

#[test]
fn marker_only_gives_author_without_conversation() {
    let tmp = TempDir::new().unwrap();
    let found = author(
        sources(vec![], tmp.path().join("none"), None),
        &item("/Users/x/p/.bb-env-1", &[AgentTag::Bb], None),
    )
    .unwrap();
    assert_eq!(found.agent_name, "bb");
    assert_eq!(found.agent, AgentTag::Bb);
    assert_eq!(found.conversation_id, None);
    assert!(!found.matched, "inferred from a marker, not matched");
}

#[test]
fn nothing_found_gives_nil() {
    let tmp = TempDir::new().unwrap();
    let finder = AuthorFinder::new(sources(vec![], tmp.path().join("none"), None));
    assert_eq!(finder.author(&item("/Users/x/p/nothing", &[], None)), None);
    // A missing history folder is no agent installed, not a problem.
    assert_eq!(finder.problems(), Vec::new());
}

#[test]
fn bb_search_gives_thread_id() {
    let tmp = TempDir::new().unwrap();
    let search = bb(|q| {
        if BRIEF_SIGNATURES.contains(&q) {
            vec![]
        } else {
            strings(&["t-42"])
        }
    });
    let found = author(
        sources(vec![], tmp.path().join("none"), search),
        &item("/Users/x/p/w", &[], None),
    )
    .unwrap();
    assert_eq!(found.agent, AgentTag::Bb);
    assert_eq!(found.conversation_id.as_deref(), Some("t-42"));
    assert!(found.matched);
}

#[test]
fn huge_file_is_read_in_chunks_and_capped() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/.codex-worktrees/big";
    let big = tmp.path().join("state_9.sqlite");
    let mut f = fs::File::create(&big).unwrap();
    f.set_len(300 << 20).unwrap();
    f.seek(SeekFrom::Start(299 << 20)).unwrap();
    f.write_all(format!("{path} {ID}").as_bytes()).unwrap();
    drop(f);
    let capped = AuthorFinder::new(sources(vec![big.clone()], tmp.path().join("none"), None))
        .with_limits(1 << 20, aftersweep_core::authors::CHUNK_SIZE);
    let start = Instant::now();
    assert_eq!(capped.author(&item(path, &[], None)), None);
    assert!(start.elapsed() < Duration::from_secs(2));
    // With a larger cap the same far-away match is found (so the cap, not the search, hid it).
    let uncapped = AuthorFinder::new(sources(vec![big], tmp.path().join("none"), None))
        .with_limits(400 << 20, aftersweep_core::authors::CHUNK_SIZE);
    let found = uncapped.author(&item(path, &[], None)).unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(ID));
}

#[test]
fn suggested_agent_is_majority_installed() {
    fn by(tag: AgentTag, path: &str) -> Leftover {
        let mut it = item(path, &[], None);
        it.author = Some(Author {
            agent: tag,
            agent_name: format!("{tag:?}"),
            conversation_id: None,
            matched: false,
        });
        it
    }
    use AgentKind::{Claude, Codex};
    use AgentTag as T;
    let items = [
        by(T::Codex, "/a/1"),
        by(T::Codex, "/a/2"),
        by(T::Codex, "/a/3"),
        by(T::Claude, "/a/4"),
    ];
    // The fallback is always the other agent, so a pass means the majority rule chose it.
    assert_eq!(
        suggested_agent(&items, &[Claude, Codex], Claude),
        Some(Codex)
    );
    assert_eq!(suggested_agent(&items, &[Claude], Codex), Some(Claude));
    let bb_only = [by(T::Bb, "/a/1"), by(T::Bb, "/a/2")];
    assert_eq!(
        suggested_agent(&bb_only, &[Claude, Codex], Claude),
        Some(Claude)
    );
    assert_eq!(
        suggested_agent(&bb_only, &[Claude, Codex], Codex),
        Some(Codex)
    );
    let tie = [by(T::Codex, "/a/1"), by(T::Claude, "/a/2")];
    assert_eq!(
        suggested_agent(&tie, &[Claude, Codex], Claude),
        Some(Claude)
    );
    assert_eq!(suggested_agent(&tie, &[Claude, Codex], Codex), Some(Codex));
    // Without the Mac app's settings, ties pick Claude Code (design rule 12).
    assert_eq!(NO_SETTINGS_FALLBACK, Claude);
    assert_eq!(
        suggested_agent(&tie, &[Codex, Claude], NO_SETTINGS_FALLBACK),
        Some(Claude)
    );
    // A fallback that isn't installed gives nothing.
    assert_eq!(suggested_agent(&tie, &[], Claude), None);
}

// Fix round 1

#[test]
fn newest_matching_claude_session_wins_by_modification_date() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/.claude/worktrees/a";
    let projects = tmp.path().join("claude-projects");
    // The older one sorts first by name, the newer one last.
    let older_id = "00000000-0000-4000-8000-000000000001";
    let newer_id = "ffffffff-ffff-4fff-8fff-fffffffffff2";
    let line = format!("{{\"cwd\":\"{path}\"}}");
    let older = file(
        &projects,
        &format!("-x/{older_id}.jsonl"),
        &[line.as_bytes()],
    );
    let newer = file(
        &projects,
        &format!("-x/{newer_id}.jsonl"),
        &[line.as_bytes()],
    );
    set_mtime(&older, 1_000);
    set_mtime(&newer, 2_000);
    let found = author(sources(vec![], projects, None), &item(path, &[], None)).unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(newer_id));
}

fn chunked(tmp: &TempDir, codex: PathBuf, chunk: usize) -> AuthorFinder {
    AuthorFinder::new(sources(vec![codex], tmp.path().join("none"), None))
        .with_limits(1 << 20, chunk)
}

#[test]
fn path_straddling_chunk_edge_is_found() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/w1";
    let chunk = 64;
    // The path starts 5 bytes before the first chunk edge, so it is split across chunks 1 and 2.
    let f = file(
        tmp.path(),
        "state_a.sqlite",
        &[
            &[b' '; 64 - 5],
            path.as_bytes(),
            format!(" {ID}").as_bytes(),
        ],
    );
    let found = chunked(&tmp, f, chunk)
        .author(&item(path, &[], None))
        .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(ID));
}

#[test]
fn uuid_window_reaches_back_into_previous_chunk() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/w2";
    let chunk = 64;
    // The id sits entirely before the path, and the path begins in a later chunk.
    let f = file(
        tmp.path(),
        "state_b.sqlite",
        &[ID.as_bytes(), &[b' '; 2 * 64], path.as_bytes()],
    );
    let found = chunked(&tmp, f, chunk)
        .author(&item(path, &[], None))
        .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(ID));
}

#[test]
fn uuid_window_covers_id_spanning_chunk_edge() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/w3";
    let chunk = 64;
    // The path ends at byte 16; the id starts at byte chunk - 10, crossing the chunk edge.
    let gap = vec![b' '; chunk - 10 - path.len()];
    let f = file(
        tmp.path(),
        "state_c.sqlite",
        &[path.as_bytes(), &gap, ID.as_bytes()],
    );
    let found = chunked(&tmp, f, chunk)
        .author(&item(path, &[], None))
        .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(ID));
}

#[test]
fn longer_path_is_not_a_match_even_at_chunk_end() {
    let tmp = TempDir::new().unwrap();
    let chunk = 64;
    // "/a/bc" mid-chunk, and "/a/b" followed by "c" as the first byte of the next chunk.
    let mid = file(
        tmp.path(),
        "state_d.sqlite",
        &[format!("/a/bc {ID}").as_bytes()],
    );
    assert_eq!(
        chunked(&tmp, mid, chunk).author(&item("/a/b", &[], None)),
        None
    );
    let edge = file(
        tmp.path(),
        "state_e.sqlite",
        &[&[b' '; 64 - 4], b"/a/b", format!("c {ID}").as_bytes()],
    );
    assert_eq!(
        chunked(&tmp, edge, chunk).author(&item("/a/b", &[], None)),
        None
    );
    // A real match for "/a/b" followed by a separator at the chunk end still works.
    let ok = file(
        tmp.path(),
        "state_f.sqlite",
        &[&[b' '; 64 - 4], b"/a/b", format!("/sub {ID}").as_bytes()],
    );
    let found = chunked(&tmp, ok, chunk)
        .author(&item("/a/b", &[], None))
        .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(ID));
}

#[test]
fn parse_bb_search() {
    let active = br#"{"active":{"total":1,"totalCapped":false,"results":[{"id":"t-1"}]},"archived":{"total":0,"totalCapped":false,"results":[]}}"#;
    assert_eq!(authors::parse_bb_search(active), strings(&["t-1"]));
    let archived_only = br#"{"active":{"results":[]},"archived":{"results":[{"threadId":"t-9"}]}}"#;
    assert_eq!(authors::parse_bb_search(archived_only), strings(&["t-9"]));
    let empty = br#"{"active":{"results":[]},"archived":{"results":[]}}"#;
    assert_eq!(authors::parse_bb_search(empty), Vec::<String>::new());
    let error = br#"{"ok":false,"error":{"code":"x","message":"y"}}"#;
    assert_eq!(authors::parse_bb_search(error), Vec::<String>::new());
    assert_eq!(authors::parse_bb_search(b"not json"), Vec::<String>::new());
}

// Aftersweep's own review sessions are never the author (R24)

/// Partly ported: the CLI doesn't write briefs yet (stage 2), so only the signature's own rules
/// are checked here.
#[test]
fn brief_starts_with_its_signature() {
    assert!(
        review_brief(BRIEF_SIGNATURE, "/Users/x/proj/.worktrees/a")
            .starts_with(&format!("{BRIEF_SIGNATURE}\n"))
    );
    assert_eq!(BRIEF_SIGNATURES, [BRIEF_SIGNATURE, LEGACY_BRIEF_SIGNATURE]);
    for signature in BRIEF_SIGNATURES {
        for bad in ["\"", "\\", "/", "\n"] {
            assert!(!signature.contains(bad), "stored as-is in JSON: {bad}");
        }
    }
}

#[test]
fn newer_claude_review_session_is_not_the_author() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/.claude/worktrees/a";
    let projects = tmp.path().join("claude-projects");
    let real_id = "2b7e1516-28ae-4d2a-abf7-158809cf4f3c";
    let review_id = "3243f6a8-885a-408d-8131-98a2e0370734";
    let cwd = format!("{{\"cwd\":\"{path}\"}}\n");
    let real = file(
        &projects,
        &format!("-Users-x-proj/{real_id}.jsonl"),
        &[cwd.as_bytes()],
    );
    // A review session stores the brief as a JSON string (as Claude Code does: slashes are not
    // escaped).
    let brief = json_line(&review_brief(BRIEF_SIGNATURE, path));
    let review = file(
        &projects,
        &format!("-Users-x-proj/{review_id}.jsonl"),
        &[&brief, cwd.as_bytes()],
    );
    set_mtime(&real, 1_000);
    set_mtime(&review, 2_000);
    let found = author(
        sources(vec![], projects, None),
        &item(path, &[], Some("/Users/x/proj")),
    )
    .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(real_id));
}

#[test]
fn codex_review_session_is_not_the_author() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/.codex-worktrees/fix-1";
    let review_id = "11111111-2222-4333-8444-555555555555";
    // The review's row comes first in the file and its id sits right next to the path.
    let brief = review_brief(BRIEF_SIGNATURE, path);
    let real = format!("junk\"cwd\":\"{path}\"\0\u{1}{ID}\0tail");
    let state = file(
        tmp.path(),
        "state_5.sqlite",
        &[
            brief.as_bytes(),
            format!("\0{review_id}\0").as_bytes(),
            &vec![0u8; 200_000],
            real.as_bytes(),
        ],
    );
    let found = author(
        sources(vec![state], tmp.path().join("none"), None),
        &item(path, &[], None),
    )
    .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(ID));
}

#[test]
fn review_session_from_before_the_rename_is_not_the_author() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/.claude/worktrees/a";
    let projects = tmp.path().join("claude-projects");
    let real_id = "2b7e1516-28ae-4d2a-abf7-158809cf4f3c";
    let review_id = "3243f6a8-885a-408d-8131-98a2e0370734";
    let cwd = format!("{{\"cwd\":\"{path}\"}}\n");
    let real = file(
        &projects,
        &format!("-Users-x-proj/{real_id}.jsonl"),
        &[cwd.as_bytes()],
    );
    let old_brief = review_brief(LEGACY_BRIEF_SIGNATURE, path);
    assert!(old_brief.starts_with(LEGACY_BRIEF_SIGNATURE));
    let review = file(
        &projects,
        &format!("-Users-x-proj/{review_id}.jsonl"),
        &[&json_line(&old_brief)],
    );
    set_mtime(&real, 1_000);
    set_mtime(&review, 2_000);
    let found = author(
        sources(vec![], projects, None),
        &item(path, &[], Some("/Users/x/proj")),
    )
    .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(real_id));

    let search = bb(|q| {
        if q == LEGACY_BRIEF_SIGNATURE {
            strings(&["t-old-review"])
        } else if q == BRIEF_SIGNATURE {
            vec![]
        } else {
            strings(&["t-old-review", "t-real"])
        }
    });
    let found = author(
        sources(vec![], tmp.path().join("none"), search),
        &item("/Users/x/p/w", &[], None),
    )
    .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some("t-real"));
}

#[test]
fn bb_review_thread_is_not_the_author() {
    let tmp = TempDir::new().unwrap();
    let search = bb(|q| {
        if BRIEF_SIGNATURES.contains(&q) {
            strings(&["t-review"])
        } else {
            strings(&["t-review", "t-real"])
        }
    });
    let found = author(
        sources(vec![], tmp.path().join("none"), search),
        &item("/Users/x/p/w", &[], None),
    )
    .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some("t-real"));
}

// New: design rules 11 and 12

#[test]
fn windows_path_spellings_are_matched() {
    let tmp = TempDir::new().unwrap();
    let path = r"C:\Users\x\proj\.codex-worktrees\fix-1";
    let spellings = [
        path.to_string(),
        path.replace('\\', "/"),
        path.replace('\\', r"\\"),
    ];
    for (n, spelled) in spellings.iter().enumerate() {
        let id = format!("019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e{n}");
        let line = format!("{{\"cwd\":\"{spelled}\"}}\0{id}\0");
        let f = file(
            tmp.path(),
            &format!("state_w{n}.sqlite"),
            &[line.as_bytes()],
        );
        let found = author(
            sources(vec![f], tmp.path().join("none"), None),
            &item(path, &[], None),
        )
        .unwrap_or_else(|| panic!("spelling {spelled} not matched"));
        assert_eq!(found.conversation_id.as_deref(), Some(id.as_str()));
    }
    // A Claude session that stores the path JSON-escaped, in the folder Claude names after it.
    let projects = tmp.path().join("claude-projects");
    let session = "6f1c9a52-3b7d-4e0a-8f21-9c4d5e6f7a8b";
    let line = serde_json::to_vec(&serde_json::json!({ "cwd": path })).unwrap();
    assert!(String::from_utf8_lossy(&line).contains(r"C:\\Users"));
    file(
        &projects,
        &format!("C--Users-x-proj/{session}.jsonl"),
        &[&line],
    );
    let found = author(
        sources(vec![], projects, None),
        &item(path, &[], Some(r"C:\Users\x\proj")),
    )
    .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(session));
    // A longer path is still not a match in any spelling.
    let longer = format!("{}c", path.replace('\\', "/"));
    let f = file(
        tmp.path(),
        "state_w9.sqlite",
        &[format!("{longer} {ID}").as_bytes()],
    );
    assert_eq!(
        author(
            sources(vec![f], tmp.path().join("none"), None),
            &item(path, &[], None)
        ),
        None
    );
}

#[test]
fn invalid_conversation_ids_are_dropped_never_echoed() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/.claude/worktrees/a";
    let projects = tmp.path().join("claude-projects");
    let cwd = format!("{{\"cwd\":\"{path}\"}}\n");
    // The newest session file has a name that isn't a Claude id: it is skipped, the older valid
    // one is the author.
    let bad = file(&projects, "-x/abc-123; rm -rf ~.jsonl", &[cwd.as_bytes()]);
    let valid_id = "6f1c9a52-3b7d-4e0a-8f21-9c4d5e6f7a8b";
    let good = file(
        &projects,
        &format!("-x/{valid_id}.jsonl"),
        &[cwd.as_bytes()],
    );
    set_mtime(&good, 1_000);
    set_mtime(&bad, 2_000);
    let found = author(
        sources(vec![], projects.clone(), None),
        &item(path, &[], None),
    )
    .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(valid_id));
    // With only the invalid one, the marker gives the author, without a conversation.
    fs::remove_file(&good).unwrap();
    let found = author(
        sources(vec![], projects, None),
        &item(path, &[AgentTag::Claude], None),
    )
    .unwrap();
    assert_eq!(found.conversation_id, None);
    assert!(!found.matched);
    // bb ids that could be read as options or hold shell characters are skipped.
    let search = bb(|q| {
        if BRIEF_SIGNATURES.contains(&q) {
            vec![]
        } else {
            strings(&["-rf", "t 1", "$(x)", "", "t-real"])
        }
    });
    let found = author(
        sources(vec![], tmp.path().join("none"), search),
        &item("/Users/x/p/w", &[], None),
    )
    .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some("t-real"));
}

#[test]
fn unreadable_history_file_is_a_problem() {
    let tmp = TempDir::new().unwrap();
    // A folder where a history file should be: it can't be read as one, on every system.
    let not_a_file = tmp.path().join("state_7.sqlite");
    fs::create_dir(&not_a_file).unwrap();
    let projects = tmp.path().join("claude-projects");
    fs::create_dir_all(projects.join("-x/11111111-2222-4333-8444-555555555555.jsonl")).unwrap();
    let (found, problems) = find_author(
        &item("/Users/x/p/w", &[], None),
        &sources(vec![not_a_file], projects, None),
    );
    assert_eq!(found, None);
    assert!(!problems.is_empty());
    assert!(problems.iter().all(|p| p.code == codes::HISTORY_UNREADABLE));
    assert!(problems.iter().any(|p| p.text.contains("state_7.sqlite")));
}

#[test]
fn history_bytes_never_panic() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/w";
    // Pseudo-random bytes with pieces of the path and of ids scattered in, ending mid-path.
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut bytes = Vec::new();
    for i in 0..20_000 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        bytes.push(seed as u8);
        if i % 997 == 0 {
            bytes.extend_from_slice(&path.as_bytes()[..(seed as usize) % path.len()]);
        }
        if i % 1499 == 0 {
            bytes.extend_from_slice(&ID.as_bytes()[(seed as usize) % ID.len()..]);
        }
    }
    bytes.extend_from_slice(&path.as_bytes()[..path.len() - 1]);
    let f = file(tmp.path(), "state_r.sqlite", &[&bytes]);
    for chunk in [1, 2, 3, 7, 64, 4096] {
        let finder = chunked(&tmp, f.clone(), chunk);
        let _ = finder.author(&item(path, &[], None));
        assert_eq!(finder.problems(), Vec::new());
    }
    // The path at the very end of a file, then right after the cap.
    let end = file(
        tmp.path(),
        "state_s.sqlite",
        &[ID.as_bytes(), b" ", path.as_bytes()],
    );
    let found = chunked(&tmp, end, 5)
        .author(&item(path, &[], None))
        .unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(ID));
}

#[test]
fn classify_fills_author_from_history() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "proj/.claude/worktrees/a", Some("b1"));
    let wt = aftersweep_core::paths::resolve(&wt).unwrap();
    let projects = fake.root().join("claude-projects");
    let session = "6f1c9a52-3b7d-4e0a-8f21-9c4d5e6f7a8b";
    let line = serde_json::to_vec(&serde_json::json!({ "cwd": wt.to_str().unwrap() })).unwrap();
    file(&projects, &format!("-x/{session}.jsonl"), &[&line]);
    let home = fake.home();
    let now = SystemTime::now() + Duration::from_secs(2 * 24 * 60 * 60);
    let detector = Detector::new(
        home.clone(),
        Vec::new(),
        Git::find().unwrap(),
        Box::new(FixedClock(now)),
        LocationEnv::new(Vec::new(), false, &home),
    )
    .with_processes(Box::new(|| (ProcessDirs::Known(Vec::new()), Vec::new())))
    .with_histories(HistorySources::new(Vec::new(), projects, None));
    let found = detector.classify(&wt).expect("a worktree");
    let by = found.author.expect("an author");
    assert_eq!(by.agent, AgentTag::Claude);
    assert_eq!(by.conversation_id.as_deref(), Some(session));
    assert!(by.matched);
}

#[test]
fn claude_search_falls_back_to_other_project_folders() {
    let tmp = TempDir::new().unwrap();
    let path = "/Users/x/proj/.claude/worktrees/a";
    let projects = tmp.path().join("claude-projects");
    // The folder named after the item holds a session about something else...
    let elsewhere = "1d2c3b4a-5f6e-4d7c-8b9a-0f1e2d3c4b5a";
    file(
        &projects,
        &format!("-Users-x-proj--claude-worktrees-a/{elsewhere}.jsonl"),
        &[&json_line("/Users/x/other")],
    );
    // ...and another folder holds the one that made it.
    let session = "6f1c9a52-3b7d-4e0a-8f21-9c4d5e6f7a8b";
    file(
        &projects,
        &format!("-Users-x-home/{session}.jsonl"),
        &[&json_line(path)],
    );
    let found = author(sources(vec![], projects, None), &item(path, &[], None)).unwrap();
    assert_eq!(found.conversation_id.as_deref(), Some(session));
}

#[test]
fn folders_in_archived_codex_sessions_are_not_problems() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let archived = home.join(".codex").join("archived_sessions");
    fs::create_dir_all(archived.join("2026")).unwrap();
    file(&archived, "rollout-1.jsonl.zst", &[b"compressed"]);
    let (found, problems) = find_author(
        &item("/Users/x/proj/w", &[], None),
        &HistorySources::live(home),
    );
    assert_eq!(found, None);
    assert_eq!(problems, Vec::new());
}

#[cfg(unix)]
#[test]
fn claude_project_entry_that_cannot_be_examined_is_a_problem() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().unwrap();
    let projects = tmp.path().join("claude-projects");
    fs::create_dir_all(projects.join("-Users-x-proj")).unwrap();
    // Listed but not searchable: names can be read, entries can't be examined.
    fs::set_permissions(&projects, fs::Permissions::from_mode(0o444)).unwrap();
    let examinable = fs::symlink_metadata(projects.join("-Users-x-proj")).is_ok();
    let (found, problems) = find_author(
        &item("/Users/x/proj/w", &[], None),
        &sources(vec![], projects.clone(), None),
    );
    fs::set_permissions(&projects, fs::Permissions::from_mode(0o755)).unwrap();
    if examinable {
        // Running as root: nothing is unreadable.
        return;
    }
    assert_eq!(found, None);
    assert!(
        problems
            .iter()
            .any(|p| p.code == codes::HISTORY_UNREADABLE && p.text.contains("-Users-x-proj")),
        "{problems:?}"
    );
}

#[test]
fn classify_carries_unreadable_history() {
    let fake = FakeHome::new();
    let repo = fake.repo("proj");
    let wt = fake.worktree(&repo, "proj/.claude/worktrees/a", Some("b1"));
    // A Codex history that is a folder can't be read.
    let broken = fake.root().join("state_9.sqlite");
    fs::create_dir_all(&broken).unwrap();
    let home = fake.home();
    let now = SystemTime::now() + Duration::from_secs(2 * 24 * 60 * 60);
    let detector = Detector::new(
        home.clone(),
        Vec::new(),
        Git::find().unwrap(),
        Box::new(FixedClock(now)),
        LocationEnv::new(Vec::new(), false, &home),
    )
    .with_processes(Box::new(|| (ProcessDirs::Known(Vec::new()), Vec::new())))
    .with_histories(HistorySources::new(
        vec![broken],
        fake.root().join("no-claude"),
        None,
    ));
    let found = detector.classify(&wt).expect("a worktree");
    // Only its marker says who made it.
    assert!(found.author.as_ref().is_some_and(|a| !a.matched));
    assert!(
        found.has_problem(codes::HISTORY_UNREADABLE),
        "{:?}",
        found.problems
    );
}

/// Many items looked up together get exactly what each gets alone: Codex matches (some next to a
/// review, one only as the start of a longer path, one Windows spelling), Claude sessions (in a
/// project folder named after one item, elsewhere, a review), bb, markers and nothing; for many
/// chunk sizes, so matches of paths of different lengths land on every chunk edge.
#[test]
fn many_items_together_get_what_each_gets_alone() {
    let tmp = TempDir::new().unwrap();
    let far = vec![b' '; 70 << 10];
    let ids: Vec<String> = (0..8)
        .map(|n| format!("019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e{n}"))
        .collect();
    let codex_a = file(
        tmp.path(),
        "codex/state_a.sqlite",
        &[
            b"{\"cwd\":\"/u/p/one\"} ",
            ids[0].as_bytes(),
            b" filler filler /u/p/twoX /u/p/two-longer ",
            ids[1].as_bytes(),
            // Past the signature window of everything else.
            &far,
            review_brief(BRIEF_SIGNATURE, "/u/p/three").as_bytes(),
            ids[2].as_bytes(),
            &far,
            br"C:\\u\\p\\win ",
            ids[3].as_bytes(),
        ],
    );
    let codex_b = file(
        tmp.path(),
        "codex/thread_history_b.sqlite",
        &[b"/u/p/three ", ids[4].as_bytes(), b" /u/p/one"],
    );
    let projects = tmp.path().join("projects");
    let four = file(
        &projects,
        &format!("-u-p-four/{}.jsonl", ids[5]),
        &[&json_line("work in /u/p/four now")],
    );
    let elsewhere = file(
        &projects,
        &format!("-other/{}.jsonl", ids[6]),
        &[&json_line("cd /u/p/five && make; /u/p/four too")],
    );
    let review = file(
        &projects,
        &format!("-other/{}.jsonl", ids[7]),
        &[&json_line(&review_brief(BRIEF_SIGNATURE, "/u/p/six"))],
    );
    set_mtime(&four, 1_000);
    set_mtime(&elsewhere, 3_000);
    set_mtime(&review, 2_000);
    let items = [
        item("/u/p/one", &[], None),
        item("/u/p/two", &[AgentTag::Claude], None),
        item("/u/p/three", &[], None),
        item(r"C:\u\p\win", &[], None),
        item("/u/p/four", &[], Some("/u/p")),
        item("/u/p/five", &[AgentTag::Bb], None),
        item("/u/p/six", &[AgentTag::Codex], None),
        item("/u/p/seven", &[], None),
        item("/u/p/nothing", &[], None),
        item("", &[AgentTag::Codex], None),
    ];
    let search = bb(|text: &str| {
        if text == "/u/p/seven" {
            strings(&["bb-thread-7"])
        } else {
            Vec::new()
        }
    });
    let sources = sources(vec![codex_a, codex_b], projects, search);
    let refs: Vec<&Leftover> = items.iter().collect();
    let sizes = (1..=40).chain([63, 64, 65, 127, 4096, aftersweep_core::authors::CHUNK_SIZE]);
    for chunk in sizes {
        let finder = || AuthorFinder::new(sources.clone()).with_limits(1 << 20, chunk);
        let alone: Vec<Option<Author>> = items.iter().map(|i| finder().author(i)).collect();
        let together = finder().authors(&refs);
        assert_eq!(together, alone, "chunk size {chunk}");
    }
    // What they are, for the record (and so a bug in both can't hide).
    let found = AuthorFinder::new(sources.clone()).authors(&refs);
    let conversation = |i: usize| found[i].as_ref().and_then(|a| a.conversation_id.clone());
    assert_eq!(conversation(0).as_deref(), Some(ids[0].as_str()));
    assert_eq!(
        found[1].as_ref().map(|a| (a.agent, a.matched)),
        Some((AgentTag::Claude, false))
    );
    assert_eq!(conversation(2).as_deref(), Some(ids[4].as_str()));
    assert_eq!(conversation(3).as_deref(), Some(ids[3].as_str()));
    assert_eq!(conversation(4).as_deref(), Some(ids[5].as_str()));
    assert_eq!(conversation(5).as_deref(), Some(ids[6].as_str()));
    assert_eq!(
        found[6].as_ref().map(|a| (a.agent, a.matched)),
        Some((AgentTag::Codex, false))
    );
    assert_eq!(conversation(7).as_deref(), Some("bb-thread-7"));
    assert_eq!(found[8], None);
    assert_eq!(found[9], None);
}

/// A file that a search for many items is limited in reads no further for any of them.
#[test]
fn many_items_together_respect_the_read_limit() {
    let tmp = TempDir::new().unwrap();
    let late = file(
        tmp.path(),
        "state_late.sqlite",
        &[&[b' '; 300], b"/a/late ", ID.as_bytes(), b" /a/early"],
    );
    let early = file(
        tmp.path(),
        "state_early.sqlite",
        &[b"/a/early ", ID.as_bytes()],
    );
    let items = [item("/a/late", &[], None), item("/a/early", &[], None)];
    let refs: Vec<&Leftover> = items.iter().collect();
    let found = AuthorFinder::new(sources(vec![late, early], tmp.path().join("none"), None))
        .with_limits(200, 64)
        .authors(&refs);
    assert_eq!(found[0], None, "beyond the limit");
    assert_eq!(
        found[1].as_ref().and_then(|a| a.conversation_id.as_deref()),
        Some(ID)
    );
}

/// bb's searches stop once they took the budget in all: the items left get their markers, and a
/// scan-level problem says bb was not asked about them.
///
/// Only the item searches sleep: a sleep can run long on a busy machine (CI's macOS runners) but
/// never short, so the budget always holds the first item (the review searches before it take
/// next to nothing) and always runs out after at most `BUDGET / SLEEP` items, however slow.
#[test]
fn bb_searches_stop_when_their_time_is_spent() {
    const SLEEP: Duration = Duration::from_millis(100);
    const BUDGET: Duration = Duration::from_millis(500);
    let tmp = TempDir::new().unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = calls.clone();
    let search = bb(move |text: &str| {
        counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if BRIEF_SIGNATURES.contains(&text) {
            Vec::new()
        } else {
            std::thread::sleep(SLEEP);
            strings(&["bb-thread"])
        }
    });
    let items: Vec<Leftover> = (0..20)
        .map(|n| item(&format!("/u/p/w{n}"), &[AgentTag::Claude], None))
        .collect();
    let refs: Vec<&Leftover> = items.iter().collect();
    let finder =
        AuthorFinder::new(sources(vec![], tmp.path().join("none"), search)).with_bb_budget(BUDGET);
    let found = finder.authors(&refs);
    let asked = calls.load(std::sync::atomic::Ordering::Relaxed);
    // The review searches, then the items until the budget is spent: at least one, at most
    // BUDGET / SLEEP (each takes SLEEP or more).
    let reviews = BRIEF_SIGNATURES.len();
    let most = (BUDGET.as_millis() / SLEEP.as_millis()) as usize;
    assert!(
        asked > reviews && asked <= reviews + most,
        "bb was asked {asked} times"
    );
    let answered = asked - reviews;
    for (i, author) in found.iter().enumerate() {
        let author = author.as_ref().map(|a| (a.agent, a.matched));
        if i < answered {
            assert_eq!(author, Some((AgentTag::Bb, true)), "item {i}");
        } else {
            assert_eq!(author, Some((AgentTag::Claude, false)), "item {i}");
        }
    }
    let problems = finder.problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].code, codes::HISTORY_UNREADABLE);
    assert!(problems[0].text.contains("bb"), "{}", problems[0].text);
}

/// When the budget runs out before the review threads could all be asked for, bb gives no
/// author at all: an unknown review must not pass for an author.
#[test]
fn bb_gives_no_author_when_reviews_could_not_be_asked() {
    let tmp = TempDir::new().unwrap();
    let search = bb(|_text: &str| strings(&["maybe-a-review"]));
    let only = item("/u/p/w", &[], None);
    let finder = AuthorFinder::new(sources(vec![], tmp.path().join("none"), search))
        .with_bb_budget(Duration::ZERO);
    assert_eq!(finder.author(&only), None);
    assert_eq!(finder.problems().len(), 1);
}

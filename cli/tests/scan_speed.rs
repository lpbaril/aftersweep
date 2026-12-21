//! How long a scan of a large fake home takes (ignored by default: it builds thousands of files
//! and runs hundreds of git commands). Never touches the real home folder or real agent history.
//!
//! ```text
//! cargo test --release --locked --test scan_speed -- --ignored --nocapture
//! ```
//!
//! The fake home: 50 main checkouts with 3 worktrees each (one in each worktree folder), one
//! with a `node_modules` of 50,000 files, 20 task folders, 4 task clones, Codex and Claude Code
//! histories that name a third of the items, and a bb search that takes 20 ms per call. With
//! `ASW_BENCH_DIR` set the fake home is built there once and reused (so two builds can scan the
//! same folder), and with `ASW_BENCH_OUT` the scan's JSON, with the folder's path replaced by
//! `<bench>`, is written there to compare results.

mod support;

use aftersweep_core::authors::{BbSearch, HistorySources};
use aftersweep_core::clock::FixedClock;
use aftersweep_core::detect::Detector;
use aftersweep_core::git::Git;
use aftersweep_core::inuse::ProcessDirs;
use aftersweep_core::location::LocationEnv;
use aftersweep_core::model::Scan;
use aftersweep_core::output::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};
use support::{TEST_GIT_CONFIG, write_script};

const REPOS: usize = 50;
const TASKS: usize = 20;
const CLONES: usize = 4;
const NODE_FILES: usize = 50_000;
const BB_DELAY: Duration = Duration::from_millis(20);
/// The scan's clock, fixed so two runs over the same folder can be compared: far enough ahead
/// that everything is older than every age rule.
const NOW_SECS: u64 = 4_102_444_800; // 2100-01-01

fn git_cmd(config: &Path, dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", config)
        .env("GIT_CONFIG_SYSTEM", config)
        .env("GIT_AUTHOR_NAME", "Bench")
        .env("GIT_AUTHOR_EMAIL", "bench@example.com")
        .env("GIT_COMMITTER_NAME", "Bench")
        .env("GIT_COMMITTER_EMAIL", "bench@example.com")
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn uuid(n: usize) -> String {
    format!("{:08x}-0000-4000-8000-{:012x}", n, n * 7919)
}

/// Some JSON-ish filler: lines that name other paths, so a search has `/` everywhere to look at.
fn filler(lines: usize, seed: usize) -> String {
    let mut text = String::new();
    for i in 0..lines {
        text.push_str(&format!(
            "{{\"type\":\"tool\",\"cwd\":\"/srv/other/project{}/src/file{}.rs\",\"text\":\"lorem ipsum dolor sit amet {}\"}}\n",
            (i + seed) % 97,
            i % 13,
            i * 31 + seed
        ));
    }
    text
}

/// Builds the fake home under `root` (home in `root/home`, the test git config in
/// `root/gitconfig`, histories in `root/home/.codex` and `root/home/.claude`).
fn build(root: &Path) {
    let config = root.join("gitconfig");
    fs::create_dir_all(root).unwrap();
    fs::write(&config, TEST_GIT_CONFIG).unwrap();
    let home = root.join("home");
    let projects = home.join("Projects");
    let mut named: Vec<PathBuf> = Vec::new();
    for r in 0..REPOS {
        let repo = projects.join(format!("repo{r:02}"));
        fs::create_dir_all(&repo).unwrap();
        git_cmd(
            &config,
            &repo,
            &["init", "--quiet", "--initial-branch=main"],
        );
        write(&repo.join(".gitignore"), "node_modules/\ndist/\n");
        for f in 0..30 {
            write(
                &repo.join(format!("src/mod{}/file{f}.rs", f % 5)),
                &format!("// file {f} of repo {r}\nfn f{f}() {{}}\n"),
            );
        }
        git_cmd(&config, &repo, &["add", "-A"]);
        git_cmd(
            &config,
            &repo,
            &["commit", "--quiet", "-m", "Initial commit"],
        );
        // An `origin` that holds `main`, as most checkouts have.
        let origin = root.join("remotes").join(format!("repo{r:02}.git"));
        fs::create_dir_all(&origin).unwrap();
        git_cmd(&config, &origin, &["init", "--quiet", "--bare"]);
        git_cmd(
            &config,
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git_cmd(&config, &repo, &["push", "--quiet", "origin", "main"]);
        git_cmd(&config, &repo, &["fetch", "--quiet", "origin"]);
        for (w, dir) in [".claude/worktrees", ".worktrees", ".codex-worktrees"]
            .iter()
            .enumerate()
        {
            let path = repo.join(dir).join(format!("task-{r}-{w}"));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let branch = format!("agent/{r}-{w}");
            git_cmd(
                &config,
                &repo,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "-b",
                    &branch,
                    path.to_str().unwrap(),
                ],
            );
            if w == 1 {
                write(&path.join("notes.txt"), "uncommitted\n");
            }
            if w == 2 {
                write(&path.join("change.txt"), "committed\n");
                git_cmd(&config, &path, &["add", "-A"]);
                git_cmd(&config, &path, &["commit", "--quiet", "-m", "agent work"]);
            }
            if (r * 3 + w) % 3 == 0 {
                named.push(path);
            }
        }
        if r % 10 == 0 {
            write(&repo.join("dist/bundle.js"), "built\n");
        }
    }
    // One large build folder.
    let modules = projects.join("repo00").join("node_modules");
    for i in 0..NODE_FILES {
        write(
            &modules.join(format!("pkg{}/lib/sub{}/f{i}.js", i % 500, i % 7)),
            "module.exports = 1;\n",
        );
    }
    for t in 0..TASKS {
        let task = home.join(format!("tkt{t}-w20260101-d{t}"));
        for f in 0..40 {
            write(
                &task.join(format!("work/part{}/out{f}.txt", f % 4)),
                "draft\n",
            );
        }
        if t % 3 == 0 {
            named.push(task);
        }
    }
    for c in 0..CLONES {
        let clone = home.join(format!("bug{c}-20260102-clone"));
        fs::create_dir_all(&clone).unwrap();
        git_cmd(
            &config,
            &clone,
            &["init", "--quiet", "--initial-branch=main"],
        );
        write(&clone.join("a.txt"), "a\n");
        git_cmd(&config, &clone, &["add", "-A"]);
        git_cmd(&config, &clone, &["commit", "--quiet", "-m", "c"]);
    }
    // Histories: a third of the items named (half of them in Codex, half in Claude Code), the
    // rest only in bb (whose fake search knows nothing) or nowhere.
    let codex = home.join(".codex");
    let mut codex_text = filler(60_000, 1);
    let sessions = home.join(".claude/projects");
    for (i, path) in named.iter().enumerate() {
        let shown = path.to_str().unwrap();
        if i % 2 == 0 {
            codex_text.push_str(&format!(
                "{{\"id\":\"{}\",\"cwd\":\"{shown}\"}}\n{}",
                uuid(i),
                filler(200, i)
            ));
        } else {
            let folder = sessions.join(format!("-bench-{i}"));
            write(
                &folder.join(format!("{}.jsonl", uuid(1000 + i))),
                &format!("{}{{\"cwd\":\"{shown}\"}}\n", filler(2_000, i)),
            );
        }
    }
    write(&codex.join("state_5.sqlite"), &codex_text);
    write(&codex.join("thread_history_1.sqlite"), &filler(40_000, 7));
    for s in 0..30 {
        write(
            &sessions
                .join(format!("-other-{}", s % 6))
                .join(format!("{}.jsonl", uuid(5000 + s))),
            &filler(3_000, s),
        );
    }
    fs::write(root.join("built"), "").unwrap();
}

fn histories(home: &Path, bb_calls: Arc<AtomicUsize>) -> HistorySources {
    let codex = home.join(".codex");
    let bb: BbSearch = Arc::new(move |_text: &str| {
        bb_calls.fetch_add(1, Ordering::Relaxed);
        std::thread::sleep(BB_DELAY);
        Vec::new()
    });
    HistorySources::new(
        vec![
            codex.join("state_5.sqlite"),
            codex.join("thread_history_1.sqlite"),
        ],
        home.join(".claude/projects"),
        Some(bb),
    )
}

fn detector(home: &Path, git: Git, bb_calls: Arc<AtomicUsize>) -> Detector {
    let now = UNIX_EPOCH + Duration::from_secs(NOW_SECS);
    Detector::new(
        home.to_path_buf(),
        Vec::new(),
        git,
        Box::new(FixedClock(now)),
        LocationEnv::new(Vec::new(), false, home),
    )
    .with_processes(Box::new(|| (ProcessDirs::Known(Vec::new()), Vec::new())))
    .with_histories(histories(home, bb_calls))
}

fn count_items(scan: &Scan) -> usize {
    scan.groups.iter().map(|g| g.items.len()).sum()
}

#[test]
#[ignore = "builds a large fake home; run with --ignored"]
fn scan_of_a_large_fake_home() {
    let kept = std::env::var_os("ASW_BENCH_DIR").map(PathBuf::from);
    let temp = tempfile::TempDir::new().unwrap();
    let root = kept.clone().unwrap_or_else(|| temp.path().join("bench"));
    if !root.join("built").exists() {
        let started = Instant::now();
        build(&root);
        eprintln!(
            "built the fake home in {:.1} s",
            started.elapsed().as_secs_f64()
        );
    }
    let home = root.join("home");
    let real_git = Git::find().expect("find git");

    // Git commands one scan runs, counted by a wrapper around the real git.
    let counter = root.join("git-count");
    let _ = fs::remove_file(&counter);
    let wrapper = write_script(
        &root.join("counting-git"),
        &format!(
            "echo x >> '{}'\nexec '{}' \"$@\"",
            counter.display(),
            real_git.executable().display()
        ),
    );
    let counting = Git::at(&wrapper, aftersweep_core::git::DEFAULT_TIMEOUT).unwrap();
    let bb_calls = Arc::new(AtomicUsize::new(0));
    let scan = detector(&home, counting, bb_calls.clone()).scan();
    let git_runs = fs::read_to_string(&counter)
        .map(|t| t.lines().count())
        .unwrap_or(0);
    let bb_runs = bb_calls.load(Ordering::Relaxed);

    let runs: usize = std::env::var("ASW_BENCH_RUNS")
        .ok()
        .and_then(|r| r.parse().ok())
        .unwrap_or(3);
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..runs.max(1) {
        let calls = Arc::new(AtomicUsize::new(0));
        let started = Instant::now();
        let scan = detector(&home, real_git.clone(), calls).scan();
        times.push(started.elapsed().as_secs_f64());
        last = Some(scan);
    }
    let last = last.unwrap();
    assert_eq!(json::render(&scan), json::render(&last), "two scans differ");
    times.sort_by(f64::total_cmp);
    eprintln!(
        "scan: {} items, {} protected, {} problems; {git_runs} git runs, {bb_runs} bb searches; \
         best {:.2} s, median {:.2} s (of {})",
        count_items(&last),
        last.protected.len(),
        last.problems.len(),
        times[0],
        times[times.len() / 2],
        times.len()
    );
    if let Some(out) = std::env::var_os("ASW_BENCH_OUT") {
        let text = json::render(&last).replace(root.to_str().unwrap(), "<bench>");
        fs::write(out, text).unwrap();
    }
}

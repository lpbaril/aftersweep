mod support;

use assert_cmd::Command;
use std::fs;
use std::time::{Duration, SystemTime};
use support::FakeHome;

#[test]
fn version_prints_name_and_version() {
    let output = Command::cargo_bin("aftersweep")
        .unwrap()
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("aftersweep 0.1.0"), "got: {stdout}");
}

#[test]
fn stub_subcommands_exit_2_until_built() {
    for name in ["scan", "conversation"] {
        let output = Command::cargo_bin("aftersweep")
            .unwrap()
            .arg(name)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{name}");
        assert!(output.stdout.is_empty(), "{name} wrote to stdout");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("not built yet"), "{name}: {stderr}");
    }
}

#[test]
fn fake_home_makes_repos_worktrees_and_old_files() {
    let fake = FakeHome::new();
    let repo = fake.repo("code/app");
    assert!(repo.join(".git").exists());

    let worktree = fake.worktree(&repo, "code/app/.worktrees/task-1", Some("task-1"));
    assert!(worktree.join("README.md").exists());
    let detached = fake.worktree(&repo, "code/app/.worktrees/task-2", None);
    assert!(detached.join("README.md").exists());

    let file = fake.write("notes/old.txt", "hello");
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
    fake.touch_old(&file, 10);
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    let age = SystemTime::now().duration_since(modified).unwrap();
    assert!(
        age >= Duration::from_secs(10 * 24 * 60 * 60 - 60),
        "{age:?}"
    );
    assert!(file.starts_with(fake.home()));
}

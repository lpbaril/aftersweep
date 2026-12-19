//! Test support: a fake home folder with real git repositories inside a temp folder.
//! Never touches the real home folder, real repositories or real agent history.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

/// The test git's global and system config: no background maintenance or gc, no fsmonitor daemon.
pub const TEST_GIT_CONFIG: &str = "[maintenance]\n\tauto = false\n\
    [gc]\n\tauto = 0\n\tautoDetach = false\n\
    [core]\n\tfsmonitor = false\n";

pub struct FakeHome {
    dir: TempDir,
    git_config: PathBuf,
}

impl FakeHome {
    pub fn new() -> FakeHome {
        let dir = TempDir::new().expect("create temp folder");
        // The test git's own global and system config, so nothing from the real machine leaks in.
        // It only switches off what git would otherwise start in the background: `commit` spawns
        // `git maintenance run --auto --detach`, which can create and remove files in `.git` after
        // the command has returned, so a test that lists or ages every file could see one vanish.
        let git_config = dir.path().join("test-gitconfig");
        fs::write(&git_config, TEST_GIT_CONFIG).unwrap();
        let home = dir.path().join("home");
        fs::create_dir(&home).unwrap();
        FakeHome { dir, git_config }
    }

    /// The temp folder that holds the fake home; for test files that must sit outside it.
    pub fn root(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    /// The fake home folder (inside the temp folder).
    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// Writes a file under the fake home, creating folders as needed.
    pub fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let path = self.home().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    /// Makes a git repository at `rel` (under the fake home) with one commit.
    pub fn repo(&self, rel: &str) -> PathBuf {
        let path = self.home().join(rel);
        fs::create_dir_all(&path).unwrap();
        self.git(&path, &["init", "--quiet", "--initial-branch=main"]);
        fs::write(path.join("README.md"), "fake repo\n").unwrap();
        self.git(&path, &["add", "README.md"]);
        self.git(&path, &["commit", "--quiet", "-m", "Initial commit"]);
        path
    }

    /// Adds a worktree of `repo` at `rel` (under the fake home); a new branch, or detached when `None`.
    pub fn worktree(&self, repo: &Path, rel: &str, branch: Option<&str>) -> PathBuf {
        let path = self.home().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let target = path.to_str().unwrap();
        match branch {
            Some(name) => self.git(repo, &["worktree", "add", "--quiet", "-b", name, target]),
            None => self.git(repo, &["worktree", "add", "--quiet", "--detach", target]),
        }
        path
    }

    /// Sets the access and modification times of `path` (a file or a folder, not followed if a
    /// link) to `days` days ago. On Windows the handle asks only for FILE_WRITE_ATTRIBUTES, which a
    /// read-only file (git's object files) grants, with backup semantics so a folder opens too:
    /// `filetime` asks for write access, which a read-only file refuses. No attribute is changed.
    pub fn touch_old(&self, path: &Path, days: u64) {
        let when = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            let file = fs::OpenOptions::new()
                .access_mode(FILE_WRITE_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)
                .unwrap_or_else(|e| panic!("open {} to age it: {e}", path.display()));
            file.set_times(fs::FileTimes::new().set_accessed(when).set_modified(when))
                .unwrap_or_else(|e| panic!("age {}: {e}", path.display()));
        }
        #[cfg(not(windows))]
        {
            let time = filetime::FileTime::from_system_time(when);
            filetime::set_file_times(path, time, time).unwrap();
        }
    }

    /// Runs the plain test git (fixed identity, [`TEST_GIT_CONFIG`] as global and system config) and
    /// checks it succeeded.
    pub fn git(&self, dir: &Path, args: &[&str]) {
        let output = self.git_unchecked(dir, args);
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Like `git`, returning its standard output with surrounding whitespace removed.
    pub fn git_stdout(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.git_unchecked(dir, args);
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    /// Runs the plain test git without checking the result: the control runs of the hardening tests.
    pub fn git_unchecked(&self, dir: &Path, args: &[&str]) -> Output {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", &self.git_config)
            .env("GIT_CONFIG_SYSTEM", &self.git_config)
            .env("GIT_AUTHOR_NAME", "Test Author")
            .env("GIT_AUTHOR_EMAIL", "author@example.com")
            .env("GIT_COMMITTER_NAME", "Test Author")
            .env("GIT_COMMITTER_EMAIL", "author@example.com")
            .output()
            .expect("run git")
    }

    /// The file used as the test git's global and system config ([`TEST_GIT_CONFIG`]).
    pub fn git_config(&self) -> &Path {
        &self.git_config
    }
}

/// The argument a script from [`write_script`] answers by exiting at once.
pub const SCRIPT_PROBE: &str = "--aftersweep-probe";

/// Writes an executable `/bin/sh` script running `body` at `path` and returns `path` once it can
/// be run. On Linux, starting a program fails with ETXTBSY ("Text file busy") while any process
/// holds it open for writing, and a test thread that forks while this one writes hands its child
/// a copy of the write handle until that child starts its own program. So the script is written
/// under a temporary name, flushed and closed, renamed into place, then run in its probe mode
/// (its first line exits on [`SCRIPT_PROBE`]) until that works, retrying on ETXTBSY. Once it has
/// started, no write handle is left and none can appear again: this one is closed, so no later
/// fork can copy it.
pub fn write_script(path: &Path, body: &str) -> PathBuf {
    use std::io::Write;
    let name = path
        .file_name()
        .expect("a script file name")
        .to_string_lossy();
    let temporary = path.with_file_name(format!(".{name}.writing"));
    {
        let mut file = fs::File::create(&temporary).unwrap();
        write!(
            file,
            "#!/bin/sh\nif [ \"$1\" = {SCRIPT_PROBE} ]; then exit 0; fi\n{body}\n"
        )
        .unwrap();
        file.sync_all().unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::rename(&temporary, path).unwrap();
    #[cfg(unix)]
    {
        const TEXT_FILE_BUSY: i32 = 26; // ETXTBSY on Linux (also 26 on macOS and the BSDs)
        let mut tries = 0;
        loop {
            match Command::new(path).arg(SCRIPT_PROBE).status() {
                Ok(status) => {
                    assert!(
                        status.success(),
                        "{} {SCRIPT_PROBE}: {status}",
                        path.display()
                    );
                    break;
                }
                Err(e) if e.raw_os_error() == Some(TEXT_FILE_BUSY) && tries < 200 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("can't start {}: {e}", path.display()),
            }
        }
    }
    path.to_path_buf()
}

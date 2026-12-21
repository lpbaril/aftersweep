//! Ignored build output in idle main checkouts (port of `regenerableItem` and `repoIdleSince` in
//! `AgentLeftovers.swift`; design rule 3).

use super::dirty::checkout_reads_itself;
use super::worktrees::blank;
use super::{
    Context, Detector, REGENERABLE_NAMES, git_failed, is_regenerable_name, older_than,
    path_from_git, record_size, run,
};
use crate::git::nul_fields;
use crate::model::{Kind, Leftover, Problem, codes};
use crate::paths;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A main checkout must not have changed for this long before its build output is listed.
pub const REPO_IDLE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

impl Detector {
    /// The folder `path` directly inside the main checkout `repo`, when it is named like build
    /// output (exactly), the checkout hasn't changed for 30 days, and git's ignore rules ignore
    /// it. A folder that also holds files git tracks is listed with `tracked_in_build_output`: it
    /// needs a person. When git can't answer, git would read another folder as the checkout
    /// (`worktree_redirected`), or the checkout's change time can't be read, the folder is not
    /// listed and the scan has a problem.
    pub(super) fn regenerable_item(
        &self,
        ctx: &Context,
        path: &Path,
        repo: &Path,
    ) -> Option<Leftover> {
        let name = path.file_name()?;
        if !is_regenerable_name(name) {
            return None;
        }
        let name = name.to_str()?;
        let newest = match ctx.repo_newest(repo) {
            Ok(newest) => newest,
            Err(problem) => {
                ctx.problems.add(problem);
                return None;
            }
        };
        if !older_than(newest, self.clock.now(), REPO_IDLE) {
            return None;
        }
        let not_checked = |problem: Problem| {
            ctx.problems.add(Problem::new(
                &problem.code,
                format!(
                    "{} could not be checked as build output: {}",
                    paths::display(path),
                    problem.text
                ),
            ))
        };
        if let Err(problem) = ctx.finder.gate() {
            not_checked(problem);
            return None;
        }
        // `check-ignore` and `ls-files` read the ignore rules and index of the folder git takes
        // as the checkout: one its own config redirects (`core.worktree`, `core.bare`) or that
        // git doesn't name as itself is not this one, so nothing it says is trusted here.
        if let Err(problem) = checkout_reads_itself(&ctx.git, repo) {
            not_checked(problem);
            return None;
        }
        // The ignore rules alone: by default git calls a folder holding tracked files not
        // ignored, which would hide this case instead of reporting it.
        let ignored = run(
            &ctx.git,
            repo,
            &["check-ignore", "-q", "--no-index", "--", name],
        );
        if !ignored.ok() {
            if ignored.status == Some(1) && !ignored.timed_out {
                return None;
            }
            not_checked(git_failed("check-ignore", &ignored));
            return None;
        }
        let mut item = blank(path, Kind::Regenerable);
        item.project = Some(repo.to_path_buf());
        let size = ctx.finder.walks().size(path, Kind::Regenerable);
        item.modified = size.newest;
        record_size(&mut item, &size);
        item.unpushed = Some(0);
        item.has_stash = Some(false);
        item.ignored_other = Some(Vec::new());
        let tracked = run(&ctx.git, repo, &["ls-files", "-z", "--", name]);
        if !tracked.ok() {
            item.problems.push(git_failed("ls-files", &tracked));
        } else if let Some(first) = nul_fields(&tracked.out).into_iter().find(|f| !f.is_empty()) {
            item.problems.push(Problem::new(
                codes::TRACKED_IN_BUILD_OUTPUT,
                format!(
                    "git tracks files in this build folder (first: {}), so it is not \
                     regenerable; ask the user",
                    paths::display(&path_from_git(first))
                ),
            ));
        } else {
            item.dirty = Some(Vec::new());
        }
        Some(item)
    }
}

/// The newest change in the main checkout `repo`: every entry's own walk except `.git`, build
/// output and the worktree folders (`.claude` without its `worktrees`), plus the git files that
/// change on commit, checkout, staging and fetch. A problem when anything in it can't be read:
/// then it may have changed recently, and it is never called idle.
pub(super) fn repo_newest(repo: &Path) -> Result<SystemTime, Problem> {
    let mut newest = Newest::default();
    let entries = list(repo).map_err(|e| unknown_change_time(repo, repo, &e))?;
    for entry in entries {
        let name = entry.file_name().unwrap_or_default().as_encoded_bytes();
        let skipped = [b".git".as_slice(), b".worktrees", b".codex-worktrees"];
        if skipped.contains(&name) || REGENERABLE_NAMES.iter().any(|r| r.as_bytes() == name) {
            continue;
        }
        let claude_folder = name == b".claude"
            && fs::symlink_metadata(&entry).is_ok_and(|m| m.is_dir())
            && paths::is_link_or_reparse(&entry).is_ok_and(|link| !link);
        if !claude_folder {
            newest.walk(&entry);
            continue;
        }
        // `.claude` itself, and everything in it but its worktrees.
        match fs::symlink_metadata(&entry) {
            Ok(meta) => newest.time = newest.time.max(meta.modified().ok()),
            Err(e) => return Err(unknown_change_time(repo, &entry, &e)),
        }
        for sub in list(&entry).map_err(|e| unknown_change_time(repo, &entry, &e))? {
            if sub.file_name().is_some_and(|n| n != "worktrees") {
                newest.walk(&sub);
            }
        }
    }
    for file in ["index", "HEAD", "logs/HEAD", "FETCH_HEAD"] {
        let path = super::roots::join_rel(&repo.join(".git"), file);
        match fs::symlink_metadata(&path) {
            Ok(meta) => newest.time = newest.time.max(meta.modified().ok()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(unknown_change_time(repo, &path, &e)),
        }
    }
    if let Some(first) = newest.unreadable.first() {
        let why = format!("{} entries could not be read", newest.unreadable.len());
        return Err(unknown_change_time(repo, first, &why));
    }
    newest
        .time
        .ok_or_else(|| unknown_change_time(repo, repo, &"nothing in it could be read"))
}

/// The newest change seen so far, and what could not be read.
#[derive(Default)]
struct Newest {
    time: Option<SystemTime>,
    unreadable: Vec<PathBuf>,
}

impl Newest {
    /// Everything under `path` (links and other volumes not entered, as `paths::dir_size`).
    fn walk(&mut self, path: &Path) {
        let size = paths::dir_size(path);
        self.time = self.time.max(size.newest);
        self.unreadable.extend(size.unreadable);
    }
}

/// The entries of a folder, as paths.
fn list(dir: &Path) -> io::Result<Vec<PathBuf>> {
    fs::read_dir(dir)?
        .map(|entry| entry.map(|e| e.path()))
        .collect()
}

fn unknown_change_time(repo: &Path, what: &Path, why: &dyn std::fmt::Display) -> Problem {
    Problem::new(
        codes::UNREADABLE_FOLDER,
        format!(
            "{} could not be read ({why}), so it is unknown when {} last changed; its build \
             output is not listed",
            paths::display(what),
            paths::display(repo)
        ),
    )
}

//! One walk per candidate. The walk that measures a candidate (its size, and for some kinds its
//! files) also does design rule 6's search inside it and the change-time walk of the in-use check
//! ([`paths::walk_together`]), and keeps what they found for
//! [`classify_in`](super::Detector) and `check_in_use`, which take it instead of walking the
//! candidate twice more. Each of the three keeps its own limits and records, so each says what it
//! would say alone; only when each looks changes (see [`CandidateWalks::for_scan`]).

use crate::inuse::{ChangeWalk, ChangeWalker};
use crate::model::Kind;
use crate::paths::{self, FileList, SearchWalk, SizeResult, SizeWalk, TreeSearch};
use crate::protect::{NESTED_SEARCH_DEPTH, search_visit};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

/// The walks over candidates of one scan, and what each found that is not used yet.
#[derive(Default)]
pub(crate) struct CandidateWalks {
    /// What else to walk for: `None` measures only (outside a scan).
    plan: Option<Plan>,
    done: Mutex<HashMap<PathBuf, Walked>>,
}

#[derive(Debug, Clone, Copy)]
struct Plan {
    entries: usize,
    now: SystemTime,
}

/// What the other walks found in one candidate, until it is taken.
struct Walked {
    kind: Kind,
    entries: usize,
    search: Option<TreeSearch>,
    change: Option<(ChangeWalk, Result<Option<String>, String>)>,
}

/// The change-time walk the in-use check runs over an item of `kind`.
pub(crate) fn change_walk(kind: Kind, entries: usize) -> ChangeWalk {
    ChangeWalk {
        max_entries: entries,
        build_output: kind == Kind::Regenerable,
    }
}

impl CandidateWalks {
    /// For a scan: the walk that measures a candidate also searches it (design rule 6, at most
    /// `entries` entries) and walks it for changes within 24 hours of `now`, the time the scan
    /// began. Both then look a little earlier than when they were walked on their own: when the
    /// candidate is measured, not after the checks (and git runs) that came between; and the 24
    /// hours are counted back from the scan's start rather than from the in-use check, which can
    /// only find more changes.
    pub(crate) fn for_scan(entries: usize, now: SystemTime) -> CandidateWalks {
        CandidateWalks {
            plan: Some(Plan { entries, now }),
            done: Mutex::default(),
        }
    }

    /// The size of the candidate at `path`, of `kind`, and its files when `listing` is given (see
    /// [`paths::dir_size_and_files`]), with the other walks done in the same pass.
    pub(crate) fn measure(
        &self,
        path: &Path,
        kind: Kind,
        listing: Option<&dyn Fn(&OsStr) -> bool>,
    ) -> (SizeResult, Option<FileList>) {
        let mut size = SizeWalk::new(listing);
        let Some(plan) = self.plan else {
            paths::walk_together(path, &mut [&mut size]);
            return size.finish();
        };
        let visit = search_visit(kind);
        let mut search = SearchWalk::new(NESTED_SEARCH_DEPTH, plan.entries, &visit);
        let walk = change_walk(kind, plan.entries);
        let mut change = ChangeWalker::new(plan.now, walk);
        paths::walk_together(path, &mut [&mut size, &mut search, &mut change]);
        lock(&self.done).insert(
            path.to_path_buf(),
            Walked {
                kind,
                entries: plan.entries,
                search: Some(search.finish()),
                change: Some((walk, change.outcome())),
            },
        );
        size.finish()
    }

    /// [`paths::dir_size`] of a candidate, through [`measure`](CandidateWalks::measure).
    pub(crate) fn size(&self, path: &Path, kind: Kind) -> SizeResult {
        self.measure(path, kind, None).0
    }

    /// The search inside the candidate at `path` made while measuring it, when it was measured as
    /// `kind` with this entry limit.
    pub(crate) fn take_search(
        &self,
        path: &Path,
        kind: Kind,
        entries: usize,
    ) -> Option<TreeSearch> {
        let mut done = lock(&self.done);
        let walked = done.get_mut(path)?;
        if walked.kind != kind || walked.entries != entries {
            return None;
        }
        walked.search.take()
    }

    /// The change-time walk's outcome for the candidate at `path`, when it was measured as `kind`
    /// and walked as `walk`. What was kept for it goes.
    pub(crate) fn take_change(
        &self,
        path: &Path,
        kind: Kind,
        walk: ChangeWalk,
    ) -> Option<Result<Option<String>, String>> {
        let walked = lock(&self.done).remove(path)?;
        if walked.kind != kind {
            return None;
        }
        walked
            .change
            .filter(|(done, _)| *done == walk)
            .map(|(_, outcome)| outcome)
    }

    /// Drops what was kept for every candidate (the next one is being classified).
    pub(crate) fn clear(&self) {
        lock(&self.done).clear();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inuse::ChangeWalker;
    use std::fs;
    use std::time::{Duration, UNIX_EPOCH};

    const OLD: i64 = 1_500_000_000;
    const RECENT: i64 = 1_600_000_000;

    fn at(path: &Path, secs: i64) {
        let time = filetime::FileTime::from_unix_time(secs, 0);
        filetime::set_symlink_file_times(path, time, time).unwrap();
    }

    fn file(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    /// A tree with something for every walk to meet: build output and a `.git` at the top,
    /// nested repositories, bare-looking folders, `HEAD` files, a deep chain, links, and (on
    /// Unix) a folder that can't be read. `seed` varies the shape and what changed recently.
    fn tree(root: &Path, seed: u64) -> Vec<PathBuf> {
        let mut state = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let mut next = |n: u64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) % n
        };
        let names = [
            "a",
            "b",
            "node_modules",
            "target",
            ".git",
            ".GIT",
            "HEAD",
            "objects",
            "refs",
        ];
        let mut dirs = vec![root.to_path_buf()];
        for i in 0..(8 + next(30)) {
            let parent = dirs[next(dirs.len() as u64) as usize].clone();
            let name = names[next(names.len() as u64) as usize];
            let dir = parent.join(if next(2) == 0 {
                name.to_string()
            } else {
                format!("{name}{i}")
            });
            if fs::create_dir_all(&dir).is_ok() {
                dirs.push(dir);
            }
        }
        for dir in dirs.clone() {
            for j in 0..next(5) {
                let name = ["f", "HEAD", "index", "FETCH_HEAD"][next(4) as usize];
                let path = dir.join(if j == 0 {
                    name.to_string()
                } else {
                    format!("{name}{j}")
                });
                if !path.exists() {
                    file(&path, next(5000) as usize);
                }
            }
        }
        file(&root.join(".git/index"), 10);
        file(&root.join(".git/logs/HEAD"), 10);
        file(&root.join("node_modules/pkg/i.js"), 10);
        let mut deep = root.join("a");
        for _ in 0..(2 + next(6)) {
            deep.push("d");
        }
        file(&deep.join("leaf"), 10);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("a", root.join("link")).unwrap();
            std::os::unix::fs::symlink("nowhere", root.join("a/dangling")).unwrap();
        }
        let mut all: Vec<PathBuf> = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if fs::symlink_metadata(&path).unwrap().is_dir() {
                    pending.push(path.clone());
                }
                all.push(path);
            }
        }
        all.push(root.to_path_buf());
        all.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for path in &all {
            at(path, OLD);
        }
        for _ in 0..next(3) {
            at(&all[next(all.len() as u64) as usize], RECENT);
        }
        #[cfg(unix)]
        if seed % 2 == 0 {
            use std::os::unix::fs::PermissionsExt;
            let locked = root.join("a/locked");
            file(&locked.join("secret"), 10);
            at(&locked, OLD);
            at(&root.join("a"), OLD);
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
            return vec![locked];
        }
        Vec::new()
    }

    fn alone(
        path: &Path,
        kind: Kind,
        entries: usize,
        now: SystemTime,
    ) -> (
        SizeResult,
        FileList,
        TreeSearch,
        Result<Option<String>, String>,
    ) {
        let skip = |name: &OsStr| name == "node_modules" || name == "target";
        let size = paths::dir_size(path);
        let (listed, files) = paths::dir_size_and_files(path, &skip);
        assert_eq!(size, listed);
        let search = paths::search_tree(path, NESTED_SEARCH_DEPTH, entries, &search_visit(kind));
        let mut change = ChangeWalker::new(now, change_walk(kind, entries));
        paths::walk_together(path, &mut [&mut change]);
        (size, files, search, change.outcome())
    }

    /// Each of the three walks done together says exactly what it says alone, for every kind,
    /// entry limit and start (the tree, a folder in it, a file, a link, nothing).
    #[test]
    fn walks_together_find_what_each_finds_alone() {
        let kinds = [
            Kind::Worktree,
            Kind::OrphanWorktree,
            Kind::TaskFolder,
            Kind::TaskClone,
            Kind::Regenerable,
        ];
        let caps = [0usize, 1, 2, 3, 5, 8, 13, 40, 2_000_000];
        let mut met_too_many = false;
        let mut met_yes = false;
        let mut met_unknown = false;
        let mut met_nested = false;
        for seed in 0..10u64 {
            let tmp = tempfile::TempDir::new().unwrap();
            let root = tmp.path().join("item");
            fs::create_dir(&root).unwrap();
            let locked = tree(&root, seed);
            let starts = [
                root.clone(),
                root.join("a"),
                root.join("node_modules"),
                root.join(".git/index"),
                root.join("link"),
                root.join("missing"),
            ];
            for now in [
                OLD as u64 + 3600,
                RECENT as u64 + 3600,
                RECENT as u64 + 100 * 24 * 3600,
            ] {
                let now = UNIX_EPOCH + Duration::from_secs(now);
                for start in &starts {
                    for kind in kinds {
                        for entries in caps {
                            let walks = CandidateWalks::for_scan(entries, now);
                            let skip = |name: &OsStr| name == "node_modules" || name == "target";
                            let listing = kind == Kind::TaskFolder;
                            let (size, files) = walks.measure(
                                start,
                                kind,
                                listing.then_some(&skip as &dyn Fn(&OsStr) -> bool),
                            );
                            let search = walks.take_search(start, kind, entries).unwrap();
                            let change = walks
                                .take_change(start, kind, change_walk(kind, entries))
                                .unwrap();
                            let (size_alone, files_alone, search_alone, change_alone) =
                                alone(start, kind, entries, now);
                            let at = format!("seed {seed}, {start:?}, {kind:?}, {entries} entries");
                            assert_eq!(size, size_alone, "{at}");
                            assert_eq!(files, listing.then_some(files_alone), "{at}");
                            assert_eq!(search, search_alone, "{at}");
                            assert_eq!(change, change_alone, "{at}");
                            met_too_many |= search.too_many;
                            met_yes |= matches!(change, Ok(Some(_)));
                            met_unknown |= change.is_err();
                            met_nested |= !search.found.is_empty();
                        }
                    }
                }
            }
            // Readable again, so the folder can be deleted.
            for locked in locked {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(locked, fs::Permissions::from_mode(0o755)).unwrap();
                }
                #[cfg(not(unix))]
                let _ = locked;
            }
        }
        assert!(met_too_many && met_yes && met_unknown && met_nested);
    }

    /// What a walk kept is given only for the kind and limits it was made with, once.
    #[test]
    fn kept_walks_are_taken_only_as_they_were_made() {
        let tmp = tempfile::TempDir::new().unwrap();
        file(&tmp.path().join("item/f"), 10);
        let item = tmp.path().join("item");
        let now = SystemTime::now();
        let walks = CandidateWalks::for_scan(100, now);
        walks.measure(&item, Kind::Worktree, None);
        assert!(walks.take_search(&item, Kind::Regenerable, 100).is_none());
        assert!(walks.take_search(&item, Kind::Worktree, 99).is_none());
        assert!(
            walks
                .take_search(&tmp.path().join("other"), Kind::Worktree, 100)
                .is_none()
        );
        assert!(walks.take_search(&item, Kind::Worktree, 100).is_some());
        assert!(
            walks.take_search(&item, Kind::Worktree, 100).is_none(),
            "taken twice"
        );
        assert!(
            walks
                .take_change(&item, Kind::Worktree, change_walk(Kind::Worktree, 99))
                .is_none()
        );
        assert!(
            walks
                .take_change(&item, Kind::Worktree, change_walk(Kind::Worktree, 100))
                .is_none(),
            "gone"
        );
        walks.measure(&item, Kind::Regenerable, None);
        assert!(
            walks
                .take_change(&item, Kind::Worktree, change_walk(Kind::Worktree, 100))
                .is_none()
        );
        walks.measure(&item, Kind::Regenerable, None);
        assert!(
            walks
                .take_change(
                    &item,
                    Kind::Regenerable,
                    change_walk(Kind::Regenerable, 100)
                )
                .is_some()
        );
        walks.measure(&item, Kind::Worktree, None);
        walks.clear();
        assert!(
            walks.take_search(&item, Kind::Worktree, 100).is_none(),
            "cleared"
        );
        // Outside a scan only the size is walked.
        let plain = CandidateWalks::default();
        plain.measure(&item, Kind::Worktree, None);
        assert!(plain.take_search(&item, Kind::Worktree, 100).is_none());
    }
}

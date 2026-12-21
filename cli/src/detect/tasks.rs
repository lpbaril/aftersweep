//! Agents' task folders and task clones (port of `matchesTaskName`, `isTaskFolder` and `taskItem`
//! in `AgentLeftovers.swift`).

use super::dirty::work_facts_with;
use super::worktrees::{bb_marker, blank, record_files_without_repo};
use super::{Context, Detector, is_rebuildable_name, older_than, record_size};
use crate::model::{AgentTag, Kind, Leftover, Problem, codes};
use crate::paths;
use fancy_regex::Regex;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// A task folder must not have changed for this long.
pub const TASK_IDLE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// A ticket (two or more letters, then up to five digits) and a date (`20YYMMDD` or
/// `20YY-MM-DD`), as Swift's patterns, verbatim.
const TICKET: &str = r"(?<![A-Za-z])[A-Za-z]{2,}\d{1,5}(?!\d)";
const DATE: &str = r"(?<!\d)20(\d{6}|\d{2}-\d{2}-\d{2})(?!\d)";

/// True when a folder name has both a ticket and a date, as agents name their task folders
/// (`tkt155-w20261208-d25`). A pattern that fails to run counts as no match.
pub fn matches_task_name(name: &str) -> bool {
    static PATTERNS: OnceLock<(Regex, Regex)> = OnceLock::new();
    let (ticket, date) = PATTERNS.get_or_init(|| {
        (
            Regex::new(TICKET).expect("ticket pattern"),
            Regex::new(DATE).expect("date pattern"),
        )
    });
    ticket.is_match(name).unwrap_or(false) && date.is_match(name).unwrap_or(false)
}

/// A task folder by its name, or by bb's `.bb-env-*.sh` marker inside it. An error when the name
/// doesn't match and the folder can't be listed.
pub(super) fn is_task_folder(path: &Path) -> io::Result<bool> {
    let named = path
        .file_name()
        .is_some_and(|n| matches_task_name(&n.to_string_lossy()));
    if named { Ok(true) } else { bb_marker(path) }
}

impl Detector {
    /// The task folder or task clone at `path`, or `None` when it changed within the last 7 days
    /// (by the injected clock). A task folder has no repository of its own, so every file in it
    /// (outside build output and tool caches) is uncommitted work (unless a repository sits
    /// inside it); a clone's facts come from git. When anything in it can't be read its age is
    /// unknown: it is listed with `modified` `None`, unless what could be read already changed
    /// within the 7 days.
    pub(super) fn task_item(&self, ctx: &Context, path: &Path, kind: Kind) -> Option<Leftover> {
        let walks = ctx.finder.walks();
        let (size, files) = if kind == Kind::TaskFolder {
            let skip = |name: &std::ffi::OsStr| is_rebuildable_name(name.as_encoded_bytes());
            let (size, files) = walks.measure(path, kind, Some(&skip));
            (size, Some(files.unwrap_or_default()))
        } else {
            (walks.size(path, kind), None)
        };
        let complete = size.unreadable.is_empty();
        match size.newest {
            Some(newest) if !older_than(newest, self.clock.now(), TASK_IDLE) => return None,
            None if complete => {
                ctx.problems
                    .unreadable(path, &"its change time could not be read");
                return None;
            }
            _ => {}
        }
        let mut item = blank(path, kind);
        item.modified = size.newest.filter(|_| complete);
        record_size(&mut item, &size);
        match bb_marker(path) {
            Ok(true) => item.markers.push(AgentTag::Bb),
            Ok(false) => {}
            Err(e) => item.problems.push(Problem::new(
                codes::UNREADABLE_FOLDER,
                format!(
                    "{} could not be listed ({e}); whether it has an agent marker is unknown",
                    paths::display(path)
                ),
            )),
        }
        match files {
            Some(files) => {
                let repos: Vec<PathBuf> = ctx.repos.iter().map(|(_, r)| r.clone()).collect();
                record_files_without_repo(&mut item, files, &repos);
            }
            None => match ctx.finder.gate() {
                Err(problem) => item.problems.push(problem),
                Ok(()) => {
                    let facts =
                        work_facts_with(&ctx.git, path, true, true, ctx.finder.remote_refs());
                    item.unpushed = facts.unpushed;
                    item.dirty = facts.dirty;
                    item.ignored_other = facts.ignored_other;
                    item.has_stash = facts.has_stash;
                    item.problems.extend(facts.problems);
                }
            },
        }
        Some(item)
    }
}

//! `scan` for people: the layout of the Mac app's Agent Leftovers section ("What the user sees" in
//! `docs/2026-12-16-agent-leftovers-design.md`), without buttons.
//!
//! Every path, name and piece of git or agent text is untrusted (design rule 11): it is shown with
//! control and formatting characters made visible (never printed raw, so nothing can move the
//! cursor, change colours or reorder the line) and cut to `UntrustedText.maxLength` characters,
//! as Swift's `UntrustedText.line`.

use super::utc_date;
use crate::location::Location;
use crate::model::{Author, InUse, Kind, Leftover, Scan, codes, enclosing};
use crate::paths;
use std::fmt::Write;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::time::SystemTime;

/// Longest value shown, in characters (Swift's `UntrustedText.maxLength`).
pub const MAX_LENGTH: usize = 300;

/// How many file names of a list are shown under an item.
const NAMES_SHOWN: usize = 5;

/// Cuts `s` to [`MAX_LENGTH`] characters, the last one an ellipsis (Swift's `UntrustedText.line`).
fn cap(s: String) -> String {
    if s.chars().count() <= MAX_LENGTH {
        return s;
    }
    let mut out: String = s.chars().take(MAX_LENGTH - 1).collect();
    out.push('…');
    out
}

fn escaped(s: &str, double_backslash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\\' && double_backslash {
            out.push_str("\\\\");
        } else if paths::is_control(c) {
            let _ = write!(out, "\\u{{{:x}}}", c as u32);
        } else {
            out.push(c);
        }
    }
    cap(out)
}

/// One untrusted value (a branch, an id, a provider's name), one-to-one: `\` shows as `\\` and
/// control characters as `\u{1b}`; cut to [`MAX_LENGTH`].
pub fn shown(s: &str) -> String {
    escaped(s, true)
}

/// A sentence that may hold untrusted text (a problem, a reason): control characters show as
/// `\u{1b}`; `\` stays as it is (paths in it are already [`paths::display`] text); cut to
/// [`MAX_LENGTH`].
pub fn prose(s: &str) -> String {
    escaped(s, false)
}

/// A path as [`paths::display`] shows it, cut to [`MAX_LENGTH`].
fn path_text(path: &Path) -> String {
    cap(paths::display(path))
}

/// Bytes the way the Mac app shows them (decimal units, as `ByteCountFormatter`): `999 bytes`,
/// `12 KB`, `3.9 GB`, `43 GB`.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["KB", "MB", "GB", "TB", "PB", "EB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.95 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit > 0 && value < 9.95 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// Where things are shown from: paths inside the item's project are shown relative to it, those
/// in the home folder as `~/…`.
struct Places {
    home: PathBuf,
}

impl Places {
    fn of(&self, path: &Path, project: Option<&Path>) -> String {
        if let Some(rest) = project
            .and_then(|p| path.strip_prefix(p).ok())
            .filter(|rest| !rest.as_os_str().is_empty())
        {
            return path_text(rest);
        }
        match path.strip_prefix(&self.home) {
            Ok(rest) if !rest.as_os_str().is_empty() => {
                cap(format!("~{MAIN_SEPARATOR}{}", paths::display(rest)))
            }
            _ => path_text(path),
        }
    }
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Worktree => "worktree",
        Kind::OrphanWorktree => "orphaned worktree",
        Kind::TaskFolder => "task folder",
        Kind::TaskClone => "task clone",
        Kind::Regenerable => "build output",
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn age(modified: SystemTime, now: SystemTime) -> String {
    let date = utc_date(modified);
    match now.duration_since(modified) {
        Ok(d) => match d.as_secs() / 86_400 {
            0 => format!("changed {date} (today)"),
            1 => format!("changed {date} (1 day ago)"),
            days => format!("changed {date} ({days} days ago)"),
        },
        Err(_) => format!("changed {date} (in the future)"),
    }
}

/// Who made the item. With no author while some agent history couldn't be read, the author is
/// unknown rather than "not found".
fn author_text(author: Option<&Author>, history_unreadable: bool) -> String {
    match author {
        Some(Author {
            agent_name,
            conversation_id: Some(id),
            ..
        }) => format!("author: {}, conversation {}", shown(agent_name), shown(id)),
        Some(Author { agent_name, .. }) => {
            format!(
                "author: {} (from a marker; no conversation found)",
                shown(agent_name)
            )
        }
        None if history_unreadable => {
            "author unknown (some agent history could not be read)".to_string()
        }
        None => "no conversation found".to_string(),
    }
}

/// The total of `items` (those not inside another listed item): "12 KB", or "at least 12 KB (2
/// sizes unknown)".
fn total_text<'a>(items: impl Iterator<Item = &'a Leftover>) -> String {
    let (known, unknown) = items.fold((0u64, 0usize), |(known, unknown), item| match item.size {
        Some(s) => (known.saturating_add(s), unknown),
        None => (known, unknown + 1),
    });
    if unknown == 0 {
        size(known)
    } else {
        format!(
            "at least {} ({} unknown)",
            size(known),
            plural(unknown, "size", "sizes")
        )
    }
}

fn location_text(location: &Location) -> Option<String> {
    match location {
        Location::Local => None,
        Location::Cloud { provider } => Some(format!("in a {} folder", shown(provider))),
        Location::Network => Some("on a network share".to_string()),
        Location::Wsl => Some("on a WSL drive".to_string()),
        Location::Unknown { reason } => Some(format!("location unknown ({})", prose(reason))),
    }
}

fn names(list: &[PathBuf]) -> String {
    let mut shown: Vec<String> = list
        .iter()
        .take(NAMES_SHOWN)
        .map(|p| path_text(p))
        .collect();
    if list.len() > NAMES_SHOWN {
        shown.push(format!("and {} more", list.len() - NAMES_SHOWN));
    }
    shown.join(", ")
}

fn item_block(
    out: &mut String,
    item: &Leftover,
    places: &Places,
    inside: Option<&Path>,
    now: SystemTime,
    history_unreadable: bool,
) {
    let project = item.project.as_deref();
    let mark = if item.needs_person() {
        "  [needs a person]"
    } else {
        ""
    };
    let _ = writeln!(
        out,
        "  {}  {}{mark}",
        kind_label(item.kind),
        places.of(&item.path, project)
    );

    let mut facts = vec![match item.size {
        Some(bytes) => size(bytes),
        None => "size unknown".to_string(),
    }];
    facts.push(match item.modified {
        Some(t) => age(t, now),
        None => "last change unknown".to_string(),
    });
    match (&item.branch, &item.head) {
        (Some(branch), _) => facts.push(format!("branch {}", shown(branch))),
        (None, Some(head)) if item.detached => {
            let short: String = head.chars().take(12).collect();
            facts.push(format!("detached at {}", shown(&short)));
        }
        _ => {}
    }
    facts.extend(location_text(&item.location));
    if let Some(outer) = inside {
        facts.push(format!("inside {}", places.of(outer, project)));
    }
    let _ = writeln!(out, "      {}", facts.join(" · "));

    let mut work = vec![match item.unpushed {
        Some(0) => "no unpushed commits".to_string(),
        Some(n) => plural(n as usize, "commit not pushed", "commits not pushed"),
        None => "unpushed commits unknown".to_string(),
    }];
    work.push(match &item.dirty {
        Some(list) if list.is_empty() => "no uncommitted files".to_string(),
        Some(list) => plural(list.len(), "uncommitted file", "uncommitted files"),
        None => "uncommitted files unknown".to_string(),
    });
    match item.has_stash {
        Some(true) => work.push("has stashes".to_string()),
        Some(false) => {}
        None => work.push("stashes unknown".to_string()),
    }
    match &item.ignored_other {
        Some(list) if list.is_empty() => {}
        Some(list) => work.push(plural(
            list.len(),
            "other ignored file",
            "other ignored files",
        )),
        None => work.push("other ignored files unknown".to_string()),
    }
    let _ = writeln!(out, "      {}", work.join(" · "));
    if let Some(list) = item.dirty.as_deref().filter(|l| !l.is_empty()) {
        let _ = writeln!(out, "      uncommitted: {}", names(list));
    }
    if let Some(list) = item.ignored_other.as_deref().filter(|l| !l.is_empty()) {
        let _ = writeln!(out, "      other ignored: {}", names(list));
    }

    let explained = item.has_problem(codes::IN_USE_UNKNOWN);
    let in_use = match &item.in_use {
        InUse::No => "not in use".to_string(),
        InUse::Yes { why } => format!("IN USE: {}", prose(why)),
        InUse::Unknown { .. } if explained => "in use: unknown".to_string(),
        InUse::Unknown { why } => format!("in use: unknown ({})", prose(why)),
    };
    let _ = writeln!(
        out,
        "      {in_use} · {}",
        author_text(
            item.author.as_ref(),
            history_unreadable || item.has_problem(codes::HISTORY_UNREADABLE)
        )
    );
    for problem in &item.problems {
        let _ = writeln!(out, "      - {}", prose(&problem.text));
    }
}

/// The scan as a report for people. `home` is the home folder (paths in it are shown as `~/…`),
/// `now` what ages are counted from.
pub fn render(scan: &Scan, home: &Path, now: SystemTime) -> String {
    let places = Places {
        home: paths::resolve(home).unwrap_or_else(|_| home.to_path_buf()),
    };
    let listed: Vec<&Path> = scan
        .groups
        .iter()
        .flat_map(|g| g.items.iter().map(|i| i.path.as_path()))
        .collect();
    let history_unreadable = scan
        .problems
        .iter()
        .any(|p| p.code == codes::HISTORY_UNREADABLE);
    let mut out = String::new();
    if scan.groups.is_empty() {
        out.push_str("No agent leftovers found.\n");
    }
    for group in &scan.groups {
        let title = match &group.project {
            Some(project) => places.of(project, None),
            None => "Home folder and other folders".to_string(),
        };
        let insides: Vec<Option<&Path>> = group
            .items
            .iter()
            .map(|i| enclosing(&i.path, listed.iter().copied()))
            .collect();
        let total = total_text(
            group
                .items
                .iter()
                .zip(&insides)
                .filter(|(_, inside)| inside.is_none())
                .map(|(item, _)| item),
        );
        let _ = writeln!(
            out,
            "\n{title}    {total} · {}",
            plural(group.items.len(), "item", "items")
        );
        for (item, inside) in group.items.iter().zip(insides) {
            item_block(&mut out, item, &places, inside, now, history_unreadable);
        }
    }

    let refused: Vec<_> = scan
        .protected
        .iter()
        .filter_map(|p| Some((p, p.refused.as_ref()?)))
        .collect();
    if !refused.is_empty() {
        let kept_paths: Vec<&Path> = refused
            .iter()
            .map(|(kept, _)| kept.path.as_path())
            .collect();
        let total = total_text(
            refused
                .iter()
                .filter(|(kept, _)| enclosing(&kept.path, kept_paths.iter().copied()).is_none())
                .map(|(_, item)| *item),
        );
        let _ = writeln!(
            out,
            "\nProject data, kept (never offered for removal)    {total}"
        );
        for (kept, item) in refused {
            let shown_size = item.size.map_or("size unknown".to_string(), size);
            let _ = writeln!(
                out,
                "  {}  {shown_size}",
                places.of(&kept.path, item.project.as_deref())
            );
            if !kept.named_in.is_empty() {
                let files: Vec<String> = kept.named_in.iter().map(|f| places.of(f, None)).collect();
                let _ = writeln!(out, "      named in {}", files.join(", "));
            }
            for problem in &item.problems {
                let _ = writeln!(out, "      - {}", prose(&problem.text));
            }
        }
    }
    let named: Vec<_> = scan
        .protected
        .iter()
        .filter(|p| p.refused.is_none())
        .collect();
    if !named.is_empty() {
        out.push_str("\nNamed in project files (kept; nothing listed there)\n");
        for kept in named {
            let files: Vec<String> = kept.named_in.iter().map(|f| places.of(f, None)).collect();
            let _ = writeln!(
                out,
                "  {}  named in {}",
                places.of(&kept.path, None),
                files.join(", ")
            );
        }
    }
    if !scan.problems.is_empty() {
        out.push_str("\nScan problems (leftovers may be missing):\n");
        for problem in &scan.problems {
            let _ = writeln!(out, "  - {}", prose(&problem.text));
        }
    }
    out
}

//! `scan --json`: the schema 1 document (described in `cli/docs/json-schema-v1.md`). Field names
//! here are the contract: renaming one is a schema change.

use super::utc;
use crate::location::Location;
use crate::model::{AgentTag, Author, InUse, Kind, Leftover, Problem, Scan, enclosing};
use crate::paths::{self, LosslessPath};
use crate::protect::REFUSING;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// The schema version every document carries.
pub const SCHEMA: u32 = 1;

/// At most this many paths are given in an item's `dirty` and `ignored_other` lists; a longer list
/// says `truncated: true` (its `count` is always the full number).
pub const LIST_CAP: usize = 1000;

#[derive(Serialize)]
struct Document<'a> {
    schema: u32,
    groups: Vec<GroupOut<'a>>,
    protected: ProtectedOut<'a>,
    problems: &'a [Problem],
}

/// A path for people (`display`, one-to-one, control characters escaped) and exactly as the
/// system spells it (`path`).
#[derive(Serialize)]
struct PathOut {
    display: String,
    path: LosslessPath,
}

fn path_out(path: &Path) -> PathOut {
    PathOut {
        display: paths::display(path),
        path: paths::lossless(path),
    }
}

#[derive(Serialize)]
struct GroupOut<'a> {
    project: Option<PathOut>,
    item_count: usize,
    /// Sum of the known sizes of the items not inside another listed item.
    known_bytes: u64,
    /// `known_bytes` when every such item's size is known, else `null`.
    total_bytes: Option<u64>,
    /// How many such items have an unknown size.
    sizes_unknown: usize,
    total_excludes_nested: bool,
    items: Vec<ItemOut<'a>>,
}

#[derive(Serialize)]
struct ListOut {
    count: usize,
    truncated: bool,
    paths: Vec<PathOut>,
}

fn list_out(list: &[PathBuf]) -> ListOut {
    ListOut {
        count: list.len(),
        truncated: list.len() > LIST_CAP,
        paths: list.iter().take(LIST_CAP).map(|p| path_out(p)).collect(),
    }
}

#[derive(Serialize)]
struct ItemOut<'a> {
    kind: Kind,
    path: PathOut,
    project: Option<PathOut>,
    /// The listed item this one is inside (its bytes are counted there), if any.
    inside: Option<PathOut>,
    size_bytes: Option<u64>,
    modified: Option<String>,
    branch: Option<&'a str>,
    head: Option<&'a str>,
    detached: bool,
    unpushed: Option<u32>,
    dirty: Option<ListOut>,
    ignored_other: Option<ListOut>,
    has_stash: Option<bool>,
    in_use: &'a InUse,
    markers: &'a [AgentTag],
    author: Option<&'a Author>,
    location: &'a Location,
    problems: &'a [Problem],
    removable: bool,
    needs_person: bool,
}

fn item_out<'a>(item: &'a Leftover, inside: Option<&Path>) -> ItemOut<'a> {
    ItemOut {
        kind: item.kind,
        path: path_out(&item.path),
        project: item.project.as_deref().map(path_out),
        inside: inside.map(path_out),
        size_bytes: item.size,
        modified: item.modified.map(utc),
        branch: item.branch.as_deref(),
        head: item.head.as_deref(),
        detached: item.detached,
        unpushed: item.unpushed,
        dirty: item.dirty.as_deref().map(list_out),
        ignored_other: item.ignored_other.as_deref().map(list_out),
        has_stash: item.has_stash,
        in_use: &item.in_use,
        markers: &item.markers,
        author: item.author.as_ref(),
        location: &item.location,
        problems: &item.problems,
        // Stage 1 only reads: nothing is offered for removal.
        removable: false,
        needs_person: item.needs_person(),
    }
}

#[derive(Serialize)]
struct ProtectedOut<'a> {
    refused: Vec<RefusedOut<'a>>,
    named_only: Vec<NamedOut>,
}

/// A candidate design rule 6 refuses.
#[derive(Serialize)]
struct RefusedOut<'a> {
    path: PathOut,
    /// The item's problems that refuse it (codes in `protect::REFUSING`).
    reasons: Vec<&'a Problem>,
    named_in: Vec<PathOut>,
    named: Vec<PathOut>,
    item: ItemOut<'a>,
}

/// A path a project's own files name that no refused candidate is, is inside or holds.
#[derive(Serialize)]
struct NamedOut {
    path: PathOut,
    named_in: Vec<PathOut>,
}

/// The scan as one schema 1 JSON document (pretty-printed, no trailing newline).
pub fn render(scan: &Scan) -> String {
    let listed: Vec<&Path> = scan
        .groups
        .iter()
        .flat_map(|g| g.items.iter().map(|i| i.path.as_path()))
        .collect();
    let groups = scan
        .groups
        .iter()
        .map(|group| {
            let items: Vec<(&Leftover, Option<&Path>)> = group
                .items
                .iter()
                .map(|item| (item, enclosing(&item.path, listed.iter().copied())))
                .collect();
            let top: Vec<&Leftover> = items
                .iter()
                .filter(|(_, inside)| inside.is_none())
                .map(|(item, _)| *item)
                .collect();
            let known_bytes = top
                .iter()
                .filter_map(|i| i.size)
                .fold(0u64, u64::saturating_add);
            let sizes_unknown = top.iter().filter(|i| i.size.is_none()).count();
            GroupOut {
                project: group.project.as_deref().map(path_out),
                item_count: group.items.len(),
                known_bytes,
                total_bytes: (sizes_unknown == 0).then_some(known_bytes),
                sizes_unknown,
                total_excludes_nested: true,
                items: items
                    .into_iter()
                    .map(|(item, inside)| item_out(item, inside))
                    .collect(),
            }
        })
        .collect();
    let mut refused = Vec::new();
    let mut named_only = Vec::new();
    for kept in &scan.protected {
        match &kept.refused {
            Some(item) => refused.push(RefusedOut {
                path: path_out(&kept.path),
                reasons: item
                    .problems
                    .iter()
                    .filter(|p| REFUSING.contains(&p.code.as_str()))
                    .collect(),
                named_in: kept.named_in.iter().map(|p| path_out(p)).collect(),
                named: kept.named.iter().map(|p| path_out(p)).collect(),
                item: item_out(item, None),
            }),
            None => named_only.push(NamedOut {
                path: path_out(&kept.path),
                named_in: kept.named_in.iter().map(|p| path_out(p)).collect(),
            }),
        }
    }
    let document = Document {
        schema: SCHEMA,
        groups,
        protected: ProtectedOut {
            refused,
            named_only,
        },
        problems: &scan.problems,
    };
    // Every value is a string, number, bool or null with string keys: this can't fail.
    serde_json::to_string_pretty(&document).expect("scan document serializes")
}

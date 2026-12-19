# `aftersweep scan --json`: schema 1

`scan --json` writes exactly one JSON document to stdout (progress and warnings go to stderr). It
only reports: stage 1 never removes anything, so no item is ever `removable`. The example document
`cli/tests/golden/scan-v1.json` (placeholders for paths, sizes, times and commit ids) is decoded by
the Rust tests (`tests/output.rs`) and the Swift tests (`CLIGoldenTests.swift`). Renaming, removing
or retyping a field is a new schema version; adding a field is not.

Rule for every value: **unknown is `null`, never `0`, `false` or an empty list**, and an item with
an unknown value carries a problem saying why. Fields marked "null = none" below use `null` for
"there is none" (no branch, no author), not for "unknown".

## Document

| Field | Type | |
| --- | --- | --- |
| `schema` | number | always `1` |
| `groups` | array of Group | one per main checkout, plus one with `project: null` for the rest; largest first |
| `protected` | Protected | kept data (design rule 6), for information only |
| `problems` | array of Problem | what the scan itself couldn't do: leftovers may be missing |

## Path

Every path is an object: `display` (string) is for people, one-to-one (two paths never look the
same) with control and formatting characters escaped (`\u{1b}`; on Unix `\` shows as `\\`, on
Windows the escape is `^`); `path` is the exact native path, one of:

- `{"utf8": "…"}` when it is valid Unicode,
- `{"bytes_b64": "…"}` (Unix bytes, base64 with padding),
- `{"utf16_b64": "…"}` (Windows UTF-16 code units, little-endian, base64 with padding).

Use `path` to find the file again, never `display`. Paths in `dirty` and `ignored_other` are
relative to the item; all others are absolute.

## Group

| Field | Type | |
| --- | --- | --- |
| `project` | Path or null | the main checkout; null = the home folder and scan-root group |
| `item_count` | number | |
| `known_bytes` | number | sum of the known sizes of the group's items that are not inside another listed item |
| `total_bytes` | number or null | `known_bytes` when all those sizes are known, else null |
| `sizes_unknown` | number | how many of those items have an unknown size |
| `total_excludes_nested` | bool | always `true`: an item inside another listed item (`inside` set) is counted in that item's size, not again |
| `items` | array of Item | sorted by path |

## Item

| Field | Type | |
| --- | --- | --- |
| `kind` | string | `worktree`, `orphan_worktree`, `task_folder`, `task_clone`, `regenerable` |
| `path` | Path | |
| `project` | Path or null | its main checkout; null = none (or not readable, then with a problem) |
| `inside` | Path or null | the listed item it is inside; null = none |
| `size_bytes` | number or null | bytes on disk; null = unknown (something inside couldn't be read: the item then has `unreadable_entries`). Links, junctions and other reparse points are not followed or counted, and nothing on another volume is entered: their bytes are not in the size |
| `modified` | string or null | newest change of it or anything in it, RFC 3339 UTC (`2026-12-08T10:11:12Z`); null = unknown |
| `branch` | string or null | null = none (detached, or not a checkout) |
| `head` | string or null | commit id; null = none |
| `detached` | bool | |
| `unpushed` | number or null | commits no remote-tracking ref holds; null = unknown |
| `dirty` | List or null | changed tracked files and new files no `.gitignore` ignores; null = unknown |
| `ignored_other` | List or null | ignored files that are not build output or tool caches (a `.env`); null = unknown |
| `has_stash` | bool or null | null = unknown |
| `in_use` | InUse | |
| `markers` | array of string | agents its path, branch or marker files point to: `codex`, `claude`, `bb` |
| `author` | Author or null | null = no conversation or marker found (no problem: informational). When the document's `problems` hold a `history_unreadable`, a null author may only mean that history couldn't be read: treat it as unknown |
| `location` | Location | |
| `problems` | array of Problem | |
| `removable` | bool | always `false` in stage 1 |
| `needs_person` | bool | `true` when it has any problem, `in_use` is not `no`, `location` is not `local`, or `unpushed`, `dirty`, `has_stash` or `ignored_other` is unknown or not none |

An item without a repository (an orphaned worktree folder, a task folder that is not a clone) has
`unpushed: 0`, `has_stash: false`, `ignored_other` empty and every file in `dirty`, since nothing
tracks them; see `model::Leftover` for the exact rules.

**List**: `{"count": number, "truncated": bool, "paths": [Path]}`. `count` is always the full
number; at most 1000 paths are given, and `truncated` is `true` when there are more.

**InUse**: `{"state": "no"}`, `{"state": "yes", "why": string}` or `{"state": "unknown", "why":
string}`. `unknown` is never idle.

**Author**: `{"agent": "codex"|"claude"|"bb", "agent_name": string, "conversation_id": string or
null, "matched": bool}`. `matched` is `false` when the author comes only from a marker (then
`conversation_id` is null). Conversation ids are validated for their agent (design rule 11);
`aftersweep conversation <path>` prints the command that reopens one.

**Location**: `{"kind": "local"}`, `{"kind": "cloud", "provider": string}`, `{"kind": "network"}`,
`{"kind": "wsl"}` or `{"kind": "unknown", "reason": string}`. Anything but `local` is report-only.

**Problem**: `{"code": string, "text": string}`. `code` is stable snake_case; every code is listed
with its meaning in `cli/PORTING.md`. `text` is for people and may change.

## Protected

| Field | Type | |
| --- | --- | --- |
| `refused` | array of Refused | candidates design rule 6 refuses; largest first |
| `named_only` | array of Named | paths projects' own files name that no refused candidate is, is inside or holds (they may not exist); sorted by path |

**Refused**: `path` (Path); `reasons` (array of Problem: the item's problems with a refusing code,
`protected_data`, `nested_repository`, `submodule` or `serves_worktrees`); `named_in` (array of
Path: the files naming it, empty when it is refused only for what it holds); `named` (array of
Path: the named paths that protect it); `item` (Item: the candidate as classified, with `in_use`
`unknown` "not checked", since nothing will act on it).

**Named**: `path` (Path) and `named_in` (array of Path).

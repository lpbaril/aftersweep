# Aftersweep CLI: agent leftovers on Windows, Linux and Mac (design)

Builds on `2026-12-16-agent-leftovers-design.md` (what counts as a leftover, protected project data,
finding the author, the worktree rule) and `2026-12-16-agent-helper-design.md` (the brief, the
Trash-first helper, the cleanup history).

**Which source wins.** Those two documents predate many safety fixes made while building the Mac
app. Where they and the Swift code disagree, the **Swift implementation in `Sources/AftersweepCore`
and its tests are the authority**, and this document is above both. Every Swift regression test for
detection, protected data, author lookup, removal and history is ported as an acceptance test; the
port is done when each one has a Rust counterpart that passes (or a written reason it does not apply
off the Mac).

## Why
Coding agents (Claude Code, Codex, Gemini CLI, OpenCode, Cursor Agent, bb) leave the same mess on
every system: stale git worktrees, task scratch folders, and gigabytes of `node_modules`/`target` in
projects nobody touches. The Mac app's uninstaller and Library cleanup are tied to macOS, but this
part is not, and as far as we know no other tool does it. Windows and Linux users who run agents
deserve it too, and they live in a terminal, so a command-line tool fits them.

## Goals
- One command-line tool, `aftersweep`, that runs on Windows 11, Linux and macOS 14+, as a single
  downloadable file (see "Supported systems").
- The full loop of the Mac app's Agent Leftovers section: find and report leftovers with size, age,
  branch, what's inside that matters, and author; keep protected project data off-limits; remove
  only Trash-first under the worktree rule; record every removal in a cleanup history with the way
  back; hand a project's leftovers to the agent that made them for a review.
- Output a person can read and a versioned machine-readable form (JSON) an agent can read.
- Become the one implementation of these rules: once the CLI matches the Mac app, the Mac app's
  Agent Leftovers section calls the CLI instead of its own Swift code (a later, separate change).

## Non-goals
- The Mac app's uninstaller, Library leftovers and Cleanup sections.
- Agents' own data folders (`~/.codex`, `~/.claude`, …): read for author lookup, never candidates.
- Administrator rights: never asked for; anything that needs them is refused with a message.
- Cleaning git branches; switching the Mac app over (separate change, after this one ships).
- Reaching into WSL from the Windows build *(builder's call)*: agents inside WSL are covered by
  running the Linux build inside WSL. The Windows build skips `\\wsl$` and `\\wsl.localhost` paths.

## Anti-goals (a failure even if it "works")
- Deleting project data, losing uncommitted work, or deleting anything outright instead of moving it
  to the Trash / Recycle Bin. **No code path ever deletes recursively, not even after a copy.**
- Pushing anything to any remote, or letting git fetch anything while inspecting.
- Removing anything a person did not approve in Aftersweep's own prompt (see "Approval").
- Running a program that a repository controls (git hooks, filters, fsmonitor) during scan or removal.
- Editing agents' configuration files.
- Sending anything off the machine from `scan`, `trash`, `history` or `conversation`.

## Approaches (user picked A)
- **A. A Rust engine the Mac app later switches to (chosen).** Single binaries for every system; the
  Mac tests become the CLI's tests. Two implementations exist until the Mac app switches.
- B. Port the Swift core to Windows and Linux: one codebase, but the core mixes in Mac-only parts,
  Swift on Windows needs runtime files, and Trash and in-use checks there would be the most custom
  code.
- C. A separate Rust tool that stays separate: two sets of safety rules forever. Dropped.

## Commands
```
aftersweep scan [--json] [--root <folder>]...
aftersweep propose <path>... --reason "why" [--save-changes] [--owner "…"] [--root <folder>]...
aftersweep apply [<proposal file>] [--dry-run]
aftersweep trash <path>... --reason "why" [--save-changes] [--owner "…"] [--root <folder>]... [--dry-run]
aftersweep trash --record "what you did" --reason "why" [--owner "…"] [--size <bytes>]
aftersweep review <project> [--agent claude|codex|gemini|opencode|cursor] [--root <folder>]...
aftersweep history [--json]
aftersweep conversation <path> [--root <folder>]...
```
- One `trash`/`propose` grammar for every kind: the CLI classifies each path itself (worktree,
  task folder, clone, regenerable output) and applies that kind's rule; `--worktree` is accepted as
  an alias for compatibility with existing briefs. `--save-changes` applies to worktrees and clones
  alike. `--` ends options. Duplicate or overlapping paths (one inside another) are refused as a
  whole. A batch checks every path before moving any, and reports each path's outcome.
- `--root` means the same in every command: extra scan roots added to the default ones. A root is
  never itself a candidate, nor is any of its ancestors, and a root cannot override an exclusion.
- `--dry-run` has no lasting effect at all: no branches, refs, saved changes, history lines,
  journal entries or git index refreshes.
- Exit codes: 0 success, 1 something refused or failed (details on stderr), 2 usage error.
  Progress goes to stderr; `--json` output on stdout is only the document.

## Approval (decided with the user: Aftersweep asks the person itself)
Aftersweep cannot tell whether a person approved a command an agent runs: some agents run shell
commands without asking by default, and an agent can always add `--yes`. So:
- `trash` moves anything only after Aftersweep itself shows the list (path, size, kind, what will be
  saved first, the way back) and the person types `y` at Aftersweep's prompt. With no interactive
  terminal it refuses; there is no `--yes`.
- In a review, the agent never removes anything. It finishes by running `aftersweep propose …`,
  which checks everything, writes a proposal file in Aftersweep's data folder and prints one line:
  `Run: aftersweep apply`. The person runs that in their own terminal, sees Aftersweep's table, and
  approves or declines. `apply` re-checks every item at that moment; the proposal file is only a
  list of paths and reasons, never trusted for any fact.

## Supported systems
- Linux x86_64 and arm64, built static against musl, so one file runs on any distribution. Ubuntu
  24.04 LTS and later is the tested floor (its git is 2.43).
- Windows 11 x86_64 and arm64, with Git for Windows.
- macOS 14+ universal.
- git 2.40 or later is required for anything that removes; with older git, `scan` runs and marks
  items "can't be checked safely with this git" (same rule as the Mac app's `--attr-source` check).
  The CLI probes the git version and capabilities at start and reports what is missing.

## Safety specification
Each rule below exists in the Swift code unless marked *new*; the Swift tests named in the file
list for each are ported.

1. **One hardened git runner for every git command, scan included** (`Git.swift`). Clean
   environment; hooks, filters, textconv, external diff, fsmonitor, replace objects, optional locks,
   signature checks, prompts and credential helpers off; `--attr-source` of the empty tree;
   timeouts. *New:* lazy fetching off (`GIT_NO_LAZY_FETCH=1`) and network transports disallowed
   (`GIT_ALLOW_PROTOCOL` empty, `protocol.allow=never`), so partial clones never fetch. The git
   executable is found once, outside any project folder (on Windows: Git for Windows' install
   location, never the current folder). Per-command `core.longpaths=true` on Windows. All parsing
   uses NUL-separated porcelain output; SHA-256 repositories are supported.
2. **Uncommitted work is found completely** (`AgentLeftovers.swift` dirty checks). Tracked changes
   and untracked files are listed independently of `status.showUntrackedFiles`, global excludes,
   `info/exclude`, `assume-unchanged` and `skip-worktree`; any of those settings on a candidate, or a
   `.gitignore` changed locally or in commits not on a remote, makes the item "needs a person".
   Root commits, merges, replacement refs and the narrow tool-cache exceptions as in Swift. The same
   complete file set is used for the decision and for saving; display limits apply only to output.
   *New:* compare `.gitignore` contents with CRLF normalised, so a Windows checkout is not refused
   for line endings alone.
3. **Ignored is not the same as rebuildable** (tightened, *new*). Only known build output and tool
   caches (`node_modules`, `target`, `.next`, `dist`, `build`, `.venv` and Swift's tool-cache list)
   count as "rebuildable". Any other ignored file inside a worktree or task folder (for example a
   `.env`) is listed by name and treated like uncommitted work: kept unless `--save-changes`, which
   copies it to the saved-changes folder first. A regenerable folder that contains tracked files, a
   nested repository, or files git does not ignore is not regenerable. History never calls unknown
   content "rebuildable".
4. **`--save-changes` saves everything, and checks the copy before moving anything.** Staged changes
   (`git diff-index --cached -p --binary HEAD`) and unstaged changes (`git diff-files -p --binary`)
   are saved as two separate patches (*new*: the Mac app saves only one combined working-tree
   patch, which loses a staged version that differs from the file on disk; fixed separately in the
   Mac app). Untracked and ignored-but-not-rebuildable files are copied byte for byte with a
   manifest of sizes and SHA-256 hashes. Clones are bundled with every local ref, detached HEAD and
   every stash as its own ref (`refs/aftersweep/stash/<n>`, as in Swift). Before the move: the
   bundle is verified (`git bundle verify`, then cloned into a temporary folder and its refs
   compared), the copies are re-hashed against the manifest, and the patches are checked to apply
   (`git apply --check`) to the recorded base commit. Unresolved conflicts or an operation in
   progress (merge, rebase, cherry-pick, bisect) are refused.
5. **Worktree identity is proven both ways** (`LeftoverRemoval.swift`, `AgentLeftovers.swift`
   orphan checks). The worktree's `.git` file, its admin folder `<common>/worktrees/<id>`, that
   folder's `gitdir` pointing back, the main checkout's common folder and `git worktree list
   --porcelain` must all agree (relative pointers resolved correctly). Locked worktrees, ambiguous or
   unreadable admin entries, private refs and operations in progress are refused. Removable
   worktrees must sit in the agent worktree folders of their own main checkout, as in Swift. The
   admin entry's identity is re-checked right before it is moved.
6. **Protected data works in both directions** (`ProjectDataGuard.swift`). A candidate that is, is
   inside, or *contains* a protected path is protected. Paths named in docs are read as `~/…`,
   `<home>/…`, absolute POSIX paths, Windows drive paths and UNC paths, quoted paths with spaces, and
   `%USERPROFILE%` / `$HOME` forms, including on other volumes. Carried over: `eval/*.toml`, the
   same-project documentation exemption, standard home folders, scan roots and their ancestors.
   Candidates holding an embedded repository, submodule or gitlink, or a clone whose git folder
   serves worktrees elsewhere, are refused. A search depth limit that stops a check makes the item
   "can't be checked", never "clean".
7. **The approved object is the object moved** (*new* path-safety layer). Paths are kept in their
   native form (never round-tripped through lossy Unicode or lowercased for decisions). Deny rules
   are checked on both the given and the fully resolved path. Traversal components, device and
   `\\?\GLOBALROOT`-style namespaces, reparse points other than plain directories, mount crossings
   and unsupported aliases are refused. Each item's identity (Windows volume serial + file ID; Unix
   device + inode) and its parent's are recorded at check time and re-verified immediately before
   the move, using handle-relative operations where the platform has them. Case is compared with the
   rules of the actual directory (per-directory case sensitivity on Windows, case-sensitive APFS on
   Mac), not assumed per system. The saved-changes and history folders are created private
   (owner-only), exclusively, and must not resolve inside any target.
8. **Trash never deletes** (*new*, replaces the `trash` crate). Aftersweep owns a small Trash layer
   per system with one rule: move, or refuse.
   - macOS: `NSFileManager trashItemAtURL:resultingItemURL:` called from Rust, as the app does; the
     resulting URL is the receipt. If macOS refuses or returns no URL, the item is not moved.
   - Linux: the freedesktop Trash spec, same filesystem only (home Trash, or the volume's
     `.Trash/<uid>` / `.Trash-<uid>` after checking owner and permissions as the spec requires), a
     `.trashinfo` written first, then a single `rename`. If no same-filesystem Trash is usable the
     item is refused; there is no copy fallback.
   - Windows: Shell `IFileOperation` with recycle-only flags (`FOFX_RECYCLEONDELETE`, and refusal
     instead of the "delete permanently?" path); network shares and volumes without a Recycle Bin
     are refused before trying.
   (Codex's review reported that the `trash` crate's maintainer announced its last planned release
   and that its Linux backend falls back to copy-and-delete across filesystems. The decision to own
   this layer holds either way, because of the no-delete rule.)
9. **In use** is checked again right before the move. Git's locks are read from the real admin
   folders (`<common>/worktrees/<id>/index.lock`, `<common>/index.lock`), plus agents' own lock
   files listed in code. Linux: `/proc/<pid>/cwd` of the user's own processes; a process that
   vanished is ignored, one that can't be read is reported, and failing to list processes at all
   makes items "can't be checked". Windows: sharing violations during the identity check, open
   handles found through the Restart Manager API for files directly under the item, and the 24-hour
   change rule; the README states that Windows cannot see a terminal merely sitting in a folder.
   Change times follow Swift's walk (build output and most git internals skipped).
10. **Cloud, network and WSL locations are report-only at first.** Items under a cloud provider's
    folder (OneDrive including redirected known folders, Dropbox, Google Drive, iCloud), on network
    shares or mapped drives, on WSL-backed filesystems, or under `/mnt/<drive>` from inside WSL, are
    listed with a reason and refused. Detection uses the provider's registration and the filesystem
    type, not folder names alone; scans never open files in a way that downloads online-only ones.
    The Mac app already protects cloud storage the same way.
11. **Untrusted text stays data** (`UntrustedText.swift`, `Agent.swift`). Paths, names and git
    output are escaped for terminals (control and escape sequences shown visibly), for Markdown in
    briefs, and for each shell separately (POSIX and PowerShell renderers; no generated `cmd`
    commands for arbitrary paths). Conversation IDs are validated; commands are built from known
    templates; agents are started with argument arrays, Windows `.cmd` shims handled explicitly, and
    long briefs passed as private files, never on the command line.
12. **Author lookup** keeps Swift's exclusions (Aftersweep's own review conversations), whole-path
    matching, read limits and marker fallback, and adds the Windows path spellings (backslashes,
    forward slashes, JSON-escaped). Results say whether the author was matched from a conversation
    or inferred from a marker. With no Mac app settings, ties pick Claude Code.

## Removal journal and history
- **Journal first** (*new*). Before the first change of any removal, an intent record is written and
  flushed to `journal/<operation id>.json`: what will happen, in order. Each step (saved changes
  verified, kept ref created, item moved with its receipt, admin entry moved with its receipt) is
  appended as it completes. A removal that stops part way stops all later steps. On the next run,
  any unfinished journal is reported with the exact state and how to undo or finish it, and the
  history gets the entry.
- **History** keeps the Mac app's JSON Lines format. Each entry adds an operation id, the volume
  identity, and a per-system receipt (macOS resulting URL; Linux `.trashinfo` path; Windows Recycle
  Bin item path from `IFileOperation`'s post-operation callback). `trashPath` is omitted, never an
  empty string, when unknown; the Mac app reads a missing value as "location unknown". Status is
  never inferred from the original path reappearing alone (a rebuild recreates `build/`) or from a
  volume being offline.
- **Locking**: one lock file in the data folder guards appends and rewrites, used by both the CLI
  and the Mac app (the Mac app's history writer gains the same lock). `history.md` is regenerated
  from the JSON Lines file and never parsed.
- Data folders: Linux `$XDG_DATA_HOME/aftersweep`; Windows `%LOCALAPPDATA%\Aftersweep`; macOS
  `~/Library/Application Support/Aftersweep`, shared with the app. Briefs, proposals and saved
  changes are owner-only; briefs and proposals are deleted after 30 days, saved changes are kept
  until the user removes them.

## Agent review
`review` is the one command that hands data to someone else: the chosen agent's provider receives
whatever the agent reads. Before starting it, the CLI prints what the brief contains (paths, sizes,
branches, conversation ids) and which agent will get it, and asks to continue. The brief never
includes conversation contents, and checking pull requests on GitHub is optional (offered in the
brief, used only if the user agrees in the session). The agent starts in the current terminal in its
strictest mode (flags from the leftovers design) and ends by proposing, never removing (see
Approval).

## JSON contract
`scan --json` and `history --json` carry `"schema": 1`. Stable item kinds; refusal reasons as codes
plus text; unknown values are `null` with a reason, never `0` or `false`; truncated lists say so;
paths are given both as display text and in a lossless form. Golden files in the repo are decoded by
both the Rust tests and the Swift tests, so the Mac app's later switch can't drift.

## Repository, tests and releases
- `cli/` folder of this repository, a Cargo project; the Mac app's build is unchanged.
- Policy tests use fake folders, fake histories and a fake Trash, on Ubuntu, Windows and macOS in
  the GitHub checks.
- **Native Trash tests block every release**: on throwaway folders in a disposable account or VM,
  per system: move to the real Trash and put back, duplicate names, a second volume, a volume with
  no usable Trash (must refuse), locked files, junctions and symlinks, long paths, a case-sensitive
  folder, an interrupted removal (journal recovery), and a check that file contents and git state
  come back exactly. Windows is tested both in a desktop session and over SSH. Tests never empty a
  shared Trash.
- Releases: `cli-v<version>` tags from `cli-v0.1.0`, one file per system and architecture with
  SHA-256 sums and GitHub's build attestation, so a download can be checked against the workflow
  that built it. Unsigned at first; the README explains SmartScreen and Gatekeeper. Code signing is
  planned before removal is promoted beyond early users.

## Order of work
1. `scan` and `conversation` with the hardened git runner, path layer and protected-data rules;
   released on its own (read-only).
2. Trash layer per system, journal and history, `trash`/`propose`/`apply`; released only after the
   native Trash tests pass on all three systems.
3. `review`.

## Testing on the user's machines
The user's Ubuntu 26.04 server and Windows 11 PC run builds made by the GitHub checks (no Rust
toolchain on them). Each gets a standard account without admin rights (`aftersweep-dev`), reached
over SSH with this Mac's existing key; the user does the admin steps (SSH server, Git for Windows).
Work happens only in that account's test folder with fake repositories and histories. Trying the
tool on the user's real leftovers is done only with the user's OK, and only `scan` until they say
otherwise.

## Left to the builder
- Argument parsing and JSON crates; structure of the Rust modules.
- Exact `scan` layout, as long as it shows the fields in Goals and the protected data section.
- Exact wording of prompts and messages.

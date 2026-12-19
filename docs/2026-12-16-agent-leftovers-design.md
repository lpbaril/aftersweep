# Aftersweep: Agent Leftovers (design)

Builds on the "Ask an agent" helper (`2026-12-16-agent-helper-design.md`): its launch script,
brief, `aftersweep-trash` helper, Claude Code deny rules and cleanup history are reused as they are
unless this document says otherwise.

## Why
The user runs several coding agents (Codex, Claude Code, bb, Gemini CLI, Cursor Agent) in parallel.
They finish tasks but don't clean up. Measured on this Mac on 2026-12-16:

- `~/GitHub/work-repo`: 60 git worktrees, about 43 GB (47 in `.codex-worktrees`, 13 in
  `.worktrees`), some from June. 46 are on `codex/…` branches; 14 are detached (e.g.
  `review-pr-761`), and 11 of those hold 2–7 commits no local branch reaches. Most of the size is ignored build
  output and `node_modules` (one Tauri worktree is 5 GB).
- `~/tkt155-w20261208-d25` (3.4 GB), `~/tkt262-w20261208-d25-checkout`, `~/tkt262-uv-w20261208-d25`:
  task scratch folders for Live Caption Studio tickets, created by an agent (bb marker files
  `.bb-env-*.sh`) on Dec 8 and never touched again.
- Right next to them, `~/eval-data` (6.8 GB) looks just as disposable but is the project's
  designated store for private recordings and signed consent forms (named in its `.gitignore`,
  `docs/evaluation.md` and `eval/GUIDELINES.md`). Possibly the only copy.

The user's idea: Aftersweep finds what agents probably left behind, and instead of judging it
itself, opens the agent that made it ("the author") in Terminal to confirm what is stale and clean
up through Aftersweep's Trash-first helper, so nothing important is lost.

## Goals
- Find agent leftovers and show them grouped by project, with size, age, branch and author,
  before any agent is opened.
- One click per project opens a briefed agent session that reviews every leftover of that project,
  shows a keep/remove table, and removes only what the user approves.
- Point the agent (and the user) at the original conversation behind each item when one can be
  found, so unclear items can be checked against what the task actually was.
- Every removal is Trash-first, recorded in the cleanup history with a way back.

## Non-goals
- Agents' own data (`~/.codex` 2.3 GB, `~/.gemini` 7.5 GB, Claude's `vm_bundles` 6.9 GB, session
  histories). These histories are how Aftersweep finds authors; the section may show their sizes as
  information only, never as cleanup candidates.
- Docker and iOS simulators: already covered by Cleanup.
- Cleaning git branches. Branches cost almost no space and are what makes a removed worktree
  recoverable.

## Anti-goals (a failure even if it "works")
- Deleting project data such as `eval-data`.
- Losing uncommitted work.
- Aftersweep removing or pre-selecting anything in this section by itself: it measures, labels and
  hands over; the agent proposes; the user approves.
- Pushing anything to GitHub or any remote (it publishes code off the Mac and can start dozens of
  CI runs).
- Editing the user's agent configuration files (decided in the earlier design, still holds).

## Approaches (user picked A)
- **A. Aftersweep finds everything, the agent only judges (chosen).** Aftersweep's own scanner finds
  candidates, measures them, reads git state and looks up the author by searching agent histories
  for the folder's path. The list is visible before any agent opens and the brief arrives with
  the facts gathered. If an agent changes its storage format, the lookup finds nothing and the item
  shows "no conversation found" instead of failing.
- B. Aftersweep lists folders, the agent finds the authors: less to maintain, but Aftersweep can't say
  which agent to ask, and every review spends time and tokens on detective work.
- C. An agent scans the Mac from scratch: rejected, slow and costly, and nothing is visible until it
  ends, against Aftersweep's "see everything first" principle.

Session grouping (user picked "mix of both"): one agent session per project, and its brief lists
the original conversation behind each item so the agent can read it when an item is unclear.
The user can also open an item's original conversation directly (see "What the user sees").

## What the user sees
A new sidebar section, **Agent Leftovers**, after Cleanup:

```
Agent Leftovers                                   Scan

work-repo            43 GB · 60 items      [Ask Codex to Review…]
  .codex-worktrees/fix-twenty-import-500   720 MB  codex/fix-twenty-import-500 · Jun 19 · Codex conversation
  .worktrees/tray-icon-contrast            3.9 GB  codex/tray-icon-contrast   · Jun 7  · Codex conversation
  …
Home folder            3.5 GB · 3 items      [Ask an Agent to Review…]
  tkt155-w20261208-d25                     3.4 GB  bb files · Dec 8 · no conversation found
  …
Project data, kept      6.8 GB
  eval-data          named in caption-app/.gitignore and docs
```

- Groups are sorted by size. No checkboxes: this section has nothing to select.
- Each item's line shows path, size, last change, branch (worktrees), what's inside that matters
  ("2 uncommitted files", "3 commits not on GitHub"), and the author if found.
- Right-click on an item: Show in Finder, Copy Path, **Open Original Conversation** (when found:
  opens Terminal with e.g. `codex resume <id>`, no prompt sent), Ask an Agent About This… (the
  existing per-item helper).
- The group button names the agent Aftersweep will open; a small menu next to it lets the user pick
  another installed agent first.
- When the user comes back to Aftersweep, the section rescans (same as the existing helper).

## What counts as a leftover
Three kinds. A path is a candidate only if Aftersweep's detector says so; the same detector is
reused by the helper at removal time (see Safety).

1. **Linked git worktrees.** Any folder whose `.git` is a file pointing into
   `<repo>/.git/worktrees/…`, found via `git worktree list --porcelain` for each repository under
   the scan roots, plus orphan folders in `.worktrees`, `.codex-worktrees`, `.claude/worktrees`
   that git no longer lists. The main checkout is never a candidate. *(Builder's call)* A worktree
   is shown but marked "in use" (and refused by the helper) when a running process has its working
   folder inside it (`lsof`) or a file in it changed in the last 24 hours: agents run in parallel.
2. **Agent task folders.** Top-level, non-hidden folders in the home folder (and in the scan roots)
   that are not git repositories' main checkouts and either:
   - have a name with a ticket-like token and a date stamp (e.g. `tkt155-w20261208-d25`:
     letters+digits, and `20261208` or `2026-12-08`), or
   - contain agent marker files (`.bb-env-setup.sh` / `.bb-env-common.sh`, a Codex or Claude
     worktree marker),
   and have not changed for 7 days. *(Builder's call)* A task folder may itself be a standalone
   git clone (`~/tkt262-w20261208-d25-checkout` is one, detached); it is still a task folder, not a
   scan root, but is removed with the clone rule below.
3. **Regenerable output in idle projects.** Inside main checkouts not changed for 30 days:
   `node_modules`, `target`, `.next`, `dist`, `build`, `.venv`, only when git reports them as
   ignored (`git check-ignore`).

**Scan roots:** the home folder's top level, plus every top-level home folder that contains a git
repository within two levels (on this Mac that finds `~/GitHub`). Hidden folders and `~/Library`
are skipped.

## Protected project data
Before listing anything, Aftersweep reads each project's `.gitignore`, `README*`, `AGENTS.md`,
`CLAUDE.md` and `docs/` + `eval/` Markdown files (text only, size-capped) and collects every path
they name under the home folder (`~/…` or absolute). Any candidate that is, or is inside, one of
those paths is moved to "Project data, kept", left out of every brief, and refused by the helper.

## Finding the author
For each candidate, Aftersweep searches agent histories for the candidate's absolute path as plain
text (no parsing of agents' private formats):

| Agent | Where | Conversation id |
|---|---|---|
| Codex | `~/.codex/state_*.sqlite`, `~/.codex/thread_history_*.sqlite`, `~/.codex/archived_sessions/*` | the thread/session UUID found near the match; resumable with `codex resume <id>` |
| Claude Code | `~/.claude/projects/*/*.jsonl` | the file name (session id); resumable with `claude --resume <id>` |
| bb | `bb thread search <path>` when the bb server is running | thread id; resumable with `bb thread open <id>` |
| others | Gemini, Cursor Agent, OpenCode data folders | best effort; "no conversation found" is fine |

Markers count too: `codex/` branch prefix or `.codex-worktrees` → Codex; `.claude/worktrees` →
Claude Code; `.bb-env-*` → bb. A marker gives the author without a conversation.

The search runs in the background after the list is shown and fills authors in as it finds them.
It never sends anything off the Mac.

**Which agent a project's button opens:** the installed agent that authored most of that project's
items. bb is a manager rather than a Terminal agent, so bb-authored items fall back to the agent
chosen in Settings (default Claude Code), with the bb thread ids in the brief.

## The review session
Same launch mechanism as the existing helper (brief file + `.command` script opened in Terminal,
started in the project's folder). New purpose `leftoverReview`. The brief contains:

- The rules (existing ones, plus: never delete branches, never push, never use `git worktree
  remove`, `git clean`, `git reset --hard` or `git branch -d/-D`; remove only with
  `aftersweep-trash`).
- One row per item: path, size, kind, last change, branch, head commit, commits not on any remote,
  uncommitted/new files that aren't ignored (names only, capped), author and conversation id with
  the command to read it.
- What to check: whether the branch's PR was merged or closed (`gh pr list --head <branch>
  --state all` when `gh` is available and logged in), whether anything references the folder,
  what the original conversation says when an item is unclear.
- The worktree rule below, verbatim.
- The ask: show a keep/remove table with a one-line reason each, wait for the user's OK (they may
  edit it), then remove, then summarise space freed and anything kept.

## Worktree rule (decided with the user)
| What's in the worktree | What happens |
|---|---|
| Committed work, pushed or not | May be removed: commits live in the main repository and stay on the kept branch. History notes e.g. "3 commits not on GitHub, branch kept: `codex/…`". |
| Ignored files (node_modules, build output, caches) | May be removed: a reinstall or rebuild brings them back. |
| Uncommitted changes or new files that aren't ignored | Kept by default. The agent lists them and asks. If the user says remove, the helper first saves them (below), then removes the worktree. |
| Detached worktree with commits no branch reaches | *(Builder's call)* May be removed: the helper first creates a local branch `aftersweep/kept/<folder-name>` at its head commit (local only, never pushed), so the commits stay reachable like any other kept branch. |

Ignored output inside a worktree or task folder that is **kept** (e.g. its `node_modules`,
`target`) may still be removed on its own: it falls under the "ignored files" row. The helper
accepts such subfolders when git reports them as ignored.

Caveat stated in the brief and in each history entry: kept branches live only in that project's
folder; if the whole clone is deleted, commits that were never pushed go with it.

## Helper changes (`aftersweep-trash`)
- **Safety:** a path outside today's allow-list is accepted only if Aftersweep's leftover detector,
  run again at removal time, classifies it as a candidate and it is not protected project data.
  The helper does not trust any file the agent could edit.
- **New option `--worktree`:** for a linked worktree. The helper:
  1. reads branch, head commit, unpushed commit count and `git status --porcelain` (non-ignored);
  2. refuses if there are uncommitted or new non-ignored files, unless `--save-changes` is given;
  3. with `--save-changes`: writes the tracked changes as a patch (`git diff HEAD --binary`) and
     copies new non-ignored files into `~/Library/Application Support/Aftersweep/History/saved/
     <date>-<folder-name>/`;
  4. for a detached head whose commits no branch reaches, creates the local branch
     `aftersweep/kept/<folder-name>`;
  5. moves the folder to the Trash, and moves only that worktree's own entry
     (`<main repo>/.git/worktrees/<id>`) to the Trash too. *(Builder's call)* It never runs
     `git worktree prune`, which would also drop other worktrees' stale entries;
  6. records the history entry with branch, head commit, unpushed count, saved-changes folder (if
     any) and the way back: `git -C <main repo> worktree add <path> <branch>` (plus "apply the
     saved patch" when one exists).
- **Clone rule** *(builder's call)*: a task folder that is a standalone clone is refused if it has
  commits not on any of its remotes, local branches not on a remote, stashes, or uncommitted
  non-ignored files, unless `--save-changes` is given; then the helper first writes
  `git bundle create <saved folder>/repo.bundle --all` plus the patch/copies above, and the history
  says how to restore from the bundle.
- Other task folders and regenerable output use the normal path mode.
- **Strict launch for reviews (decided with the user):** these review sessions start every agent
  in its strictest mode that still lets the user approve the helper. Nothing changes for the
  existing "Ask an agent" helper.
  - Claude Code: as today (`--settings` with the deny rules; it asks before commands).
  - Codex: `-s read-only -a on-request`. In the read-only sandbox any command that changes files,
    including `aftersweep-trash`, must ask the user to run outside the sandbox. (This Codex has no
    "ask before every command" policy; its values are `on-request` and `never`.)
  - Gemini CLI: `--approval-mode default` (prompts for approval); never `--yolo`.
  - Cursor Agent and OpenCode: their default prompting; never `--force`/`--yolo`/`--auto`.
  - Settings keeps labelling non-Claude agents "rules as instructions only", with a note that
    leftover reviews run them in their strict mode.
- Claude Code deny rules gain: `git worktree remove`, `git clean`, `git reset --hard`,
  `git branch -d`, `git branch -D`, `git push`.

## Cleanup history
Unchanged format. Owner: "<project> · <agent> conversation <id>" (or "<project> · unknown
author"). Recovery text: for worktrees the restore command above; for regenerable output
"reinstall/rebuild (e.g. `npm install`)"; for task folders "put back from the Trash".

## Testable pieces
- Detector: worktree, orphan worktree folder, main checkout (never), task-folder name patterns,
  marker files, the 7-day and 30-day rules, ignored vs non-ignored output folders.
- Protected data: a path named in `.gitignore` / docs is excluded and refused by the helper.
- Author lookup: path found in a fake Codex sqlite file / Claude jsonl; marker fallback; nothing found.
- Helper `--worktree`: refuses with uncommitted changes; `--save-changes` writes patch + copies;
  trashes and prunes; never touches the branch; history entry has the restore command.
- Brief: contains rules, rows, worktree rule, conversation commands; agent choice by majority.

## Left to the builder
- Exact UI layout within Aftersweep's existing style; progress display while scanning.
- Size caps and timeouts for history search and doc reading.
- Exact regex for ticket/date names, as long as the examples above match and ordinary folders like
  `Documents`, `GitHub`, `Movies` don't.
- How the brief tells each agent to read a conversation (e.g. `codex resume` is interactive, so the
  brief may suggest reading the session file instead).

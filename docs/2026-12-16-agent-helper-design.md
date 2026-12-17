# Aftersweep: "Ask an agent" helper (short design)

## Why
Aftersweep stops where judgment or a tool it can't drive is needed: Docker's 82 GB disk image,
leftovers flagged in orange ("changed recently", "same developer installed"), AI models, iOS
simulators. Today the user is left alone with a hint. The helper opens an AI agent CLI in Terminal,
already briefed, to (1) help decide whether something is safe to remove and (2) help run the
cleanup Aftersweep can't do itself.

## Goals
- One click from any "you decide" spot to a briefed agent in Terminal.
- The agent investigates (contents, logs, running processes, related apps), explains, and can
  clean up, Trash-first.
- Works with the agent CLIs installed here: Claude Code (default), Codex, Gemini CLI, OpenCode,
  Cursor Agent.

## Anti-goals
- Permanent deletion of files. Everything the agent removes goes to the Trash via `/usr/bin/trash`.
  Only exception: Docker's own cleanup commands (`docker system prune`, `docker image rm`, …),
  since Docker data lives in one disk image and can't be trashed.
- Any command running without the user's approval: never launch an agent with
  auto-approve or "bypass" flags.
- Aftersweep acting on the agent's verdict by itself: the user still decides.
- Sending file contents in the brief: it carries only paths, sizes, dates, kinds and Aftersweep's notes.
- Editing the user's agent configuration (`~/.claude/CLAUDE.md`, Codex `AGENTS.md`, …): the user
  decided against it. Agents outside Aftersweep learn about the history only when the user tells them.

## Approaches (user picked A)
- **A. Launch script opened in Terminal (chosen).** Aftersweep writes the brief to a file plus a
  small `.command` script, and opens the script with Terminal. Works with any agent, needs no
  extra macOS permission, and the brief stays inspectable on disk.
- B. Script Terminal via AppleScript: same result, but adds a "control Terminal" permission prompt
  and fragile quoting of long briefs.
- C. Terminal embedded in Aftersweep's window: most polished, but a third-party terminal component
  and ~3× the work; only worth it for constant use.

## What the user sees
- **Cleanup → Docker note:** "Ask an agent to help…"
- **Leftovers:** an "Ask an agent…" button on every group with an orange note; on all groups and
  items through the right-click menu.
- **Cleanup → AI models, iOS simulators:** the same button on the category; every item has it in
  its right-click menu.
- **Settings (⌘,):** which agent to use. Only installed agents are listed. Agents other than
  Claude Code are marked "rules given as instructions only". If none is installed, the buttons
  are disabled with a tooltip.
- After a session, Aftersweep rescans when it becomes active again (existing refresh, extended to the
  open scan), so trashed items disappear.

## Cleanup history (user's idea)
So a later agent session (or the user) can answer "why did we remove this, and how do I get it back?":
- **Every removal is recorded,** by Aftersweep (Uninstaller, Leftovers, Cleanup, Empty Trash) and by the
  agent: date, original path, size, owner (app name, bundle ID, version, or tool such as "npm cache"),
  reason, who removed it (Aftersweep / agent), and how to get it back ("rebuilt automatically",
  "reinstall <app> <version>", "put back from Trash until it's emptied").
- Stored in `~/Library/Application Support/Aftersweep/History/`: `history.md` (readable, newest first)
  and `history.jsonl` (one JSON record per line, for Aftersweep). Kept forever; briefs are kept too,
  and each agent-session entry links to its brief.
- **The agent removes only through `aftersweep-trash <path> --reason "…"`,** a small script Aftersweep
  puts in the agent's working folder. It refuses paths Aftersweep's safety rules refuse, moves the item
  with `/usr/bin/trash`, and appends the history entry, so nothing is removed without being logged.
  For Claude Code, plain `trash` is also denied so this helper is the only way.
- Emptying the Trash marks the affected entries "permanently deleted on <date>".
- Every brief tells the agent where the history is, so it can check past removals.
- Settings shows the history folder with "Show in Finder" and "Copy path", so the user can point any
  agent at it.

## The brief (my calls)
Markdown, written to `~/Library/Application Support/Aftersweep/Agent/brief-<timestamp>.md`:
1. Role: "You're helping the user free disk space on their Mac, launched from Aftersweep."
2. Rules: investigate freely (read-only commands); before any change, explain and ask; remove only
   with `./aftersweep-trash <path> --reason "…"`; never `rm`, `rmdir`, `unlink`, `find -delete`, `srm`; never touch
   `/System`, `com.apple.*` data, Keychains, iCloud folders; for Docker use Docker's own commands
   one at a time with approval; end with a short summary of what was trashed and how much was freed.
3. What Aftersweep found: per item path, size, last modified, kind, Aftersweep's note and why it was
   flagged (orphan / same developer installed / changed recently / advisory).
4. Context: installed apps from the same developer, running processes whose name matches.
5. Where the cleanup history is, and to check it when relevant.
6. The question: for a decision, "Is this safe to remove? If not, why, and what would you do
   instead?"; for Docker, "Help me reclaim this space: show what's using it, then clean up
   with my approval."

## Launch (my calls)
- Script `launch-<timestamp>.command` (mode 0700) in the same folder: `cd` there, then run the
  agent with the brief as its starting prompt:
  - Claude Code: `claude --settings '<json>' "$(cat brief.md)"`, where the settings JSON makes `rm`,
    `rmdir`, `unlink`, `srm`, `find … -delete` deny rules; normal per-command approval stays on.
  - Codex, Cursor Agent: positional prompt; Gemini: positional prompt (interactive);
    OpenCode: `--prompt`. Default approval modes, no bypass flags.
- Opened with `NSWorkspace.open(_:withApplicationAt: Terminal.app)`.
- Agent discovery: GUI apps don't get the shell PATH, so look in `~/.local/bin`, `/opt/homebrew/bin`,
  `/usr/local/bin`, `~/.opencode/bin`, `~/.bun/bin`, `~/.npm-global/bin`. The script itself runs in a
  login shell, so the agent gets the user's normal environment.
- Launch scripts are deleted after a day; briefs are kept with the history.

## Testable pieces (AftersweepCore)
- `AgentBrief.make(items:context:question:)`: contains every path and size, the rules, no file
  contents.
- `AgentLauncher.script(for:agent:briefURL:)`: correct command per agent, safe quoting of paths
  with spaces and quotes, Claude Code deny rules present, no bypass flags for any agent.
- `AgentCatalog.installed(searchDirs:)`: finds executables in a fake folder layout.
- `CleanupHistory`: appending writes both files; `markPermanentlyDeleted` updates entries;
  readable output lists the newest first.
- `aftersweep-trash`: trashes an allowed path and logs it; refuses a protected path and logs nothing.

## Left to the builder
Exact button styling and wording, how the brief is formatted beyond the sections above, and the
Settings window layout.

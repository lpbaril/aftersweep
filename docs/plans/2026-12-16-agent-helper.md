# Ask-an-agent helper + cleanup history: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Aftersweep records every removal in a permanent history, and can open a briefed AI agent CLI in Terminal that removes things only through a logging, Trash-first helper.

**Architecture:** All logic lives in `AftersweepCore` (history, agent catalog, brief, launcher, helper command), unit-tested with XCTest. The `Aftersweep` executable gains a command-line mode (`--agent-trash`) so the helper script reuses the same SafetyPolicy/Remover/CleanupHistory. The SwiftUI side adds buttons, a Settings scene and history logging in `AppState`.

**Tech Stack:** Swift 5 language mode (tools 5.10), SwiftUI, macOS 14+, XCTest. No new dependencies.

**Spec:** `docs/2026-12-16-agent-helper-design.md`

## Global Constraints
- Agents remove files only via `aftersweep-trash`; nothing in this feature calls `removeItem` on user data.
- Never pass auto-approve/bypass flags to any agent.
- Briefs contain paths, sizes, dates, kinds, notes; never file contents.
- Do not modify any agent configuration file outside Aftersweep's own folder.
- Support folder: `~/Library/Application Support/Aftersweep/` with `History/` (`history.jsonl`, `history.md`) and `Agent/` (briefs, `aftersweep-trash`, `claude-settings.json`, `launch-*.command`).
- Launch scripts are deleted after 1 day; briefs and history are kept.

## Review Focus
1. Paths with spaces, quotes or `$` (the support folder itself has a space): launch script and helper must quote correctly. Test in Task 3.
2. Helper given a protected path (`/System/...`, `~/Library/Keychains/...`, a path with `..`): refused, nothing trashed, nothing logged, non-zero exit. Test in Task 2.
3. Two removals with the same file name: the history must record the real name the Trash gave it, so reconcile doesn't mislabel. Test in Task 1.
4. A corrupt or partially written line in `history.jsonl`: load skips it and appends still work. Test in Task 1.
5. An item put back from the Trash must show as "restored", not "permanently deleted", after reconcile. Test in Task 1.

---

### Task 1: Cleanup history

**Files:** Create `Sources/AftersweepCore/CleanupHistory.swift`; modify `Sources/AftersweepCore/Remover.swift` (record trash locations), `Sources/AftersweepCore/Models.swift` (Layout helpers). Test `Tests/AftersweepCoreTests/HistoryTests.swift`.

**Interfaces (produces):**
- `Layout.supportFolder: URL` (= `user("Application Support/Aftersweep")`), `Layout.historyFolder`, `Layout.agentFolder`.
- `RemovalResult.trashLocations: [String: URL]` (item id → where it landed in the Trash).
- `public struct HistoryEntry: Codable, Sendable, Equatable { id: UUID; date: Date; path: String; size: Int64; owner: String; reason: String; removedBy: String /* "Aftersweep" | "agent" */; recovery: String; trashPath: String?; status: Status; statusDate: Date?; brief: String? }` with `enum Status: String, Codable { inTrash, restored, deleted, record }` (`record` = logged action that wasn't a file move, e.g. a Docker command).
- `public struct CleanupHistory { init(folder: URL); func append(_ entries: [HistoryEntry]) throws; func load() -> [HistoryEntry]; func reconcile(now: Date) throws -> Int; func markdown(_ entries: [HistoryEntry]) -> String }`.
- `public enum HistoryDescriber { static func entries(for result: RemovalResult, owner: (FoundItem) -> String, reason: (FoundItem) -> String, recovery: (FoundItem) -> String, removedBy: String, brief: String?, now: Date) -> [HistoryEntry] }`.

- [ ] Tests: `testAppendWritesJSONLAndMarkdownNewestFirst`; `testLoadSkipsCorruptLine` (write `{"bad` then append, load returns only valid entries); `testReconcileMarksDeletedAndRestored` (entry A: trash file gone + original gone → `.deleted`; entry B: trash file gone + original back → `.restored`; entry C: trash file present → stays `.inTrash`); `testRemoverRecordsRenamedTrashLocation` (trash two files both named `x.txt`; both `trashLocations` exist and differ).
- [ ] Implement. `append` adds lines to the JSONL, then rewrites `history.md` from `load()`. `reconcile` rewrites the JSONL atomically. Markdown has a header explaining what the file is, then one section per day (newest first) and one bullet per entry: path, size, owner, reason, how to get it back, status.
- [ ] Run `swift test`. Expected: all pass.

### Task 2: Helper command (`aftersweep-trash`)

**Files:** Create `Sources/AftersweepCore/AgentTrashCommand.swift`; create `Sources/Aftersweep/Main.swift` (new `@main` entry); modify `Sources/Aftersweep/AftersweepApp.swift` (drop `@main`). Test `Tests/AftersweepCoreTests/AgentTrashCommandTests.swift`.

**Interfaces:**
- `public struct AgentTrashCommand { init(layout: Layout, policy: SafetyPolicy, allowAdmin: Bool); func run(_ args: [String], now: Date) -> (status: Int32, output: String) }`.
- Arguments: `<path>... --reason "<why>" [--brief <file>]` trashes paths; `--record "<what was done>" --reason "<why>" [--size <bytes>]` logs a non-file action (status `.record`). `--reason` is required; `--help` prints usage. Relative paths resolve against the current directory.
- Exit status 0 when everything succeeded, 1 when anything was refused or failed, 2 for a usage error.
- `Main.swift`: if `CommandLine.arguments.dropFirst().first == "--agent-trash"`, run the command with the remaining arguments, print the output, `exit(status)`; otherwise `AftersweepApp.main()`.

- [ ] Tests: `testTrashesAllowedPathAndLogs` (file under `~/Library/Caches/Foo`: moved, 1 entry with `removedBy == "agent"`, reason kept); `testRefusesProtectedPathAndLogsNothing` (`~/Library/Keychains/x` and `<cache>/../Keychains/x`: status 1, still exists, history empty); `testRecordLogsWithoutTouchingFiles`; `testMissingReasonIsUsageError` (status 2).
- [ ] Implement: owner = app name + version for `.app` bundles, otherwise `Matcher.groupKey`; recovery = "Put back from the Trash (Finder › Trash › Put Back) until the Trash is emptied", plus "or reinstall <name> <version>" for apps.
- [ ] Run `swift test`. Expected: all pass.

### Task 3: Agent catalog, brief and launcher

**Files:** Create `Sources/AftersweepCore/Agent.swift`. Test `Tests/AftersweepCoreTests/AgentTests.swift`.

**Interfaces:**
- `public enum AgentKind: String, CaseIterable, Codable, Sendable { case claude, codex, gemini, opencode, cursor }` with `displayName` ("Claude Code", "Codex", "Gemini CLI", "OpenCode", "Cursor Agent"), `binary` ("claude", "codex", "gemini", "opencode", "cursor-agent"), `usesSettingsFile` (only `.claude`).
- `public struct InstalledAgent: Hashable, Sendable { kind: AgentKind; executable: URL }`; `public enum AgentCatalog { static func searchDirs(home: URL) -> [URL]; static func installed(searchDirs: [URL]) -> [InstalledAgent] }` (dirs: `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`, `~/.opencode/bin`, `~/.bun/bin`, `~/.npm-global/bin`, `~/.claude/local`; first executable match per kind wins).
- `public struct AgentRequest: Sendable { enum Purpose { case decide, dockerCleanup }; title: String; purpose: Purpose; items: [FoundItem]; flags: [String]; relatedApps: [String]; runningProcesses: [String]; extra: String? }`.
- `public enum AgentBrief { static func markdown(_ r: AgentRequest, historyFolder: URL, helper: URL) -> String }`. Sections: role, rules (from the spec's brief section, with `./aftersweep-trash <path> --reason "…"` and `--record` for Docker), what Aftersweep found (path, size, last modified, kind, note per item, plus flags), context, history location, question.
- `public enum AgentLauncher { static let claudeDenyRules: [String]; static func shellCommand(agent: InstalledAgent, briefFile: URL, settingsFile: URL) -> String; static func prepare(_ r: AgentRequest, agent: InstalledAgent, layout: Layout, appExecutable: URL, now: Date) throws -> URL /* the .command file */; static func removeOldLaunchScripts(in folder: URL, now: Date) }`.
- Claude deny rules: `Bash(rm:*)`, `Bash(rmdir:*)`, `Bash(unlink:*)`, `Bash(srm:*)`, `Bash(trash:*)`, `Bash(/usr/bin/trash:*)`, `Bash(sudo:*)`, `Bash(find * -delete*)`, `Bash(find * -exec rm*)`.
- Commands: claude `<exe> --settings <settings> "$(cat <brief>)"`; codex / gemini / cursor `<exe> "$(cat <brief>)"`; opencode `<exe> --prompt "$(cat <brief>)"`. All paths go through `shellQuote`. The `.command` file is `#!/bin/zsh -l`, `cd <agent folder>`, prints one line naming the brief file, then the command; mode 0700.

- [ ] Tests: `testCatalogFindsExecutablesOnly` (fake dirs: executable `claude`, non-executable `codex` → only Claude); `testBriefListsItemsRulesAndHistory` (contains each path, formatted size, `aftersweep-trash`, history path, "never" + `rm`; contains no file content written into a fake item); `testClaudeCommandHasDenySettingsAndNoBypass`; `testCommandsQuotePathsWithSpacesAndQuotes` (brief at `/tmp/a b/it's.md` → `'it'\''s'` form); `testNoBypassFlagsForAnyAgent` (no `--dangerously`, `--yolo`, `bypass`, `--full-auto`, `-y ` in any command); `testPrepareWritesExecutableScriptHelperAndSettings`; `testOldLaunchScriptsRemovedBriefsKept`.
- [ ] Implement.
- [ ] Run `swift test`. Expected: all pass.

### Task 4: App integration

**Files:** Create `Sources/Aftersweep/AgentSupport.swift` (AppState extension + `AskAgentButton`), `Sources/Aftersweep/SettingsView.swift`; modify `AppState.swift`, `Components.swift`, `LeftoversView.swift`, `CleanupView.swift`, `UninstallerView.swift` (owner info only), `AftersweepApp.swift`.

- [ ] `AppState`:
  - `agents: [InstalledAgent]` loaded at init.
  - `agentKind` stored in UserDefaults key `agentKind`; defaults to Claude Code if installed, else the first agent found.
  - `askAgent(_ r: AgentRequest)`: prepare, then open with `/System/Applications/Utilities/Terminal.app`; failures show an error banner.
  - `pendingAgentSession` flag: when the app becomes active and the flag is set, rescan whichever scans have run (leftovers/cleanup), refresh the uninstaller, and clear the flag.
  - Builders: `request(forGroup:)`, `request(forItem:)`, `request(forCategory:)`, `dockerRequest(_:)`, which fill in related installed apps (same `Matcher.groupKey` / company) and running processes (`NSWorkspace.runningApplications` names containing the group key).
- [ ] History logging:
  - `remove(_:)` takes a describer and appends entries for `result.removed` to `CleanupHistory(folder: layout.historyFolder)`.
  - Uninstaller: owner "App name version (bundle id)", reason "Uninstalled <app>", recovery "Reinstall <app> <version>".
  - Leftovers: owner = group title, reason = "Leftover: <relation text>", recovery "Put back from the Trash until emptied".
  - Cleanup: owner = item kind, reason = category title, recovery "Rebuilt automatically when needed" for caches/logs/dev/toolcache, "Download it again" for models, otherwise put back from the Trash.
  - `emptyTrash()` and `refreshStatus()` call `reconcile`.
- [ ] UI:
  - `ItemRow` gets an optional `askAgent: (() -> Void)?`, shown as an "Ask an Agent About This…" context-menu entry.
  - Leftovers: an "Ask an agent…" button on groups with an orange flag, and a context-menu entry on every group label.
  - Cleanup: the button in the Docker advisory ("Ask an agent to help…") and on the AI models category label; context menus on all items.
  - Buttons are disabled with the tooltip "No AI agent command-line tool found" when `agents` is empty.
- [ ] `Settings` scene (⌘,):
  - Agent picker listing installed agents; non-Claude ones show "Rules are given as instructions only".
  - Cleanup history folder path with "Show in Finder", "Copy Path" and "Open History".
- [ ] Build: `swift build` with no errors.

### Task 5: Verify and install
- [ ] Run `swift test`. Expected: all tests pass.
- [ ] Run `./build.sh --install`. Expected: "Installed to /Applications/Aftersweep.app".
- [ ] Run `/Applications/Aftersweep.app/Contents/MacOS/Aftersweep --agent-trash --help`. Expected: usage text, exit 0.
- [ ] In the app: Leftovers scan, then "Ask an agent…" on one orange group. Expected: Terminal opens with Claude Code and the brief. I'll stop the session there without approving any command.
- [ ] Check Settings opens and lists the agents.

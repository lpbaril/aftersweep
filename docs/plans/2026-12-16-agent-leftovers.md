# Agent Leftovers: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Aftersweep finds what coding agents left behind (worktrees, task folders, build output in idle projects), shows it grouped by project with its author, and opens a strictly-launched agent per project that removes only what the user approves, through the Trash-first helper.

**Architecture:** Detection, project-data protection, author lookup, removal rules and the brief all live in `AftersweepCore` and are unit-tested with XCTest against throwaway git repositories made in a temp folder (real `/usr/bin/git`). The helper (`Aftersweep --agent-trash`) reuses the same detector at removal time, so it trusts nothing the agent can edit. The SwiftUI side adds one sidebar section and reuses the existing launch mechanism.

**Tech Stack:** Swift 5 language mode (tools 5.10), SwiftUI, macOS 14+, XCTest, `/usr/bin/git`, `/usr/sbin/lsof`. No new dependencies.

**Spec:** `docs/2026-12-16-agent-leftovers-design.md` (builds on `docs/2026-12-16-agent-helper-design.md`).

## Global Constraints
- Nothing in this feature deletes permanently. Files go to the Trash through `Remover`/its `trashMover`; git refs are only ever **added** (`aftersweep/kept/<folder-name>`), never deleted or moved.
- Never run `git push`, `git worktree prune`, `git worktree remove`, `git clean`, `git reset --hard`, `git branch -d/-D`, `git gc`.
- Aftersweep never pre-selects or removes anything in this section by itself; only the helper removes, when an agent calls it.
- Briefs contain paths, sizes, dates, branch/commit facts and file names; never file contents.
- Do not modify agent configuration files. Read agent histories only; never write to them.
- Thresholds: task folders idle ≥ 7 days; regenerable output only in main checkouts idle ≥ 30 days; a worktree changed in the last 24 h or with a process working inside it is "in use".
- Regenerable folder names: `node_modules`, `target`, `.next`, `dist`, `build`, `.venv`, and only when `git check-ignore` says they are ignored.
- Saved changes go to `~/Library/Application Support/Aftersweep/History/saved/<yyyy-MM-dd-HHmmss>-<folder-name>/`.
- Agent histories excluded from cleanup: `~/.codex`, `~/.claude`, `~/.gemini`, `~/.cursor`, `~/.opencode`, `~/.local/share/opencode`, `~/.bb`.

## Review Focus
1. A worktree path with spaces or quotes (`~/GitHub/my app/.worktrees/x y`): git commands, the saved folder and the restore command must quote correctly. Test in Task 4.
2. The same worktree removed twice, or a stale worktree whose folder is already gone: helper reports it clearly, creates no duplicate `aftersweep/kept/...` branch error, and logs nothing for the missing folder. Test in Task 4.
3. A home folder with a date but no ticket (`Screenshots 2026-12-08`) or a ticket but no date (`tkt-archive`): never a task folder. Test in Task 1.
4. A protected path written with a placeholder (`~/eval-data/<recording-id>/`) or as an absolute `/Users/<me>/…` path: still protects `~/eval-data`. Test in Task 2.
5. Very large agent history files (hundreds of MB): author lookup stays bounded and never loads a whole file in memory. Test in Task 3.

---

### Task 1: Git runner and leftover detector

**Files:** Create `Sources/AftersweepCore/Git.swift`, `Sources/AftersweepCore/AgentLeftovers.swift`. Test `Tests/AftersweepCoreTests/AgentLeftoverDetectorTests.swift`; add `FakeMac.gitRepo(_:)`, `FakeMac.git(_:in:)` and `FakeMac.age(_:days:)` (sets mtimes recursively) to `TestSupport.swift`.

**Interfaces (produces):**
- `public struct GitRunner: Sendable { init(executable: URL = /usr/bin/git); func run(_ args: [String], in dir: URL) -> (status: Int32, out: String, err: String) }`. Always passes `--no-optional-locks`; sets `GIT_TERMINAL_PROMPT=0`.
- `public struct AgentLeftover: Identifiable, Hashable, Sendable` with `id` (path), `url`, `size`, `lastModified`, `kind: Kind`, `project: URL?` (main checkout, nil for loose home folders), `branch: String?`, `head: String?`, `detached: Bool`, `unpushedCommits: Int`, `dirtyFiles: [String]` (non-ignored, max 20 names), `inUse: Bool`, `markers: Set<AgentKindTag>`, `author: LeftoverAuthor?` (filled by Task 3).
  - `enum Kind: String, Sendable { case worktree, orphanWorktree, taskFolder, taskClone, regenerable }`
  - `enum AgentKindTag: String, Sendable { case codex, claude, bb }`
- `public struct AgentLeftoverGroup: Identifiable, Sendable { title: String; project: URL?; items: [AgentLeftover]; var size: Int64 }`.
- `public struct ProtectedData: Hashable, Sendable { url: URL; size: Int64; namedIn: [String] }` (filled by Task 2).
- `public struct AgentLeftoverScan: Sendable { groups: [AgentLeftoverGroup]; protected: [ProtectedData] }`.
- `public struct AgentLeftoverDetector { init(layout: Layout, git: GitRunner = .init(), now: Date = Date(), processDirectories: @escaping () -> [String] = AgentLeftoverDetector.liveProcessDirectories); func scanRoots() -> [URL]; func scan() -> AgentLeftoverScan; func classify(_ url: URL) -> AgentLeftover?; static func liveProcessDirectories() -> [String] }`.
  - `liveProcessDirectories` = cwd of every process from `lsof -a -d cwd -Fn` (lines starting `n`).
  - `classify` is what the helper reuses: returns the item if and only if `scan()` would list it. It may skip the size measurement.

- [ ] Tests:
  - `testLinkedWorktreeIsFoundWithBranchAndUnpushedCount`: repo with remote-less branch commits; `git worktree add ../wt -b codex/x`; 2 commits in wt. Expect kind `.worktree`, `branch == "codex/x"`, `unpushedCommits == 2`, `markers == [.codex]`, `project` = main checkout.
  - `testDetachedWorktreeIsMarkedDetached`: `git worktree add --detach`. Expect `detached == true`, `branch == nil`.
  - `testMainCheckoutIsNeverACandidate`: `classify(mainRepo) == nil`.
  - `testOrphanFolderInWorktreesDirIsFound`: plain folder `.codex-worktrees/old` that git doesn't list. Expect `.orphanWorktree`.
  - `testWorktreeChangedTodayOrWithProcessInsideIsInUse`: two cases. One worktree is aged 2 days with `processDirectories` returning a path inside it. The other is changed now. Both expect `inUse == true`. A third, aged 2 days with no process inside, expects `false`.
  - `testTaskFolderNamePatterns`: in `home`, aged 8 days. Matches: `tkt155-w20261208-d25`, `tkt262-uv-w20261208-d25`, `abc12-2026-12-08`. No match: `Screenshots 2026-12-08`, `tkt-archive`, `eval-data`, `Documents`, `GitHub`, `Movies`, `w20261208`.
  - `testTaskFolderWithBbMarkerAndNoPatternMatches`: folder `scratch` containing `.bb-env-setup.sh`, aged 8 days. Expect `.taskFolder` with `markers == [.bb]`.
  - `testTaskFolderYoungerThan7DaysIsSkipped`.
  - `testTaskFolderThatIsACloneIsTaskClone`: `tkt262-w20261208-d25-checkout` containing a `.git` directory. Expect `.taskClone`, not a scan root.
  - `testIgnoredOutputInIdleMainCheckout`: repo whose `.gitignore` has `node_modules/`, aged 31 days, with `node_modules` present. Expect `.regenerable`. The same repo aged 10 days expects nothing. A non-ignored `build/` expects nothing.
  - `testScanRootsIncludeFoldersHoldingRepos`: `home/GitHub/p/.git` makes `home/GitHub` a root. `home/Music` isn't one.
  - `testAgentHistoryFoldersAreNeverCandidates`: `home/.codex`, `home/.bb` never appear.
- [ ] Run `swift test --filter AgentLeftoverDetectorTests`. Expected: fails to compile (types missing).
- [ ] Implement.
  - Worktrees come from `git worktree list --porcelain` per repository found under the scan roots, at most 2 levels deep, plus each repo's `.worktrees`, `.codex-worktrees` and `.claude/worktrees` children that are not listed.
  - Markers: `.codex` comes from the `codex/` branch prefix or a `.codex-worktrees` parent; `.claude` from a `.claude/worktrees` parent; `.bb` from `.bb-env-*.sh` files at the item's top level.
  - Unpushed commits: `rev-list --count HEAD --not --remotes`. Dirty files: `status --porcelain`.
  - Task-folder name rule: the name contains a ticket token `[A-Za-z]{2,}\d{1,5}` (not followed by a digit), and also a date `20\d{6}` or `20\d{2}-\d{2}-\d{2}`.
  - Home top level skips hidden folders and the standard folders `Applications Desktop Documents Downloads Library Movies Music Pictures Public`.
  - Groups: one per `project`, plus "Home folder" for nil, sorted by size.
- [ ] Run `swift test`. Expected: all pass.

### Task 2: Protected project data

**Files:** Create `Sources/AftersweepCore/ProjectDataGuard.swift`; modify `AgentLeftovers.swift` (`scan()` moves protected items into `AgentLeftoverScan.protected`; `classify` returns nil for them). Test `Tests/AftersweepCoreTests/ProjectDataGuardTests.swift`.

**Interfaces (produces):** `public struct ProjectDataGuard { init(home: URL); func protectedPaths(projects: [URL]) -> [URL: [String]] /* protected path → files that name it, relative to their project */; func isProtected(_ url: URL, in table: [URL: [String]]) -> Bool }`.
- **Files read:** for each project, `.gitignore`, `README*`, `AGENTS.md`, `CLAUDE.md`, `docs/**/*.md`, `eval/**/*.md`, and `*.toml` directly in `eval/`. At most 200 files per project and 512 KB per file.
- **What a path is:** a `~/…` or `<home>/…` token. Its first component containing `<`, `{` or `*` ends it. Only paths at least one level below home count; bare `~` doesn't.

- [ ] Tests:
  - `testGitignoreCommentAndDocsProtectEvalData`: `.gitignore` contains `# … (~/eval-data/), never …`, and a doc contains `` `~/eval-data/<recording-id>/` `` and `<home>/eval-data/names.txt`. Expect the table key `home/eval-data` with both file names.
  - `testProtectedTaskFolderMovesToProtected`: a folder named like a task (`tkt99-w20261208-data`, aged 8 days) that a project doc names. Expect it in `scan().protected`, not in groups, and `classify == nil`.
  - `testBareHomeIsNotProtected`: the text `~/` alone or `~` protects nothing.
- [ ] Run `swift test --filter ProjectDataGuardTests`. Expected: FAIL before implementing.
- [ ] Implement, then run `swift test`. Expected: all pass.

### Task 3: Finding the author

**Files:** Create `Sources/AftersweepCore/LeftoverAuthors.swift`. Test `Tests/AftersweepCoreTests/LeftoverAuthorTests.swift`.

**Interfaces (produces):**
- `public struct LeftoverAuthor: Hashable, Sendable { agent: AgentKindTag?; agentName: String; conversationID: String?; openCommand: String? }`, for example `codex resume <id>`, `claude --resume <id>`, or `bb thread open <id>`.
- `public struct AgentHistorySources: Sendable { codexFiles: [URL]; claudeProjects: URL; bbSearch: (@Sendable (String) -> String?)?; static func live(home: URL) -> AgentHistorySources }`.
  - `codexFiles`: `~/.codex/state_*.sqlite`, `~/.codex/thread_history_*.sqlite` and `~/.codex/archived_sessions/*`.
  - `bbSearch` runs `bb thread search <path>` and returns the first thread id, or nil when the bb server isn't running.
- `public struct LeftoverAuthorFinder { init(sources: AgentHistorySources, maxBytesPerFile: Int = 256 << 20); func author(for item: AgentLeftover) -> LeftoverAuthor? }`.
- `extension AgentLeftoverGroup { func suggestedAgent(installed: [InstalledAgent], fallback: AgentKind) -> InstalledAgent? }`: the installed agent that authored the most items. `bb` doesn't count. Ties and no authors fall back to `fallback`.

- [ ] Tests:
  - `testCodexConversationFoundNearPath`: a fake `state_5.sqlite` file holds bytes `…"cwd":"<path>"…019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e6…`. Expect `agent == .codex`, that id, and `openCommand == "codex resume 019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e6"`.
  - `testClaudeSessionIsTheFileName`: `claudeProjects/-x/abc-123.jsonl` containing the path. Expect `conversationID == "abc-123"` and `openCommand == "claude --resume abc-123"`.
  - `testMarkerOnlyGivesAuthorWithoutConversation`: no histories, item markers `[.bb]`. Expect `agentName == "bb"`, `conversationID == nil`.
  - `testNothingFoundGivesNil`.
  - `testHugeFileIsReadInChunksAndCapped`: a 300 MB sparse file with the path at byte 299 MB and `maxBytesPerFile` set to 1 MB. Expect nil, and the test finishes in under 2 s.
  - `testSuggestedAgentIsMajorityInstalled`: items 3×codex and 1×claude with both installed expect Codex; with only Claude installed, expect Claude; all bb expects the fallback.
- [ ] Run `swift test --filter LeftoverAuthorTests`. Expected: FAIL before implementing.
- [ ] Implement.
  - Search raw bytes in 4 MB chunks with path-length overlap. A conversation id is the closest UUID (`[0-9a-f]{8}-…-[0-9a-f]{12}`) within 4 KB of the match.
  - Claude: only scan `*.jsonl` whose folder name contains the item's project or home path encoded the way Claude encodes it (`/` and spaces → `-`). Fall back to all files if none match.
  - Order: Codex, Claude, bb, then markers.
- [ ] Run `swift test`. Expected: all pass.

### Task 4: Removal rules in the helper

**Files:**
- Modify `Sources/AftersweepCore/SafetyPolicy.swift` (`public var additionallyAllowed: (@Sendable (URL) -> Bool)? = nil`). Only paths that already passed the `..`, `com.apple.*`, `deniedNames` and self-bundle checks consult it.
- Create `Sources/AftersweepCore/LeftoverRemoval.swift`.
- Modify `Sources/AftersweepCore/AgentTrashCommand.swift` (`--worktree`, `--save-changes`, routing through `LeftoverRemoval`) and `Sources/Aftersweep/Entry.swift` (wire the detector into the policy).
- Test `Tests/AftersweepCoreTests/LeftoverRemovalTests.swift`.

**Interfaces (consumes):** Task 1 `AgentLeftoverDetector.classify`, `GitRunner`; Task 2 via `classify`. Existing `Remover`, `CleanupHistory`, `HistoryEntry`, `HistoryDescriber.putBack`.

**Interfaces (produces):**
- `public struct LeftoverRemoval { init(layout: Layout, remover: Remover, detector: AgentLeftoverDetector, git: GitRunner = .init()); func remove(_ url: URL, saveChanges: Bool, reason: String, owner: String?, brief: String?, now: Date) -> (status: Int32, lines: [String], entries: [HistoryEntry]) }`.
- **Acceptance:** a path is accepted only if `detector.classify` returns a non-in-use item, or the path is a regenerable folder (the names in the constraints, `git check-ignore` true) inside such an item or inside an idle main checkout. Otherwise it's refused with "not an agent leftover Aftersweep can verify".
- **Worktree steps** (design, "Helper changes"):
  1. Refuse dirty without `saveChanges`.
  2. Save `changes.patch` (`git diff HEAD --binary`) and untracked files (`ls-files --others --exclude-standard -z`) under `untracked/`.
  3. If detached and `git branch --contains HEAD` is empty, create `aftersweep/kept/<folder-name>`. Suffix `-2`, `-3` if the name exists. Never move an existing ref.
  4. Trash the folder.
  5. Trash `rev-parse --git-dir` (the admin entry) via `remover.trashMover`.
  6. Append a history entry.
- **Clone rule:** refuse if `rev-list --count --all --not --remotes` > 0, `stash list` is non-empty, or status is dirty, unless `saveChanges`. Then write `repo.bundle` (`git bundle create <f> --all`), plus the patch and untracked copies, and trash.
- **History text, exact:**
  - Worktree recovery: `Put the folder back from the Trash, or recreate it: git -C '<main>' worktree add '<path>' '<branch>'`. Append `, then apply <saved>/changes.patch` when saved.
  - Owner: `<project name> · <agentName>[ conversation <id>]`.
  - Reason suffix: ` · <n> commits not on GitHub, branch kept: <branch>` when `unpushedCommits > 0`.
  - Every worktree entry ends with: `Kept branches live only in <main>; deleting that clone loses unpushed commits.`
  - Regenerable recovery: `Reinstall or rebuild (e.g. npm install, cargo build)`.
  - Clone recovery: `Put it back from the Trash, or: git clone '<saved>/repo.bundle'`.
- `aftersweep-trash --worktree <path> --reason … [--save-changes]`. Plain paths that classify as a leftover go through `LeftoverRemoval` too; everything else is unchanged.

- [ ] Tests (all with a fake Trash via `FakeMac.remover`):
  - `testCleanWorktreeIsTrashedAdminEntryTrashedBranchKept`: after removal, the folder and `.git/worktrees/<id>` are gone (in the Trash). `git branch --list codex/x` still lists it, and `git worktree list` no longer shows it. The history recovery contains `worktree add`.
  - `testDirtyWorktreeRefusedWithoutSaveChanges`: status 1, folder still there, nothing logged.
  - `testSaveChangesWritesPatchAndUntrackedCopy`: `saved/<stamp>-<name>/changes.patch` contains the edit, `untracked/new.txt` exists, and the recovery mentions the patch.
  - `testDetachedWorktreeWithUnreachableCommitsGetsKeptBranch`: `aftersweep/kept/<name>` points at the old HEAD. Removing a second worktree with the same name creates `aftersweep/kept/<name>-2`.
  - `testOtherStaleWorktreeEntryIsUntouched`: a second worktree whose folder was deleted beforehand still appears in `git worktree list` after removing the first, which proves there was no prune.
  - `testCloneWithLocalOnlyCommitsRefusedThenBundled`: refused without the flag. With the flag, `repo.bundle` exists and `git bundle verify` succeeds.
  - `testInUseWorktreeRefused`.
  - `testPathOutsideLeftoversRefused`: `home/GitHub/p/src` (a normal project folder) and the main checkout are both refused.
  - `testIgnoredNodeModulesInsideKeptWorktreeAccepted`: dirty worktree with ignored `node_modules`. Removing `node_modules` alone works, and the worktree stays.
  - `testPathsWithSpacesAndQuotes` (Review Focus 1).
  - `testAlreadyRemovedWorktreeReportsNotFound` (Review Focus 2): second call returns "Not found", no new history entry, no new branch.
  - `testProtectedDataRefusedByHelper`: the `eval-data` case from Task 2.
- [ ] Run `swift test --filter LeftoverRemovalTests`. Expected: FAIL before implementing.
- [ ] Implement, then run `swift test`. Expected: all pass, including the existing `AgentTrashCommandTests`.

### Task 5: Review brief, strict launch, open-conversation script

**Files:**
- Modify `Sources/AftersweepCore/Agent.swift`:
  - `AgentRequest.Purpose.leftoverReview`
  - `AgentRequest.leftovers: [AgentLeftover] = []`
  - `AgentRequest.workingDirectory: URL? = nil`
  - brief section
  - `shellCommand(agent:briefFile:settingsFile:strict:)`
  - `prepare` uses `workingDirectory` and `strict = (purpose == .leftoverReview)`
  - deny rules
  - `prepareOpenConversation`
- Test: extend `Tests/AftersweepCoreTests/AgentTests.swift`.

**Interfaces (produces):**
- `AgentLauncher.shellCommand(agent: InstalledAgent, briefFile: URL, settingsFile: URL, strict: Bool = false) -> String`. With `strict`:
  - codex: `codex -s read-only -a on-request <prompt>`
  - gemini: `gemini --approval-mode default <prompt>`
  - claude, cursor, opencode: unchanged
- `AgentLauncher.claudeDenyRules` adds:
  - `Bash(git push:*)`
  - `Bash(git worktree remove:*)`
  - `Bash(git worktree prune:*)`
  - `Bash(git clean:*)`
  - `Bash(git reset --hard:*)`
  - `Bash(git branch -d:*)`
  - `Bash(git branch -D:*)`
  - `Bash(git -C * push:*)`
  - `Bash(git -C * worktree remove:*)`
  - `Bash(git -C * clean:*)`
- `AgentLauncher.prepareOpenConversation(_ author: LeftoverAuthor, in directory: URL, layout: Layout, now: Date = Date()) throws -> URL`: a `launch-*.command` that `cd`s to the directory and runs `author.openCommand`, with no prompt. It throws if `openCommand` is nil.
- **The brief for `.leftoverReview`:**
  1. The existing rules.
  2. The extra rules from the design ("never delete branches, never push…").
  3. The full quoted helper path, used for every removal, with `--worktree` for worktrees. The session starts in the project folder, so for this purpose the existing rules' `./aftersweep-trash` must be replaced by the full path.
  4. One table row per item: path, kind, size, last change, branch or "detached", head commit, unpushed commits, dirty file names, in use, author, and the command to read the conversation.
  5. The worktree rule table verbatim from the design, plus the kept-branch caveat.
  6. What to check: `gh pr list --head <branch> --state all` when `gh` exists, and references to the folder.
  7. The ask: a keep/remove table with one reason each, then wait for an OK.

- [ ] Tests:
  - `testStrictCodexCommandIsReadOnlyOnRequest`
  - `testStrictGeminiUsesDefaultApproval`
  - `testNonStrictCommandsUnchanged`
  - `testLeftoverBriefContainsRowsRuleAndCommands`: a detached item and a codex item. The brief contains `detached`, `--worktree`, `codex resume <id>`, `never push` and the caveat sentence, and contains no file contents.
  - `testLaunchScriptCdsIntoWorkingDirectoryQuoted`: working directory with a space.
  - `testDenyRulesBlockGitDestructiveCommands`
  - `testOpenConversationScriptRunsResumeCommand`
- [ ] Run `swift test --filter AgentTests`. Expected: the new tests FAIL.
- [ ] Implement, then run `swift test`. Expected: all pass.

### Task 6: App section

**Files:**
- Modify `Sources/Aftersweep/AppState.swift`:
  - `case agentLeftovers` after `cleanup`
  - `var agentLeftovers: AgentLeftoverScan?`
  - `var scanningAgentLeftovers`
  - `func scanAgentLeftovers()`
  - `func reviewAgentLeftovers(_ group: AgentLeftoverGroup, agent: InstalledAgent)`
  - `func openConversation(_ item: AgentLeftover)`
  - `refreshAfterAgentSession` rescans when this section was used
- Create `Sources/Aftersweep/AgentLeftoversView.swift`.
- Modify `Sources/Aftersweep/AftersweepApp.swift` (sidebar row "Agent Leftovers", icon `sparkles.rectangle.stack`), `Sources/Aftersweep/OverviewView.swift` (a fourth card) and `Sources/Aftersweep/AgentSupport.swift` (Settings note: "Leftover reviews start other agents in their strict mode").

**Interfaces (consumes):** Tasks 1, 2, 3 and 5 as above.

- [ ] Implement:
  - **Scan.** It runs off the main actor. Groups appear as soon as `scan()` returns, then authors fill in as `LeftoverAuthorFinder` finds them.
  - **List layout.** The view follows the design's text sketch: groups by size, then the "Project data, kept" box listing `namedIn`. There are no checkboxes and no Remove button.
  - **Each row** shows:
    - size, last change, and branch or "detached"
    - orange "in use"
    - "N uncommitted", "N not on GitHub"
    - the author, or "no conversation found"
  - **Group button.** It reads "Ask <Agent> to Review…" and has a menu of the other installed agents.
  - **Row right-click menu:**
    - Show in Finder
    - Copy Path
    - Open Original Conversation (disabled without `openCommand`)
    - Ask an Agent About This… (the existing per-item `.decide` request)
  - **What each action starts.** The group review builds `AgentRequest(title: "Agent leftovers in <group>", purpose: .leftoverReview, items: [], leftovers: group.items, workingDirectory: group.project ?? layout.home)` and opens it with Terminal, like `askAgent`.
- [ ] Run `swift build`. Expected: Build complete.

### Task 7: Verify and install
- [ ] Run `swift test`. Expected: all tests pass (34 existing + new).
- [ ] `./build.sh --install`, relaunch Aftersweep, and open Agent Leftovers using background computer-use tools only. Expected:
  - work-repo shows about 60 items, about 43 GB, with Codex authors, and 14 marked "detached".
  - The 3 `tkt…-w20261208…` folders appear under "Home folder".
  - `eval-data` appears under "Project data, kept".
  - `tkt-archive` doesn't appear.
- [ ] Do **not** click a review button or run the helper on real files. Check the brief by building it in a test, not by launching an agent.
- [ ] Report the measured totals and anything that differs from the design to the user.

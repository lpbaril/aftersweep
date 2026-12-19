# Porting the Swift tests

Every Swift test that applies off the Mac gets a Rust test with the same name in snake_case.
A Swift test that cannot apply off the Mac is listed here with one line saying why.

| Swift test | Rust test | status |
| --- | --- | --- |
| `testRepoConfigCannotRunCommandsDuringScan` | `git::repo_config_cannot_run_commands_during_scan` | ported (runner level; the scan-level check comes with the scanner) |
| `testRepoFilterDriversAreNeverRun` | `git::repo_filter_drivers_are_never_run` | ported (runner level; the scan-level `gitProblem` checks come with the scanner) |
| `testGitThatSleepsPastTheTimeoutFails` | `git::git_that_sleeps_past_the_timeout_fails` | ported, Unix only: the fake git is a `#!/bin/sh` script, which Windows can't start directly; on Windows the timeout (and killing everything git started) is covered by `git::timed_out_run_kills_the_whole_process_tree`, whose fake git is a `.bat` |
| `testChildHoldingThePipeOpenIsBounded` | `git::child_holding_the_pipe_open_is_bounded` | ported, Unix only: same reason and same Windows coverage |
| `testTimedOutGitIsAGitProblemNeverClean` | `git::timed_out_git_is_a_git_problem_never_clean` | ported (runner level), Unix only: same reason; the scan-level `gitProblem` check comes with the scanner |
| `testBareRepositoryIsNeverFoundImplicitly` | `git::bare_repository_is_never_found_implicitly` | ported |
| `testLinkedWorktreeIsFoundWithBranchAndUnpushedCount` | `detect_worktrees::linked_worktree_is_found_with_branch_and_unpushed_count` | ported (through `WorktreeFinder::classify` with the repos given; scan roots come with the scanner) |
| `testDirtyFilesListsNonIgnoredChanges` | `detect_worktrees::dirty_files_lists_non_ignored_changes` | ported |
| `testDetachedWorktreeIsMarkedDetached` | `detect_worktrees::detached_worktree_is_marked_detached` | ported |
| `testMainCheckoutIsNeverACandidate` | `detect_worktrees::main_checkout_is_never_a_candidate`, `detect_scan::main_checkout_is_never_a_candidate` | ported (worktree level and scan level) |
| `testOrphanFolderInWorktreesDirIsFound` | `detect_worktrees::orphan_folder_in_worktrees_dir_is_found` | ported |
| `testWorktreeWhoseMainCheckoutIsOutsideScanRootsIsNotAnything` | `detect_worktrees::worktree_whose_main_checkout_is_outside_scan_roots_is_not_anything`, `detect_scan::worktree_whose_main_checkout_is_outside_scan_roots_is_not_anything` | ported (worktree level and scan level) |
| `testGitFailureIsReportedAsProblemNotAsClean` | `detect_worktrees::git_failure_is_reported_as_problem_not_as_clean` | ported |
| `testSiblingWorktreeOwnFilterConfigIsHonoured` | `detect_worktrees::sibling_worktree_own_filter_config_is_honoured` | ported |
| `testConditionalIncludeInSharedConfigIsHonoured` | `detect_worktrees::conditional_include_in_shared_config_is_honoured` | ported |
| `testPlainIncludeIsNotInspected` | `detect_worktrees::plain_include_is_not_inspected` | ported |
| `testIncludeOfAFifoIsRefusedWithinTheTimeout` | `detect_worktrees::include_of_a_fifo_is_refused_within_the_timeout` | ported, Unix only: Windows has no FIFO files (its named pipes live in `\\.\pipe\`, outside the file system an include path names); a git that blocks is still bounded there by the runner's timeout, covered by `git::timed_out_run_kills_the_whole_process_tree` |
| `testTaskFolderNamePatterns` | `detect_scan::task_folder_name_patterns` | ported |
| `testTaskFolderWithBbMarkerAndNoPatternMatches` | `detect_scan::task_folder_with_bb_marker_and_no_pattern_matches` | ported |
| `testTaskFolderYoungerThan7DaysIsSkipped` | `detect_scan::task_folder_younger_than_7_days_is_skipped` | ported (the detector's clock is set ahead instead of ageing the folder) |
| `testTaskFolderThatIsACloneIsTaskClone` | `detect_scan::task_folder_that_is_a_clone_is_task_clone` | ported |
| `testIgnoredOutputInIdleMainCheckout` | `detect_scan::ignored_output_in_idle_main_checkout` | ported |
| `testScanRootsIncludeFoldersHoldingRepos` | `detect_scan::scan_roots_include_folders_holding_repos` | ported |
| `testAgentHistoryFoldersAreNeverCandidates` | `detect_scan::agent_history_folders_are_never_candidates` | ported (also with the history folder given as a `--root`) |
| `testGroupsAreOnePerProjectPlusHomeFolder` | `detect_scan::groups_are_one_per_project_plus_home_folder` | ported (groups carry `project`, not a title) |
| `testFolderWithAgentMarkerIsNeverAScanRoot` | `detect_scan::folder_with_agent_marker_is_never_a_scan_root` | ported |
| `testTaskCloneReportsLocalCommitsAndStash` | `detect_scan::task_clone_reports_local_commits_and_stash` | ported |
| `testGitignoreCommentAndDocsProtectEvalData` | `protect::gitignore_comment_and_docs_protect_eval_data` | ported |
| `testProtectedTaskFolderMovesToProtected` | `protect::protected_task_folder_moves_to_protected` | ported (`Scan.protected` holds the refused item in `refused`) |
| `testBareHomeIsNotProtected` | `protect::bare_home_is_not_protected` | ported |
| `testFolderInsideProtectedPathIsProtected` | `protect::folder_inside_protected_path_is_protected` | ported |
| `testFolderContainingProtectedPathIsProtected` | `protect::folder_containing_protected_path_is_protected` | ported; on a case-sensitive file system the differently cased name is another folder, so the test checks that it stays listed and the named path is shown on its own |
| `testReadLimits` | `protect::read_limits` | ported |
| `testEvalNotesAreReadBeforeManyDocs` | `protect::eval_notes_are_read_before_many_docs` | ported |
| `testWorktreeIsListedWhenDocsNameTheProjectRoot` | `protect::worktree_is_listed_when_docs_name_the_project_root` | ported |
| `testWorktreeIsListedWhenDocsNameTheProjectsParentFolder` | `protect::worktree_is_listed_when_docs_name_the_projects_parent_folder` | ported |
| `testWorktreeNamedDirectlyStaysProtected` | `protect::worktree_named_directly_stays_protected` | ported |
| `testDataInsideProjectStillProtectsWorktreesInsideIt` | `protect::data_inside_project_still_protects_worktrees_inside_it` | ported |
| `testHomeFolderCandidateInsideNamedPathStaysProtected` | `protect::home_folder_candidate_inside_named_path_stays_protected` | ported |
| `testTaskCloneNamedByAnotherProjectStaysProtected` | `protect::task_clone_named_by_another_project_stays_protected` | ported |
| `testOtherProjectNamingTheRootStillProtectsWorktrees` | `protect::other_project_naming_the_root_still_protects_worktrees` | ported |
| `testIsProtectedAgreesWithListingForProjectRootNamed` | `protect::is_protected_agrees_with_listing_for_project_root_named` | ported (`Detector::is_protected` against `scan`; Rust has no batch `classify([url])`, so `classify` is checked per path) |
| `testWorktreeChangedTodayOrWithProcessInsideIsInUse` | `inuse::worktree_changed_today_or_with_process_inside_is_in_use` | ported (process list injected; the clock is set ahead instead of ageing the folders) |
| `testLsofThatHangsOrFailsMeansUnknownNotIdle` | `inuse::lsof_that_hangs_or_fails_means_unknown_not_idle` | ported; the fake `lsof` scripts are Unix only (`#!/bin/sh`), the real `/usr/sbin/lsof` is run on macOS only, and the detector part (an unknown process list makes the item unknown with `in_use_unknown`) runs everywhere |
| `testCodexConversationFoundNearPath` | `authors::codex_conversation_found_near_path` | ported; its `safeOpenCommand` check is covered by `cli::open_conversation_script_runs_resume_command` |
| `testClaudeSessionIsTheFileName` | `authors::claude_session_is_the_file_name` | ported with UUID session names: `abc-123` is not a Claude Code id and is dropped (design rule 11); its `safeOpenCommand` check is covered by `cli::open_conversation_script_runs_resume_command` |
| `testMarkerOnlyGivesAuthorWithoutConversation` | `authors::marker_only_gives_author_without_conversation` | ported (`matched: false`) |
| `testNothingFoundGivesNil` | `authors::nothing_found_gives_nil` | ported (also: no problem for history folders that don't exist) |
| `testBbSearchGivesThreadId` | `authors::bb_search_gives_thread_id` | ported (bb's search injected as a closure, as in Swift); its `safeOpenCommand` check is covered by `cli::open_conversation_script_runs_resume_command` (`bb thread open`, as Swift) |
| `testHugeFileIsReadInChunksAndCapped` | `authors::huge_file_is_read_in_chunks_and_capped` | ported |
| `testSuggestedAgentIsMajorityInstalled` | `authors::suggested_agent_is_majority_installed` | ported; the Mac app's settings aren't read, so the fallback is `NO_SETTINGS_FALLBACK` (Claude Code, design rule 12) |
| `testNewestMatchingClaudeSessionWinsByModificationDate` | `authors::newest_matching_claude_session_wins_by_modification_date` | ported |
| `testPathStraddlingChunkEdgeIsFound` | `authors::path_straddling_chunk_edge_is_found` | ported |
| `testUUIDWindowReachesBackIntoPreviousChunk` | `authors::uuid_window_reaches_back_into_previous_chunk` | ported |
| `testUUIDWindowCoversIDSpanningChunkEdge` | `authors::uuid_window_covers_id_spanning_chunk_edge` | ported |
| `testLongerPathIsNotAMatchEvenAtChunkEnd` | `authors::longer_path_is_not_a_match_even_at_chunk_end` | ported |
| `testParseBbSearch` | `authors::parse_bb_search` | ported |
| `testBriefStartsWithItsSignature` | `authors::brief_starts_with_its_signature` | partly ported: the CLI doesn't write briefs yet (stage 2), so only the signature's own rules (one line, plain ASCII, no quote or slash, the legacy one kept) are checked |
| `testNewerClaudeReviewSessionIsNotTheAuthor` | `authors::newer_claude_review_session_is_not_the_author` | ported |
| `testCodexReviewSessionIsNotTheAuthor` | `authors::codex_review_session_is_not_the_author` | ported |
| `testReviewSessionFromBeforeTheRenameIsNotTheAuthor` | `authors::review_session_from_before_the_rename_is_not_the_author` | ported |
| `testBbReviewThreadIsNotTheAuthor` | `authors::bb_review_thread_is_not_the_author` | ported |
| `testOpenConversationScriptRunsResumeCommand` | `cli::open_conversation_script_runs_resume_command` | ported for the commands `aftersweep conversation` prints (no launch script: the CLI prints the `cd` and the resume command); Codex and Claude Code ids are UUIDs (design rule 11); bb is `bb thread open <id>`, as Swift (R21) |
| `testOpenConversationThrowsWithoutConversationOrWithBadID` | `cli::open_conversation_throws_without_conversation_or_with_bad_id` | ported (every bad id of Swift's list, for each agent); the brief part waits for briefs (stage 2) |

## Worktrees and uncommitted work (`detect/`, design rules 2 and 3)

Problem codes (`model::codes`):

| Code | Meaning |
| --- | --- |
| `git_unavailable` | git's version check failed (timed out, couldn't start, gave no version); nothing else was asked, and the scan doesn't ask again for each item |
| `git_too_old` | git is older than 2.40 (no `--attr-source`); nothing was asked |
| `git_failed` | a git command failed, timed out, or printed something not understood (the text names the command) |
| `config_unreadable` | the repository config, or an `info/attributes` entry, could not be read |
| `config_includes` | the repository config includes other files |
| `config_filters` | the repository config defines filter or textconv commands |
| `config_commands` | the repository config names another program git may start (`diff.external` included) |
| `info_attributes` | a git folder has a non-empty (or non-regular) `info/attributes` |
| `hidden_index_entry` | an assume-unchanged or skip-worktree index entry (sparse checkouts have them) |
| `gitignore_changed` | a `.gitignore` was added or changed locally (beyond line endings), or ignores itself |
| `gitignore_unpushed` | a `.gitignore` was changed in commits no remote holds (with no remote: in any commit) |
| `operation_in_progress` | a rebase, `am`, merge, cherry-pick, revert or bisect is in progress in the checkout (*new*) |
| `worktree_unverified` | a worktree folder's state could not be verified against git's own records |
| `worktree_redirected` | the checkout's own config points git at another folder: `core.worktree` (any value) or a `core.bare` whose last value is not plainly false, in the repository's local config or (with `extensions.worktreeConfig`) the worktree's `config.worktree`; or `git rev-parse --show-toplevel`, asked through the hardened runner, names a folder that is not the one inspected (compared by identity, links resolved). `status` and `ls-files` would describe that other folder, so `unpushed`, `dirty`, `ignored_other` and (for a clone) `has_stash` are `None` (*new*) |
| `worktree_entry_unreadable` | an entry in git's worktree records could not be read |
| `unreadable_entries` | something inside the item could not be read: its size and contents are incomplete |
| `hidden_by_settings` | an `info/exclude` with any rule (a line that is not blank or a comment, or one that can't be read), or a local or worktree `status.showUntrackedFiles` or `core.excludesFile`, can hide new files (design rule 2, R15; *new*) |
| `unverified_remote_ref` | a remote-tracking ref used to count unpushed commits has a reflog whose newest entry was not written by a fetch, pull, push or clone, or doesn't match its current value (or can't be read), so it may not match the remote (R16b; *new*) |
| `locked_worktree` | the linked worktree is locked (`git worktree lock`) (*new*) |
| `unreadable_folder` | scan- or item-level: at scan level, a folder the scan looks in, or a candidate, could not be read (or a main checkout's change time couldn't be read completely), and leftovers in it, if any, are not listed; on an item, its own folder could not be listed to look for an agent marker (Review Focus 4; *new*) |
| `root_unusable` | scan level: a `--root` that doesn't exist, isn't a folder or can't be resolved (*new*) |
| `tracked_in_build_output` | a folder named like build output that git's ignore rules ignore holds tracked files, so it is not regenerable (design rule 3; *new*) |
| `nested_repository` | a verified orphan or a task folder that is not a clone holds a git repository below its top (a `.git` there, or a main checkout of the scan inside it): its commits, stashes and ignored files are unknown (R18b; *new*) |

A scan-level problem (in `Scan.problems`, not on an item) is also made from a repository whose worktrees couldn't be listed and from build output git couldn't check; those keep the code of the underlying problem (`git_failed`, `git_too_old`, `git_unavailable`). A folder a main checkout's `git worktree list` names, but that can't be inspected as its worktree (git can't be asked from inside it, or from inside names another main checkout or one outside the scan), is not listed and gives a scan-level `worktree_unverified` naming it.

Differences from Swift, all in the safe direction or new:
- No list is cut to 20 names: the same complete set is used for decisions and saving (design rule 2).
- Ignored files that aren't build output or a tool cache (`.env`, say) are listed in `ignored_other` (design rule 3). An entry is left out only when git reports a folder as wholly ignored (`ls-files --directory` prints it with a trailing `/`) and that folder's own name is build output or a tool cache; what git also lists inside such a folder (it does below a folder whose own `.gitignore` ignores everything, as a tool cache's does) is left out with it. A file git lists by name anywhere else is kept, even inside a folder named like build output (`build/prod.env` next to a tracked `build/Makefile`: git lists it alone because `build/` is not wholly ignored). Any other folder git collapses is kept only if it holds something other than folders named like build output.
- A modified tracked `.gitignore` whose committed, staged and working copies are equal once CRLF is read as LF is not a change, and the tool-cache `.gitignore`s match with CRLF too (design rule 2).
- A git run that times out stops the item's remaining git checks (one timeout per item, not one per command); `info/attributes` that can't be examined refuses (Swift read it as absent).
- A linked worktree's `has_stash` is `Some(false)` once git's list (asked from inside it) names it as a linked worktree: stashes live in the shared repository, so removing it loses none. When that list can't be read, or doesn't name it, `has_stash` stays `None` (with the problem that says why).
- C1 (*new*): before any work fact is trusted, the checkout's config must not redirect git (`core.worktree`, `core.bare`), and `rev-parse --show-toplevel` must name the folder inspected; otherwise every work fact is `None` with `worktree_redirected` (a failing `rev-parse` is `git_failed`). A `config.worktree` (with `extensions.worktreeConfig` on) that git can't list and whose existence can't be determined (anything but "not found") is `config_unreadable`, as before.
- Every git run that can show a diff (`log`, `show`, `diff`, `diff-tree`, `diff-index`, `diff-files`, `whatchanged`, `reflog`, `format-patch`, `range-diff`) must pass `--no-ext-diff`: `Git::run` refuses one that doesn't, without running it (`git::tests::diff_producing_commands_must_switch_external_diff_off`). Both `log` runs here pass it. A local or worktree `diff.external` is also refused like any other program the config names (`config_commands`). Stage 2: any new diff, log or show (a content check before removal, say) must pass `--no-ext-diff` and `--no-textconv` too; the runner enforces the first.
- Sizes (`size`) count no link, junction or other reparse point (they are not followed) and nothing on another volume (not entered): `paths::SizeResult::skipped` lists those, and it is not shown. Every item's size, worktrees and orphans included, is `None` with `unreadable_entries` when anything in it can't be read (`detect::record_size`; worktrees and orphans used to report the part that could be read).
- A verified orphan (R17) has no repository (its size and file list come from one walk): `unpushed` is `Some(0)`, `has_stash` `Some(false)` and `ignored_other` `Some([])` by construction, and `dirty` lists every file in it (walked like `paths::dir_size`: no link followed, no other volume entered; links and mount points listed as entries), except inside folders named like build output or tool caches (`node_modules`, `target`, `.next`, `dist`, `build`, `.venv`, `.ruff_cache`, `.pytest_cache`, `.mypy_cache`), which are skipped. An entry that can't be read makes `dirty` unknown with `unreadable_entries`. An unverified orphan leaves every fact unknown.
- Unpushed commits (R16) are counted against the remote-tracking refs of remotes configured (locally or for the worktree) with a non-empty URL only: `--not --remotes=<name>` for each, from the config already read; a remote whose name has glob characters is left out, and with no such remote every commit counts. The `.gitignore`-in-unpushed-commits check uses the same refs. Every ref those patterns match that has a reflog must have a newest entry whose message starts with `fetch`, `pull`, `push`, `clone` or `update by push` (R16b) and whose new value is the ref's current value (R16c: a ref changed by hand without a log entry); a ref moved with `update-ref` (empty or custom message), or a reflog that can't be read or parsed, is `unverified_remote_ref`. A ref with no reflog is accepted: `clone` packs remote-tracking refs without one. With the files ref store the reflog is read directly (`<common>/logs/<ref>`, last 64 KiB, no git command); reftable repositories keep reflogs inside the table, so the newest entry is asked of git (`log -g -1 --no-show-signature --no-ext-diff --no-textconv --format=%H%x00%gs <ref> --`, R16d) under the same rules, and a run that fails is `unverified_remote_ref`. The ref store is decided from git and the disk, never from config git doesn't read (R16e): reftable when `rev-parse --show-ref-format` says so or `<common>/reftable` exists; files only when git says `files`, or, on a git too old to say, when there is no reftable folder and the shared config names files or nothing; anything else is `unverified_remote_ref`. With `extensions.worktreeConfig` on, any `extensions.*` key in a worktree's own `config.worktree` (which git ignores) is `unverified_remote_ref` too. A symbolic ref must point inside the same refs. Residual: a ref with no reflog is accepted however it got there — a reflog deleted after `update-ref`, a new ref created with `core.logAllRefUpdates=false`, or a ref file written directly — and a forged message (`update-ref -m fetch`) isn't caught; proving a push would need the network, which the scan never uses.
- The repository's config and git folders are read before anything else; when they can't be, every fact is unknown (Swift still counted unpushed commits first).
- `log` runs with `--no-show-signature`.
- Orphan checks (R17/R18): a `.git` file's `gitdir` that resolves to nothing usable (the root, say) refuses, as does every other step that can't be taken; `..` at the root stays at the root. Own-entry and "names this folder" comparisons ignore case, and the latter also try the path with links resolved before `..` (Swift's `physical()`). A non-folder in `<common>/worktrees/` is skipped, as git skips it.
- `status` still runs with `--ignore-submodules=all`, as in Swift: work inside a submodule is not listed here; refusing candidates that hold a submodule or nested repository is design rule 6 (protected data, still to come).
- On Windows the runner's `GIT_CONFIG_NOSYSTEM` drops a system-wide `core.autocrlf`, so files checked out with CRLF may read as modified once their stat data changes. That is the safe direction (more is reported dirty); the tests run without `core.autocrlf`.

## Cloud folder detection (`location.rs`, design rule 10)

This rule is new; there is no Swift test to port. The provider registrations it reads, and where each comes from:

| Provider | Systems | What is read | Source / status |
| --- | --- | --- | --- |
| Google Drive for desktop | Windows | `DefaultMountPoint` (String: a drive letter or a folder; may use environment variables) from the first of `HKLM\Software\Policies\Google\DriveFS` (override), `HKCU\Software\Google\DriveFS` (user) and `HKLM\Software\Google\DriveFS` (host-wide) that has a non-empty one; a scope that can't be read is a problem and the next one is tried; a bare `G` or `G:` means `G:\`, any other non-absolute value is a problem | Google Workspace Admin Help, "Advanced Drive for desktop configuration" (https://knowledge.workspace.google.com/admin/drive/advanced-drive-for-desktop-configuration). This value is a setting, so a mount point chosen in the app's own preferences is not in it. |
| Google Drive for desktop | Windows | Its virtual drive is found by the volume label `Google Drive` (or a file-system name containing "google"), via `GetVolumeInformationW` on the item's volume. The default mirror folders `~\My Drive` and `~\Google Drive` are also roots. | Unverified: the label, the file-system name and the mirror-folder defaults have not been checked against a real installation. Folders mirrored from outside My Drive (for example Documents) are not detected. |
| OneDrive | Windows | `HKCU\Software\Microsoft\OneDrive\Accounts\*\UserFolder` | Value names as used by OneDrive's own client; not formally documented. |
| Cloud Files API sync roots (OneDrive, Dropbox, iCloud, Box, …) | Windows | `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager\*\UserSyncRoots` (one value per user SID) | Microsoft, "Integrate a cloud storage provider" (cloud sync engines register here). Keys are named `<provider>!<SID>!<account>`: keys of another user's SID are never opened, and inside a key only the values named by this process's user SID (`OpenProcessToken` → `TokenUser` → `ConvertSidToStringSidW`) are taken; every user's when that lookup fails. Each entry is read on its own, so one that fails doesn't hide the ones after it; an entry that may be this user's (their SID, or no SID that can be told) and can't be read is a problem and makes every path `Unknown`, as does an unreadable OneDrive `Accounts` key. Empty values are skipped. A root that is refused with "permission denied" outside this user's home (another account's folder; a link or junction on the part of its path that resolves counts as possibly inside) is only a problem; anywhere else, a root that can't be examined makes every path `Unknown`. |
| Dropbox | all | `info.json` (`personal`/`business` → `path`): `~/.dropbox` on Unix, `%LOCALAPPDATA%` and `%APPDATA%\Dropbox` on Windows. An unusable file adds the default `~/Dropbox`. | Dropbox Help Center, "Find the Dropbox folder location programmatically". |
| iCloud Drive and File Provider clouds | macOS | `~/Library/Mobile Documents` and `~/Library/CloudStorage/*`, plus those names anywhere, in any case | `SafetyPolicy.swift` `deniedNames`. |
| OneDrive (abraunegg client) | Unix | `sync_dir` in `$XDG_CONFIG_HOME/onedrive/config` (default `~/.config`; a leading `~`, `$HOME` or `${HOME}` is the home folder); `~/OneDrive` always | The client's documented configuration option `sync_dir` (default `~/OneDrive`). |
| Nextcloud | Unix | Every `…\localPath=` key in `$XDG_CONFIG_HOME/Nextcloud/nextcloud.cfg` and in the Flatpak client's `~/.var/app/com.nextcloud.desktopclient.nextcloud/config/Nextcloud/nextcloud.cfg`, decoded as `QSettings` INI values (quotes, `\\`, `\"`, `\n`, `\t`, `\r`, octal such as `\0`, `\x` + hex UTF-16 code units with surrogate pairs combined, `@@`); a value that can't be decoded (including an unquoted `,` or `;`) is a problem; `~/Nextcloud` always | Format of the desktop client's account settings as written by the client; not formally documented. |

Configuration files are untrusted: they are read only if they are regular files of at most 1 MiB (opened non-blocking on Unix), and only absolute paths become roots, which are then matched by identity.

Only the Google Drive admin page above was re-read while writing this; the other sources are cited from the clients' documentation as known, not re-checked.

Limitations: abraunegg OneDrive accounts run with `--confdir` (its multi-account setup) keep their `config` in a folder of the user's choosing, which isn't found; only the default configuration and `~/OneDrive` are. FUSE mounts such as rclone come back `Unknown` (sshfs `Network`). Linux clients that sync into an ordinary local folder and are not listed above (Insync, pCloud sync folders, Syncthing, MEGAsync, Seafile, ownCloud) are not detected and come back `Local`.

Linux file systems: when the mount table's device for a path differs from the path's own `st_dev` (a mount hidden by a later one on a parent folder, btrfs subvolumes, files on overlayfs whose `st_dev` is the lower layer's), the `statfs` magic decides too. Overlayfs (`0x794C7630`), btrfs and the other local types are on the magic's local list, so those cases stay `Local`; only a magic that isn't known (FUSE, for example) makes such a path `Unknown`.

## Scan roots, task folders and build output (`detect/`, design rules 3 and 10)

Differences from Swift, all in the safe direction or new:
- The age rules use an injected `Clock` (tests set it days ahead instead of changing files' times).
- Roots, checkouts, history folders and "a root or one of its ancestors" are compared by identity (device and inode, volume and file ID), never by path text. Standard home folders (`Applications`, `Desktop`, `Documents`, `Downloads`, `Library`, `Movies`, `Music`, `Pictures`, `Public`; on Windows also `AppData`) and history folders are matched without ASCII case, which only leaves more out. A standard home folder is never a candidate of any kind, also through `classify` (Swift only kept them out of task folders and refused them at removal).
- `--root` folders are scanned like default roots (task folders directly in them, main checkouts within two levels); a root and every ancestor of a root are never candidates, and nothing inside a history folder is, whatever the roots. A root that doesn't resolve to a folder is `root_unusable`.
- A folder that can't be read is a scan problem (`unreadable_folder`) and the scan goes on, instead of being skipped silently. A folder whose `.git` can't be examined is never taken for a task folder.
- A task folder that is not a clone has no repository: like a verified orphan, `unpushed` `Some(0)`, `has_stash` `Some(false)`, `ignored_other` `Some([])`, and `dirty` lists every file (outside build output and tool caches). Swift listed none. One walk gives its size, change time and files.
- R18b: when a verified orphan or such a task folder holds a git repository (a `.git` file or folder below its top, or a main checkout of the scan inside it), `unpushed`, `has_stash` and `ignored_other` are `None` with `nested_repository`, and `dirty` lists that `.git` once, as itself. When anything in it can't be read, those three are `None` too (with `unreadable_entries`): an unread entry may be a repository. Folders of build output and tool caches are not looked into for a `.git`, as their files aren't listed either.
- A task folder or task clone with anything unreadable in it has an unknown age: it is listed with `modified` `None` (and `unreadable_entries`), unless what could be read already changed within the 7 days. A task folder whose bb marker can't be checked carries `unreadable_folder`.
- A `--root` that is itself a main checkout is one of the repositories: its build output is checked, and folders directly in it are never task folders or task clones.
- Sizes of task folders, task clones and build output are unknown (`None`, `unreadable_entries`) when anything in them can't be read; Swift counted what it could.
- Build output is found by its exact name on disk (`Node_Modules` is not `node_modules`, even where the file system ignores case). It is checked with `check-ignore --no-index`, then `ls-files`: a folder the ignore rules ignore but that holds tracked files is listed with `tracked_in_build_output` (plain `check-ignore` calls such a folder not ignored, which would hide it).
- A main checkout whose change time can't be read completely (anything in it unreadable) is never called idle: its build output is not listed and the scan has `unreadable_folder`.
- Items in a group are sorted by path bytes; groups by known total (largest first), then by project path, the home-folder group last on a tie. The sort key is `Group::sort_bytes` (doc-hidden, not serialized): known sizes only, an unknown size counting 0, so it is never shown as a total; the outputs compute their own totals (`known_bytes`, `total_bytes`, `sizes_unknown`).
- Roots, their ancestors and the history folders are kept out by identity; one whose identity can't be read (a history folder that doesn't exist aside) is a scan-level `unreadable_folder` naming it, and is then kept out by its path instead (a weaker guard: another spelling of it gets through).

| Test | Systems |
| --- | --- |
| `detect_scan::unreadable_folder_is_a_problem_and_scan_continues` | Unix: `chmod 000`. Windows: a deny ACE for Everyone on listing the folder (`icacls /deny *S-1-1-0:(RD)`), removed again by the test; written but not yet run (only CI runs it). Skipped where the user can read it anyway (root). |
| `detect_scan::task_folder_with_an_unreadable_entry_has_unknown_size_and_files` | Unix only (`chmod 000`); the Windows ACL path is covered by the test above. |
| `detect_scan::large_regenerable_folder_size_is_reported` | all; 10,000 files of 10 bytes, under 30 s including making them. Not yet run on Windows (only CI). |

## Protected project data (`protect.rs`, design rule 6)

Port of `Sources/AftersweepCore/ProjectDataGuard.swift`. Kept exactly as Swift has them:
- Limits: 200 files read per project (`maxFilesPerProject`, line 9), the first 512 KB of each (`maxBytesPerFile`, line 10), read as UTF-8 with invalid bytes replaced (`readText`, lines 148-156: regular files only, never through a link).
- File order (`projectTexts`, lines 106-128, order at 112-121): `.gitignore`, top-level names starting `README` (sorted), `AGENTS.md`, `CLAUDE.md`, `eval/**/*.md`, `eval/*.toml` (top level), `docs/**/*.md`, each once; only files actually read count toward the 200.
- Markdown walk (`markdownFiles`, lines 131-146): skips `node_modules`, `.git`, `target`, `build`, `dist`, `.venv` (line 11) and hidden folders, never follows links, takes `.md` in any case, stops once more than 5,000 are found (line 143), then sorts.
- Parsing (lines 160-200): unquoted paths end at whitespace or `` ` " ' ( ) [ ] , ; | ``; a path doesn't start right after a letter, digit, `/ ~ _ - . > <`; a name holding `<`, `{` or `*` ends it, as do `.` and `..`; trailing `.,:;!?` is punctuation and ends it; a bare home names nothing.
- R22 (`namedIn`, lines 62-102): a named path that is a candidate's own main checkout or a folder above it doesn't protect what is strictly inside, through files of that same checkout. Another project's files, equality and "holds" always protect. Files that name a path are sorted by file, then project.

Added (design rule 6), parsed as text on every system:
- Path forms: `~/…`, `<home>/…`, `$HOME/…`, `${HOME}/…`, `%USERPROFILE%\…` (or `/`, name in any ASCII case), absolute POSIX paths (not after `:`, so URLs are not paths), Windows drive paths (`D:\…`, `D:/…`) and UNC paths (`\\server\share\…`, at least one name after the share). A path right after `"`, `'` or `` ` `` runs to the same quote on that line (at most 4,096 characters), so it can hold spaces; with no closing quote it ends as an unquoted one would. A quoted variable followed by a separator (`"$HOME"/x`, `'${HOME}'/x`, `"%USERPROFILE%"\x`) is the home form, the rest unquoted. Markdown emphasis around a path (`**~/x**`, `_~/x_`, `*~/x*.`) is taken off when the marks follow the start of the text, a space, a quote or an opening bracket; otherwise `_` still blocks a start as in Swift. Home forms are joined onto the home folder (links resolved); a Windows path on Unix is kept as written: it never matches anything but is still shown.
- `..` in a path is never taken by name: it goes up from the part before it with links resolved where that part exists (`a/link/..` is the folder holding the link's target), by name only below what exists. This applies to named paths and to worktree records.
- Paths are compared by identity (device and inode, volume and file ID), for the path as named and with links resolved, and for each existing folder above it. Below the deepest part that exists, names are compared by that folder's own case rules (`paths::dir_is_case_sensitive`; when those can't be read, without case, which only protects more, and the scan says so with `cannot_check`). Never as lowercased path strings. UNC paths are never looked up (that would reach the network); they are compared to other UNC paths by name, without case.
- What can't be read (a doc folder, a regular file that fails to open or read) is a scan problem `cannot_check`, and every item whose main checkout it belongs to gets `cannot_check` too; Swift skipped it silently. A missing file, a link or something that isn't a regular file is skipped as in Swift.

"Is, is inside or holds": a candidate is protected when it is a named path, is inside one, or holds one. "Holds" includes a link inside the candidate: the walk never follows links and never enters another volume, but every link met is resolved and checked, and a link leading to named data (or into it, or to a folder holding it) refuses the candidate with `protected_data`. A link to nothing is checked by each place its chain of links points to, a link in a folder on the way counting too (`~/hop/takes` with `~/hop` a link to nothing), up to 40 links in a row (`MAX_LINK_HOPS`, as the systems' own limits; `Detector::with_link_hops` lowers it); a longer chain, or a link that can't be resolved for any other reason (such as the system's own "too many levels of symbolic links"), is a `cannot_check`. The link itself is protected data, and removing the candidate would remove it, so the candidate is refused, not just the link.

Refused candidates leave their group and go to `Scan.protected`, with `refused` holding the item as classified and its problems saying why; `named_in` lists the naming files (absolute) and `named` the named paths that protect it, both empty for refusals for what it holds. They are sorted by size, largest first. Named paths that no refused candidate is, is inside or holds follow (also those only a listed candidate holds through R22), with `refused` `None` and `named` the path itself, sorted by path. `classify` returns `None` for a refused candidate and `Detector::is_protected` says `true`; both use the same checks as `scan` (they run in `classify_in`).

Problem codes added (`model::codes`). The first four refuse the candidate; `cannot_check` doesn't (Ruling R19b: the item needs a person and stays listed in its group):

| Code | When |
| --- | --- |
| `protected_data` | a project's files name it, something in it or a folder holding it; or a link in it leads to such data |
| `nested_repository` | a `.git` (any case), or a bare repository's folder (`HEAD`, `objects/`, `refs/`, git's own test), is below its top, in build output too (a worktree's, clone's or orphan's own top-level `.git` is its own); was a flag on task folders and orphans (R18b), now also refuses. For task folders, orphans and build output `unpushed`, `has_stash` and `ignored_other` become `None` |
| `submodule` | a worktree or task clone has `.gitmodules` at its top or a gitlink (mode `160000`) in `ls-files --stage` |
| `serves_worktrees` | a task clone's `.git/worktrees/<id>/gitdir` points outside the clone, absolute or relative (`--relative-paths`, git 2.48 and later) |
| `cannot_check` | the search inside it stopped somewhere: `NESTED_SEARCH_DEPTH` (64 levels), `NESTED_SEARCH_ENTRIES` (2,000,000 entries, far above Swift's largest walk limit of 5,000 Markdown files, so ordinary `node_modules` are searched to the end), an entry it couldn't read, a folder on another volume, a link that couldn't be resolved; git couldn't list its gitlinks, or wasn't asked (too old, unavailable); `.gitmodules`, `.git/worktrees` or a worktree record couldn't be examined; files of its main checkout couldn't be read |

The repository search walks every candidate, build output included, once, and leaves nothing out silently. The only entries it doesn't enter are: a `.git` below the top (a refusal: `nested_repository`); links (each resolved and checked; refusal or `cannot_check`); and folders it stops at (depth, entry limit, unreadable, another volume: `cannot_check`). A worktree's, clone's or orphan's own top-level `.git` (any case, as the walk matches it) is walked too, but is not a repository inside it. An entry named `HEAD` is walked like any other; a folder holding `HEAD`, `objects/` and `refs/` is a bare repository (`nested_repository`). Entries it can't read add `cannot_check` and `unreadable_entries` (if not already there). `Detector::with_search_entries` lowers the entry limit (tests use it).

Residuals: a named path on a slow or automounted volume is looked up (`lstat`) when the guard is read, as Swift's `realpath` did. The guard is read once per scan, `classify` or `is_protected` call.

## Authors and in-use (`authors.rs`, `inuse.rs`, design rules 9, 11 and 12)

Problem codes added (`model::codes`):

| Code | When |
| --- | --- |
| `in_use_unknown` | on an item: whether something is working in it couldn't be checked completely (`in_use` is `Unknown`; the text says why). Every `Unknown` of a listed item carries it; a candidate design rule 6 refuses is not checked and has `in_use` `Unknown` ("not checked") without it, so its problems only say why it is refused (see the in-use notes below) |
| `process_unreadable` | scan level (Linux): one process's working folder couldn't be read for a reason other than the process having ended; the text names its pid. `classify` also puts it on its item (see below); it never changes `in_use` |
| `history_unreadable` | scan level: an agent history file or folder exists but couldn't be read; authors recorded there are not shown |

In use (port of `liveProcessDirectories`, `processDirectories`, `inUse` and `recentlyChanged`). `in_use` is `Yes` when any check says so, `Unknown` (with `in_use_unknown`) when no check said yes and any couldn't run, and `No` only when every check that applies on this system ran clean:
- Processes: macOS runs `/usr/sbin/lsof -a -d cwd -Fn` as Swift (30 s, killed with everything it started on timeout; failure, timeout or an empty list is `Unknown`), but with `LC_ALL=C` and its names read back: lsof prints `\\` for `\`, `\n`, `\t`, `\r`, `\b`, `\f`, `\xNN` for other bytes (0x7f, and in the C locale every byte from 0x80 except 0xff), `^@`…`^_` for other control characters (ESC is `^[`, 0x1c is `^\`) and `^?` for 0xff (`safepup` in lsof's `lib/misc.c`), while printing a literal `^` as itself. So `^c` (`^?` included) is read both ways, each reading going on from its own place: as a control character after `c`, or as a literal `^` before `c`, which may start an escape (`^\\n` is `^`, `\`, `n`, or 0x1c and a newline). Either reading inside the item is `Yes`; a reading that meets an escape lsof doesn't write is dropped; at most 64 readings. A name with no reading left, or more than 64, can't be read back: then no item is `No` (`Unknown`, naming lsof's text, escaped), though another process can still show one `Yes`. Swift takes lsof's text as the path and has this bug (a process in `café/` or a folder with a backslash, newline or tab is missed); the Mac app gets its own fix. Linux reads `/proc/<pid>/cwd` of the processes the current user (`geteuid`) owns; a process that ended while listing is ignored, one whose folder can't be read otherwise is `process_unreadable`, and only a `/proc` that can't be listed (or where no process could be read) is `Unknown`. A process is in an item when its folder is the item or inside it, by path components, or with its links resolved and its folders compared by identity: never as lowercased strings. The list is taken once per scan or `classify` call, when the first item needs it.
- Windows can't see a process sitting in a folder (a terminal open there, say): `process_dirs` is `Known([])` there, and in-use relies on git's locks, the 24-hour rule and the Restart Manager: the files directly under the item (at most 1,000; more is `Unknown`) are registered in one Restart Manager session, and any process holding one open makes the item `Yes`; a session that fails is `Unknown`. Folders opened by a process and files deeper down are not seen. A file another process opened without sharing (a sharing violation when it is touched) is left to stage 2, where removal meets it. `inuse::file_held_open_makes_item_in_use` (the file is held open by a child process: the test binary again, running `hold_file_open_for_test`) and `inuse::too_many_files_to_check_for_open_handles_is_unknown` are Windows only and run on CI only. The README (still to come) must say this.
- Git's locks (*new*): `index.lock` in the item's real admin folder: a linked worktree's `<common>/worktrees/<id>`, found from git's records (the one entry whose `gitdir` names the folder; none, several, or records that can't be read make it `Unknown`), never from the worktree's own `.git` text; for build output its main checkout's git folder; for a task clone its own. An admin folder that can't be read is `Unknown`. Swift lists no agent lock files inside items, so `AGENT_LOCK_FILES` is empty.
- 24 hours (a folder whose link or reparse state can't be read is not entered and counts as not walked): a change within the last 24 hours of the clock is `Yes`, by Swift's change-time walk over the item: everything in it, except entries named like build output directly in it (not skipped when the item is build output itself), and of a `.git` directly in it only `index`, `HEAD`, `logs/HEAD` and `FETCH_HEAD`; links not followed. The walk stops at the first recent change, and after the scan's entry limit (`NESTED_SEARCH_ENTRIES`, lowered with `Detector::with_search_entries`). A walk that didn't go everywhere (an entry that can't be read, a folder on another volume, which isn't entered though its own entry counts, or the entry limit) can say `Yes`, never `No` (`Unknown`). Swift applied this rule to worktrees and orphans only; here it applies to every item, which only makes more items in use.
- Only items that stay listed are checked (in-use and author), as Swift looks authors up after the scan: a candidate design rule 6 refuses has `in_use` `Unknown` ("not checked") and no author, and `is_protected` checks neither. `scan` and `classify` decide both in one place (`Detector::fill_details`), so they give the same `in_use`. Design rule 9, as ruled: a process whose working folder can't be read is reported (scan-level `process_unreadable`); it doesn't make items `Unknown` (only a process list that can't be taken at all does). `classify` differs from the scan in one way only: it also puts the scan-level problems met while checking its one item on that item (`process_unreadable`, `history_unreadable`), since a single-path check has no scan to report them in; they make `needs_person` true for the re-check stage 2 does before acting (`inuse::single_path_check_carries_unreadable_processes`).
- On Windows, build output with more than 1,000 files at its top (a usual `node_modules`) is `Unknown` with `in_use_unknown`: the Restart Manager can't be asked about them all (`detect_scan::large_regenerable_folder_size_is_reported` asserts this).

Authors (port of `LeftoverAuthors.swift`): Codex files first (`~/.codex/state_*.sqlite`, `thread_history_*.sqlite`, `archived_sessions/*`, by name), then Claude Code sessions newest first (project folders named after the item or its main checkout, else all), then bb's search (`~/.local/bin/bb thread search <path> --json --limit 50`, 3 s), then the item's markers (`matched: false`, no conversation). Limits, chunking (4 MiB, overlapping by the needle's length less one), whole-path matching (the next byte, even past a chunk, must not be `[0-9A-Za-z-_.]`), the nearest UUID within 4,096 bytes, and the review exclusions (a Codex match with a brief signature within 64 KiB is skipped; a Claude session holding one is skipped; bb threads found by searching the signatures are skipped) are as Swift. Differences, all new:
- Windows paths are also searched as written with `/` for `\` and JSON-escaped (`\\`), and without a `\\?\` prefix; Claude Code project folder names also turn `\` and `:` into `-`.
- Conversation ids are checked (design rule 11): a lowercase UUID for Codex and Claude Code, Swift's `isValidConversationID` for bb; anything else is skipped (the search goes on) and never shown.
- When the project folders named after the item or its main checkout give no session, the other folders are searched too (Swift searched all folders only when none was named after it).
- Folders in `~/.codex/archived_sessions` are skipped without a problem (Swift couldn't read them as files and skipped them too); a Claude Code project entry that can't be examined is `history_unreadable`.
- As Swift, whole-path matching checks only the one byte after a match (a path followed by `-x` in a longer name is no match; one followed by `/` is a match, which takes a session about a folder inside the item as its author). The Windows spellings are matched byte for byte, so with another case of a drive letter or folder name they are not found.
- A history file that exists but can't be read (not a regular file, a link, permission) is `history_unreadable` at scan level; Swift skipped it silently. Files are opened without following links and non-blocking on Unix. A history folder that doesn't exist is no problem, and an author not found is `author: null` with no problem.
- `find_author` returns the problems with the author, and `HistorySources` takes bb's search as a closure (tests inject it, as Swift's tests do) instead of a path; `HistorySources::live` reads only the standard locations under the home folder.

## Output (`output/`, `commands.rs`; design rule 11 and the JSON contract)

No problem codes are added. `scan --json` is described in `cli/docs/json-schema-v1.md`; the golden
file `tests/golden/scan-v1.json` is checked by `output::scan_json_matches_golden_shape` and decoded
by Swift's `CLIGoldenTests.testCLIGoldenScanDecodes`. Rebuild it with
`AFTERSWEEP_UPDATE_GOLDEN=1 cargo test --test output scan_json_matches_golden_shape` (it holds
placeholders only: `<HOME>`, size `0`, time `1970-01-01T00:00:00Z`, `<HEAD>`).

- Text output escapes every path (`paths::display`, one-to-one), value (`output::text::shown`: `\`
  doubled, control and formatting characters as `\u{1b}`) and sentence (`output::text::prose`:
  control characters as `\u{1b}`) and cuts each to 300 characters with `…` (`UntrustedText.line`).
  Swift's `line` turns control characters into spaces; here they are shown visibly (design rule 11).
- Group totals leave out items inside another listed item (`model::enclosing`), whose bytes that
  item's size counts; JSON says so with `total_excludes_nested: true` and gives `total_bytes: null`
  when a size is unknown (`known_bytes` is the sum of the known ones).
- Every item has `removable: false` (stage 1) and `needs_person` (`Leftover::needs_person`; also
  `true` for any location but local). The text report says "author unknown" instead of "no
  conversation found" when an agent history couldn't be read. "Project data, kept" totals follow
  the group rule (nested refused items once, "at least" with unknown sizes).
- A panic is exit 1 with a message on stderr (`commands::guarded`), never 101.
- `aftersweep conversation <path>`: as Swift's "Open Original Conversation", the commands go to the
  item's main checkout, or the home folder when it has none, then run `codex resume <id>`,
  `claude --resume <id>` or `bb thread open <id>` (as Swift, R21; the id checked again). `--root`
  means the same as for `scan`. The `cd` is POSIX
  single-quoted (Swift's `shellQuote`) on Unix and `Set-Location -LiteralPath '…'` on Windows (`'`
  and `‘ ’ ‚ ‛` doubled); none is printed for a folder whose name isn't Unicode or holds a control
  character (stderr names the folder instead). Exit 1 for a path that isn't a listed leftover, no
  author, or an author from a marker only.
- The binary takes the home folder from `HOME` (Unix) or `USERPROFILE` (Windows); git not found is
  exit 1. Tests run the binary only where no item is listed (so the system's process list is never
  asked); everything else runs in-process with a fake process list.

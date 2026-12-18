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

## Cloud folder detection (`location.rs`, design rule 10)

This rule is new; there is no Swift test to port. The provider registrations it reads, and where each comes from:

| Provider | Systems | What is read | Source / status |
| --- | --- | --- | --- |
| Google Drive for desktop | Windows | `DefaultMountPoint` (String: a drive letter or a folder; may use environment variables) under `HKLM\Software\Policies\Google\DriveFS`, `HKCU\Software\Google\DriveFS` and `HKLM\Software\Google\DriveFS` | Google Workspace Admin Help, "Advanced Drive for desktop configuration" (https://knowledge.workspace.google.com/admin/drive/advanced-drive-for-desktop-configuration). This value is a setting, so a mount point chosen in the app's own preferences is not in it. |
| Google Drive for desktop | Windows | Its virtual drive is found by the volume label `Google Drive` (or a file-system name containing "google"), via `GetVolumeInformationW` on the item's volume. The default mirror folders `~\My Drive` and `~\Google Drive` are also roots. | Unverified: the label, the file-system name and the mirror-folder defaults have not been checked against a real installation. Folders mirrored from outside My Drive (for example Documents) are not detected. |
| OneDrive | Windows | `HKCU\Software\Microsoft\OneDrive\Accounts\*\UserFolder` | Value names as used by OneDrive's own client; not formally documented. |
| Cloud Files API sync roots (OneDrive, Dropbox, iCloud, Box, …) | Windows | `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager\*\UserSyncRoots` (one value per user SID) | Microsoft, "Integrate a cloud storage provider" (cloud sync engines register here). Every user's roots are taken. |
| Dropbox | all | `info.json` (`personal`/`business` → `path`): `~/.dropbox` on Unix, `%LOCALAPPDATA%` and `%APPDATA%\Dropbox` on Windows. An unusable file adds the default `~/Dropbox`. | Dropbox Help Center, "Find the Dropbox folder location programmatically". |
| iCloud Drive and File Provider clouds | macOS | `~/Library/Mobile Documents` and `~/Library/CloudStorage/*`, plus those names anywhere, in any case | `SafetyPolicy.swift` `deniedNames`. |
| OneDrive (abraunegg client) | Unix | `sync_dir` in `$XDG_CONFIG_HOME/onedrive/config` (default `~/.config`); `~/OneDrive` always | The client's documented configuration option `sync_dir` (default `~/OneDrive`). |
| Nextcloud | Unix | Every `…\localPath=` key in `$XDG_CONFIG_HOME/Nextcloud/nextcloud.cfg`; `~/Nextcloud` always | Format of the desktop client's account settings as written by the client; not formally documented. |

Configuration files are untrusted: they are read only if they are regular files of at most 1 MiB (opened non-blocking on Unix), and only absolute paths become roots, which are then matched by identity.

Only the Google Drive admin page above was re-read while writing this; the other sources are cited from the clients' documentation as known, not re-checked.

Limitations: FUSE mounts such as rclone come back `Unknown` (sshfs `Network`). Linux clients that sync into an ordinary local folder and are not listed above (Insync, pCloud sync folders, Syncthing, MEGAsync, Seafile, ownCloud) are not detected and come back `Local`.

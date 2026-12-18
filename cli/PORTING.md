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

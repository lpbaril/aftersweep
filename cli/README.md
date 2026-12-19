# Aftersweep command-line tool

`aftersweep` finds what coding agents (Claude Code, Codex, Gemini CLI, OpenCode, Cursor Agent, bb)
leave behind, on Windows, Linux and macOS. It is one file with nothing else to install.

**This release only reports.** `scan` and `conversation` read; they never move, change or delete
anything of yours. The one thing they write is a private temporary folder of their own (an empty
git config for git's runs), removed when they finish. Removal (always to the Trash or Recycle Bin)
comes in a later release.

## What it finds

In your home folder, and in the folders directly in it that hold projects:

- **Worktrees**: linked git worktrees of your projects, and folders in a project's worktree folders
  (`.worktrees`, `.codex-worktrees`, `.claude/worktrees`) that git no longer lists.
- **Task folders and clones** that agents made and nobody has changed for 7 days.
- **Build output** (`node_modules`, `target`, `.next`, `dist`, `build`, `.venv`) that git ignores, in
  projects nobody has changed for 30 days.

For each one it shows the size, when it last changed, the branch, commits not pushed anywhere,
uncommitted or untracked files, stashes, whether something is working in it, and which agent
conversation made it. Data a project names as its own (a recordings folder listed in its
`.gitignore` or docs, for example) is shown as kept and never listed as a leftover. Agents' own
folders (`~/.claude`, `~/.codex` and the like) are read to find authors and are never listed.

**Unknown is never clean**: when something can't be checked (git fails, a folder can't be read,
processes can't be listed), the item says so and is never treated as idle, unchanged or safe.

## Install

Download the file for your system from a
[release](https://github.com/lpbaril/aftersweep/releases) tagged `cli-v<version>`:

| System | File |
| --- | --- |
| Linux, Intel or AMD (static, any distribution) | `aftersweep-<version>-linux-x86_64` |
| Linux, ARM (static, any distribution) | `aftersweep-<version>-linux-arm64` |
| Windows 11, Intel or AMD | `aftersweep-<version>-windows-x86_64.exe` |
| Windows 11, ARM | `aftersweep-<version>-windows-arm64.exe` |
| macOS 14 or later, Apple Silicon or Intel | `aftersweep-<version>-macos-universal` |

You may rename it to `aftersweep` (`aftersweep.exe` on Windows) and put it in a folder on your
`PATH`. Agents inside WSL are covered by running the Linux file inside WSL.

The files are not signed yet, so each system asks once:

- **Linux**: make it runnable with `chmod +x aftersweep-<version>-linux-x86_64`.
- **macOS**: run `chmod +x aftersweep-<version>-macos-universal`, then run it. macOS says it can't
  check it for malicious software: click **Done**, open **System Settings → Privacy & Security**,
  scroll to **Security**, click **Open Anyway** next to the message about the file, confirm, and run
  it again. The file isn't notarized, which is why macOS asks this.
- **Windows**: if Windows shows "Windows protected your PC", click **More info** and then **Run
  anyway**. You can also clear the download mark in PowerShell with
  `Unblock-File .\aftersweep-<version>-windows-x86_64.exe`. With Smart App Control turned on,
  Windows blocks unsigned programs and offers no way to run them.

## Check a download

Every file is built by this repository's GitHub workflow, which records a build attestation for it.
With the [GitHub CLI](https://cli.github.com):

```
gh attestation verify aftersweep-<version>-linux-x86_64 --repo lpbaril/aftersweep
```

Or compare it with `SHA256SUMS` from the same release, in the folder holding both:

```
sha256sum -c --ignore-missing SHA256SUMS            # Linux
shasum -a 256 -c --ignore-missing SHA256SUMS        # macOS
```

On Windows, in PowerShell (prints `True` when it matches):

```powershell
$file = "aftersweep-<version>-windows-x86_64.exe"
$expected = (Select-String -Path SHA256SUMS -SimpleMatch $file).Line.Split(" ")[0]
(Get-FileHash $file -Algorithm SHA256).Hash -eq $expected
```

## Use

```
aftersweep scan                     # a report for people
aftersweep scan --json              # one JSON document for scripts and agents
aftersweep scan --root <folder>     # also scan this folder (repeatable)
aftersweep conversation <path>      # how to reopen the conversation that made a leftover
```

- Progress goes to stderr; the report or JSON document goes to stdout, and nothing else does.
- `--root <folder>` adds a folder to scan besides the default ones; it never becomes a leftover
  itself. `conversation` takes the same `--root` options.
- `conversation` prints the commands that reopen the agent conversation that made a leftover (for
  example `claude --resume <id>`, `codex resume <id>` or `bb thread open <id>`), after a `cd` to its
  project. It only prints them.
- The JSON document is described in [docs/json-schema-v1.md](docs/json-schema-v1.md). It carries
  `"schema": 1`; unknown values are `null` with a problem saying why, never `0` or `false`.

Exit codes: `0` success (a scan that lists problems still succeeded: they are in the report), `1`
something was refused or failed (details on stderr), `2` the command line was wrong.

## What "in use" can see

Before an agent's leftover is treated as idle, `aftersweep` checks whether something is working in
it. Git's lock files and a change in the last 24 hours count on every system. Beyond that:

- **macOS**: processes whose current folder is in the item, from `lsof`.
- **Linux**: processes of your own user whose current folder is in the item, from `/proc`.
- **Windows**: programs holding open a file directly in the item, from the Restart Manager.
  **Windows can't see a terminal or program merely sitting in a folder**, nor files open deeper
  inside it. Close terminals and editors in a folder before treating it as unused.

When a check can't run, the item is marked "unknown", never idle.

## Requirements and privacy

- **git** must be installed: without it `aftersweep` stops with exit code `1`. On Windows, install
  [Git for Windows](https://git-scm.com/download/win). Full checks need **git 2.40 or later**; with
  an older git, git isn't asked at all: items carry the problem `git_too_old` and what git would
  have told stays unknown.
- `aftersweep` itself makes no network connections, and git is never asked to fetch. Git runs with
  hooks, filters and similar repository settings switched off, so no program a repository
  controls is started.
- If bb is installed (`~/.local/bin/bb`), `scan` and `conversation` run `bb thread search` to find
  which conversation made an item. That is bb's own local program, and it does whatever bb does.
- It never asks for administrator rights.

## Making a release (maintainers)

Push a tag `cli-v<major>.<minor>.<patch>` matching `version` in `Cargo.toml`. The
[CLI release workflow](../.github/workflows/cli-release.yml) builds and attests the files and creates a
draft. Publish it with `gh release edit cli-v<version> --draft=false --latest=false`; in the
browser, untick "Set as the latest release", since the latest release must stay the Mac app's.

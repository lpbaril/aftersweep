<p align="center"><img src="Resources/AppIcon.png" width="128" alt="The Aftersweep icon: a broom sweeping up two small leftover squares"></p>

# Aftersweep

[![Checks](https://github.com/lpbaril/aftersweep/actions/workflows/checks.yml/badge.svg)](https://github.com/lpbaril/aftersweep/actions/workflows/checks.yml)

A Mac cleanup app that sweeps up after your apps and your AI coding agents.

Aftersweep finds what deleted apps left in your Library folders, caches and build output you can safely
rebuild, and the git worktrees, task folders and test environments that agents like Claude Code and Codex
leave behind. Everything it removes goes to the Trash and is written to a cleanup history, so you can always
see what went, why, and how to get it back.

![Aftersweep's Overview: disk space, the four sections and how it keeps your files safe](docs/screenshot.webp)

## What it does

- **Uninstaller**: removes an app together with everything it left in your Library folders.
- **Leftovers**: compares your Library folders with every app and command-line tool on the Mac and lists
  data nothing uses any more.
- **Cleanup**: caches, logs and developer build output that tools recreate on their own.
- **Agent Leftovers**: finds stale git worktrees, agent task folders and build output in idle projects, and
  works out which agent conversation created each one. It only lists and measures them. To clean up, it opens
  that agent (or one you pick) in Terminal with a brief, so the agent can confirm with you what is stale.
- **Ask an Agent**: hands anything Aftersweep isn't sure about to an AI agent in Terminal, with rules it must
  follow.

## How it keeps your files safe

- Nothing is removed without you reviewing it first. Removed items go to the Trash, never straight to deletion.
- macOS system files, Apple's own data, Keychains and cloud-storage folders are never touched.
- Large things you might still want (AI models, backups, old downloads) are never pre-selected.
- Agents remove things only through `aftersweep-trash`, a helper that applies the same safety rules as the app
  and records every removal. For a git worktree it keeps the branch, keeps uncommitted work unless you say
  otherwise (and saves it as a patch first if you do), and never pushes anything.
- Data a project's own files name as data to keep (for example a recordings folder listed in its
  `.gitignore` or docs) is shown as kept and refused by the helper.
- The cleanup history lives in `~/Library/Application Support/Aftersweep/History`, as `history.jsonl` and a
  readable `history.md`.

## Download

Aftersweep needs macOS 14 Sonoma or later, on an Apple Silicon or Intel Mac.

1. Download `Aftersweep-<version>.zip` from the [latest release](https://github.com/lpbaril/aftersweep/releases/latest).
2. Open the zip and drag **Aftersweep** into your **Applications** folder.
3. Open Aftersweep.

Aftersweep is signed with a Developer ID and notarized by Apple, so it opens like any other app you download.

**Coming from 1.1.3 or older?** Those versions can't update themselves. Download the latest release once,
replace the old app in **Applications**, open it, and turn on [Full Disk Access](#full-disk-access) again.
From then on, updates install from inside the app.

## Updates

- The second time you open Aftersweep, it asks whether to check for updates automatically. You can change
  this any time in **Aftersweep → Settings → Updates**.
- **Aftersweep → Check for Updates…** checks right away.
- When a new version is out, **Install Update** downloads it and checks that it really comes from this project
  (signed with the project's update key, or by the same Apple developer if that key ever has to be replaced).
  **Install and Relaunch** then replaces the app and opens it again. If Aftersweep is in the middle of
  removing something, it waits until that's done.

Checking for updates is the only thing Aftersweep does online, and only if you agree. About once a day it
downloads a small feed file from this project's GitHub releases to see whether a new version is out. It sends
nothing else: no usage data and no system profile. GitHub sees what any download shows, such as your IP
address and the app's version.

## Build from source

You need Xcode or the Xcode Command Line Tools (Swift 5.10 or later).

```bash
git clone https://github.com/lpbaril/aftersweep.git
cd aftersweep
./build.sh            # builds dist/Aftersweep.app
./build.sh --install  # also copies it to /Applications
./build.sh --release  # builds for Apple Silicon and Intel and zips it (ad hoc signed, for testing)
```

Builds you make yourself don't check for updates; only published releases do. The maintainer publishes with
`./build.sh --publish`, which signs with a Developer ID, has Apple notarize the app and writes the update
feed; see `publish.env.example` for its settings.

Run the tests with `swift test`. They work only on temporary folders and a fake Trash, never on your files.
GitHub runs the same tests and the release build on every push and pull request.

## Full Disk Access

To find everything, Aftersweep needs Full Disk Access: open **System Settings → Privacy & Security → Full
Disk Access** and turn it on for Aftersweep. Without it, Aftersweep still cleans what it can see but misses
some leftovers. Full Disk Access stays on when Aftersweep updates itself.

## Command-line tool

`aftersweep`, a single-file command-line tool for Windows, Linux and macOS, finds the same agent
leftovers from a terminal, with a JSON output for scripts and agents. Its first release only
reports. See [cli/README.md](cli/README.md).

## Project layout

- `Sources/AftersweepCore`: scanners, safety rules, the removal helper and the cleanup history (no UI).
- `Sources/Aftersweep`: the SwiftUI app.
- `Tests/AftersweepCoreTests`: tests that run on a fake Mac in a temporary folder.
- `cli`: the command-line tool (Rust).
- `Resources/AppIcon.png`: the app icon.
- `docs`: design notes and implementation plans.

## License

MIT. See [LICENSE](LICENSE).

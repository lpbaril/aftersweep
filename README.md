# Aftersweep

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

## Requirements

- macOS 14 Sonoma or later
- Xcode or the Xcode Command Line Tools (Swift 5.10 or later) to build it

## Build and run

```bash
git clone https://github.com/lpbaril/aftersweep.git
cd aftersweep
./build.sh            # builds dist/Aftersweep.app
./build.sh --install  # also copies it to /Applications
```

Run the tests with `swift test`. They work only on temporary folders and a fake Trash, never on your files.

The app is signed ad hoc, not with a Developer ID, so macOS may refuse to open a copy you didn't build
yourself. Building from source avoids that.

To find everything, Aftersweep needs Full Disk Access: open **System Settings → Privacy & Security → Full
Disk Access** and turn it on for Aftersweep. Without it, Aftersweep still cleans what it can see but misses
some leftovers.

## Project layout

- `Sources/AftersweepCore`: scanners, safety rules, the removal helper and the cleanup history (no UI).
- `Sources/Aftersweep`: the SwiftUI app.
- `Tests/AftersweepCoreTests`: tests that run on a fake Mac in a temporary folder.
- `docs`: design notes and implementation plans.

## License

MIT. See [LICENSE](LICENSE).

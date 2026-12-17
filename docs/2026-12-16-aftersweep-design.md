# Aftersweep — design (approved 2026-12-16)

## Intent
Disk is 94% full (54 GB free). User installs/removes many test apps; dragging apps to Trash leaves support data
(~45 GB of orphans found: Citro Labs, com.google.AIEdgeEloquent, Dia, Topaz, Gling, Eddie AI). Wants an easy-to-run
cleaner + a real uninstaller.

## Goals
- Uninstaller: pick an installed app -> find bundle + every related file (bundle id / name match) across ~20 Library
  locations, launch agents/daemons, login items; review; remove.
- Leftovers: detect support data for apps no longer installed.
- Cleanup: user caches, logs, dev caches (npm, pip, uv, yarn, CoreSimulator, DerivedData, Homebrew), large old Downloads.
- Review before removal; show sizes and totals.

## Anti-goals / safety
- Never touch /System, Apple (com.apple.*) data, or anything outside an allow-listed set of roots.
- Default removal = move to Trash (recoverable). Separate explicit "Empty Trash".
- Large model caches (lm-studio, huggingface), Docker data, Downloads files: listed, never pre-selected.
- Root-owned files (/Library/...) need admin: removal via an authorized `osascript ... with administrator privileges` mv to Trash, only for paths returned by the scanner.

## Approach (chosen)
Native SwiftUI app built with Swift Package Manager (swiftc), wrapped into Aftersweep.app by a build script.
Alternatives rejected: local web UI (needs a server/Node, clunkier to launch); CLI script (not "easy to run").

## Builder's calls
- Name Aftersweep, macOS 14+ target, arm64.
- Full Disk Access onboarding banner with button opening the Privacy pane.

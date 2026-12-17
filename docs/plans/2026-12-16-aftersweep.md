# Aftersweep Implementation Plan

**Goal:** Native macOS app that fully uninstalls apps, finds leftovers of deleted apps, and cleans caches/junk safely.
**Architecture:** SwiftPM package: `AftersweepCore` (pure Foundation: layout, safety policy, matching, scanners, remover; unit-tested)
+ `Aftersweep` SwiftUI executable; `build.sh` wraps the binary into an ad-hoc-signed `Aftersweep.app`.
**Tech Stack:** Swift 6.4 toolchain in Swift 5 language mode, SwiftUI, XCTest, macOS 14+.
**Spec:** docs/2026-12-16-aftersweep-design.md

## Global Constraints
- Removal = move to Trash; permanent deletion only via explicit "Empty Trash" with confirmation.
- Every path passes `SafetyPolicy.isRemovable` before any removal (user or admin).
- Never remove com.apple.* data, /System, or non-App-Store Apple apps.
- Model caches, Docker data, Downloads (non-installers), simulators, backups: never preselected.

## Review Focus
1. Apple/system folder names appearing as "leftovers" -> must be filtered (MatcherTests).
2. Vendor-shared folders (e.g. Google, Adobe) when another app of that vendor is installed -> not offered in uninstall (FootprintTests).
3. Path tricks (`..`, the root folders themselves, ~/Library/Caches itself) -> refused (SafetyPolicyTests).
4. Root-owned files under /Library -> admin fallback, still policy-checked.
5. Apps deleted but still sitting in the Trash -> not counted as installed.

## Tasks
1. Core models, Layout, FileMeasure, SafetyPolicy + SafetyPolicyTests.
2. Matcher (canonical ids, signatures, match/related) + MatcherTests.
3. AppCatalog, FootprintScanner, LeftoverScanner + FootprintTests/LeftoverTests on temp dirs.
4. CleanupScanner (categories) + Remover (trash, admin fallback, empty trash).
5. SwiftUI app: Overview, Uninstaller, Leftovers, Cleanup, Trash; FDA onboarding.
6. build.sh + icon, build, install to /Applications, run against real disk (scan only), verify.

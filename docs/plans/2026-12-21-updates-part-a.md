# In-app updates, part A (Sparkle in the app) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add Sparkle 2 to the Aftersweep Mac app (updater, menu item, Settings switch, busy guard, framework embedded by `build.sh`), with update checks turned on only in builds that carry a feed URL and public key, so nothing changes for users until part B publishes a Developer ID release.

**Architecture:** Two small, Sparkle-free types in `AftersweepCore` hold the testable rules (`UpdateConfiguration` reads the feed URL and key from `Info.plist`; `UpdateGate` postpones a relaunch while the app is busy). The app target wraps `SPUStandardUpdaterController` in an `UpdaterModel` that starts only when a configuration exists. `build.sh` embeds `Sparkle.framework`, writes the two `Info.plist` keys only when both environment variables are set, and signs nested code ad hoc (part B switches to Developer ID).

**Tech Stack:** Swift 5.10 package (SwiftUI, macOS 14), Sparkle 2.11.0 via Swift Package Manager, XCTest, bash, GitHub Actions.

**Spec:** `docs/2026-12-21-updates-design.md` (part A of its "Phases").

## Global Constraints

- Sparkle `https://github.com/sparkle-project/Sparkle`, pinned `exact: "2.11.0"`, a dependency of the `Aftersweep` executable target only; `AftersweepCore` and `AftersweepCoreTests` never import Sparkle. Commit `Package.resolved`.
- macOS 14, universal (arm64 + x86_64), bundle ID `io.github.lpbaril.aftersweep`. Don't change `VERSION`/`BUILD_NUMBER`.
- No network contact before the user agrees: don't set `SUEnableAutomaticChecks` (Sparkle asks on the second launch); don't set `SUEnableSystemProfiling`. Don't enable `SURequireSignedFeed` or `SUVerifyUpdateBeforeExtraction`.
- `SUFeedURL` and `SUPublicEDKey` appear in `Info.plist` only when `build.sh` gets both `AFTERSWEEP_FEED_URL` and `AFTERSWEEP_SPARKLE_PUBLIC_KEY`; plain, `--install` and `--release` builds without them (including CI) carry neither.
- The headless helper `Aftersweep --agent-trash …` (see `Sources/Aftersweep/Entry.swift`) must keep working with Sparkle linked in, and never creates an updater.
- While `AppState.busy` is true, an update never relaunches the app.
- CI (`.github/workflows/checks.yml`) needs no secrets and stays green.
- Work on a branch from `public`. Commit with `git -c user.name=lpbaril -c user.email=10776277+lpbaril@users.noreply.github.com commit`. Before each commit, run the maintainer's private-words check on `git diff --cached` (the controller supplies it; it must find nothing). Never push; never touch `main` or `feature/agent-leftovers`.
- Tests use temp folders only. Never launch the built app's window, and never run the built binary in any mode other than `--agent-trash --help` (after Task 2, that mode reads and writes nothing). `NSHomeDirectory()` ignores `HOME`, so a fake `HOME` doesn't protect the real home.
- User-facing copy is fixed in the steps below; use it verbatim.

## Review Focus

1. Sparkle linked into the binary that also runs as the agents' helper: `Aftersweep --agent-trash --help` from the built `.app` must exit 0 and print the usage, with the framework found through the run path (Task 3, CI step).
2. A build made without the two variables must have no `SUFeedURL`/`SUPublicEDKey`, and the app must not start an updater (Task 1 tests; Task 3 CI check).
3. Only one of the two variables set must stop the build, never produce a half-configured app (Task 3, CI step).
4. A relaunch requested while busy must run exactly once, only after the work ends, and never again on a later busy cycle (Task 1 tests).
5. A feed URL that isn't `https` with a host, or a key that isn't a base64 32-byte value, must count as no configuration (Task 1 tests).

---

### Task 1: Update rules in AftersweepCore

**Files:**
- Create: `Sources/AftersweepCore/Updates.swift`
- Test: `Tests/AftersweepCoreTests/UpdatesTests.swift`

**Interfaces:**
- Produces:
  ```swift
  public struct UpdateConfiguration: Equatable, Sendable {
      public let feedURL: URL
      public let publicEDKey: String          // as written in Info.plist, whitespace trimmed
      public init?(infoDictionary: [String: Any]?)
  }

  @MainActor public final class UpdateGate {
      public init()
      public private(set) var isBusy: Bool
      public func setBusy(_ busy: Bool)
      /// true = postponed: `proceed` runs once, on the main actor, when the app stops being busy.
      /// false = not busy: the caller relaunches now and `proceed` is never stored.
      public func shouldPostponeRelaunch(_ proceed: @escaping @MainActor () -> Void) -> Bool
  }
  ```

- [ ] **Step 1: Write the failing tests** in `UpdatesTests.swift` (XCTest, `@testable import AftersweepCore`; the gate tests are `@MainActor`). Use `let key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="` (32 zero bytes) and `let feed = "https://github.com/lpbaril/aftersweep/releases/latest/download/appcast.xml"`.
  - `testConfigurationNeedsBothKeys`: `UpdateConfiguration(infoDictionary: nil)`, `[:]`, `["SUFeedURL": feed]` and `["SUPublicEDKey": key]` are all `nil`; `["SUFeedURL": feed, "SUPublicEDKey": key]` gives `feedURL.absoluteString == feed` and `publicEDKey == key`.
  - `testConfigurationRejectsBadFeedURLs`: with a valid key, each of `"http://example.com/appcast.xml"`, `"file:///tmp/appcast.xml"`, `"https:///appcast.xml"`, `""`, `"not a url"` and a non-string `42` gives `nil`.
  - `testConfigurationRejectsBadKeys`: with a valid feed, each of `""`, `"   "`, `"not-base64!"`, a base64 31-byte value (`"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="`), a 33-byte value (`"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"`) and a non-string `42` gives `nil`; `" \(key)\n"` is accepted and `publicEDKey == key`.
  - `testGateRelaunchesNowWhenIdle`: a new gate returns `false` and never calls `proceed`, also not after `setBusy(true)` then `setBusy(false)`.
  - `testGatePostponesWhileBusyAndRunsOnce`: after `setBusy(true)`, returns `true`; `proceed` count stays 0 after another `setBusy(true)`; becomes 1 after `setBusy(false)`; stays 1 after a further `setBusy(true)`/`setBusy(false)` cycle.
  - `testGateRunsEveryPendingRelaunchOnce`: two requests while busy; after `setBusy(false)` each `proceed` ran exactly once.

- [ ] **Step 2: Run them to see them fail**

  Run: `swift test --filter UpdatesTests`
  Expected: compile failure, `cannot find 'UpdateConfiguration' in scope`.

- [ ] **Step 3: Implement `UpdateConfiguration` and `UpdateGate` in `Sources/AftersweepCore/Updates.swift`** with the doc comments from the Interfaces block. Key check: trimmed string whose `Data(base64Encoded:)` is exactly 32 bytes. Feed check: `URL(string:)` with scheme `https` (case-insensitive) and a non-empty host. Pending relaunches run in request order and the list is emptied before they run.

- [ ] **Step 4: Run them to see them pass**

  Run: `swift test --filter UpdatesTests`, then `swift test`
  Expected: all pass (212 existing tests plus the new ones).

- [ ] **Step 5: Commit** `Sources/AftersweepCore/Updates.swift` and the test file: `git commit -m "Updates: feed configuration and a relaunch gate for busy work"` (with the identity flags).

---

### Task 2: Sparkle in the app

**Files:**
- Modify: `Package.swift`
- Create: `Package.resolved` (generated), `Sources/Aftersweep/Updates.swift`
- Modify: `Sources/Aftersweep/AftersweepApp.swift`, `Sources/Aftersweep/AgentSupport.swift` (`SettingsView`), `Sources/Aftersweep/AppState.swift` (`busy`), `Sources/Aftersweep/Entry.swift`

**Interfaces:**
- Consumes: `UpdateConfiguration(infoDictionary:)`, `UpdateGate` (Task 1); `AgentTrashCommand.usage`.
- Produces (app target, used only inside it):
  ```swift
  @MainActor @Observable final class UpdaterModel {
      init(configuration: UpdateConfiguration?, gate: UpdateGate)
      var isAvailable: Bool { get }                      // configuration != nil
      var canCheckForUpdates: Bool { get }               // false when unavailable
      var automaticallyChecksForUpdates: Bool { get set } // Sparkle's setting; false when unavailable
      func checkForUpdates()
  }
  ```
  `AppState` gains `let updateGate = UpdateGate()`, and `busy` gets `didSet { updateGate.setBusy(busy) }`.

- [ ] **Step 1: Add the dependency.** In `Package.swift`: `dependencies: [.package(url: "https://github.com/sparkle-project/Sparkle", exact: "2.11.0")]`; the `Aftersweep` target gets `.product(name: "Sparkle", package: "Sparkle")` and `linkerSettings: [.unsafeFlags(["-Xlinker", "-rpath", "-Xlinker", "@executable_path/../Frameworks"])]`. Run `swift package resolve` and keep the generated `Package.resolved`.

- [ ] **Step 2: Answer `--agent-trash --help` before touching any data.** In `Entry.main()`, before the `LegacyData` calls: if `args.first == "--agent-trash"` and `args.dropFirst().contains` `"--help"` or `"-h"`, `print(AgentTrashCommand.usage)` and `exit(0)`. Nothing else in the helper path changes.

- [ ] **Step 3: Implement `UpdaterModel` in `Sources/Aftersweep/Updates.swift`.**
  - With a configuration: create `SPUStandardUpdaterController(startingUpdater: true, updaterDelegate: <delegate>, userDriverDelegate: nil)`; mirror `updater.canCheckForUpdates` (KVO); `automaticallyChecksForUpdates` reads and writes `updater.automaticallyChecksForUpdates`.
  - Without one: create no controller; `canCheckForUpdates` and `automaticallyChecksForUpdates` are `false` and setting the latter does nothing.
  - The `SPUUpdaterDelegate` implements `updater(_:shouldPostponeRelaunchForUpdate:untilInvokingBlock:)` by returning `gate.shouldPostponeRelaunch { installHandler() }` (Sparkle calls it on the main thread).
  - `checkForUpdates()` without a configuration shows an `NSAlert` with message text `Updates aren't available in this copy` and informative text `This copy of Aftersweep was built on this Mac. Only published releases check for updates.`, with one **OK** button.

- [ ] **Step 4: Wire it into the app.** In `AftersweepApp`, add an `init()` that creates the `AppState` once and builds `@State private var updater` from it: `UpdaterModel(configuration: UpdateConfiguration(infoDictionary: Bundle.main.infoDictionary), gate: appState.updateGate)`, so both share one gate. Add `.commands { CommandGroup(after: .appInfo) { Button("Check for Updates…") { updater.checkForUpdates() }.disabled(updater.isAvailable && !updater.canCheckForUpdates) } }` and pass `updater` into `SettingsView` through the environment. In `SettingsView`, add a last section `Section("Updates")` with `Toggle("Check for updates automatically", isOn: <binding to updater.automaticallyChecksForUpdates>)`, disabled when `!updater.isAvailable`, followed by a `.callout` secondary caption: when available `When this is on, Aftersweep asks GitHub about once a day whether a new version is out.`, otherwise `Only published releases check for updates.`

- [ ] **Step 5: Build and test**

  Run: `swift build -c release` then `swift test`
  Expected: both succeed; all tests pass. (Don't run the built app.)

- [ ] **Step 6: Commit** the files above: `git commit -m "Sparkle in the app: Check for Updates, an automatic-checks switch, no relaunch while busy"`.

---

### Task 3: Embed Sparkle in the app bundle, and CI checks

**Files:**
- Modify: `build.sh`, `.github/workflows/checks.yml`, `README.md` ("Build from source" section)

**Interfaces:**
- Consumes: the app linking `Sparkle.framework` with run path `@executable_path/../Frameworks` (Task 2); the `--agent-trash --help` early exit (Task 2).
- Produces: `./build.sh --print-info-plist` (prints the `Info.plist` the build would write, builds nothing, exits 0; exits 1 on a configuration error); environment variables `AFTERSWEEP_FEED_URL` and `AFTERSWEEP_SPARKLE_PUBLIC_KEY` (part B's publishing mode sets them).

- [ ] **Step 1: Info.plist keys from the environment.** Move the plist text into a function used both by the build and by `--print-info-plist`. Both variables set: add `<key>SUFeedURL</key><string>$AFTERSWEEP_FEED_URL</string>` and `<key>SUPublicEDKey</key><string>$AFTERSWEEP_SPARKLE_PUBLIC_KEY</string>`. Neither: add nothing and print `No update feed: this build won't check for updates.` to stderr. Exactly one: print `Set both AFTERSWEEP_FEED_URL and AFTERSWEEP_SPARKLE_PUBLIC_KEY, or neither.` to stderr and exit 1 before building. `--print-info-plist` writes the plist to stdout only.

- [ ] **Step 2: Embed and sign the framework.** After copying the executable: copy `Sparkle.framework` from the `--show-bin-path` folder to `Contents/Frameworks/` with `ditto` (keeps symlinks); delete `Contents/Frameworks/Sparkle.framework/Versions/B/XPCServices` (the app isn't sandboxed). Replace `codesign --force --deep --sign - "$APP"` with ad-hoc signing inside-out, no `--deep`: `Versions/B/Autoupdate`, `Versions/B/Updater.app`, the framework, then the app. Keep the signing commands in one function so part B can switch the identity.

- [ ] **Step 3: Run the build locally**

  Run: `./build.sh --release`, then `codesign --verify --deep --strict dist/Aftersweep.app && echo ok`, then `otool -l dist/Aftersweep.app/Contents/MacOS/Aftersweep | grep -A2 LC_RPATH`
  Expected: build succeeds, prints `No update feed…`, `ok`, and a run path `@executable_path/../Frameworks`. Then, as the only run of the built binary: `dist/Aftersweep.app/Contents/MacOS/Aftersweep --agent-trash --help | head -1` prints `aftersweep-trash: move files to the Trash and record why in Aftersweep's cleanup history.`

- [ ] **Step 4: CI checks.** In `checks.yml`'s "Check the app" step, keep the existing lines and add:
  ```bash
  test -d dist/Aftersweep.app/Contents/Frameworks/Sparkle.framework
  test ! -e dist/Aftersweep.app/Contents/Frameworks/Sparkle.framework/Versions/B/XPCServices
  ! plutil -extract SUFeedURL raw dist/Aftersweep.app/Contents/Info.plist
  ! plutil -extract SUPublicEDKey raw dist/Aftersweep.app/Contents/Info.plist
  dist/Aftersweep.app/Contents/MacOS/Aftersweep --agent-trash --help | head -1 | grep -q '^aftersweep-trash: move files to the Trash'
  AFTERSWEEP_FEED_URL=https://example.invalid/appcast.xml AFTERSWEEP_SPARKLE_PUBLIC_KEY=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA= \
    ./build.sh --print-info-plist > /tmp/with-feed.plist
  test "$(plutil -extract SUFeedURL raw /tmp/with-feed.plist)" = https://example.invalid/appcast.xml
  test "$(plutil -extract SUPublicEDKey raw /tmp/with-feed.plist)" = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
  ! AFTERSWEEP_FEED_URL=https://example.invalid/appcast.xml ./build.sh --print-info-plist
  ```
  Run those lines locally once (after Step 3's build) and check each passes.

- [ ] **Step 5: README.** In "Build from source", after the `./build.sh` lines, add: `Builds you make yourself don't check for updates; only published releases do.`

- [ ] **Step 6: Final checks**

  Run: `swift test`, `./build.sh --release`, and the Step 4 lines.
  Expected: all pass.

- [ ] **Step 7: Commit** `build.sh`, `checks.yml` and `README.md`: `git commit -m "build.sh embeds Sparkle; update keys only when configured; CI checks the bundle and the helper"`.

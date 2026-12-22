# In-app updates, Developer ID signing and notarization

Status: approved direction (2026-12-21). Work comes in two parts (see "Phases"): part A can be built and
merged now; part B, and any release, waits until the maintainer's Apple Developer ID is active.

## Intent

Today a user learns about a new Aftersweep version only by checking the GitHub repository, then downloads
a zip, drags the app into Applications, clicks **Open Anyway** in System Settings and turns Full Disk Access
back on. The maintainer wants the app itself to say when a new version is available and install it when the
user clicks a button.

Three things make the current flow painful, and this design fixes all three together:

1. Nobody is told about updates.
2. The app is ad-hoc signed and not notarized, so macOS asks for **Open Anyway** once per version.
3. macOS ties Full Disk Access to the app's code signature, and an ad-hoc signature changes with every
   build, so every new version loses Full Disk Access.

## Goals

- The app checks for updates (after asking once) and offers **Install Update**, which downloads and
  verifies the update; **Install and Relaunch** then replaces and relaunches the app.
- A **Check for Updates…** menu item and a Settings switch for automatic checks.
- Releases are signed with the maintainer's Developer ID and notarized by Apple, so a downloaded app opens
  without **Open Anyway**, and Full Disk Access survives updates.
- Every release carries two signatures: Sparkle's EdDSA signature on the archive and the Developer ID
  signature on the app. The installed app accepts an update when either one matches its own (see "Which
  updates are accepted").
- The release steps stay one command on the maintainer's Mac.

## Non-goals

- Delta (binary diff) updates, beta channels, a Mac App Store version.
- Updating the command-line tool (`cli/`); it keeps its own `cli-v*` releases.
- Sandboxing the app.
- Notarizing or signing in GitHub Actions (CI keeps building, never publishes the Mac app).

## Anti-goals (a failure even if it works)

- Any network connection before the user agrees to update checks, or any data sent beyond what an update
  check needs (no system profiling, no analytics).
- Any way to publish a release that isn't signed with both the maintainer's Sparkle key and Developer ID, or
  to install an update that is signed with neither.
- Signing keys or Apple credentials leaving the maintainer's Mac: no keys in the repository, in CI secrets
  or in chat. Claude never types the maintainer's Apple passwords.
- Pull request checks that start needing the maintainer's certificate.

## Constraints and facts

- Swift Package (`Package.swift`), no dependencies today; the app bundle is assembled by `build.sh`
  (`swift build`, manual `Info.plist`, `codesign --force --deep --sign -`, `ditto` zip). No Xcode project.
- Bundle ID `io.github.lpbaril.aftersweep`; `CFBundleVersion` is `BUILD_NUMBER` in `build.sh` and already
  increases with every release (1.1.3 is build 5). Sparkle compares `CFBundleVersion`.
- The app makes no network connections today. Sparkle would be the first; the README must say so.
- The app starts other programs only as child processes or through `NSWorkspace` (git, lsof, mdfind, bb,
  `/usr/bin/osascript` for the administrator prompt, Terminal via `NSWorkspace.open`). None of these should
  need hardened-runtime entitlements; the builder confirms.
- GitHub `releases/latest` is always the Mac app: CLI releases are published with `--latest=false`
  (see the release rules in the maintainer's notes and `.github/workflows/cli-release.yml`).
- `.github/workflows/checks.yml` runs `swift test` and `./build.sh --release` on every push and pull request
  without any secrets. That must keep working.
- macOS 14 or later, universal (arm64 + x86_64).
- The app binary is also the agents' Trash-first helper: `Entry.swift` runs `Aftersweep --agent-trash …`
  headless before SwiftUI starts, and `AgentSupport.swift` writes `Bundle.main.executableURL` (normally
  `/Applications/Aftersweep.app/Contents/MacOS/Aftersweep`) into the agents' settings. That helper must keep
  working in every build: signed, hardened runtime, with Sparkle linked in, and after an update.
- Work lands like all public work: a branch from `public`, commits with the maintainer's GitHub no-reply
  identity, merged to `main` only with the maintainer's OK, then cherry-picked to the private feature
  branch. This design doc is public, like the other docs. Tagging and publishing a release happen only when
  the maintainer says so, each time.

## Approaches considered

| Approach | Trade-off | Outcome |
| --- | --- | --- |
| "Update available" notice that links to the release | Small change; installing stays manual, Open Anyway and Full Disk Access resets remain | Rejected: doesn't give one-click updates |
| Sparkle with the current ad-hoc signature, plus a self-made certificate to keep Full Disk Access | Free; Open Anyway stays for new users; a lost Sparkle key ends one-click updates for good (no key rotation without Developer ID) | Rejected once the maintainer chose to renew the Developer ID |
| **Sparkle 2 with Developer ID signing and notarization** | $99/year; adds notarization to each release; fixes all three problems; Sparkle's recommended setup and allows key rotation | **Chosen** by the maintainer |
| A hand-written updater | Security-sensitive code we would own forever | Rejected |

## Design

### What the user sees (decided with the maintainer)

- On the second launch, Sparkle's standard question: "Check for updates automatically?" with
  **Don't Check** and **Check Automatically**. Nothing is contacted before the answer.
- With checks on, Sparkle checks about once a day. When a newer version exists it shows its standard
  window: the version, the release notes, a checkbox "Automatically download and install updates in the
  future" (unticked by default), and **Skip This Version**, **Remind Me Later**, **Install Update**.
- **Install Update** downloads the update and verifies it. Sparkle's standard window then shows **Install and
  Relaunch**, which replaces the app and relaunches it. With automatic downloads on, the update is already
  there, so that one button is all the user clicks. (Seen in the end-to-end test, 2026-12-22.)
- **Aftersweep › Check for Updates…** in the app menu, after About. Clicking it is consent for that one
  check, even before the second-launch question is answered. (My call.)
- Settings gets a "Check for updates automatically" switch bound to Sparkle's setting. Before the user has
  answered the second-launch question it shows off and can be turned on; turning it on counts as the answer.
  (My call.)
- While Aftersweep is busy (removing, uninstalling, waiting on the administrator prompt; `AppState.busy`), an
  update is never installed and the app never relaunches: the install waits until the work is done, using
  Sparkle's delegate hooks for postponing a relaunch and for install-on-quit. (My call.)

### Sparkle integration

- Add Sparkle 2 (`https://github.com/sparkle-project/Sparkle`) as a Swift Package dependency of the app
  target only, pinned to an exact current 2.x version; commit `Package.resolved`. `AftersweepCore` and the
  tests don't depend on it.
- Use Sparkle's programmatic SwiftUI setup (`SPUStandardUpdaterController`), with the menu command added in
  `AftersweepApp` and the switch in `SettingsView`.
- `Info.plist` keys written by `build.sh`: `SUFeedURL`, `SUPublicEDKey`. Leave `SUEnableAutomaticChecks`
  unset so Sparkle asks on the second launch; `SUEnableSystemProfiling` off (Sparkle's default).
- Only publishing builds get the real feed URL and public key. Plain, `--install` and CI (`--release`)
  builds get neither: the updater isn't started and **Check for Updates…** says updates come only with
  published releases. So a local build can never "update" itself to the published release, and no build
  ships with a placeholder key. A test build may set a different feed URL and key explicitly for the
  end-to-end run. (My call.)
- Sparkle linked into the binary must not break the headless `--agent-trash` mode: the framework must load
  (or not be needed) when the binary runs as the helper, and the helper never starts the updater.
- `build.sh` copies `Sparkle.framework` into `Contents/Frameworks` preserving symlinks, and the app gets the
  `@executable_path/../Frameworks` run path.

### Feed

- The feed (`appcast.xml`) is uploaded as an asset of every Mac app release. `SUFeedURL` is
  `https://github.com/lpbaril/aftersweep/releases/latest/download/appcast.xml`, so the newest Mac release's
  feed is always the one read.
- The feed is generated with Sparkle's `generate_appcast` from a local folder of release archives kept
  outside git, with the release notes included in the item. The folder starts with 1.2.0: no ad-hoc 1.1.x
  version is ever listed in the feed. (My call.)
- The feed depends on the Mac app staying GitHub's Latest release. Besides the CLI workflow's existing
  guard, the release steps end with a check that `releases/latest` is the new Mac release and that the
  feed URL serves a feed naming the new version. (My call.)
- Archive format stays a zip of the app (as today), so the GitHub download and the update are the same file.

### Which updates are accepted (decided by the maintainer, 2026-12-22)

- Keep Sparkle's standard rule: an update is installed when the archive is signed with the Sparkle key the
  installed app knows, **or** the new app is signed by the same Apple developer. Sparkle has no setting that
  requires both. An earlier version of this document asked for both.
- Why: the second path is what allows a lost Sparkle key to be replaced. The new app carries the new key, its
  archive is signed with that key, and the Developer ID vouches for it.
- The cost: someone who steals only the Sparkle key, or only the Developer ID certificate, could sign an
  update that the app accepts, if they could also change the feed or the download on GitHub. Both keys stay
  on the maintainer's Mac.
- Don't turn on `SURequireSignedFeed` / `SUVerifyUpdateBeforeExtraction`. With a zip archive they would make
  the Sparkle key mandatory, so a lost key would mean reinstalling by hand, and still not require the
  Developer ID.
- `build.sh --publish` is stricter than the app: it writes a feed only for an archive that is EdDSA-signed,
  with an app inside that is Developer ID-signed and notarized.

### Signing and notarization

- Releases are signed with the maintainer's **Developer ID Application** certificate, with the hardened
  runtime (`--options runtime`) and a secure timestamp, signing nested code inside-out (Sparkle's helpers,
  the framework, then the app) rather than `--deep`. The app isn't sandboxed, so Sparkle's XPC services may
  be removed as Sparkle documents; builder's call.
- Then: zip the app, submit it with `xcrun notarytool submit --wait` using a keychain profile, staple the
  ticket to the app (`xcrun stapler staple`), and zip the stapled app again as the release archive.
- Then sign the archive with Sparkle's key and regenerate the feed.

### Release command

- `./build.sh --release` keeps its current meaning for CI: a universal zip, ad-hoc signed, no network
  credentials needed. It must say clearly that this zip is not for publishing.
- When the Developer ID identity and the notarization keychain profile are configured on the Mac (names
  given by environment variables or a local, git-ignored config file; builder's call), a publishing mode
  does the signing, notarization, stapling, Sparkle signature and feed generation, and refuses to write a
  feed for an archive that isn't notarized and Developer ID-signed.
- The maintainer's release steps (version bump, build, tag, `gh release create` with the zip and
  `appcast.xml`, release notes) are updated in `README.md` and in the maintainer's notes.

### One-time setup the maintainer does (Claude guides, never types passwords)

1. Renew the Apple Developer Program membership and create or download a **Developer ID Application**
   certificate into the login keychain.
2. Store notarization credentials: `xcrun notarytool store-credentials <profile>` with an app-specific
   password or an App Store Connect API key, typed by the maintainer.
3. Create the Sparkle key with Sparkle's `generate_keys` (it saves the private key in the login keychain and
   prints the public key for `SUPublicEDKey`), then export a backup with `generate_keys -x <file>` and keep
   it in the maintainer's password manager, then delete the file.

### Moving users over

- Version **1.2.0** is the first Developer ID, Sparkle-enabled release. Users of 1.1.3 or older install it by
  hand one last time and turn on Full Disk Access once more; the release notes say so. From then on,
  updates are one click and Full Disk Access is kept.

### Documentation

- README: new install steps without Open Anyway; an "Updates" section; a privacy note that, only if the user
  agrees, Aftersweep checks GitHub for a new version about once a day and sends nothing else; the Full Disk
  Access note no longer says it must be turned on again after each version.

### CI

- `checks.yml` keeps building `./build.sh --release` without secrets (ad-hoc), now including Sparkle.
  No signing or notarization in CI.

### Testing

- Unit tests can't exercise Sparkle itself; add what is testable (for example that a publishing build's
  `Info.plist` has the feed URL and public key and other builds have neither, and that the framework is
  embedded and loads).
- The built app's `--agent-trash` helper is run (on a temp folder and fake Trash only) from an ad-hoc build
  in CI and from the Developer ID, hardened-runtime build before release, and again after the end-to-end
  update. A helper call made while Sparkle is replacing the app may fail; that's acceptable as long as it
  fails without touching any file.
- Before publishing 1.2.0, an end-to-end run on the maintainer's Mac: an older Sparkle-enabled build with a
  lower `CFBundleVersion` finds a newer one through a test feed (not the real release), installs it,
  relaunches, keeps Full Disk Access, and Gatekeeper accepts it (`spctl --assess`). Also check that a
  tampered archive is refused, and so is an app that isn't Developer ID-signed and comes with another
  Sparkle key.
- Test copies are unregistered from Launch Services and removed afterwards (`lsregister -u`), so stale
  copies don't confuse macOS.

## Phases (my call)

- **Part A, now:** Sparkle as a dependency, the updater, menu item, Settings switch and busy guard; `build.sh`
  embedding the framework; feed URL and key only in publishing builds (so none exist yet); tests and CI
  green. Can be reviewed and merged to `main`; nothing is released.
- **Part B, once the Developer ID is active:** the one-time setup, the publishing mode (Developer ID
  signing, hardened runtime, notarization, stapling, Sparkle signature, feed), the end-to-end test, README
  and release-step updates, then 1.2.0 when the maintainer says to release it.

## Left to the builder

- Exact Sparkle version, how the framework is fetched for `build.sh` (SwiftPM artifacts), and whether to
  drop the XPC services.
- How the publishing mode is selected and configured, and where the local archive folder lives.
- How the test feed for the end-to-end run is served.
- Whether hardened runtime needs any entitlement after testing (expected: none).

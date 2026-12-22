# In-app updates, part B (Developer ID, notarization, feed, 1.2.0) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Publish Aftersweep 1.2.0 as the first Developer ID-signed, notarized release with a Sparkle feed. From then on, users get one-click updates and keep Full Disk Access.

**Architecture:**
- `build.sh` gains a publishing mode, `--publish`, which does the following in order:
  1. builds the universal app;
  2. signs it with the maintainer's Developer ID, hardened runtime and a secure timestamp, nested code first;
  3. notarizes and staples it;
  4. checks the result with `codesign`, `stapler` and `spctl`;
  5. zips it, signs the zip with the Sparkle key and writes a one-item `appcast.xml`.
- `./build.sh --check-publishable <app>` runs the same checks on any app. CI uses it to prove that an ad-hoc app is refused.
- Configuration lives in environment variables or a git-ignored `publish.env`, so nothing secret is in the repository.
- An end-to-end run on the maintainer's Mac uses two test builds and a local feed on `127.0.0.1`. It proves the update installs, relaunches, keeps Full Disk Access and refuses bad archives. Then 1.2.0 is released, only when the maintainer says so.

**Tech Stack:** bash, `codesign`, `xcrun notarytool`/`stapler`, `spctl`, Sparkle 2.11.0 tools (`generate_keys`, `generate_appcast` in `.build/artifacts/sparkle/Sparkle/bin`), Swift/XCTest, GitHub Actions, `gh`.

**Spec:** `docs/2026-12-21-updates-design.md` (part B of its "Phases"). Part A is merged: `docs/plans/2026-12-21-updates-part-a.md`.

## Global Constraints

- **Secrets stay on the Mac.** No keys, passwords, team IDs or certificate names go in the repository, CI or chat. Signing identity, notary profile and Sparkle key account come from environment variables or `publish.env`, which is git-ignored. Claude never types the maintainer's Apple passwords: the maintainer runs `notarytool store-credentials` and any step that asks for one.
- **CI needs no secrets.** `.github/workflows/checks.yml` never signs or notarizes, and `./build.sh` and `./build.sh --release` stay ad hoc.
- **Feed URL** of a published build: exactly `https://github.com/lpbaril/aftersweep/releases/latest/download/appcast.xml`. Archive URLs in the feed: `https://github.com/lpbaril/aftersweep/releases/download/v<VERSION>/Aftersweep-<VERSION>.zip`.
- **No feed for an unchecked app.** `--publish` writes `appcast.xml` only for an app that passes all of these:
  - `codesign --verify --deep --strict`;
  - authority `Developer ID Application`;
  - the hardened-runtime flag;
  - `xcrun stapler validate`;
  - `spctl --assess --type execute`.
- Leave `SURequireSignedFeed`/`SUVerifyUpdateBeforeExtraction` off, and leave `SUEnableAutomaticChecks` and system profiling unset, as in part A.
- **Version numbers:** 1.2.0 is `VERSION=1.2.0`, `BUILD_NUMBER=6`. Test builds take their version only from `AFTERSWEEP_VERSION`/`AFTERSWEEP_BUILD_NUMBER`, never from edits to `build.sh`.
- **Never run the app's agent helper for real.** The built binary may run only as `--agent-trash --help`, because the helper always uses the real home (`NSHomeDirectory()` ignores `HOME`). The end-to-end run launches only test copies, never `/Applications/Aftersweep.app`. In the app, no removal or review button and no Empty Trash is clicked. Test copies are unregistered with `lsregister -u` and deleted afterwards.
- Branch from `public`; commit with `git -c user.name=lpbaril -c user.email=10776277+lpbaril@users.noreply.github.com commit`; run the maintainer's private-words check on every staged diff. Pushing, merging, tagging and releasing each need the maintainer's word.

## Review Focus

1. **Lost or wrong setting:** `--publish` with no identity, no notary profile, no Sparkle key or no release notes stops before building and names what is missing. It never produces an ad-hoc or half-signed zip with a feed (Task 2 CI check).
2. **Rejected notarization:** when Apple's answer is `Invalid` (or anything but `Accepted`), the run stops and prints `notarytool log`, and no feed is written (Task 2 Step 4).
3. **Leftover run path:** with the hardened runtime, the app must still start without the absolute Xcode-toolchain run path. `--publish` deletes it, and the signed app's `--agent-trash --help` must still run (Task 2 Step 5).
4. **Feed rules:** a published build's feed is exactly the GitHub URL, and only test builds may use `http://127.0.0.1`. Any other feed URL or key is refused by `build.sh`, and the app ignores it (Task 1).
5. **Install safety:** an update archive that is tampered with, or signed with neither the app's Sparkle key nor the maintainer's Developer ID, is refused by the installed app (Task 4). Either signature is enough for Sparkle; the design says why.

---

### Task 1: Feed rules for test feeds and stricter `build.sh` checks

**Files:**
- Modify: `Sources/AftersweepCore/Updates.swift`, `Tests/AftersweepCoreTests/UpdatesTests.swift`, `build.sh`, `.github/workflows/checks.yml`

**Interfaces:**
- Produces:
  - `UpdateConfiguration(infoDictionary:)` also accepts `http://127.0.0.1:<port>/…` and `http://localhost:<port>/…`, for test builds.
  - `build.sh` checks both feed values with the same rules as the app, plus a check for the published URL.
  - Info.plist gets `NSAppTransportSecurity` → `NSAllowsLocalNetworking` = true only when the feed URL is a loopback `http` URL.

- [ ] **Step 1: Failing tests** in `UpdatesTests.swift`:
  - `testConfigurationAcceptsLoopbackHTTPForTests`: `http://127.0.0.1:8123/appcast.xml` and `http://localhost:8123/appcast.xml` are accepted.
  - `testConfigurationRejectsOtherHTTP`: `http://192.168.1.2/appcast.xml`, `http://example.com/appcast.xml` and `http://127.0.0.1.example.com/appcast.xml` give `nil`.
  - Keep `testConfigurationRejectsBadFeedURLs` unchanged; its `http://example.com/appcast.xml` case must still give `nil`.
- [ ] **Step 2:** `swift test --filter UpdatesTests`. Expected: the loopback test fails.
- [ ] **Step 3: Implement.** A URL is accepted when either:
  - its scheme is `https` with a non-empty host; or
  - its scheme is `http` and its host is exactly `127.0.0.1` or `localhost`.
  
  Update the type's doc comment to say loopback `http` is for test builds only.
- [ ] **Step 4:** `swift test`. Expected: all pass.
- [ ] **Step 5: `build.sh` value checks**, run before building and also for `--print-info-plist`. The script stops with exit 1 and names the variable when:
  - the feed URL is neither `https://<host>/…` nor `http://127.0.0.1…`/`http://localhost…`;
  - the key is not base64 of 32 bytes (`printf %s "$KEY" | base64 -D | wc -c` must be 32).
  
  When the feed is loopback `http`, write the ATS exception into the plist.
- [ ] **Step 6: CI** (`checks.yml`, "Check the app" step). The negative checks use `if …; then exit 1; fi`, because bash `-e` ignores `! cmd`:
  - only the key set → exit 1, and stderr contains `Set both`;
  - only the feed URL set → exit 1, and stderr contains `Set both`;
  - a bad key → exit 1;
  - `http://example.com/a.xml` → exit 1;
  - a loopback feed → the plist has `NSAllowsLocalNetworking` true.
  
  Run the step locally with `bash -e` and check each case.
- [ ] **Step 7: Commit:** `git commit -m "Updates: loopback test feeds, and build.sh checks feed values like the app"`.

---

### Task 2: Publishing mode in `build.sh`

**Files:**
- Modify: `build.sh`, `.gitignore`, `.github/workflows/checks.yml`
- Create: `publish.env.example` (variable names only, with comments; no values)

**Interfaces:**
- Consumes: the Task 1 value checks; part A's `sign_app` and `info_plist` functions.
- Produces:
  - `./build.sh --publish` writes `dist/Aftersweep-<VERSION>.zip` (notarized and stapled) and `dist/appcast.xml`.
  - `./build.sh --check-publishable <app>`: exit 0 if the app passes all five checks in Global Constraints; exit 1 otherwise, printing which check failed.
  - Variables: `AFTERSWEEP_SIGN_IDENTITY`, `AFTERSWEEP_NOTARY_PROFILE`, `AFTERSWEEP_SPARKLE_ACCOUNT` (default `ed25519`, Sparkle's own default), `AFTERSWEEP_RELEASE_NOTES` (a Markdown file), optional `AFTERSWEEP_FEED_URL`/`AFTERSWEEP_DOWNLOAD_URL_PREFIX` (test runs only), `AFTERSWEEP_VERSION`/`AFTERSWEEP_BUILD_NUMBER`.
  - `build.sh` reads `publish.env` from the repo root if it exists.

- [ ] **Step 1: Refusals first (CI-testable).** `--publish` stops before building, naming the missing piece, when:
  - the identity, notary profile or release notes file is missing;
  - `security find-identity -v -p codesigning` doesn't list the identity;
  - `generate_keys --account "$AFTERSWEEP_SPARKLE_ACCOUNT" -p` prints no key.
  
  The public key and the default feed URL come from those values, not from environment overrides; only test runs override the feed. In CI, check that `./build.sh --publish` with no variables exits 1 before any `swift build` output.
- [ ] **Step 2: `--check-publishable`.**
  - It runs the five checks in order and prints the first failure.
  - In CI, `./build.sh --check-publishable dist/Aftersweep.app` on the ad-hoc build must exit 1 with a message naming the Developer ID check.
  - Make `--release` print `This zip is ad-hoc signed and not for publishing; use --publish.` after zipping.
- [ ] **Step 3: Signing.**
  - In `--publish`, before signing, delete the absolute Xcode-toolchain run path: every `LC_RPATH` that starts with `/Applications/` or `/Library/Developer/` goes, via `install_name_tool -delete_rpath`. Keep `/usr/lib/swift`, `@loader_path` and `@executable_path/../Frameworks`.
  - `sign_app` takes the identity. With a real identity, each `codesign` gets `--options runtime --timestamp`, in this order: `Autoupdate`, `Updater.app`, the framework, the app.
  - No entitlements, because the app sends no Apple Events itself; `osascript` is a child process.
- [ ] **Step 4: Notarize and staple.**
  - Zip with `ditto -c -k --keepParent`.
  - Run `xcrun notarytool submit <zip> --keychain-profile "$AFTERSWEEP_NOTARY_PROFILE" --wait --output-format json`, and read `status` with `plutil -extract status raw -`.
  - Anything but `Accepted`: print `xcrun notarytool log <id> --keychain-profile …` and exit 1.
  - Then run `xcrun stapler staple` and `--check-publishable`, and zip the stapled app as `dist/Aftersweep-<VERSION>.zip`.
- [ ] **Step 5: Smoke check** of the signed app:
  - `Contents/MacOS/Aftersweep --agent-trash --help` exits 0 and prints the usage line;
  - `otool -l` shows no `/Applications/` run path.
- [ ] **Step 6: Feed.**
  - Make a fresh folder `dist/feed`, with the zip and the release notes copied in as `Aftersweep-<VERSION>.md`.
  - Run `generate_appcast --account "$AFTERSWEEP_SPARKLE_ACCOUNT" --download-url-prefix "<prefix>" --embed-release-notes --maximum-versions 1 -o dist/appcast.xml dist/feed`. The prefix is the GitHub release URL, or `AFTERSWEEP_DOWNLOAD_URL_PREFIX` for tests.
  - Then check that `dist/appcast.xml` names `<VERSION>`, `BUILD_NUMBER` and an `sparkle:edSignature`.
  - The feed lists only the newest version. It is built fresh each release, so no archive folder has to be kept (my call: Sparkle only needs the newest item for full-zip updates).
- [ ] **Step 7: `.gitignore`** gets `publish.env`. `publish.env.example` lists the variables with one comment line each.
- [ ] **Step 8:** Run `swift test`, `./build.sh --release` and the CI step locally. Expected: all pass, and the two new refusals behave as Steps 1 and 2 say.
- [ ] **Step 9: Commit:** `git commit -m "build.sh --publish: Developer ID, hardened runtime, notarization, stapling and a Sparkle feed"`.

---

### Task 3: One-time setup on the maintainer's Mac (the maintainer does it; Claude checks)

**Files:** none in git. Create `publish.env` (git-ignored) only with names the maintainer gives.

- [ ] **Step 1: Developer ID certificate.**
  - The maintainer creates a **Developer ID Application** certificate: Xcode → Settings → Accounts → the team → Manage Certificates → + → Developer ID Application. This needs the Account Holder role.
  - Check: `security find-identity -v -p codesigning | grep -c "Developer ID Application"` prints 1 or more.
- [ ] **Step 2: Notary credentials.**
  - The maintainer makes an app-specific password at account.apple.com, then runs `xcrun notarytool store-credentials aftersweep-notary --apple-id <their Apple ID> --team-id <team ID>` and types the password themselves.
  - Check: `xcrun notarytool history --keychain-profile aftersweep-notary` lists submissions (possibly none) without an error.
- [ ] **Step 3: Sparkle key** (needs the maintainer's OK, because it creates a key).
  - Run `generate_keys` (default account `ed25519`). It saves the private key in the login keychain and prints the public key.
  - Then the maintainer runs `generate_keys -x <file>`, stores the file in their password manager and deletes it.
  - Check: `generate_keys -p` prints the same public key.
- [ ] **Step 4: `publish.env`** with `AFTERSWEEP_SIGN_IDENTITY="Developer ID Application: …"` (copied from `find-identity`) and `AFTERSWEEP_NOTARY_PROFILE=aftersweep-notary`. Check: `git status --porcelain` doesn't list it.

---

### Task 4: End-to-end update test (needs Task 3; on the maintainer's Mac)

**Files:** none in git. Work in a scratch folder `E2E` outside the repo; the feed is served from `E2E/feed`.

- [ ] **Step 1: Build A**, a test build:
  - versions: `AFTERSWEEP_VERSION=1.2.0-test.1 AFTERSWEEP_BUILD_NUMBER=90`;
  - feed: `AFTERSWEEP_FEED_URL=http://127.0.0.1:8123/appcast.xml`, `AFTERSWEEP_DOWNLOAD_URL_PREFIX=http://127.0.0.1:8123/`;
  - run `./build.sh --publish` with those set. It is notarized and stapled.
  
  Unzip A into `E2E/A/` and keep its zip.
- [ ] **Step 2: Build B** the same way with `1.2.0-test.2`/`91`, a short release notes file, and its feed. Copy B's zip and `appcast.xml` into `E2E/feed`. Serve the folder with `python3 -m http.server 8123 --bind 127.0.0.1 --directory E2E/feed` in the background.
- [ ] **Step 3: Before the first launch,** record which `SU*` keys the real app's settings already have: `defaults read io.github.lpbaril.aftersweep 2>/dev/null | grep -o '"\?SU[A-Za-z]*' | sort -u > E2E/su-before.txt`. Expected: none, because 1.1.x has no Sparkle. The test copies share these settings with the real app.
- [ ] **Step 4: Install-time checks on A:**
  - `spctl --assess --type execute -vv E2E/A/Aftersweep.app` says `accepted` and `source=Notarized Developer ID`;
  - `--agent-trash --help` runs;
  - `/Applications/Aftersweep.app` must not be running.
- [ ] **Step 5: Launch A** with `open E2E/A/Aftersweep.app`.
  - The maintainer grants it Full Disk Access in System Settings. **Quit & Reopen** there may open the copy in `/Applications` instead, because both have the same app ID: quit that copy and open A again.
  - On the second launch, Sparkle asks about automatic checks; answer **Check Automatically**.
  - Use **Check for Updates…** → the window shows `1.2.0-test.2` and its notes → **Install Update** → **Install and Relaunch**.
  - Check: the app relaunches as build 91 (`plutil -extract CFBundleVersion raw E2E/A/Aftersweep.app/Contents/Info.plist` = `91`), and the Full Disk Access strip doesn't appear. Only navigation; no Scan result is acted on.
- [ ] **Step 6: Refusals.**
  - Make the archive at the feed's URL a tampered copy of B (one byte changed with `printf` at an offset inside the zip). Reinstall A, check for updates, and see Sparkle refuse it.
  - Then play a stranger: a copy of B whose `SUPublicEDKey` is a second key, signed ad-hoc, zipped, and signed with that second key (`sign_update --account aftersweep-test`; put the signature and length in the feed). See Sparkle refuse it too. Leaving B's own key in the app would not test this: Sparkle refuses that archive just because the key and the signature don't match.
  - The second key is created only for this test with `generate_keys --account aftersweep-test` and deleted afterwards with `security delete-generic-password -a aftersweep-test`.
- [ ] **Step 7: Clean-up.**
  - Stop the server.
  - Quit the test copy, then delete only the `SU*` keys that are not in `E2E/su-before.txt` (`defaults delete io.github.lpbaril.aftersweep <key>`), so the real 1.2.0 still asks on its second launch. Never touch other keys, such as `agentKind`.
  - `lsregister -u` each test copy, then delete `E2E`.
  - Check that `lsregister -dump | grep -c "E2E/"` prints 0.

---

### Task 5: README and release steps

**Files:**
- Modify: `README.md`

- [ ] **Step 1:**
  - Install steps without **Open Anyway**: download, unzip, move to Applications, open.
  - Note that 1.1.3 or older must be replaced by hand once, and that Full Disk Access is asked once more.
  - An **Updates** section: Aftersweep asks on its second launch whether to check automatically; **Check for Updates…** is in the app menu; one click installs.
  - A privacy note: only if you agree, Aftersweep asks GitHub about once a day whether a new version is out, and sends nothing else.
  - The Full Disk Access note no longer says it resets with every version.
  - In "Build from source", one line: maintainers publish with `./build.sh --publish` (see `publish.env.example`).
- [ ] **Step 2: Commit:** `git commit -m "README: Developer ID install, in-app updates and what they send"`.
- [ ] **Step 3:** Open the pull request for Tasks 1, 2 and 5 at the maintainer's word. Merge it right before Task 6, so the README never describes a release that isn't out yet.

---

### Task 6: Release 1.2.0 (only when the maintainer says to)

- [ ] **Step 1:**
  - Set `VERSION=1.2.0` and `BUILD_NUMBER=6` in `build.sh`; commit `Version 1.2.0`.
  - Cherry-pick to the feature branch.
  - Push at the maintainer's word, and wait for Checks to pass.
- [ ] **Step 2:** Write the notes in `dist/notes-1.2.0.md`:
  - what's new;
  - this is a one-time manual install for 1.1.x users, with Full Disk Access turned on once more;
  - the zip's SHA-256.
  
  Then run `./build.sh --publish` with `AFTERSWEEP_RELEASE_NOTES` pointing to it.
- [ ] **Step 3: Verify:**
  - the version with PlistBuddy;
  - `lipo -archs` gives `x86_64 arm64`;
  - `--check-publishable`;
  - the zip's file list matches 1.1.3 apart from `Contents/Frameworks` and `_CodeSignature`;
  - `appcast.xml` names 1.2.0 / 6 and the v1.2.0 download URL.
  
  Unregister and delete any extracted copy.
- [ ] **Step 4:** Tag `v1.2.0` (annotated, public identity). Run `gh release create v1.2.0 dist/Aftersweep-1.2.0.zip dist/appcast.xml --title "Aftersweep 1.2.0" --notes-file dist/notes-1.2.0.md --latest --verify-tag`.
- [ ] **Step 5: Check after publishing:**
  - `gh release view --json tagName` with no tag (Latest) is `v1.2.0`;
  - `curl -sL https://github.com/lpbaril/aftersweep/releases/latest/download/appcast.xml` names 1.2.0;
  - the downloaded zip's SHA-256 matches the notes;
  - `spctl --assess` on a fresh download (unzipped in a scratch folder, then unregistered and deleted) says `Notarized Developer ID`.

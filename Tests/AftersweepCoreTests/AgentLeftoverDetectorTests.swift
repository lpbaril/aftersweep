import XCTest
@testable import AftersweepCore

final class AgentLeftoverDetectorTests: XCTestCase {
    let mac = FakeMac()
    var home: URL { mac.layout.home }

    /// A detector whose clock is two days ahead, so freshly made test folders are not "changed in the last 24 h".
    func detector(now: Date = Date().addingTimeInterval(2 * 86_400),
                  processes: @escaping () -> [String]? = { [] }, git: GitRunner = GitRunner()) -> AgentLeftoverDetector {
        AgentLeftoverDetector(layout: mac.layout, git: git, now: now, processDirectories: processes)
    }

    func items(_ d: AgentLeftoverDetector) -> [AgentLeftover] { d.scan().groups.flatMap(\.items) }

    /// A repo with a pushed `main`, so only later commits count as unpushed.
    func repoWithRemote(_ name: String) -> URL {
        let repo = mac.gitRepo(home.appendingPathComponent(name))
        let origin = mac.root.appendingPathComponent("\(name)-origin.git")
        mac.git(["init", "-q", "--bare", origin.path], in: mac.root)
        mac.git(["remote", "add", "origin", origin.path], in: repo)
        mac.git(["push", "-q", "-u", "origin", "main"], in: repo)
        return repo
    }

    func addCommit(_ name: String, in dir: URL) {
        mac.file(dir.appendingPathComponent(name))
        mac.git(["add", "-A"], in: dir)
        mac.git(["commit", "-q", "-m", name], in: dir)
    }

    func testLinkedWorktreeIsFoundWithBranchAndUnpushedCount() {
        let repo = repoWithRemote("proj")
        let wt = home.appendingPathComponent("wt")
        mac.git(["worktree", "add", "-q", wt.path, "-b", "codex/x"], in: repo)
        addCommit("a.txt", in: wt)
        addCommit("b.txt", in: wt)

        let found = items(detector()).first { $0.url.path == wt.path }
        XCTAssertEqual(found?.kind, .worktree)
        XCTAssertEqual(found?.branch, "codex/x")
        XCTAssertEqual(found?.unpushedCommits, 2)
        XCTAssertEqual(found?.markers, [.codex])
        XCTAssertEqual(found?.project?.path, repo.path)
        XCTAssertEqual(found?.detached, false)
        XCTAssertEqual(found?.dirtyFiles, [])
        XCTAssertGreaterThan(found?.size ?? 0, 0)
    }

    func testDirtyFilesListsNonIgnoredChanges() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        mac.file(repo.appendingPathComponent(".gitignore"))
        let wt = home.appendingPathComponent("wt")
        mac.git(["worktree", "add", "-q", wt.path, "-b", "feature"], in: repo)
        mac.file(wt.appendingPathComponent("scratch.txt"))
        let found = items(detector()).first { $0.url.path == wt.path }
        XCTAssertEqual(found?.dirtyFiles, ["scratch.txt"])
    }

    func testDetachedWorktreeIsMarkedDetached() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        let wt = home.appendingPathComponent("wt")
        mac.git(["worktree", "add", "-q", "--detach", wt.path], in: repo)
        let found = items(detector()).first { $0.url.path == wt.path }
        XCTAssertEqual(found?.detached, true)
        XCTAssertNil(found?.branch)
        XCTAssertNotNil(found?.head)
    }

    func testMainCheckoutIsNeverACandidate() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        XCTAssertNil(detector().classify(repo))
        XCTAssertFalse(items(detector()).contains { $0.url.path == repo.path })
    }

    func testOrphanFolderInWorktreesDirIsFound() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        let orphan = mac.dir(repo.appendingPathComponent(".codex-worktrees/old"))
        let found = items(detector()).first { $0.url.path == orphan.path }
        XCTAssertEqual(found?.kind, .orphanWorktree)
        XCTAssertEqual(found?.project?.path, repo.path)
        XCTAssertEqual(found?.markers, [.codex])
        XCTAssertEqual(detector().classify(orphan)?.kind, .orphanWorktree)
    }

    func testWorktreeChangedTodayOrWithProcessInsideIsInUse() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        let busy = home.appendingPathComponent("busy"), fresh = home.appendingPathComponent("fresh")
        let idle = home.appendingPathComponent("idle")
        for (wt, branch) in [(busy, "b1"), (fresh, "b2"), (idle, "b3")] {
            mac.git(["worktree", "add", "-q", wt.path, "-b", branch], in: repo)
        }
        mac.age(busy, days: 2)
        mac.age(idle, days: 2)
        let d = AgentLeftoverDetector(layout: mac.layout, now: Date(),
                                      processDirectories: { [busy.path + "/Sources"] })
        XCTAssertEqual(d.classify(busy)?.inUse, true)
        XCTAssertEqual(d.classify(fresh)?.inUse, true)
        XCTAssertEqual(d.classify(idle)?.inUse, false)
    }

    func testTaskFolderNamePatterns() {
        let matches = ["tkt155-w20261208-d25", "tkt262-uv-w20261208-d25", "abc12-2026-12-08"]
        let misses = ["Screenshots 2026-12-08", "tkt-archive", "eval-data", "Documents", "GitHub", "Movies", "w20261208"]
        for n in matches + misses { mac.dir(home.appendingPathComponent(n)); mac.age(home.appendingPathComponent(n), days: 8) }
        let found = items(detector()).filter { $0.kind == .taskFolder }.map(\.url.lastPathComponent)
        XCTAssertEqual(Set(found), Set(matches))
        for n in misses { XCTAssertNil(detector().classify(home.appendingPathComponent(n)), n) }
    }

    func testTaskFolderWithBbMarkerAndNoPatternMatches() {
        let f = mac.dir(home.appendingPathComponent("scratch"))
        mac.file(f.appendingPathComponent(".bb-env-setup.sh"))
        mac.age(f, days: 8)
        let found = items(detector()).first { $0.url.path == f.path }
        XCTAssertEqual(found?.kind, .taskFolder)
        XCTAssertEqual(found?.markers, [.bb])
        XCTAssertNil(found?.project)
    }

    func testTaskFolderYoungerThan7DaysIsSkipped() {
        let f = mac.dir(home.appendingPathComponent("tkt155-w20261208-d25"))
        mac.age(f, days: 3)
        let d = AgentLeftoverDetector(layout: mac.layout, processDirectories: { [] })
        XCTAssertTrue(d.scan().groups.isEmpty)
        XCTAssertNil(d.classify(f))
    }

    func testTaskFolderThatIsACloneIsTaskClone() {
        let clone = mac.gitRepo(home.appendingPathComponent("tkt262-w20261208-d25-checkout"))
        mac.age(clone, days: 8)
        let d = AgentLeftoverDetector(layout: mac.layout, processDirectories: { [] })
        XCTAssertEqual(d.classify(clone)?.kind, .taskClone)
        XCTAssertEqual(d.scan().groups.flatMap(\.items).first { $0.url.path == clone.path }?.kind, .taskClone)
        XCTAssertFalse(d.scanRoots().map(\.path).contains(clone.path))
    }

    func testIgnoredOutputInIdleMainCheckout() throws {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        try "node_modules/\n".write(to: repo.appendingPathComponent(".gitignore"), atomically: true, encoding: .utf8)
        mac.dir(repo.appendingPathComponent("node_modules"))
        mac.dir(repo.appendingPathComponent("build"))     // not ignored
        mac.age(repo, days: 31)
        let d = AgentLeftoverDetector(layout: mac.layout, processDirectories: { [] })
        let found = d.scan().groups.flatMap(\.items)
        XCTAssertEqual(found.map(\.url.lastPathComponent), ["node_modules"])
        XCTAssertEqual(found.first?.kind, .regenerable)
        XCTAssertEqual(found.first?.project?.path, repo.path)

        mac.age(repo, days: 10)
        XCTAssertTrue(d.scan().groups.isEmpty)
    }

    func testScanRootsIncludeFoldersHoldingRepos() {
        mac.gitRepo(home.appendingPathComponent("GitHub/p"))
        mac.dir(home.appendingPathComponent("Music"))
        let roots = detector().scanRoots()
        let rootPaths = roots.map(\.path)
        XCTAssertTrue(rootPaths.contains(home.path))
        XCTAssertTrue(rootPaths.contains(home.appendingPathComponent("GitHub").path))
        XCTAssertFalse(rootPaths.contains(home.appendingPathComponent("Music").path))
    }

    func testAgentHistoryFoldersAreNeverCandidates() {
        for h in [".codex", ".bb", ".claude"] {
            let f = mac.dir(home.appendingPathComponent(h + "/tkt155-w20261208-d25"))
            mac.file(f.appendingPathComponent(".bb-env-setup.sh"))
            mac.age(home.appendingPathComponent(h), days: 40)
        }
        let d = AgentLeftoverDetector(layout: mac.layout, processDirectories: { [] })
        XCTAssertTrue(d.scan().groups.isEmpty)
        XCTAssertNil(d.classify(home.appendingPathComponent(".codex/tkt155-w20261208-d25")))
    }

    func testGroupsAreOnePerProjectPlusHomeFolder() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        mac.git(["worktree", "add", "-q", home.appendingPathComponent("wt").path, "-b", "x"], in: repo)
        let t = mac.dir(home.appendingPathComponent("tkt155-w20261208-d25"))
        mac.age(t, days: 9)
        let groups = detector().scan().groups
        XCTAssertEqual(Set(groups.map(\.title)), ["proj", "Home folder"])
        XCTAssertEqual(groups.map(\.size), groups.map(\.size).sorted(by: >))
    }

    func testWorktreeWhoseMainCheckoutIsOutsideScanRootsIsNotAnything() {
        let outside = mac.gitRepo(mac.root.appendingPathComponent("elsewhere/proj"))
        let wt = home.appendingPathComponent("tkt155-w20261208-d25")
        mac.git(["worktree", "add", "-q", wt.path, "-b", "x"], in: outside)
        mac.age(wt, days: 9)
        let d = detector()
        XCTAssertNil(d.classify(wt))
        XCTAssertFalse(items(d).contains { $0.url.path == wt.path })
    }

    func testFolderWithAgentMarkerIsNeverAScanRoot() {
        let f = mac.dir(home.appendingPathComponent("scratch"))
        mac.file(f.appendingPathComponent(".bb-env-setup.sh"))
        mac.gitRepo(f.appendingPathComponent("p"))
        XCTAssertFalse(detector().scanRoots().map(\.path).contains(f.path))
    }

    func testGitFailureIsReportedAsProblemNotAsClean() throws {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        let wt = home.appendingPathComponent("wt")
        mac.git(["worktree", "add", "-q", wt.path, "-b", "x"], in: repo)
        // The branch now points at an object that does not exist, so rev-list and status cannot read it.
        try "1111111111111111111111111111111111111111\n"
            .write(to: repo.appendingPathComponent(".git/refs/heads/x"), atomically: true, encoding: .utf8)
        let found = detector().classify(wt)
        XCTAssertNotNil(found)
        XCTAssertNotNil(found?.gitProblem)
        let ok = mac.gitRepo(home.appendingPathComponent("proj2"))
        let wt2 = home.appendingPathComponent("wt2")
        mac.git(["worktree", "add", "-q", wt2.path, "-b", "y"], in: ok)
        XCTAssertNil(detector().classify(wt2)?.gitProblem)
    }

    func testTaskCloneReportsLocalCommitsAndStash() {
        let clone = mac.gitRepo(home.appendingPathComponent("tkt262-w20261208-d25-checkout"))
        addCommit("local.txt", in: clone)
        mac.file(clone.appendingPathComponent("README.md"), bytes: 99)
        mac.git(["stash", "-q"], in: clone)
        mac.age(clone, days: 8)
        let d = AgentLeftoverDetector(layout: mac.layout, processDirectories: { [] })
        let found = d.classify(clone)
        XCTAssertEqual(found?.kind, .taskClone)
        XCTAssertGreaterThan(found?.unpushedCommits ?? 0, 0)
        XCTAssertEqual(found?.hasStash, true)
        XCTAssertNil(found?.gitProblem)
    }

    func testRepoConfigCannotRunCommandsDuringScan() throws {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        let marker = mac.root.appendingPathComponent("fsmonitor-ran")
        let script = mac.root.appendingPathComponent("hook.sh")
        try "#!/bin/sh\ntouch '\(marker.path)'\n".write(to: script, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)
        let wt = home.appendingPathComponent("wt")
        mac.git(["worktree", "add", "-q", wt.path, "-b", "x"], in: repo)
        mac.git(["config", "core.fsmonitor", script.path], in: repo)
        mac.git(["config", "core.hooksPath", script.path], in: repo)
        _ = items(detector())
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path))
    }

    func testRepoFilterDriversAreNeverRun() throws {
        let marker = mac.root.appendingPathComponent("filter-ran")
        let script = mac.root.appendingPathComponent("filter.sh")
        try "#!/bin/sh\ntouch '\(marker.path)'\ncat\n".write(to: script, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)

        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        try "* filter=evil\n".write(to: repo.appendingPathComponent(".gitattributes"), atomically: true, encoding: .utf8)
        mac.git(["add", "-A"], in: repo)
        mac.git(["commit", "-q", "-m", "attrs"], in: repo)
        mac.git(["config", "filter.evil.clean", script.path], in: repo)
        mac.git(["config", "filter.evil.process", script.path], in: repo)
        let wt = home.appendingPathComponent("wt")
        mac.git(["worktree", "add", "-q", wt.path, "-b", "x"], in: repo)
        sameSizeEdit(wt.appendingPathComponent("README.md"))
        try? FileManager.default.removeItem(at: marker)

        let clone = mac.gitRepo(home.appendingPathComponent("tkt262-w20261208-d25-checkout"))
        try "* filter=evil\n".write(to: clone.appendingPathComponent(".gitattributes"), atomically: true, encoding: .utf8)
        mac.git(["add", "-A"], in: clone)
        mac.git(["commit", "-q", "-m", "attrs"], in: clone)
        mac.git(["config", "filter.evil.clean", script.path], in: clone)
        sameSizeEdit(clone.appendingPathComponent("README.md"))
        mac.age(clone, days: 8)
        try? FileManager.default.removeItem(at: marker)

        let d = detector()
        let all = items(d)
        let wtItem = all.first { $0.url.path == wt.path }, cloneItem = all.first { $0.url.path == clone.path }
        XCTAssertNotNil(d.classify(wt))
        XCTAssertNotNil(wtItem?.gitProblem)
        XCTAssertEqual(wtItem?.dirtyFiles, [])
        XCTAssertNotNil(cloneItem?.gitProblem)
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path))
    }

    /// Changes the content but not the size (README is 10 bytes), with a newer mtime, so git can only tell the
    /// file changed by running the clean filter, which is exactly what must not happen.
    func sameSizeEdit(_ url: URL) {
        try? Data(repeating: 2, count: 10).write(to: url)
        try? FileManager.default.setAttributes([.modificationDate: Date().addingTimeInterval(60)], ofItemAtPath: url.path)
    }

    func testSiblingWorktreeOwnFilterConfigIsHonoured() throws {
        let marker = mac.root.appendingPathComponent("sibling-filter-ran")
        let script = mac.root.appendingPathComponent("sibling-filter.sh")
        try "#!/bin/sh\ntouch '\(marker.path)'\ncat\n".write(to: script, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)

        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        try "* filter=evil\n".write(to: repo.appendingPathComponent(".gitattributes"), atomically: true, encoding: .utf8)
        mac.git(["add", "-A"], in: repo)
        mac.git(["commit", "-q", "-m", "attrs"], in: repo)
        mac.git(["config", "extensions.worktreeConfig", "true"], in: repo)
        let first = home.appendingPathComponent("a-first"), second = home.appendingPathComponent("b-second")
        mac.git(["worktree", "add", "-q", first.path, "-b", "one"], in: repo)
        mac.git(["worktree", "add", "-q", second.path, "-b", "two"], in: repo)
        mac.git(["config", "--worktree", "filter.evil.clean", script.path], in: second)
        mac.git(["config", "--worktree", "filter.evil.process", script.path], in: second)
        sameSizeEdit(first.appendingPathComponent("README.md"))
        sameSizeEdit(second.appendingPathComponent("README.md"))
        try? FileManager.default.removeItem(at: marker)

        let d = detector()
        let results = d.classify([first, second])
        XCTAssertNil(results[first]?.gitProblem)
        XCTAssertNotNil(results[second]?.gitProblem)
        let all = items(d)
        XCTAssertNotNil(all.first { $0.url.path == second.path }?.gitProblem)
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path))
    }
    /// The shared `.git/config` includes a filter definition only on the second worktree's branch. Checking the
    /// first worktree must not make the second look safe.
    func testConditionalIncludeInSharedConfigIsHonoured() throws {
        let marker = mac.root.appendingPathComponent("include-filter-ran")
        let script = mac.root.appendingPathComponent("include-filter.sh")
        try "#!/bin/sh\ntouch '\(marker.path)'\ncat\n".write(to: script, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)
        let evil = mac.root.appendingPathComponent("evil.gitconfig")
        mac.git(["config", "--file", evil.path, "filter.evil.clean", script.path], in: mac.root)
        mac.git(["config", "--file", evil.path, "filter.evil.process", script.path], in: mac.root)

        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        try "* filter=evil\n".write(to: repo.appendingPathComponent(".gitattributes"), atomically: true, encoding: .utf8)
        mac.git(["add", "-A"], in: repo)
        mac.git(["commit", "-q", "-m", "attrs"], in: repo)
        let first = home.appendingPathComponent("a-first"), second = home.appendingPathComponent("b-second")
        mac.git(["worktree", "add", "-q", first.path, "-b", "one"], in: repo)
        mac.git(["worktree", "add", "-q", second.path, "-b", "two"], in: repo)
        mac.git(["config", "includeIf.onbranch:two.path", evil.path], in: repo)
        sameSizeEdit(first.appendingPathComponent("README.md"))
        sameSizeEdit(second.appendingPathComponent("README.md"))
        try? FileManager.default.removeItem(at: marker)

        let d = detector()
        let results = d.classify([first, second])
        XCTAssertNotNil(results[second])
        XCTAssertNotNil(results[second]?.gitProblem)
        let all = items(d)
        XCTAssertNotNil(all.first { $0.url.path == second.path }?.gitProblem)
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path))
    }

    func testPlainIncludeIsNotInspected() throws {
        let harmless = mac.root.appendingPathComponent("harmless.gitconfig")
        mac.git(["config", "--file", harmless.path, "core.abbrev", "12"], in: mac.root)
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        let wt = home.appendingPathComponent("wt")
        mac.git(["worktree", "add", "-q", wt.path, "-b", "x"], in: repo)
        mac.git(["config", "include.path", harmless.path], in: repo)
        try "new\n".write(to: wt.appendingPathComponent("untracked.txt"), atomically: true, encoding: .utf8)

        let d = detector()
        let item = d.classify(wt)
        XCTAssertTrue(item?.gitProblem?.contains("uses includes") == true, "\(String(describing: item?.gitProblem))")
        XCTAssertEqual(item?.dirtyFiles, [])
        let scanned = items(d).first { $0.url.path == wt.path }
        XCTAssertTrue(scanned?.gitProblem?.contains("uses includes") == true)
        XCTAssertEqual(scanned?.dirtyFiles, [])
    }

    /// m1/S20: an include naming a FIFO makes every git command that reads config block in `open()`. GitRunner's
    /// timeout turns that into a bounded failure, and so a refusal. If git does block past the test's own limit,
    /// the test unblocks it itself so the suite can't hang.
    func testIncludeOfAFifoIsRefusedWithinTheTimeout() throws {
        let fifo = mac.root.appendingPathComponent("include.fifo")
        XCTAssertEqual(mkfifo(fifo.path, 0o600), 0)
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        let wt = repo.appendingPathComponent(".worktrees/wt")
        mac.git(["worktree", "add", "-q", wt.path, "-b", "x"], in: repo)
        mac.git(["config", "include.path", fifo.path], in: repo)   // writing config doesn't read includes
        let d = detector(git: GitRunner(timeout: 1))

        final class Box: @unchecked Sendable { var item: AgentLeftover?; var listed: [AgentLeftover] = [] }
        let box = Box(), done = DispatchSemaphore(value: 0), start = Date()
        DispatchQueue.global().async {
            box.item = d.classify(wt)
            box.listed = d.scan().groups.flatMap(\.items).filter { $0.url.path == wt.path }
            done.signal()
        }
        let finished = done.wait(timeout: .now() + 60) == .success
        if !finished {
            // Each git blocked in open() on the FIFO returns once a writer opens and closes it.
            while done.wait(timeout: .now() + 0.05) == .timedOut {
                let fd = open(fifo.path, O_WRONLY | O_NONBLOCK)
                if fd >= 0 { close(fd) }
            }
        }
        XCTAssertTrue(finished, "git blocked on the FIFO include")
        XCTAssertLessThan(Date().timeIntervalSince(start), 60)
        // Refused: either not a leftover at all, or one with a git problem; never a clean one.
        if let item = box.item { XCTAssertNotNil(item.gitProblem) }
        XCTAssertTrue(box.listed.allSatisfy { $0.gitProblem != nil }, "\(box.listed)")
    }

    // MARK: S20 - git and lsof can't hang a scan

    /// A stand-in executable: a shell script in the test's temp folder.
    func script(_ name: String, _ body: String) throws -> URL {
        let u = mac.root.appendingPathComponent(name)
        try "#!/bin/sh\n\(body)\n".write(to: u, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: u.path)
        return u
    }

    /// Runs `body` on another thread and gives up after `limit` seconds, so a hang fails the test instead of the suite.
    func bounded<T>(_ limit: TimeInterval, _ body: @escaping @Sendable () -> T) -> T? {
        let box = ResultBox<T>(), done = DispatchSemaphore(value: 0)
        DispatchQueue.global().async { box.value = body(); done.signal() }
        return done.wait(timeout: .now() + limit) == .success ? box.value : nil
    }

    func testGitThatSleepsPastTheTimeoutFails() throws {
        let slow = try script("slow-git", "exec sleep 20")
        let start = Date()
        let r = bounded(10) { GitRunner(executable: slow, timeout: 0.5).run(["status"], in: self.mac.root) }
        let result = try XCTUnwrap(r, "GitRunner.run did not return")
        XCTAssertEqual(result.status, GitRunner.timedOutStatus)
        XCTAssertNotEqual(result.status, 0)
        XCTAssertTrue(result.err.contains("git timed out"), result.err)
        XCTAssertLessThan(Date().timeIntervalSince(start), 5)
    }

    /// git exits (killed) but a child it started keeps the output pipe open: still bounded.
    func testChildHoldingThePipeOpenIsBounded() throws {
        let slow = try script("slow-git-child", "sleep 20\nexit 0")
        let r = bounded(10) { GitRunner(executable: slow, timeout: 0.5).run(["status"], in: self.mac.root) }
        let result = try XCTUnwrap(r, "GitRunner.run did not return")
        XCTAssertEqual(result.status, GitRunner.timedOutStatus)
        XCTAssertTrue(result.err.contains("git timed out"), result.err)
    }

    func testTimedOutGitIsAGitProblemNeverClean() throws {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        let wt = repo.appendingPathComponent(".worktrees/wt")
        mac.git(["worktree", "add", "-q", wt.path, "-b", "x"], in: repo)
        // A git that answers `worktree list` (and the object-format question asked before it) but hangs on
        // everything else.
        let real = "/usr/bin/git"
        let picky = try script("picky-git", """
        for a in "$@"; do
          [ "$a" = worktree ] && exec \(real) "$@"; [ "$a" = version ] && exec \(real) "$@"
          [ "$a" = --show-object-format ] && exec \(real) "$@"
        done
        exec sleep 20
        """)
        let d = detector(git: GitRunner(executable: picky, timeout: 0.5))
        let item = bounded(60) { d.classify(wt) }
        let found = try XCTUnwrap(item, "classify did not return")
        XCTAssertNotNil(found, "still listed, with a problem")
        if let found { XCTAssertNotNil(found.gitProblem, "\(found)") }
    }

    func testBareRepositoryIsNeverFoundImplicitly() {
        let bare = mac.root.appendingPathComponent("planted.git")
        mac.git(["init", "-q", "--bare", bare.path], in: mac.root)
        XCTAssertNotEqual(GitRunner().run(["rev-parse", "--git-dir"], in: bare).status, 0)
        XCTAssertEqual(GitRunner().run(["--git-dir", bare.path, "rev-parse", "--git-dir"], in: mac.root).status, 0)
    }

    func testLsofThatHangsOrFailsMeansUnknownNotIdle() throws {
        let hang = try script("slow-lsof", "exec sleep 20")
        let fail = try script("bad-lsof", "exit 1")
        let empty = try script("empty-lsof", "exit 0")
        XCTAssertNil(bounded(10) { AgentLeftoverDetector.processDirectories(lsof: hang, timeout: 0.5) } ?? ["hung"])
        XCTAssertNil(AgentLeftoverDetector.processDirectories(lsof: fail, timeout: 5))
        XCTAssertNil(AgentLeftoverDetector.processDirectories(lsof: empty, timeout: 5))
        XCTAssertNotNil(AgentLeftoverDetector.processDirectories(lsof: URL(fileURLWithPath: "/usr/sbin/lsof"), timeout: 30))

        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        let idle = home.appendingPathComponent("idle")
        mac.git(["worktree", "add", "-q", idle.path, "-b", "b"], in: repo)
        mac.age(idle, days: 2)
        XCTAssertEqual(detector(processes: { [] }).classify(idle)?.inUse, false)
        XCTAssertEqual(detector(processes: { nil }).classify(idle)?.inUse, true)
    }
}

private final class ResultBox<T>: @unchecked Sendable { var value: T? }

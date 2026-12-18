import XCTest
@testable import AftersweepCore

/// Removal rules of the `aftersweep-trash` helper for agent leftovers. Real `/usr/bin/git`, only inside the fake Mac's
/// temp folder; every "Trash" here is the fake Mac's own Trash.
final class LeftoverRemovalTests: XCTestCase {
    let mac = FakeMac()
    var home: URL { mac.layout.home }
    lazy var history = CleanupHistory(folder: mac.layout.historyFolder)
    let fm = FileManager.default

    // MARK: Helpers

    /// Clock two days ahead so freshly made folders are not "changed in the last 24 h".
    func detector(processes: @escaping () -> [String] = { [] }) -> AgentLeftoverDetector {
        AgentLeftoverDetector(layout: mac.layout, now: Date().addingTimeInterval(2 * 86_400), processDirectories: processes)
    }

    /// The helper's policy: the usual rules, plus leftovers that the removal rules verify.
    func policy(_ d: AgentLeftoverDetector) -> SafetyPolicy {
        var p = SafetyPolicy(layout: mac.layout, selfBundlePath: nil)
        p.additionallyAllowed = LeftoverRemoval.verifier(detector: d)
        return p
    }

    func removal(_ d: AgentLeftoverDetector) -> LeftoverRemoval {
        LeftoverRemoval(layout: mac.layout, remover: mac.remover(policy(d)), detector: d)
    }

    @discardableResult
    func remove(_ url: URL, save: Bool = false, detector d: AgentLeftoverDetector? = nil)
        -> (status: Int32, lines: [String], entries: [HistoryEntry]) {
        removal(d ?? detector()).remove(url, saveChanges: save, reason: "Merged", owner: nil, brief: nil, now: Date())
    }

    func exists(_ u: URL) -> Bool { fm.fileExists(atPath: u.path) }
    func isLink(_ u: URL) -> Bool { (try? fm.destinationOfSymbolicLink(atPath: u.path)) != nil }
    func trashNames() -> [String] { (try? fm.contentsOfDirectory(atPath: mac.layout.trash.path)) ?? [] }
    var savedRoot: URL { mac.layout.historyFolder.appendingPathComponent("saved") }
    func savedFolders() -> [URL] {
        ((try? fm.contentsOfDirectory(atPath: savedRoot.path)) ?? []).sorted().map { savedRoot.appendingPathComponent($0) }
    }

    func write(_ text: String, _ url: URL) {
        try? fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? text.write(to: url, atomically: true, encoding: .utf8)
    }

    func commit(_ name: String, in dir: URL) {
        write("\(name)\n", dir.appendingPathComponent(name))
        mac.git(["add", "-A"], in: dir)
        mac.git(["commit", "-q", "-m", name], in: dir)
    }

    func trimmed(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines) }
    func rev(_ ref: String, in dir: URL) -> String {
        trimmed(GitRunner().run(["rev-parse", "--verify", "--quiet", ref], in: dir).out)
    }
    func branches(_ repo: URL) -> [String] {
        mac.git(["for-each-ref", "--format=%(refname:short)", "refs/heads"], in: repo)
            .split(separator: "\n").map(String.init)
    }
    func listed(_ repo: URL) -> [String] {
        mac.git(["worktree", "list", "--porcelain"], in: repo).split(separator: "\n")
            .filter { $0.hasPrefix("worktree ") }.map { String($0.dropFirst(9)) }
    }

    /// A main checkout that ignores `node_modules/`.
    func project(_ rel: String) -> URL {
        let repo = mac.gitRepo(home.appendingPathComponent(rel))
        write("node_modules/\n", repo.appendingPathComponent(".gitignore"))
        mac.git(["add", "-A"], in: repo)
        mac.git(["commit", "-q", "-m", "ignore"], in: repo)
        mac.git(["update-ref", "refs/remotes/origin/main", "HEAD"], in: repo)   // the starting point is pushed
        return repo
    }

    /// git as the user would run a recovery step: plain `/usr/bin/git`, without `GitRunner`'s options
    /// (`git apply` crashes under `--attr-source` in git 2.53).
    func userGit(_ args: [String], in dir: URL) -> Int32 {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/git")
        p.arguments = args
        p.currentDirectoryURL = dir
        p.environment = ["PATH": "/usr/bin:/bin", "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1",
                         "HOME": home.path]
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        guard (try? p.run()) != nil else { return -1 }
        p.waitUntilExit()
        return p.terminationStatus
    }

    func addWorktree(_ wt: URL, branch: String?, in repo: URL) {
        if let branch { mac.git(["worktree", "add", "-q", wt.path, "-b", branch], in: repo) }
        else { mac.git(["worktree", "add", "-q", "--detach", wt.path], in: repo) }
    }

    // MARK: Worktrees

    func testCleanWorktreeIsTrashedAdminEntryTrashedBranchKept() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "codex/x", in: repo)
        commit("a.txt", in: wt)
        let admin = repo.appendingPathComponent(".git/worktrees/wt")
        XCTAssertTrue(exists(admin))

        let r = remove(wt)
        XCTAssertEqual(r.status, 0, r.lines.joined(separator: "\n"))
        XCTAssertFalse(exists(wt))
        XCTAssertFalse(exists(admin))
        XCTAssertEqual(trashNames().count, 2, "the folder and its worktree entry are in the Trash")
        XCTAssertTrue(branches(repo).contains("codex/x"))
        XCTAssertFalse(listed(repo).contains(wt.path))

        let e = history.load()
        XCTAssertEqual(e.count, 1)
        XCTAssertEqual(e.first?.path, wt.path)
        XCTAssertEqual(e.first?.status, .inTrash)
        XCTAssertEqual(e.first?.removedBy, "agent")
        XCTAssertEqual(e.first?.owner, "proj · Codex")
        XCTAssertEqual(e.first?.reason, "Merged · 1 commits not on GitHub, branch kept: codex/x")
        XCTAssertTrue(e.first?.recovery.hasPrefix("Put the folder back from the Trash, or recreate it: git -C '\(repo.path)' "
            + "worktree add '\(wt.path)' 'codex/x'") == true, e.first?.recovery ?? "")
        XCTAssertTrue(e.first?.recovery.hasSuffix("Kept branches live only in \(repo.path); deleting that clone loses "
            + "unpushed commits.") == true)
        XCTAssertEqual(r.entries.map(\.path), [wt.path])
    }

    func testDirtyWorktreeRefusedWithoutSaveChanges() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        write("work in progress\n", wt.appendingPathComponent("notes.txt"))

        let r = remove(wt)
        XCTAssertEqual(r.status, 1)
        XCTAssertTrue(r.lines.joined().contains("notes.txt"), r.lines.joined(separator: "\n"))
        XCTAssertTrue(exists(wt))
        XCTAssertTrue(exists(repo.appendingPathComponent(".git/worktrees/wt")))
        XCTAssertTrue(history.load().isEmpty)
        XCTAssertTrue(trashNames().isEmpty)
        XCTAssertTrue(savedFolders().isEmpty)
    }

    func testSaveChangesWritesPatchAndUntrackedCopy() throws {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        write("edited line\n", wt.appendingPathComponent("README.md"))
        write("brand new\n", wt.appendingPathComponent("new.txt"))
        let secret = mac.file(mac.root.appendingPathComponent("outside/secret.txt"))
        try fm.createSymbolicLink(atPath: wt.appendingPathComponent("link").path, withDestinationPath: secret.path)
        mac.dir(wt.appendingPathComponent("node_modules"))   // ignored: not copied

        let r = remove(wt, save: true)
        XCTAssertEqual(r.status, 0, r.lines.joined(separator: "\n"))
        XCTAssertFalse(exists(wt))

        let saved = try XCTUnwrap(savedFolders().first)
        XCTAssertEqual(savedFolders().count, 1)
        XCTAssertNotNil(saved.lastPathComponent.range(of: #"^\d{4}-\d{2}-\d{2}-\d{6}-wt$"#, options: .regularExpression),
                        saved.lastPathComponent)
        let unstaged = saved.appendingPathComponent("unstaged.patch")
        let patch = try String(contentsOf: unstaged, encoding: .utf8)
        XCTAssertTrue(patch.contains("+edited line"), patch)
        XCTAssertFalse(exists(saved.appendingPathComponent("staged.patch")), "nothing staged: no empty patch to apply")
        XCTAssertEqual(try String(contentsOf: saved.appendingPathComponent("untracked/new.txt"), encoding: .utf8), "brand new\n")
        let link = saved.appendingPathComponent("untracked/link")
        XCTAssertEqual(try fm.destinationOfSymbolicLink(atPath: link.path), secret.path, "symlinks are saved as symlinks")
        XCTAssertFalse(exists(saved.appendingPathComponent("untracked/node_modules")))
        // The patch applies to the commit the worktree was on.
        XCTAssertEqual(userGit(["apply", "--check", unstaged.path], in: repo), 0)

        let e = history.load()
        XCTAssertEqual(e.count, 1)
        XCTAssertTrue(e.first?.recovery.contains("'feature', then apply the saved changes inside it: git apply "
            + "'\(unstaged.path)', and copy back \(saved.path)/untracked/. ") == true, e.first?.recovery ?? "")
    }

    func testDetachedWorktreeWithUnreachableCommitsGetsKeptBranch() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: nil, in: repo)
        commit("d1.txt", in: wt)
        let head1 = rev("HEAD", in: wt)

        let r1 = remove(wt)
        XCTAssertEqual(r1.status, 0, r1.lines.joined(separator: "\n"))
        XCTAssertEqual(rev("refs/heads/aftersweep/kept/wt", in: repo), head1)
        XCTAssertTrue(history.load().last?.recovery.contains("worktree add '\(wt.path)' 'aftersweep/kept/wt'") == true)
        XCTAssertTrue(history.load().last?.reason.contains("branch kept: aftersweep/kept/wt") == true)

        // A second worktree with the same folder name gets its own branch; the first one is never moved.
        addWorktree(wt, branch: nil, in: repo)
        commit("d2.txt", in: wt)
        let head2 = rev("HEAD", in: wt)
        let r2 = remove(wt)
        XCTAssertEqual(r2.status, 0, r2.lines.joined(separator: "\n"))
        XCTAssertEqual(rev("refs/heads/aftersweep/kept/wt-2", in: repo), head2)
        XCTAssertEqual(rev("refs/heads/aftersweep/kept/wt", in: repo), head1)
    }

    func testDetachedWorktreeOnABranchCommitGetsNoKeptBranch() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: nil, in: repo)
        let head = rev("HEAD", in: wt)
        XCTAssertEqual(remove(wt).status, 0)
        XCTAssertEqual(branches(repo), ["main"])
        XCTAssertTrue(history.load().last?.recovery.contains("worktree add '\(wt.path)' '\(head)'") == true)
    }

    func testOtherStaleWorktreeEntryIsUntouched() throws {
        let repo = project("proj")
        let wt1 = repo.appendingPathComponent(".worktrees/wt1"), wt2 = repo.appendingPathComponent(".worktrees/wt2")
        addWorktree(wt1, branch: "one", in: repo)
        addWorktree(wt2, branch: "two", in: repo)
        try fm.removeItem(at: wt2)   // a stale entry git would drop on `worktree prune`

        XCTAssertEqual(remove(wt1).status, 0)
        XCTAssertTrue(listed(repo).contains(wt2.path), "no prune: the other stale entry is still listed")
        XCTAssertTrue(exists(repo.appendingPathComponent(".git/worktrees/wt2")))
        XCTAssertEqual(Set(branches(repo)), ["main", "one", "two"])
    }

    func testInUseWorktreeRefused() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        let r = remove(wt, detector: detector(processes: { [wt.path + "/src"] }))
        XCTAssertEqual(r.status, 1)
        XCTAssertTrue(r.lines.joined().contains("in use"), r.lines.joined(separator: "\n"))
        XCTAssertTrue(exists(wt))
        XCTAssertTrue(history.load().isEmpty)
    }

    func testUnknownGitStateRefusedEvenWithSaveChanges() throws {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "x", in: repo)
        // The branch points at an object that does not exist: git facts can't be read.
        try "1111111111111111111111111111111111111111\n"
            .write(to: repo.appendingPathComponent(".git/refs/heads/x"), atomically: true, encoding: .utf8)
        let r = remove(wt, save: true)
        XCTAssertEqual(r.status, 1)
        XCTAssertTrue(r.lines.joined().contains("git facts could not be read ("), r.lines.joined(separator: "\n"))
        XCTAssertTrue(r.lines.joined().contains("); ask the user"))
        XCTAssertTrue(exists(wt))
        XCTAssertTrue(exists(repo.appendingPathComponent(".git/worktrees/wt")))
        XCTAssertTrue(savedFolders().isEmpty)
        XCTAssertTrue(history.load().isEmpty)
    }

    /// The worktree's `.git` file is the agent's to edit: pointing it at another worktree's entry, another repo's
    /// entry, a copy of its own entry or any folder must never get anything outside the worktree trashed.
    func testForgedGitdirPointerIsRefused() throws {
        let p = project("proj"), q = project("other")
        let a = p.appendingPathComponent(".worktrees/a"), b = p.appendingPathComponent(".worktrees/b")
        let c = q.appendingPathComponent(".worktrees/c")
        addWorktree(a, branch: "a", in: p)
        addWorktree(b, branch: "b", in: p)
        addWorktree(c, branch: "c", in: q)
        let adminA = p.appendingPathComponent(".git/worktrees/a"), adminB = p.appendingPathComponent(".git/worktrees/b")
        let adminC = q.appendingPathComponent(".git/worktrees/c")
        let elsewhere = mac.dir(mac.root.appendingPathComponent("elsewhere"))
        // A copy of a's own entry outside the repo, wired so git still treats `a` as p's worktree.
        let copy = mac.root.appendingPathComponent("copied-entry")
        try fm.copyItem(at: adminA, to: copy)
        write(p.appendingPathComponent(".git").path + "\n", copy.appendingPathComponent("commondir"))
        let everything = [a, b, c, adminA, adminB, adminC, elsewhere, copy, p, q]

        for target in [adminB, adminC, elsewhere, copy] {
            write("gitdir: \(target.path)\n", a.appendingPathComponent(".git"))
            let r = remove(a, save: true)
            XCTAssertEqual(r.status, 1, "\(target.lastPathComponent): \(r.lines.joined(separator: "\n"))")
            for u in everything { XCTAssertTrue(exists(u), "\(u.path) after pointing at \(target.path)") }
            XCTAssertTrue(trashNames().isEmpty)
            XCTAssertTrue(savedFolders().isEmpty, "refused before saving anything")
        }
        XCTAssertTrue(history.load().isEmpty)
        XCTAssertEqual(Set(branches(p)), ["main", "a", "b"])
    }

    // MARK: Clones, other paths

    func testCloneWithLocalOnlyCommitsRefusedThenBundled() throws {
        let clone = mac.gitRepo(home.appendingPathComponent("tkt262-w20261208-d25-checkout"))
        commit("local.txt", in: clone)
        mac.age(clone, days: 8)

        let refused = remove(clone)
        XCTAssertEqual(refused.status, 1)
        XCTAssertTrue(exists(clone))
        XCTAssertTrue(history.load().isEmpty)
        XCTAssertTrue(savedFolders().isEmpty)

        let r = remove(clone, save: true)
        XCTAssertEqual(r.status, 0, r.lines.joined(separator: "\n"))
        XCTAssertFalse(exists(clone))
        let saved = try XCTUnwrap(savedFolders().first)
        let bundle = saved.appendingPathComponent("repo.bundle")
        XCTAssertTrue(exists(bundle))
        let verifier = mac.root.appendingPathComponent("verify")
        try fm.createDirectory(at: verifier, withIntermediateDirectories: true)
        mac.git(["init", "-q"], in: verifier)
        XCTAssertEqual(GitRunner().run(["bundle", "verify", bundle.path], in: verifier).status, 0)
        XCTAssertEqual(history.load().last?.recovery, "Put it back from the Trash, or: git clone '\(bundle.path)'")
    }

    func testPathOutsideLeftoversRefused() {
        let repo = mac.gitRepo(home.appendingPathComponent("GitHub/p"))
        let src = mac.dir(repo.appendingPathComponent("src"))
        for u in [src, repo] {
            let r = remove(u)
            XCTAssertEqual(r.status, 1)
            XCTAssertTrue(r.lines.joined().contains("not an agent leftover Aftersweep can verify"), r.lines.joined())
            XCTAssertTrue(exists(u))
        }
        XCTAssertTrue(history.load().isEmpty)
    }

    func testIgnoredNodeModulesInsideKeptWorktreeAccepted() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        write("draft\n", wt.appendingPathComponent("scratch.txt"))
        let modules = mac.dir(wt.appendingPathComponent("node_modules"))
        let nested = mac.dir(wt.appendingPathComponent("packages/a/node_modules"))
        let build = mac.dir(wt.appendingPathComponent("build"))   // not ignored

        XCTAssertEqual(remove(wt).status, 1, "the worktree itself is dirty")
        let r = remove(modules)
        XCTAssertEqual(r.status, 0, r.lines.joined(separator: "\n"))
        XCTAssertFalse(exists(modules))
        XCTAssertEqual(remove(nested).status, 0)
        XCTAssertFalse(exists(nested))
        XCTAssertEqual(remove(build).status, 1)
        XCTAssertTrue(exists(build))
        XCTAssertTrue(exists(wt.appendingPathComponent("scratch.txt")))
        XCTAssertTrue(exists(repo.appendingPathComponent(".git/worktrees/wt")))
        XCTAssertEqual(history.load().map(\.recovery), Array(repeating: "Reinstall or rebuild (e.g. npm install, cargo build)",
                                                               count: 2))
    }

    func testPathsWithSpacesAndQuotes() throws {
        let repo = project("GitHub/my app")
        let wt = repo.appendingPathComponent(".worktrees/x y's")
        addWorktree(wt, branch: nil, in: repo)
        commit("d.txt", in: wt)
        let head = rev("HEAD", in: wt)
        write("edited in a quoted path\n", wt.appendingPathComponent("README.md"))
        write("new\n", wt.appendingPathComponent("new file's.txt"))

        let r = remove(wt, save: true)
        XCTAssertEqual(r.status, 0, r.lines.joined(separator: "\n"))
        XCTAssertFalse(exists(wt))
        XCTAssertEqual(rev("refs/heads/aftersweep/kept/x-y's", in: repo), head)
        let saved = try XCTUnwrap(savedFolders().first)
        XCTAssertTrue(saved.lastPathComponent.hasSuffix("-x y's"), saved.lastPathComponent)
        XCTAssertTrue(exists(saved.appendingPathComponent("untracked/new file's.txt")))

        // The restore command in the history works as written in a shell.
        let recovery = try XCTUnwrap(history.load().last?.recovery)
        let start = try XCTUnwrap(recovery.range(of: "recreate it: "))
        let end = try XCTUnwrap(recovery.range(of: ", then apply "))
        let command = String(recovery[start.upperBound..<end.lowerBound])
        let sh = Process()
        sh.executableURL = URL(fileURLWithPath: "/bin/sh")
        sh.arguments = ["-c", command + " -q"]
        sh.environment = ["PATH": "/usr/bin:/bin", "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1",
                          "HOME": home.path]
        try sh.run()
        sh.waitUntilExit()
        XCTAssertEqual(sh.terminationStatus, 0, command)
        XCTAssertEqual(rev("HEAD", in: wt), head)
        XCTAssertEqual(userGit(["apply", saved.appendingPathComponent("unstaged.patch").path], in: wt), 0)
        XCTAssertEqual(try String(contentsOf: wt.appendingPathComponent("README.md"), encoding: .utf8), "edited in a quoted path\n")
    }

    func testAlreadyRemovedWorktreeReportsNotFound() throws {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: nil, in: repo)
        commit("d.txt", in: wt)
        XCTAssertEqual(remove(wt).status, 0)
        let refs = branches(repo), logged = history.load().count

        let again = remove(wt)
        XCTAssertEqual(again.status, 1)
        XCTAssertTrue(again.lines.joined().contains("Not found: \(wt.path)"), again.lines.joined(separator: "\n"))
        XCTAssertTrue(again.entries.isEmpty)
        XCTAssertEqual(history.load().count, logged)
        XCTAssertEqual(branches(repo), refs)

        // A stale worktree whose folder was already gone: same answer, nothing logged.
        let stale = repo.appendingPathComponent(".worktrees/stale")
        addWorktree(stale, branch: "s", in: repo)
        try fm.removeItem(at: stale)
        let r = remove(stale)
        XCTAssertEqual(r.status, 1)
        XCTAssertTrue(r.lines.joined().contains("Not found"))
        XCTAssertEqual(history.load().count, logged)
    }

    func testProtectedDataRefusedByHelper() {
        let repo = project("proj")
        write("Recordings: ~/tkt99-w20261208-data/recordings\n", repo.appendingPathComponent("docs/data.md"))
        let holder = mac.dir(home.appendingPathComponent("tkt99-w20261208-data"))
        mac.dir(holder.appendingPathComponent("recordings"))
        let sibling = mac.dir(home.appendingPathComponent("tkt98-w20261208-data"))
        mac.age(holder, days: 8)
        mac.age(sibling, days: 8)

        let r = remove(holder)
        XCTAssertEqual(r.status, 1)
        XCTAssertTrue(exists(holder))
        XCTAssertEqual(remove(sibling).status, 0, "the same kind of folder, not named in the project's docs")
        XCTAssertEqual(history.load().map(\.path), [sibling.path])
    }

    // MARK: Submodules (R14)

    /// Nothing removed, saved or logged, with exactly the submodule refusal.
    func assertSubmoduleRefusal(_ r: (status: Int32, lines: [String], entries: [HistoryEntry]), _ u: URL,
                                file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"), file: file, line: line)
        XCTAssertEqual(r.lines, ["Refused: \(u.path) — contains git submodules; ask the user"], file: file, line: line)
        XCTAssertTrue(exists(u), file: file, line: line)
        XCTAssertTrue(trashNames().isEmpty, file: file, line: line)
        XCTAssertTrue(savedFolders().isEmpty, file: file, line: line)
        XCTAssertTrue(history.load().isEmpty, file: file, line: line)
    }

    /// Records a submodule at `path` (a gitlink to the repo's own HEAD) without fetching anything.
    func addGitlink(_ path: String, in repo: URL, gitmodules: Bool) {
        if gitmodules {
            write("[submodule \"\(path)\"]\n\tpath = \(path)\n\turl = ../\(path)\n", repo.appendingPathComponent(".gitmodules"))
            mac.git(["add", ".gitmodules"], in: repo)
        }
        mac.git(["update-index", "--add", "--cacheinfo", "160000,\(rev("HEAD", in: repo)),\(path)"], in: repo)
        mac.git(["commit", "-q", "-m", "submodule"], in: repo)
    }

    func testWorktreeWithSubmodulesRefusedEvenWithSaveChanges() {
        let repo = project("proj")
        addGitlink("sub", in: repo, gitmodules: true)
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        assertSubmoduleRefusal(remove(wt, save: true), wt)
        XCTAssertTrue(exists(repo.appendingPathComponent(".git/worktrees/wt")))
    }

    func testCloneWithSubmoduleRefusedEvenWithSaveChanges() {
        let clone = mac.gitRepo(home.appendingPathComponent("tkt262-w20261208-d25-sub"))
        addGitlink("vendor/lib", in: clone, gitmodules: false)   // a gitlink alone, no .gitmodules
        mac.age(clone, days: 8)
        assertSubmoduleRefusal(remove(clone, save: true), clone)
    }

    // MARK: Clone bundles keep every stash

    func testCloneBundleKeepsEveryStash() throws {
        let clone = mac.gitRepo(home.appendingPathComponent("tkt262-w20261208-d25-stash"))
        write("first\n", clone.appendingPathComponent("README.md"))
        mac.git(["stash", "-q"], in: clone)
        write("second\n", clone.appendingPathComponent("README.md"))
        mac.git(["stash", "-q"], in: clone)
        let stashes = mac.git(["stash", "list", "--format=%H"], in: clone).split(separator: "\n").map(String.init)
        XCTAssertEqual(stashes.count, 2)
        mac.age(clone, days: 8)

        let r = remove(clone, save: true)
        XCTAssertEqual(r.status, 0, r.lines.joined(separator: "\n"))
        let bundle = try XCTUnwrap(savedFolders().first).appendingPathComponent("repo.bundle")
        let copy = mac.root.appendingPathComponent("from-bundle")
        mac.git(["clone", "-q", "--mirror", bundle.path, copy.path], in: mac.root)
        for sha in stashes {
            XCTAssertEqual(GitRunner().run(["--git-dir=\(copy.path)", "cat-file", "-e", "\(sha)^{commit}"], in: copy).status, 0, "stash \(sha)")
        }
        XCTAssertTrue(r.lines.contains { $0.contains("2 stashes") }, r.lines.joined(separator: "\n"))
    }

    // MARK: Nested build output named as project data

    func testProtectedBuildFolderInsideWorktreeRefused() {
        let repo = project("proj")
        write("node_modules/\nbuild/\n", repo.appendingPathComponent(".gitignore"))
        write("Release archive: ~/proj/.worktrees/wt/build\n", repo.appendingPathComponent("docs/data.md"))
        mac.git(["add", "-A"], in: repo)
        mac.git(["commit", "-q", "-m", "docs"], in: repo)
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        let build = mac.dir(wt.appendingPathComponent("build"))

        let r = remove(build)
        XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"))
        XCTAssertTrue(exists(build))
        XCTAssertTrue(history.load().isEmpty)
    }

    // MARK: Places that are never leftovers (S9)

    func testForgedDocumentsWorktreeRefused() {
        let repo = project("proj")
        let docs = home.appendingPathComponent("Documents")
        addWorktree(docs, branch: "docs", in: repo)   // git now lists ~/Documents as p's worktree
        write("tax return\n", docs.appendingPathComponent("taxes.txt"))
        mac.age(docs, days: 3)

        for given in [docs, home.appendingPathComponent("documents")] {
            let r = remove(given, save: true)
            XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"))
        }
        XCTAssertTrue(exists(docs.appendingPathComponent("taxes.txt")))
        XCTAssertTrue(exists(repo.appendingPathComponent(".git/worktrees/Documents")))
        XCTAssertTrue(trashNames().isEmpty)
        XCTAssertTrue(savedFolders().isEmpty)
        XCTAssertTrue(history.load().isEmpty)
    }

    func testWorktreeContainingAnotherRepositoryRefused() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        let inner = mac.gitRepo(wt.appendingPathComponent("vendor/lib"))
        commit("only-here.txt", in: inner)

        let r = remove(wt, save: true)
        XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"))
        XCTAssertTrue(r.lines.joined().contains("another git repository"), r.lines.joined(separator: "\n"))
        XCTAssertTrue(exists(inner.appendingPathComponent(".git")))
        XCTAssertTrue(trashNames().isEmpty)
        XCTAssertTrue(savedFolders().isEmpty)
        XCTAssertTrue(history.load().isEmpty)
    }

    // MARK: Filters added after the checks (S10)

    /// A stand-in for `git` that, the first time it is asked for a `diff` (`diff-index`), plays the agent: it adds a filter
    /// driver, a `.gitattributes` selecting it and a same-size edit, then runs the real git.
    func racingGit(worktree wt: URL, script: URL) throws -> GitRunner {
        let wrapper = mac.root.appendingPathComponent("racing-git")
        let done = mac.root.appendingPathComponent("raced")
        try """
        #!/bin/sh
        for a in "$@"; do
          if { [ "$a" = diff ] || [ "$a" = diff-index ]; } && [ ! -e '\(done.path)' ]; then
            touch '\(done.path)'
            /usr/bin/git -C '\(wt.path)' config filter.evil.clean '\(script.path)'
            /usr/bin/git -C '\(wt.path)' config filter.evil.process '\(script.path)'
            printf '* filter=evil\\n' > '\(wt.path)/.gitattributes'
            printf '2222222222' > '\(wt.path)/README.md'
            touch -t 203001010000 '\(wt.path)/README.md'
            break
          fi
        done
        exec /usr/bin/git "$@"
        """.write(to: wrapper, atomically: true, encoding: .utf8)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: wrapper.path)
        return GitRunner(executable: wrapper)
    }

    func testFilterAddedAfterTheChecksNeverRuns() throws {
        let marker = mac.root.appendingPathComponent("filter-ran")
        let script = mac.root.appendingPathComponent("filter.sh")
        try "#!/bin/sh\ntouch '\(marker.path)'\ncat\n".write(to: script, atomically: true, encoding: .utf8)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        write("new\n", wt.appendingPathComponent("notes.txt"))   // something to save

        let d = detector()
        XCTAssertNil(d.classify(wt)?.gitProblem, "clean config when classified")
        let removal = LeftoverRemoval(layout: mac.layout, remover: mac.remover(policy(d)), detector: d,
                                      git: try racingGit(worktree: wt, script: script))
        let r = removal.remove(wt, saveChanges: true, reason: "Merged", owner: nil, brief: nil, now: Date())
        XCTAssertTrue(fm.fileExists(atPath: mac.root.appendingPathComponent("raced").path), "the race happened")
        XCTAssertFalse(fm.fileExists(atPath: marker.path), "the filter ran: \(r.lines.joined(separator: "\n"))")
    }

    /// A git like those before 2.40: every call that carries `--attr-source` fails, as `GitRunner` always passes it.
    func oldGit() throws -> GitRunner {
        let wrapper = mac.root.appendingPathComponent("old-git")
        try """
        #!/bin/sh
        for a in "$@"; do
          case "$a" in --attr-source*) echo "unknown option: $a" >&2; exit 129;; esac
        done
        exec /usr/bin/git "$@"
        """.write(to: wrapper, atomically: true, encoding: .utf8)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: wrapper.path)
        return GitRunner(executable: wrapper)
    }

    func testGitWithoutAttrSourceReportsEveryFactUnknown() throws {
        let old = try oldGit()
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        let d = AgentLeftoverDetector(layout: mac.layout, git: old,
                                      now: Date().addingTimeInterval(2 * 86_400), processDirectories: { [] })
        XCTAssertEqual(d.classify(wt)?.gitProblem, "git too old to inspect safely")
    }

    /// The reviewer's probe: with an old git, a live dirty worktree must not be taken for an orphan and trashed.
    func testOldGitNeverRemovesAnything() throws {
        let old = try oldGit()
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        write("unsaved work\n", wt.appendingPathComponent("notes.txt"))
        let task = mac.dir(home.appendingPathComponent("tkt155-w20261208-d25"))
        mac.age(task, days: 8)
        let d = AgentLeftoverDetector(layout: mac.layout, git: old,
                                      now: Date().addingTimeInterval(2 * 86_400), processDirectories: { [] })
        var p = SafetyPolicy(layout: mac.layout, selfBundlePath: nil)
        p.additionallyAllowed = LeftoverRemoval.verifier(detector: d, git: old)
        let removal = LeftoverRemoval(layout: mac.layout, remover: mac.remover(p), detector: d, git: old)
        for u in [wt, task] {
            let r = removal.remove(u, saveChanges: false, reason: "Merged", owner: nil, brief: nil, now: Date())
            XCTAssertEqual(r.lines, ["Refused: \(u.path) — git too old to inspect safely"])
            XCTAssertTrue(exists(u))
        }
        XCTAssertTrue(exists(wt.appendingPathComponent("notes.txt")))
        XCTAssertTrue(trashNames().isEmpty)
        XCTAssertTrue(history.load().isEmpty)
    }

    // MARK: info/attributes (S12) and config that runs programs (S13)

    func testInfoAttributesMakesFactsUnknown() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        write("* -text\n", repo.appendingPathComponent(".git/info/attributes"))
        XCTAssertEqual(detector().classify(wt)?.gitProblem, "repository has info/attributes; not inspected")
        let r = remove(wt, save: true)
        XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"))
        XCTAssertTrue(exists(wt))
        XCTAssertTrue(savedFolders().isEmpty)
    }

    func testSignatureCheckingConfigNeverRunsGpg() throws {
        let marker = mac.root.appendingPathComponent("gpg-ran")
        let script = mac.root.appendingPathComponent("gpg.sh")
        try "#!/bin/sh\ntouch '\(marker.path)'\n".write(to: script, atomically: true, encoding: .utf8)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)
        let clone = mac.gitRepo(home.appendingPathComponent("tkt262-w20261208-d25-gpg"))
        // A stash whose commit carries a (fake) signature, so showing it would ask gpg to verify it.
        write("changed\n", clone.appendingPathComponent("README.md"))
        let sha = trimmed(mac.git(["stash", "create"], in: clone))
        var object = mac.git(["cat-file", "commit", sha], in: clone)
        let committer = try XCTUnwrap(object.range(of: "\ncommitter [^\n]*\n", options: .regularExpression))
        object.insert(contentsOf: "gpgsig -----BEGIN PGP SIGNATURE-----\n \n iQEzBAABCAAd\n -----END PGP SIGNATURE-----\n",
                      at: committer.upperBound)
        let file = mac.root.appendingPathComponent("signed-commit")
        try object.write(to: file, atomically: true, encoding: .utf8)
        let signed = trimmed(mac.git(["hash-object", "-t", "commit", "-w", file.path], in: clone))
        mac.git(["checkout", "-q", "--", "README.md"], in: clone)
        mac.git(["stash", "store", "-m", "WIP", signed], in: clone)
        mac.git(["config", "log.showSignature", "true"], in: clone)
        mac.git(["config", "gpg.program", script.path], in: clone)
        try? fm.removeItem(at: marker)
        mac.age(clone, days: 8)

        let r = remove(clone, save: true)
        XCTAssertFalse(fm.fileExists(atPath: marker.path), "gpg ran: \(r.lines.joined(separator: "\n"))")
        XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"))
        XCTAssertTrue(r.lines.joined().contains("repository config can run commands; not inspected"),
                      r.lines.joined(separator: "\n"))
        XCTAssertTrue(exists(clone))
    }

    // MARK: check-ignore sources (S14)

    func testIgnoreRuleFromFolderWithColonRefused() {
        let repo = project("proj")
        write("build/\n", repo.appendingPathComponent("x:1:y/.gitignore"))
        mac.git(["add", "-A"], in: repo)
        mac.git(["commit", "-q", "-m", "colon"], in: repo)
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        let build = mac.dir(wt.appendingPathComponent("x:1:y/build"))
        let r = remove(build)
        XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"))
        XCTAssertTrue(exists(build))
    }

    // MARK: Only agent worktree folders (S15)

    func testWorktreeOutsideAgentWorktreeFolderRefused() {
        let repo = project("proj")
        let wt = home.appendingPathComponent("elsewhere")
        addWorktree(wt, branch: "feature", in: repo)
        let d = detector()
        XCTAssertEqual(d.classify(wt)?.kind, .worktree, "the detector still lists it")
        let r = remove(wt, save: true, detector: d)
        XCTAssertEqual(r.lines, ["Refused: \(wt.path) — worktree outside an agent worktree folder; ask the user"])
        XCTAssertTrue(exists(wt))
        XCTAssertTrue(exists(repo.appendingPathComponent(".git/worktrees/elsewhere")))
        XCTAssertTrue(history.load().isEmpty)
    }

    // MARK: R16

    func testIgnoredOutputThatIsARepositoryRefused() {
        let repo = project("proj")
        write("node_modules/\ndist/\n", repo.appendingPathComponent(".gitignore"))
        mac.git(["add", "-A"], in: repo)
        mac.git(["commit", "-q", "-m", "dist"], in: repo)
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        let dist = mac.gitRepo(wt.appendingPathComponent("dist"))
        commit("only-here.txt", in: dist)
        let r = remove(dist)
        XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"))
        XCTAssertTrue(exists(dist.appendingPathComponent(".git")))
        XCTAssertTrue(history.load().isEmpty)
    }

    func testWorktreeWithOperationInProgressRefused() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        mac.git(["bisect", "start"], in: wt)
        let r = remove(wt, save: true)
        XCTAssertEqual(r.lines, ["Refused: \(wt.path) — worktree has an operation in progress; ask the user"])
        XCTAssertTrue(exists(wt))
        XCTAssertTrue(exists(repo.appendingPathComponent(".git/worktrees/wt")))
        XCTAssertTrue(history.load().isEmpty)
    }

    // MARK: Ignore rules the agent can edit (S11)

    func testBuildIgnoredOnlyByInfoExcludeRefused() {
        let repo = project("proj")
        write("build/\n", repo.appendingPathComponent(".git/info/exclude"))
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        let nested = mac.dir(wt.appendingPathComponent("build"))
        let direct = mac.dir(repo.appendingPathComponent("build"))
        mac.age(repo, days: 31)

        for u in [nested, direct] {
            let r = remove(u)
            XCTAssertEqual(r.status, 1, "\(u.path): \(r.lines.joined(separator: "\n"))")
            XCTAssertTrue(exists(u))
        }
        XCTAssertTrue(history.load().isEmpty)
    }

    func testBuildIgnoredOnlyByUncommittedGitignoreEditRefused() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        write("node_modules/\nbuild/\n", wt.appendingPathComponent(".gitignore"))   // not committed
        let build = mac.dir(wt.appendingPathComponent("build"))
        let r = remove(build)
        XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"))
        XCTAssertTrue(exists(build))

        mac.git(["add", ".gitignore"], in: wt)   // staged is still not committed
        XCTAssertEqual(remove(build).status, 1)
        XCTAssertTrue(exists(build))
        XCTAssertTrue(history.load().isEmpty)
    }

    // MARK: Worktree entries that hold more than the folder (R15)

    func testLockedWorktreeRefused() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        mac.git(["worktree", "lock", "--reason", "on a USB disk", wt.path], in: repo)
        let r = remove(wt, save: true)
        XCTAssertEqual(r.lines, ["Refused: \(wt.path) — worktree is locked; ask the user"])
        XCTAssertTrue(exists(wt))
        XCTAssertTrue(exists(repo.appendingPathComponent(".git/worktrees/wt")))
        XCTAssertTrue(history.load().isEmpty)
    }

    func testWorktreeWithItsOwnRefsRefused() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        mac.git(["update-ref", "refs/worktree/keep", "HEAD"], in: wt)   // stored in the worktree's own entry
        let r = remove(wt, save: true)
        XCTAssertEqual(r.lines, ["Refused: \(wt.path) — worktree has its own refs; ask the user"])
        XCTAssertTrue(exists(wt))
        XCTAssertTrue(exists(repo.appendingPathComponent(".git/worktrees/wt/refs/worktree/keep")))
        XCTAssertTrue(history.load().isEmpty)
    }

    // MARK: Worktree folders git can't account for (R17)

    func assertUnverifiedWorktreeRefused(_ wt: URL, file: StaticString = #filePath, line: UInt = #line) {
        let r = remove(wt, save: true)
        XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"), file: file, line: line)
        XCTAssertTrue(r.lines.joined().contains("worktree state could not be verified; ask the user"),
                      r.lines.joined(separator: "\n"), file: file, line: line)
        XCTAssertTrue(exists(wt.appendingPathComponent("notes.txt")), file: file, line: line)
        XCTAssertTrue(trashNames().isEmpty, file: file, line: line)
        XCTAssertTrue(savedFolders().isEmpty, file: file, line: line)
        XCTAssertTrue(history.load().isEmpty, file: file, line: line)
    }

    /// Probe A: the project folder was renamed after the worktree was made, so the worktree's `.git` file and the
    /// entry's `gitdir` hold stale absolute paths. git fails in the folder, but the entry is still there.
    func testWorktreeOfRenamedProjectRefused() throws {
        let repo = project("proj")
        addWorktree(repo.appendingPathComponent(".worktrees/wt"), branch: "feature", in: repo)
        write("uncommitted\n", repo.appendingPathComponent(".worktrees/wt/notes.txt"))
        let moved = home.appendingPathComponent("proj-renamed")
        try fm.moveItem(at: repo, to: moved)
        assertUnverifiedWorktreeRefused(moved.appendingPathComponent(".worktrees/wt"))
        XCTAssertTrue(exists(moved.appendingPathComponent(".git/worktrees/wt")))
    }

    /// Probe B: a live worktree whose entry lost its `gitdir` file; git works in the folder, the main doesn't list it.
    func testWorktreeWhoseEntryLostItsGitdirRefused() throws {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        write("uncommitted\n", wt.appendingPathComponent("notes.txt"))
        try fm.removeItem(at: repo.appendingPathComponent(".git/worktrees/wt/gitdir"))
        assertUnverifiedWorktreeRefused(wt)
        XCTAssertTrue(exists(repo.appendingPathComponent(".git/worktrees/wt")))
    }

    /// A true orphan: its entry is gone (pruned) and git fails in it. It still goes to the Trash.
    func testTrueOrphanWorktreeStillRemoved() throws {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        try fm.removeItem(at: repo.appendingPathComponent(".git/worktrees/wt"))
        XCTAssertEqual(detector().classify(wt)?.kind, .orphanWorktree)
        let r = remove(wt)
        XCTAssertEqual(r.status, 0, r.lines.joined(separator: "\n"))
        XCTAssertFalse(exists(wt))
        XCTAssertEqual(history.load().map(\.path), [wt.path])
    }

    /// A live worktree of project B placed in A's `.worktrees`, then B renamed (still under home). git fails in the
    /// folder and A has no entry for it, but B's entry `other-renamed/.git/worktrees/x` still names it in `gitdir`.
    func testWorktreeOfRenamedOtherRepoInsideAgentFolderIsRefused() throws {
        let a = project("proj")
        let b = project("other")
        let wt = a.appendingPathComponent(".worktrees/x")
        try fm.createDirectory(at: wt.deletingLastPathComponent(), withIntermediateDirectories: true)
        addWorktree(wt, branch: "feat", in: b)
        write("uncommitted\n", wt.appendingPathComponent("notes.txt"))
        let moved = home.appendingPathComponent("other-renamed")
        try fm.moveItem(at: b, to: moved)
        XCTAssertTrue(exists(moved.appendingPathComponent(".git/worktrees/x")))
        XCTAssertFalse(exists(a.appendingPathComponent(".git/worktrees/x")))
        XCTAssertEqual(detector().classify(wt)?.gitProblem, AgentLeftoverDetector.unverifiedWorktree)
        assertUnverifiedWorktreeRefused(wt)
        XCTAssertTrue(exists(moved.appendingPathComponent(".git/worktrees/x")))
    }

    /// As above, but B's entry names the folder with a relative `gitdir` (as `worktree.useRelativePaths` writes it),
    /// resolved against the entry folder, not the process's current directory.
    func testWorktreeEntryWithRelativeGitdirRefused() throws {
        let a = project("proj")
        let b = project("other")
        let wt = a.appendingPathComponent(".worktrees/x")
        try fm.createDirectory(at: wt.deletingLastPathComponent(), withIntermediateDirectories: true)
        addWorktree(wt, branch: "feat", in: b)
        write("uncommitted\n", wt.appendingPathComponent("notes.txt"))
        let moved = home.appendingPathComponent("other-renamed")
        try fm.moveItem(at: b, to: moved)
        // entry folder: other-renamed/.git/worktrees/x → up four levels is home.
        write("../../../../proj/.worktrees/x/.git\n", moved.appendingPathComponent(".git/worktrees/x/gitdir"))
        assertUnverifiedWorktreeRefused(wt)
    }

    /// R18: B lives deeper than two levels below any scan root, so it is not among the scanned repos. Its worktree
    /// sits in A's `.worktrees`; B is then renamed, so git fails in the folder and no scanned repo has an entry for it.
    /// The folder's `.git` file names B's admin folder, not A's, so it is not A's orphan.
    func testWorktreeOfUnscannedRepoInsideAgentFolderIsRefused() throws {
        let a = project("proj")
        let b = project("deep/a/b/other")
        XCTAssertFalse(detector().scanRoots().map(\.lastPathComponent).contains("deep"))
        let wt = a.appendingPathComponent(".worktrees/x")
        try fm.createDirectory(at: wt.deletingLastPathComponent(), withIntermediateDirectories: true)
        addWorktree(wt, branch: "feat", in: b)
        write("uncommitted\n", wt.appendingPathComponent("notes.txt"))
        let moved = b.deletingLastPathComponent().appendingPathComponent("other-renamed")
        try fm.moveItem(at: b, to: moved)
        XCTAssertEqual(detector().classify(wt)?.gitProblem, AgentLeftoverDetector.unverifiedWorktree)
        assertUnverifiedWorktreeRefused(wt)
        XCTAssertTrue(exists(moved.appendingPathComponent(".git/worktrees/x")))
    }

    /// B's worktree in A's `.worktrees` lost its `.git` file. A's `worktree list` doesn't list it, but B's entry
    /// still names `<folder>/.git`.
    func testFolderWithoutGitFileNamedByOtherRepoEntryRefused() throws {
        let a = project("proj")
        let b = project("other")
        let wt = a.appendingPathComponent(".worktrees/y")
        try fm.createDirectory(at: wt.deletingLastPathComponent(), withIntermediateDirectories: true)
        addWorktree(wt, branch: "feat", in: b)
        write("uncommitted\n", wt.appendingPathComponent("notes.txt"))
        try fm.removeItem(at: wt.appendingPathComponent(".git"))
        XCTAssertEqual(detector().classify(wt)?.gitProblem, AgentLeftoverDetector.unverifiedWorktree)
        assertUnverifiedWorktreeRefused(wt)
        XCTAssertTrue(exists(b.appendingPathComponent(".git/worktrees/y")))
    }

    /// An unreadable entry in another repo refuses the folder, and the message names that entry.
    func testUnreadableOtherRepoEntryIsNamedInRefusal() throws {
        let a = project("proj")
        let b = project("other")
        let wt = a.appendingPathComponent(".worktrees/z")
        try fm.createDirectory(at: wt.deletingLastPathComponent(), withIntermediateDirectories: true)
        addWorktree(wt, branch: "feat", in: b)
        write("uncommitted\n", wt.appendingPathComponent("notes.txt"))
        try fm.removeItem(at: wt.appendingPathComponent(".git"))
        let gitdir = b.appendingPathComponent(".git/worktrees/z/gitdir")
        try fm.setAttributes([.posixPermissions: 0o000], ofItemAtPath: gitdir.path)
        defer { try? fm.setAttributes([.posixPermissions: 0o644], ofItemAtPath: gitdir.path) }
        let r = remove(wt, save: true)
        XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"))
        XCTAssertTrue(r.lines.joined().contains("worktree state could not be verified (unreadable entry: "),
                      r.lines.joined(separator: "\n"))
        XCTAssertTrue(r.lines.joined().contains("/other/.git/worktrees/z/gitdir); ask the user"),
                      r.lines.joined(separator: "\n"))
        XCTAssertTrue(exists(wt.appendingPathComponent("notes.txt")))
        XCTAssertTrue(trashNames().isEmpty)
        XCTAssertTrue(savedFolders().isEmpty)
        XCTAssertTrue(history.load().isEmpty)
    }

    /// R18 with the whole `worktrees/` folder pruned: the gitdir the `.git` file names no longer resolves, and is
    /// still recognised as the containing repo's own (the temp folder is reached through `/var` → `/private/var`).
    func testTrueOrphanWithPrunedWorktreesFolderStillRemoved() throws {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        try fm.removeItem(at: repo.appendingPathComponent(".git/worktrees"))
        XCTAssertNil(detector().classify(wt)?.gitProblem)
        let r = remove(wt)
        XCTAssertEqual(r.status, 0, r.lines.joined(separator: "\n"))
        XCTAssertFalse(exists(wt))
    }

    // MARK: Config that is overridden anyway (R17b)

    func testHuskyHooksPathIsNotRefusedAndNeverRuns() throws {
        let repo = project("proj")
        let marker = mac.root.appendingPathComponent("hook-ran")
        for hook in ["reference-transaction", "post-checkout", "pre-commit", "post-commit"] {
            let u = repo.appendingPathComponent(".husky/\(hook)")
            write("#!/bin/sh\ntouch '\(marker.path)'\n", u)
            try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: u.path)
        }
        mac.git(["config", "core.hooksPath", ".husky"], in: repo)
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: nil, in: repo)
        commit("d.txt", in: wt)   // unreachable from any branch: removal creates a kept branch
        try? fm.removeItem(at: marker)

        XCTAssertNil(detector().classify(wt)?.gitProblem)
        let r = remove(wt)
        XCTAssertEqual(r.status, 0, r.lines.joined(separator: "\n"))
        XCTAssertTrue(branches(repo).contains("aftersweep/kept/wt"))
        XCTAssertFalse(fm.fileExists(atPath: marker.path), "a hook ran")
    }

    // MARK: R16b: bisect refs alone

    func testWorktreeWithBisectRefsRefused() {
        let repo = project("proj")
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        mac.git(["update-ref", "refs/bisect/bad", "HEAD"], in: wt)   // a ref only, no BISECT_LOG
        XCTAssertFalse(exists(repo.appendingPathComponent(".git/worktrees/wt/BISECT_LOG")))
        let r = remove(wt, save: true)
        XCTAssertEqual(r.lines, ["Refused: \(wt.path) — worktree has an operation in progress; ask the user"])
        XCTAssertTrue(exists(wt))
    }

    // MARK: The helper command

    func command(_ d: AgentLeftoverDetector) -> AgentTrashCommand {
        let p = policy(d)
        var c = AgentTrashCommand(layout: mac.layout, policy: p,
                                  currentDirectory: mac.layout.agentFolder.path, detector: d)
        c.remover = mac.remover(p)
        return c
    }

    func testHelperRoutesWorktreesThroughRemovalRules() {
        let repo = project("proj")
        let flagged = repo.appendingPathComponent(".codex-worktrees/flagged")
        let plain = repo.appendingPathComponent(".claude/worktrees/plain")
        addWorktree(flagged, branch: "f", in: repo)
        addWorktree(plain, branch: "p", in: repo)
        write("wip\n", plain.appendingPathComponent("wip.txt"))
        let task = mac.dir(home.appendingPathComponent("tkt155-w20261208-d25"))
        mac.age(task, days: 8)
        let d = detector()

        let a = command(d).run(["--worktree", flagged.path, "--reason", "PR merged"])
        XCTAssertEqual(a.status, 0, a.output)
        XCTAssertFalse(exists(repo.appendingPathComponent(".git/worktrees/flagged")))

        // A plain path that is a worktree still gets the worktree rules: dirty, so refused...
        let b = command(d).run([plain.path, "--reason", "PR merged"])
        XCTAssertEqual(b.status, 1, b.output)
        XCTAssertTrue(exists(plain))
        // ...and with --save-changes it is saved, then removed with its entry.
        let c = command(d).run([plain.path, "--save-changes", "--reason", "PR merged"])
        XCTAssertEqual(c.status, 0, c.output)
        XCTAssertFalse(exists(repo.appendingPathComponent(".git/worktrees/plain")))
        XCTAssertEqual(savedFolders().count, 1)

        let t = command(d).run(["--worktree", task.path, "--reason", "x"])
        XCTAssertEqual(t.status, 1)
        XCTAssertTrue(exists(task))
        XCTAssertEqual(command(d).run([task.path, "--reason", "Old task"]).status, 0)
        XCTAssertFalse(exists(task))
        XCTAssertEqual(history.load().count, 3)
    }
}

// MARK: Repo settings that hide uncommitted work (C1)

extension LeftoverRemovalTests {
    enum Place: String { case worktree, clone }

    /// A worktree (of a main checkout) or an otherwise clean task clone (its commits are on its remote), after
    /// `setup(dir, configRepo)` has run in it. `configRepo` is where repo-local config and `info/exclude` live.
    func leftover(_ place: Place, _ setup: (_ dir: URL, _ configRepo: URL) -> Void) -> URL {
        switch place {
        case .worktree:
            let repo = project("proj")
            let wt = repo.appendingPathComponent(".worktrees/wt")
            addWorktree(wt, branch: "feature", in: repo)
            setup(wt, repo)
            return wt
        case .clone:
            let origin = project("origin")
            let clone = home.appendingPathComponent("tkt262-w20261208-d25-hidden")
            mac.git(["clone", "-q", origin.path, clone.path], in: home)
            setup(clone, clone)
            mac.age(clone, days: 8)
            return clone
        }
    }

    /// `new.swift` must be reported as uncommitted work: refused without --save-changes, saved with it.
    func assertNewFileIsDirtyThenSaved(_ u: URL, _ place: Place, file: StaticString = #filePath, line: UInt = #line) throws {
        let refused = remove(u)
        XCTAssertEqual(refused.status, 1, "\(place): \(refused.lines.joined(separator: "\n"))", file: file, line: line)
        XCTAssertTrue(refused.lines.joined().contains("new.swift"), "\(place): \(refused.lines.joined(separator: "\n"))",
                      file: file, line: line)
        XCTAssertTrue(exists(u), "\(place)", file: file, line: line)
        XCTAssertTrue(trashNames().isEmpty, "\(place): nothing trashed", file: file, line: line)

        let r = remove(u, save: true)
        XCTAssertEqual(r.status, 0, "\(place): \(r.lines.joined(separator: "\n"))", file: file, line: line)
        let saved = try XCTUnwrap(savedFolders().first, "\(place)", file: file, line: line)
        XCTAssertEqual(try? String(contentsOf: saved.appendingPathComponent("untracked/new.swift"), encoding: .utf8),
                       "work\n", "\(place): the new file was saved", file: file, line: line)
    }

    /// Refused with a git problem even with --save-changes: nothing saved, nothing trashed.
    func assertRefusedAsHidden(_ u: URL, _ place: Place, _ text: String, file: StaticString = #filePath, line: UInt = #line) {
        let r = remove(u, save: true)
        let all = r.lines.joined(separator: "\n")
        XCTAssertEqual(r.status, 1, "\(place): \(all)", file: file, line: line)
        XCTAssertTrue(all.contains("git facts could not be read"), "\(place): \(all)", file: file, line: line)
        XCTAssertTrue(all.contains(text), "\(place): \(all)", file: file, line: line)
        XCTAssertTrue(exists(u), "\(place)", file: file, line: line)
        XCTAssertTrue(trashNames().isEmpty, "\(place): nothing trashed", file: file, line: line)
        XCTAssertTrue(savedFolders().isEmpty, "\(place): nothing saved", file: file, line: line)
        XCTAssertTrue(history.load().isEmpty, "\(place)", file: file, line: line)
    }

    /// m3: a clone whose own worktrees live elsewhere is not one folder: trashing it would orphan them.
    func testTaskCloneWithLinkedWorktreesElsewhereRefused() {
        let clone = leftover(.clone) { dir, _ in
            mac.git(["worktree", "add", "-q", self.home.appendingPathComponent("elsewhere/wt").path, "-b", "side"], in: dir)
        }
        let r = remove(clone, save: true)
        let all = r.lines.joined(separator: "\n")
        XCTAssertEqual(r.status, 1, all)
        XCTAssertTrue(all.contains("other worktrees use this clone; ask the user"), all)
        XCTAssertTrue(exists(clone))
        XCTAssertTrue(exists(home.appendingPathComponent("elsewhere/wt")))
        XCTAssertTrue(trashNames().isEmpty)
        XCTAssertTrue(savedFolders().isEmpty)
    }

    func testCleanTaskCloneWithRemoteIsTrashed() {
        let clone = leftover(.clone) { _, _ in }
        XCTAssertEqual(remove(clone).status, 0)
        XCTAssertFalse(exists(clone))
    }

    /// A staged version that differs from both HEAD and the file on disk is in neither a HEAD-to-disk patch nor the
    /// file: it must be saved on its own (staged.patch, applied with --index), then the unstaged changes on top.
    func assertStagedVersionSurvives(_ place: Place, file: StaticString = #filePath, line: UInt = #line) throws {
        var original = ""
        let u = leftover(place) { dir, _ in
            let readme = dir.appendingPathComponent("README.md")
            original = (try? String(contentsOf: readme, encoding: .utf8)) ?? ""
            write("staged version B\n", readme)
            mac.git(["add", "README.md"], in: dir)
            write(original, readme)                                    // the file on disk is HEAD's again
            write("B\n", dir.appendingPathComponent("added.txt"))
            mac.git(["add", "added.txt"], in: dir)
            write("C\n", dir.appendingPathComponent("added.txt"))      // staged B, then edited to C
        }
        let r = remove(u, save: true)
        XCTAssertEqual(r.status, 0, "\(place): \(r.lines.joined(separator: "\n"))", file: file, line: line)
        XCTAssertFalse(exists(u), "\(place)", file: file, line: line)
        let saved = try XCTUnwrap(savedFolders().first, "\(place)", file: file, line: line)
        let staged = saved.appendingPathComponent("staged.patch"), unstaged = saved.appendingPathComponent("unstaged.patch")
        XCTAssertFalse(exists(saved.appendingPathComponent("changes.patch")), "\(place)", file: file, line: line)

        let recovery = try XCTUnwrap(history.load().last?.recovery, file: file, line: line)
        XCTAssertTrue(recovery.contains("git apply --index '\(staged.path)', then git apply '\(unstaged.path)'"),
                      "\(place): \(recovery)", file: file, line: line)

        // Restore as the recovery says: the same commit, then both patches in order.
        let restored: URL
        switch place {
        case .worktree:
            restored = u
            XCTAssertEqual(userGit(["worktree", "add", u.path, "feature"], in: u.deletingLastPathComponent()
                .deletingLastPathComponent()), 0, file: file, line: line)
        case .clone:
            restored = mac.root.appendingPathComponent("restored")
            XCTAssertEqual(userGit(["clone", saved.appendingPathComponent("repo.bundle").path, restored.path],
                                   in: mac.root), 0, file: file, line: line)
        }
        XCTAssertEqual(userGit(["apply", "--index", staged.path], in: restored), 0, "\(place)", file: file, line: line)
        XCTAssertEqual(userGit(["apply", unstaged.path], in: restored), 0, "\(place)", file: file, line: line)
        XCTAssertEqual(mac.git(["cat-file", "-p", ":README.md"], in: restored), "staged version B\n", "\(place)",
                       file: file, line: line)
        XCTAssertEqual(try String(contentsOf: restored.appendingPathComponent("README.md"), encoding: .utf8), original,
                       "\(place)", file: file, line: line)
        XCTAssertEqual(mac.git(["cat-file", "-p", ":added.txt"], in: restored), "B\n", "\(place)", file: file, line: line)
        XCTAssertEqual(try String(contentsOf: restored.appendingPathComponent("added.txt"), encoding: .utf8), "C\n",
                       "\(place)", file: file, line: line)
    }

    func testStagedVersionDifferentFromDiskIsSavedForWorktree() throws { try assertStagedVersionSurvives(.worktree) }
    func testStagedVersionDifferentFromDiskIsSavedForClone() throws { try assertStagedVersionSurvives(.clone) }

    func testShowUntrackedFilesNoDoesNotHideNewFilesInWorktree() throws {
        let wt = leftover(.worktree) { dir, repo in
            mac.git(["config", "status.showUntrackedFiles", "no"], in: repo)
            write("work\n", dir.appendingPathComponent("new.swift"))
        }
        try assertNewFileIsDirtyThenSaved(wt, .worktree)
    }

    func testShowUntrackedFilesNoDoesNotHideNewFilesInClone() throws {
        let clone = leftover(.clone) { dir, repo in
            mac.git(["config", "status.showUntrackedFiles", "no"], in: repo)
            write("work\n", dir.appendingPathComponent("new.swift"))
        }
        try assertNewFileIsDirtyThenSaved(clone, .clone)
    }

    func testInfoExcludeDoesNotHideNewFilesInWorktree() throws {
        let wt = leftover(.worktree) { dir, repo in
            write("*.swift\n", repo.appendingPathComponent(".git/info/exclude"))
            write("work\n", dir.appendingPathComponent("new.swift"))
        }
        try assertNewFileIsDirtyThenSaved(wt, .worktree)
    }

    func testInfoExcludeDoesNotHideNewFilesInClone() throws {
        let clone = leftover(.clone) { dir, repo in
            write("*.swift\n", repo.appendingPathComponent(".git/info/exclude"))
            write("work\n", dir.appendingPathComponent("new.swift"))
        }
        try assertNewFileIsDirtyThenSaved(clone, .clone)
    }

    func testRepoExcludesFileDoesNotHideNewFilesInWorktree() throws {
        let excludes = mac.root.appendingPathComponent("agent-excludes")
        write("*.swift\n", excludes)
        let wt = leftover(.worktree) { dir, repo in
            mac.git(["config", "core.excludesFile", excludes.path], in: repo)
            write("work\n", dir.appendingPathComponent("new.swift"))
        }
        try assertNewFileIsDirtyThenSaved(wt, .worktree)
    }

    func testRepoExcludesFileDoesNotHideNewFilesInClone() throws {
        let excludes = mac.root.appendingPathComponent("agent-excludes")
        write("*.swift\n", excludes)
        let clone = leftover(.clone) { dir, repo in
            mac.git(["config", "core.excludesFile", excludes.path], in: repo)
            write("work\n", dir.appendingPathComponent("new.swift"))
        }
        try assertNewFileIsDirtyThenSaved(clone, .clone)
    }

    func testAssumeUnchangedEditRefusesWorktree() {
        let wt = leftover(.worktree) { dir, _ in
            mac.git(["update-index", "--assume-unchanged", "README.md"], in: dir)
            write("hidden edit\n", dir.appendingPathComponent("README.md"))
        }
        assertRefusedAsHidden(wt, .worktree, "the index hides changes; ask the user")
    }

    func testAssumeUnchangedEditRefusesClone() {
        let clone = leftover(.clone) { dir, _ in
            mac.git(["update-index", "--assume-unchanged", "README.md"], in: dir)
            write("hidden edit\n", dir.appendingPathComponent("README.md"))
        }
        assertRefusedAsHidden(clone, .clone, "the index hides changes; ask the user")
    }

    func testSkipWorktreeEditRefusesWorktree() {
        let wt = leftover(.worktree) { dir, _ in
            mac.git(["update-index", "--skip-worktree", "README.md"], in: dir)
            write("hidden edit\n", dir.appendingPathComponent("README.md"))
        }
        assertRefusedAsHidden(wt, .worktree, "the index hides changes; ask the user")
    }

    func testSkipWorktreeEditRefusesClone() {
        let clone = leftover(.clone) { dir, _ in
            mac.git(["update-index", "--skip-worktree", "README.md"], in: dir)
            write("hidden edit\n", dir.appendingPathComponent("README.md"))
        }
        assertRefusedAsHidden(clone, .clone, "the index hides changes; ask the user")
    }

    /// Only committed, unchanged `.gitignore` files may make a file "ignored": a new `.gitignore` that ignores
    /// itself, or an edited one, could hide new work from both the dirty check and the copy.
    func testSelfIgnoringNewGitignoreRefuses() {
        for place in [Place.worktree, .clone] {
            let u = leftover(place) { dir, _ in
                write("*\n", dir.appendingPathComponent("new/.gitignore"))
                write("work\n", dir.appendingPathComponent("new/work.swift"))
            }
            assertRefusedAsHidden(u, place, "a .gitignore was added or changed")
            try? fm.removeItem(at: u)
        }
    }

    /// Ruff, pytest and mypy write a `.gitignore` of `*` into their cache folders. Only that exact file, in that
    /// tool's own folder, is trusted: it hides nothing but the cache, which is ignored output the user lets go.
    static let ruffIgnore = "# Automatically created by ruff.\n*\n"
    static let pytestIgnore = "# Created by pytest automatically.\n*\n"
    static let mypyIgnore = "# Automatically created by mypy\n*\n"

    func addToolCaches(_ dir: URL) {
        write(Self.ruffIgnore, dir.appendingPathComponent(".ruff_cache/.gitignore"))
        write("cache\n", dir.appendingPathComponent(".ruff_cache/0.6.9/123"))
        write(Self.ruffIgnore, dir.appendingPathComponent("backend/.ruff_cache/.gitignore"))
        write(Self.pytestIgnore, dir.appendingPathComponent(".pytest_cache/.gitignore"))
        write("{}\n", dir.appendingPathComponent(".pytest_cache/v/cache/nodeids"))
        write(Self.mypyIgnore, dir.appendingPathComponent("backend/.mypy_cache/.gitignore"))
        write("work\n", dir.appendingPathComponent("new.swift"))
    }

    func testStandardToolCacheGitignoresDoNotBlockWorktree() throws {
        let wt = leftover(.worktree) { dir, _ in addToolCaches(dir) }
        try assertNewFileIsDirtyThenSaved(wt, .worktree)
    }

    func testStandardToolCacheGitignoresDoNotBlockClone() throws {
        let clone = leftover(.clone) { dir, _ in addToolCaches(dir) }
        try assertNewFileIsDirtyThenSaved(clone, .clone)
    }

    /// Anything that only looks like a tool's cache file still refuses: other text, another folder, another case.
    func testLookalikeToolCacheGitignoresRefuse() {
        let variants: [(String, String)] = [
            (".ruff_cache/.gitignore", "*\n"),                                  // the rule without ruff's header
            (".ruff_cache/.gitignore", Self.ruffIgnore + "!../src/\n"),         // extra rules
            (".ruff_cache/.gitignore", Self.pytestIgnore),                      // another tool's text
            ("src/.gitignore", Self.ruffIgnore),                                // not a cache folder
            ("src/.ruff_cache_old/.gitignore", Self.ruffIgnore),                // a lookalike folder name
            (".RUFF_CACHE/.gitignore", Self.ruffIgnore),                        // another case
            (".ruff_cache/.GitIgnore", Self.ruffIgnore),                        // another spelling
        ]
        for place in [Place.worktree, .clone] {
            for (path, text) in variants {
                let u = leftover(place) { dir, _ in
                    write(text, dir.appendingPathComponent(path))
                    write("work\n", dir.appendingPathComponent(path).deletingLastPathComponent()
                        .appendingPathComponent("work.swift"))
                }
                assertRefusedAsHidden(u, place, "a .gitignore was added or changed")
                for name in ["proj", "origin", "tkt262-w20261208-d25-hidden"] {
                    try? fm.removeItem(at: home.appendingPathComponent(name))
                }
            }
        }
    }

    /// A symlink named like a cache's `.gitignore` is never trusted, whatever it points at.
    func testSymlinkedToolCacheGitignoreRefuses() {
        let wt = leftover(.worktree) { dir, _ in
            write(Self.ruffIgnore, dir.appendingPathComponent("elsewhere.txt"))
            try? fm.createDirectory(at: dir.appendingPathComponent(".ruff_cache"), withIntermediateDirectories: true)
            try? fm.createSymbolicLink(at: dir.appendingPathComponent(".ruff_cache/.gitignore"),
                                       withDestinationURL: dir.appendingPathComponent("elsewhere.txt"))
            write("work\n", dir.appendingPathComponent(".ruff_cache/work.swift"))
        }
        assertRefusedAsHidden(wt, .worktree, "a .gitignore was added or changed")
    }

    /// The exception is per file: a real cache .gitignore next to a self-ignoring one elsewhere still refuses,
    /// and so does cache text with other line endings or trailing spaces.
    func testToolCacheExceptionIsPerFileAndExact() {
        let variants: [(String, String)] = [
            ("notes/.gitignore", "*\n"),
            (".ruff_cache/.gitignore", "# Automatically created by ruff.\r\n*\r\n"),
            (".ruff_cache/.gitignore", "# Automatically created by ruff. \n*\n"),
        ]
        for (path, text) in variants {
            let wt = leftover(.worktree) { dir, _ in
                if path.hasPrefix("notes/") { write(Self.ruffIgnore, dir.appendingPathComponent(".ruff_cache/.gitignore")) }
                write(text, dir.appendingPathComponent(path))
                write("work\n", dir.appendingPathComponent(path).deletingLastPathComponent()
                    .appendingPathComponent("work.swift"))
            }
            assertRefusedAsHidden(wt, .worktree, "a .gitignore was added or changed")
            try? fm.removeItem(at: home.appendingPathComponent("proj"))
        }
    }

    /// S17: on a case-insensitive volume git reads `sub/.GitIgnore` as `sub/.gitignore`; any spelling counts.
    func testDifferentlySpelledGitignoreRefuses() {
        for place in [Place.worktree, .clone] {
            let u = leftover(place) { dir, _ in
                write("notes.txt\n", dir.appendingPathComponent("sub/.GitIgnore"))
                write("work\n", dir.appendingPathComponent("sub/notes.txt"))
            }
            assertRefusedAsHidden(u, place, "a .gitignore was added or changed")
            try? fm.removeItem(at: u)
        }
        XCTAssertTrue(AgentLeftoverDetector.isGitignorePath("a/.GITIGNORE"))
        XCTAssertTrue(AgentLeftoverDetector.isGitignorePath(".gitignore"))
        XCTAssertFalse(AgentLeftoverDetector.isGitignorePath("a/.gitignore.bak"))
        XCTAssertFalse(AgentLeftoverDetector.isGitignorePath("ignored-dir/"))
    }

    /// S18: committed ignore rules are only trusted when they aren't the branch's own unpushed work.
    func testBranchCommittingGitignoreRefuses() {
        let wt = leftover(.worktree) { dir, _ in
            write("node_modules/\n*.txt\n", dir.appendingPathComponent(".gitignore"))
            mac.git(["add", ".gitignore"], in: dir)
            mac.git(["commit", "-q", "-m", "ignore txt"], in: dir)
            write("work\n", dir.appendingPathComponent("notes.txt"))
        }
        assertRefusedAsHidden(wt, .worktree, "this branch changed .gitignore; ask the user")
    }

    func testBuildOutputIgnoredByTheBranchsOwnGitignoreRefused() {
        let wt = leftover(.worktree) { dir, _ in
            write("node_modules/\nbuild/\n", dir.appendingPathComponent(".gitignore"))
            mac.git(["add", ".gitignore"], in: dir)
            mac.git(["commit", "-q", "-m", "ignore build"], in: dir)
        }
        let build = mac.dir(wt.appendingPathComponent("build"))
        let r = remove(build)
        XCTAssertEqual(r.status, 1, r.lines.joined(separator: "\n"))
        XCTAssertTrue(r.lines.joined().contains("this branch changed .gitignore"), r.lines.joined(separator: "\n"))
        XCTAssertTrue(exists(build))
    }

    // MARK: S19 - only remote-tracking refs make committed ignore rules trusted

    /// Commits `*.txt` ignore rules on the main checkout's local branch (never pushed).
    func commitIgnoreTxtOnLocalMain(_ repo: URL) {
        write("node_modules/\n*.txt\n", repo.appendingPathComponent(".gitignore"))
        mac.git(["add", ".gitignore"], in: repo)
        mac.git(["commit", "-q", "-m", "ignore txt on main"], in: repo)
    }

    func testGitignoreFromLocalMainMergedIntoBranchRefuses() {
        let wt = leftover(.worktree) { dir, repo in
            commit("a.swift", in: dir)
            commitIgnoreTxtOnLocalMain(repo)
            mac.git(["merge", "-q", "--no-ff", "--no-edit", "main"], in: dir)
            write("work\n", dir.appendingPathComponent("notes.txt"))
        }
        assertRefusedAsHidden(wt, .worktree, "this branch changed .gitignore; ask the user")
    }

    /// A merge whose own result changes .gitignore (no parent commit touches it) is seen through `-m`.
    func testMergeCommitThatItselfChangesGitignoreRefuses() {
        let wt = leftover(.worktree) { dir, repo in
            commit("a.swift", in: dir)
            write("b\n", repo.appendingPathComponent("b.swift"))
            mac.git(["add", "b.swift"], in: repo)   // not -A: that would add the worktree folder as a gitlink
            mac.git(["commit", "-q", "-m", "b"], in: repo)
            mac.git(["update-ref", "refs/remotes/origin/main", "HEAD"], in: repo)   // main's side is pushed
            mac.git(["merge", "-q", "--no-ff", "--no-commit", "main"], in: dir)
            write("node_modules/\n*.txt\n", dir.appendingPathComponent(".gitignore"))
            mac.git(["add", ".gitignore"], in: dir)
            mac.git(["commit", "-q", "-m", "merge main"], in: dir)
            mac.git(["update-ref", "refs/remotes/origin/feature", "HEAD^1"], in: dir)   // branch side is pushed too
            write("work\n", dir.appendingPathComponent("notes.txt"))
        }
        assertRefusedAsHidden(wt, .worktree, "this branch changed .gitignore; ask the user")
    }

    func testWorktreeBranchedAfterLocalMainChangedGitignoreRefuses() {
        let repo = project("proj")
        commitIgnoreTxtOnLocalMain(repo)
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        write("work\n", wt.appendingPathComponent("notes.txt"))
        assertRefusedAsHidden(wt, .worktree, "this branch changed .gitignore; ask the user")
    }

    func testGitignoreChangeOnARemoteTrackingRefIsTrusted() {
        let repo = project("proj")
        commitIgnoreTxtOnLocalMain(repo)
        mac.git(["update-ref", "refs/remotes/origin/main", "HEAD"], in: repo)
        let wt = repo.appendingPathComponent(".worktrees/wt")
        addWorktree(wt, branch: "feature", in: repo)
        let r = remove(wt)
        XCTAssertEqual(r.status, 0, r.lines.joined(separator: "\n"))
        XCTAssertFalse(r.lines.joined().contains(".gitignore"), r.lines.joined(separator: "\n"))
        XCTAssertFalse(exists(wt))
    }

    func testBranchCommittingNestedGitignoreInAnyCaseRefuses() {
        let wt = leftover(.worktree) { dir, _ in
            write("*.txt\n", dir.appendingPathComponent("src/.GitIgnore"))
            mac.git(["add", "src/.GitIgnore"], in: dir)
            mac.git(["commit", "-q", "-m", "ignore txt"], in: dir)
            write("work\n", dir.appendingPathComponent("src/notes.txt"))
        }
        assertRefusedAsHidden(wt, .worktree, "this branch changed .gitignore; ask the user")
    }

    func testBranchNotTouchingGitignoreBehavesAsBefore() throws {
        let wt = leftover(.worktree) { dir, _ in
            commit("a.txt", in: dir)
            write("work\n", dir.appendingPathComponent("new.swift"))
        }
        try assertNewFileIsDirtyThenSaved(wt, .worktree)
    }

    /// Repo config `log.diffMerges=off` must not switch merge diffs off for the S18 check.
    func testDiffMergesOffDoesNotHideAMergeThatChangesGitignore() {
        let wt = leftover(.worktree) { dir, repo in
            mac.git(["config", "log.diffMerges", "off"], in: repo)
            commit("a.swift", in: dir)
            write("b\n", repo.appendingPathComponent("b.swift"))
            mac.git(["add", "b.swift"], in: repo)
            mac.git(["commit", "-q", "-m", "b"], in: repo)
            mac.git(["update-ref", "refs/remotes/origin/main", "HEAD"], in: repo)
            mac.git(["merge", "-q", "--no-ff", "--no-commit", "main"], in: dir)
            write("node_modules/\n*.txt\n", dir.appendingPathComponent(".gitignore"))
            mac.git(["add", ".gitignore"], in: dir)
            mac.git(["commit", "-q", "-m", "merge main"], in: dir)
            mac.git(["update-ref", "refs/remotes/origin/feature", "HEAD^1"], in: dir)
            write("work\n", dir.appendingPathComponent("notes.txt"))
        }
        assertRefusedAsHidden(wt, .worktree, "this branch changed .gitignore; ask the user")
    }

    /// A replace ref that swaps the pushed base for a commit with HEAD's tree must not hide the branch's
    /// .gitignore change.
    func testReplaceRefDoesNotHideABranchGitignoreChange() {
        let wt = leftover(.worktree) { dir, _ in
            let base = mac.git(["rev-parse", "HEAD"], in: dir).trimmingCharacters(in: .whitespacesAndNewlines)
            write("node_modules/\n*.txt\n", dir.appendingPathComponent(".gitignore"))
            mac.git(["add", ".gitignore"], in: dir)
            mac.git(["commit", "-q", "-m", "ignore txt"], in: dir)
            let fake = mac.git(["commit-tree", "HEAD^{tree}", "-m", "fake base"], in: dir)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            mac.git(["replace", base, fake], in: dir)
            write("work\n", dir.appendingPathComponent("notes.txt"))
        }
        assertRefusedAsHidden(wt, .worktree, "this branch changed .gitignore; ask the user")
    }

    /// `core.trustctime=false` + `core.checkStat=minimal` must not hide a same-size edit whose mtime was restored.
    func testStatConfigDoesNotHideASameSizeEdit() throws {
        let wt = leftover(.worktree) { dir, repo in
            mac.git(["config", "core.trustctime", "false"], in: repo)
            mac.git(["config", "core.checkStat", "minimal"], in: repo)
            let readme = dir.appendingPathComponent("README.md")
            // Backdate the file and refresh the index so git trusts the recorded stat (not "racily clean").
            let before = Date(timeIntervalSinceNow: -3600)
            try! fm.setAttributes([.modificationDate: before], ofItemAtPath: readme.path)
            mac.git(["update-index", "--really-refresh"], in: dir)
            Thread.sleep(forTimeInterval: 1.1)
            let text = try! String(contentsOf: readme, encoding: .utf8)
            let edited = String(text.map { $0 == "\n" ? $0 : ($0 == "x" ? "y" : "x") })
            XCTAssertEqual(edited.utf8.count, text.utf8.count)
            try! edited.write(to: readme, atomically: false, encoding: .utf8)
            try! fm.setAttributes([.modificationDate: before], ofItemAtPath: readme.path)
        }
        let r = remove(wt)
        let all = r.lines.joined(separator: "\n")
        XCTAssertEqual(r.status, 1, all)
        XCTAssertTrue(exists(wt), all)
        XCTAssertTrue(trashNames().isEmpty, all)
    }

    func testCloneWithoutRemoteThatHasAGitignoreRefuses() {
        let clone = mac.gitRepo(home.appendingPathComponent("tkt262-w20261208-d25-noremote"))
        write("*.log\n", clone.appendingPathComponent(".gitignore"))
        mac.git(["add", "-A"], in: clone)
        mac.git(["commit", "-q", "-m", "ignore"], in: clone)
        mac.age(clone, days: 8)
        assertRefusedAsHidden(clone, .clone, "this branch changed .gitignore; ask the user")
    }

    /// Repo config `log.showRoot=false` must not hide a .gitignore committed in a branch's first (root) commit.
    func testShowRootOffDoesNotHideARootCommitGitignore() {
        let clone = mac.gitRepo(home.appendingPathComponent("tkt262-w20261208-d25-showroot"))
        write("*.txt\n", clone.appendingPathComponent(".gitignore"))
        mac.git(["add", "-A"], in: clone)
        mac.git(["commit", "-q", "--amend", "-m", "init with ignore"], in: clone)   // the root commit itself
        mac.git(["config", "log.showRoot", "false"], in: clone)
        write("work\n", clone.appendingPathComponent("notes.txt"))
        mac.age(clone, days: 8)
        assertRefusedAsHidden(clone, .clone, "this branch changed .gitignore; ask the user")
    }

    /// The same on an orphan branch in a worktree: every commit is unpushed, the root one included.
    func testShowRootOffDoesNotHideAnOrphanBranchGitignore() {
        let wt = leftover(.worktree) { dir, repo in
            mac.git(["checkout", "-q", "--orphan", "fresh"], in: dir)
            mac.git(["rm", "-rq", "--cached", "."], in: dir)
            write("*.txt\n", dir.appendingPathComponent(".gitignore"))
            mac.git(["add", ".gitignore"], in: dir)
            mac.git(["commit", "-q", "-m", "fresh"], in: dir)
            mac.git(["config", "log.showRoot", "false"], in: repo)
            write("work\n", dir.appendingPathComponent("notes.txt"))
        }
        assertRefusedAsHidden(wt, .worktree, "this branch changed .gitignore; ask the user")
    }

    func testEditedGitignoreRefuses() {
        for place in [Place.worktree, .clone] {
            let u = leftover(place) { dir, _ in
                write("node_modules/\nsrc/\n", dir.appendingPathComponent(".gitignore"))
                write("work\n", dir.appendingPathComponent("src/work.swift"))
            }
            assertRefusedAsHidden(u, place, "a .gitignore was added or changed")
            try? fm.removeItem(at: u)
        }
    }
}

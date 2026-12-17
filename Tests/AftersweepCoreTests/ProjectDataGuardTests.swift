import XCTest
@testable import AftersweepCore

final class ProjectDataGuardTests: XCTestCase {
    let mac = FakeMac()
    var home: URL { mac.layout.home }

    func detector() -> AgentLeftoverDetector {
        AgentLeftoverDetector(layout: mac.layout, now: Date().addingTimeInterval(2 * 86_400),
                              processDirectories: { [] })
    }

    func write(_ text: String, _ url: URL) {
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? text.write(to: url, atomically: true, encoding: .utf8)
    }

    func table(_ projects: [URL]) -> [String: [String]] {
        let t = ProjectDataGuard(home: home).protectedPaths(projects: projects)
        return Dictionary(uniqueKeysWithValues: t.map { ($0.key.path, $0.value.map(\.file)) })
    }

    func testGitignoreCommentAndDocsProtectEvalData() {
        let repo = mac.gitRepo(home.appendingPathComponent("caption-app"))
        write("node_modules\n# Private recordings (~/eval-data/), never commit them\n", repo.appendingPathComponent(".gitignore"))
        write("Recordings live in `~/eval-data/<recording-id>/`.\nNames: <home>/eval-data/names.txt\n",
              repo.appendingPathComponent("docs/eval/setup.md"))

        let t = table([repo])
        XCTAssertEqual(t[home.path + "/eval-data"], [".gitignore", "docs/eval/setup.md"])
        XCTAssertEqual(t[home.path + "/eval-data/names.txt"], ["docs/eval/setup.md"])
        XCTAssertNil(t[home.path + "/eval-data/<recording-id>"])
    }

    func testProtectedTaskFolderMovesToProtected() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        write("Keep ~/tkt99-w20261208-data, it holds the eval set.\n", repo.appendingPathComponent("AGENTS.md"))
        let folder = mac.dir(home.appendingPathComponent("tkt99-w20261208-data"))
        let other = mac.dir(home.appendingPathComponent("tkt98-w20261208-data"))
        mac.age(folder, days: 8)
        mac.age(other, days: 8)

        let d = detector()
        let scan = d.scan()
        let listed = scan.groups.flatMap(\.items).map(\.url.path)
        XCTAssertFalse(listed.contains(folder.path))
        XCTAssertTrue(listed.contains(other.path))
        XCTAssertEqual(scan.protected.map(\.url.path), [folder.path])
        XCTAssertEqual(scan.protected.first?.namedIn, ["AGENTS.md"])
        XCTAssertGreaterThan(scan.protected.first?.size ?? 0, 0)
        XCTAssertNil(d.classify(folder))
        XCTAssertNil(d.classify([folder])[folder])
        XCTAssertNotNil(d.classify(other))
    }

    func testBareHomeIsNotProtected() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        write("Use ~/ or ~ or <home>/ or `~/*` or ~/<name>/x or ~/../x\n", repo.appendingPathComponent("README.md"))
        XCTAssertTrue(table([repo]).isEmpty)
    }

    func testFolderInsideProtectedPathIsProtected() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        write("Data is in ~/eval-data.\n", repo.appendingPathComponent("CLAUDE.md"))
        let g = ProjectDataGuard(home: home)
        let t = g.protectedPaths(projects: [repo])
        let root = home.appendingPathComponent("eval-data")
        XCTAssertTrue(g.isProtected(root, in: t))
        XCTAssertTrue(g.isProtected(URL(fileURLWithPath: root.path + "/"), in: t))
        XCTAssertTrue(g.isProtected(root.appendingPathComponent("tkt77-w20261208-x/inner"), in: t))
        XCTAssertFalse(g.isProtected(home.appendingPathComponent("eval-data-2"), in: t))

        // As a detector candidate: a task folder inside the protected folder is never listed.
        let inner = mac.dir(root.appendingPathComponent("tkt77-w20261208-x"))
        mac.age(inner, days: 8)
        XCTAssertNil(detector().classify(inner))
    }

    func testFolderContainingProtectedPathIsProtected() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        write("Recordings: ~/tkt99-w20261208-data/recordings and ~/TKT97-W20261208-Data/Recordings\n",
              repo.appendingPathComponent("docs/data.md"))
        let holder = mac.dir(home.appendingPathComponent("tkt99-w20261208-data"))
        mac.dir(holder.appendingPathComponent("recordings"))
        let variant = mac.dir(home.appendingPathComponent("tkt97-w20261208-data"))
        mac.dir(variant.appendingPathComponent("recordings"))
        let sibling = mac.dir(home.appendingPathComponent("tkt98-w20261208-data"))
        for f in [holder, variant, sibling] { mac.age(f, days: 8) }

        let d = detector()
        let scan = d.scan()
        let listed = scan.groups.flatMap(\.items).map(\.url.path)
        XCTAssertEqual(listed, [sibling.path])
        XCTAssertEqual(Set(scan.protected.map(\.url.path)), [holder.path, variant.path])
        XCTAssertEqual(scan.protected.first?.namedIn, ["docs/data.md"])
        for f in [holder, variant] {
            XCTAssertNil(d.classify(f))
            XCTAssertNil(d.classify([f])[f])
        }
        XCTAssertNotNil(d.classify(sibling))
    }

    func testReadLimits() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        // Past 512 KB is not read.
        write(String(repeating: "x", count: 600_000) + "\n~/beyond-cap\n", repo.appendingPathComponent("README.md"))
        // Only 200 files per project are read.
        for i in 0..<210 { write("~/doc\(String(format: "%03d", i))\n", repo.appendingPathComponent("docs/d\(String(format: "%03d", i)).md")) }
        let t = table([repo])
        XCTAssertNil(t[home.path + "/beyond-cap"])
        XCTAssertNotNil(t[home.path + "/doc000"])
        XCTAssertNil(t[home.path + "/doc209"])
    }

    func testEvalNotesAreReadBeforeManyDocs() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        for i in 0..<250 { write("Notes \(i)\n", repo.appendingPathComponent("docs/d\(String(format: "%03d", i)).md")) }
        write("The eval set lives in ~/data.\n", repo.appendingPathComponent("eval/notes.md"))
        write("data = \"~/data2\"\n", repo.appendingPathComponent("eval/config.toml"))
        let t = table([repo])
        XCTAssertEqual(t[home.path + "/data"], ["eval/notes.md"])
        XCTAssertEqual(t[home.path + "/data2"], ["eval/config.toml"])
    }

    // MARK: R22 - naming the project (or a folder above it) is not naming data

    /// A project with a linked worktree at `<project>/.worktrees/x`; the docs text is written into the project.
    private func projectWithWorktree(docs: (URL) -> String) -> (repo: URL, wt: URL) {
        let repo = mac.gitRepo(home.appendingPathComponent("biz"))
        let wt = repo.appendingPathComponent(".worktrees/x")
        mac.git(["worktree", "add", "-q", wt.path, "-b", "feature/x"], in: repo)
        mac.age(wt, days: 8)
        write(docs(repo), repo.appendingPathComponent("docs/plan.md"))
        return (repo, wt)
    }

    private func listedPaths(_ d: AgentLeftoverDetector) -> [String] { d.scan().groups.flatMap(\.items).map(\.url.path) }

    func testWorktreeIsListedWhenDocsNameTheProjectRoot() {
        let (repo, wt) = projectWithWorktree { "The repo lives at \($0.path).\n" }
        let d = detector()
        let scan = d.scan()
        XCTAssertTrue(listedPaths(d).contains(wt.path))
        XCTAssertFalse(scan.protected.map(\.url.path).contains(wt.path))
        XCTAssertNotNil(d.classify(wt))
        XCTAssertEqual(scan.groups.first { $0.items.contains { $0.url.path == wt.path } }?.project?.path, repo.path)
    }

    func testWorktreeIsListedWhenDocsNameTheProjectsParentFolder() {
        let project = mac.gitRepo(home.appendingPathComponent("clients/acme/app"))
        let wt = project.appendingPathComponent(".worktrees/y")
        mac.git(["worktree", "add", "-q", wt.path, "-b", "feature/y"], in: project)
        mac.age(wt, days: 8)
        write("Everything under ~/clients/acme is the Acme account.\n", project.appendingPathComponent("docs/plan.md"))
        let d = detector()
        let scan = d.scan()
        XCTAssertTrue(listedPaths(d).contains(wt.path))
        XCTAssertFalse(scan.protected.map(\.url.path).contains(wt.path))
        XCTAssertNotNil(d.classify(wt))
        XCTAssertFalse(d.isProtected(wt))
    }

    func testWorktreeNamedDirectlyStaysProtected() {
        let (_, wt) = projectWithWorktree { "Keep \($0.path)/.worktrees/x, it holds the eval set.\n" }
        let d = detector()
        let scan = d.scan()
        XCTAssertFalse(listedPaths(d).contains(wt.path))
        XCTAssertEqual(scan.protected.map(\.url.path), [wt.path])
        XCTAssertNil(d.classify(wt))
        XCTAssertTrue(d.isProtected(wt))
    }

    func testDataInsideProjectStillProtectsWorktreesInsideIt() {
        let (_, wt) = projectWithWorktree { "Data: \($0.path)/.worktrees and \($0.path)\n" }
        let d = detector()
        XCTAssertFalse(listedPaths(d).contains(wt.path))
        XCTAssertTrue(d.isProtected(wt))
    }

    func testHomeFolderCandidateInsideNamedPathStaysProtected() {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        write("Private data is in ~/data.\n", repo.appendingPathComponent("docs/plan.md"))
        let inner = mac.dir(home.appendingPathComponent("data/tkt77-w20261208-x"))
        mac.age(inner, days: 8)
        let d = detector()
        XCTAssertNil(d.classify(inner))
        XCTAssertFalse(listedPaths(d).contains(inner.path))
        XCTAssertTrue(d.isProtected(inner))
    }

    func testTaskCloneNamedByAnotherProjectStaysProtected() {
        let other = mac.gitRepo(home.appendingPathComponent("other"))
        let clone = mac.gitRepo(home.appendingPathComponent("tkt262-w20261208-d25-checkout"))
        mac.age(clone, days: 8)
        write("The checkout is \(clone.path).\n", other.appendingPathComponent("docs/plan.md"))
        let d = detector()
        let scan = d.scan()
        XCTAssertFalse(listedPaths(d).contains(clone.path))
        XCTAssertEqual(scan.protected.map(\.url.path), [clone.path])
        XCTAssertNil(d.classify(clone))
        XCTAssertTrue(d.isProtected(clone))
    }

    /// R22 is only for a project's own files: another project's docs naming this project's root (or a folder
    /// above it) still protect everything inside it.
    func testOtherProjectNamingTheRootStillProtectsWorktrees() {
        let (repo, wt) = projectWithWorktree { "The repo lives at \($0.path).\n" }   // own docs: exempt (R22)
        let other = mac.gitRepo(home.appendingPathComponent("other"))
        write("Our data sits in \(repo.path).\n", other.appendingPathComponent("docs/plan.md"))
        let d = detector()
        XCTAssertFalse(listedPaths(d).contains(wt.path))
        XCTAssertNil(d.classify(wt))
        XCTAssertTrue(d.isProtected(wt))
        XCTAssertEqual(d.scan().protected.map(\.url.path), [wt.path])

        let parent = mac.gitRepo(home.appendingPathComponent("clients/acme/app"))
        let wt2 = parent.appendingPathComponent(".worktrees/y")
        mac.git(["worktree", "add", "-q", wt2.path, "-b", "feature/y"], in: parent)
        mac.age(wt2, days: 8)
        write("Everything under ~/clients/acme is client data.\n", other.appendingPathComponent("AGENTS.md"))
        XCTAssertTrue(d.isProtected(wt2))
        XCTAssertNil(d.classify(wt2))
    }

    func testIsProtectedAgreesWithListingForProjectRootNamed() {
        let (_, wt) = projectWithWorktree { "The repo lives at \($0.path).\n" }
        let d = detector()
        XCTAssertTrue(listedPaths(d).contains(wt.path))
        XCTAssertFalse(d.isProtected(wt))
    }
}

import XCTest
@testable import AftersweepCore

/// `GitRunner`'s `--attr-source` must name the empty tree by its full id in the repository's own object format.
/// git reads a shorter hex string as a ref first, so in a SHA-256 repository the SHA-1 empty tree id could be a branch
/// an agent made, pointing at a commit whose `.gitattributes` selects a filter the repository's config defines.
final class GitRunnerTests: XCTestCase {
    let mac = FakeMac()

    static let sha1EmptyTree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
    static let sha256EmptyTree = "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321"

    /// Plain `/usr/bin/git` with a local identity and no user or system config, for building the planted repositories
    /// without going through the code under test.
    @discardableResult
    func plainGit(_ args: [String], in dir: URL) -> String {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/git")
        p.arguments = ["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"] + args
        p.currentDirectoryURL = dir
        p.environment = ["PATH": "/usr/bin:/bin", "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1",
                         "HOME": mac.layout.home.path]
        let out = Pipe()
        p.standardOutput = out
        p.standardError = FileHandle.nullDevice
        guard (try? p.run()) != nil else { XCTFail("git \(args) did not start"); return "" }
        let data = out.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        XCTAssertEqual(p.terminationStatus, 0, "git \(args.joined(separator: " "))")
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// A script that records it ran, then passes its input through (as a clean filter would).
    func filterScript(_ marker: URL) throws -> URL {
        let script = mac.root.appendingPathComponent("filter.sh")
        try "#!/bin/sh\ntouch '\(marker.path)'\ncat\n".write(to: script, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)
        return script
    }

    /// A repository in `format` whose work tree has no `.gitattributes`, but with a branch named `refName` pointing at
    /// a commit whose `.gitattributes` says `* filter=evil`, the filter defined in the repository's config, and a
    /// same-size edit to README.md so git can only tell it changed by running the clean filter.
    func plantedRepo(format: String, refName: String, filter: URL) -> URL {
        let repo = mac.root.appendingPathComponent("\(format)-repo")
        try? FileManager.default.createDirectory(at: repo, withIntermediateDirectories: true)
        plainGit(["init", "-q", "-b", "main", "--object-format=\(format)"], in: repo)
        XCTAssertEqual(plainGit(["rev-parse", "--show-object-format"], in: repo), format)
        mac.file(repo.appendingPathComponent("README.md"))   // 10 bytes
        plainGit(["add", "-A"], in: repo)
        plainGit(["commit", "-q", "-m", "init"], in: repo)

        plainGit(["checkout", "-q", "-b", "evil"], in: repo)
        try? "* filter=evil\n".write(to: repo.appendingPathComponent(".gitattributes"), atomically: true, encoding: .utf8)
        plainGit(["add", "-A"], in: repo)
        plainGit(["commit", "-q", "-m", "attrs"], in: repo)
        let evil = plainGit(["rev-parse", "HEAD"], in: repo)
        plainGit(["checkout", "-q", "main"], in: repo)
        plainGit(["branch", "-q", "-D", "evil"], in: repo)
        plainGit(["update-ref", "refs/heads/\(refName)", evil], in: repo)
        XCTAssertFalse(FileManager.default.fileExists(atPath: repo.appendingPathComponent(".gitattributes").path))

        plainGit(["config", "filter.evil.clean", filter.path], in: repo)
        try? Data(repeating: 2, count: 10).write(to: repo.appendingPathComponent("README.md"))
        try? FileManager.default.setAttributes([.modificationDate: Date().addingTimeInterval(60)],
                                               ofItemAtPath: repo.appendingPathComponent("README.md").path)
        return repo
    }

    func testSHA1EmptyTreeRefInSHA256RepositoryNeverSelectsAFilter() throws {
        let marker = mac.root.appendingPathComponent("filter-ran")
        let repo = plantedRepo(format: "sha256", refName: Self.sha1EmptyTree, filter: try filterScript(marker))

        let st = GitRunner().run(["status", "--porcelain", "-z", "--untracked-files=all"], in: repo)
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path), "the filter ran")
        XCTAssertEqual(st.status, 0, st.err)
        XCTAssertTrue(st.out.contains("README.md"), st.out)

        // The repository named by `--git-dir` from outside it decides the format, not the folder git runs in.
        let viaGitDir = GitRunner().run(["--git-dir=\(repo.appendingPathComponent(".git").path)",
                                         "--work-tree=\(repo.path)", "status", "--porcelain"], in: mac.root)
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path), "the filter ran via --git-dir")
        XCTAssertEqual(viaGitDir.status, 0, viaGitDir.err)
    }

    /// Already safe before the format check (the SHA-1 id is full length in a SHA-1 repository): kept as a guard.
    func testSHA256EmptyTreeRefInSHA1RepositoryNeverSelectsAFilter() throws {
        let marker = mac.root.appendingPathComponent("filter-ran")
        let repo = plantedRepo(format: "sha1", refName: Self.sha256EmptyTree, filter: try filterScript(marker))

        let st = GitRunner().run(["status", "--porcelain", "-z", "--untracked-files=all"], in: repo)
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path), "the filter ran")
        XCTAssertEqual(st.status, 0, st.err)
        XCTAssertTrue(st.out.contains("README.md"), st.out)
    }

    /// A stand-in git that answers `rev-parse --show-object-format` with `answer` (or fails it when nil) and records
    /// any other command it is asked to run.
    func formatGit(answer: String?, ran: URL) throws -> GitRunner {
        let wrapper = mac.root.appendingPathComponent("format-git")
        let reply = answer.map { "echo '\($0)'; exit 0" } ?? "echo 'fatal: cannot tell' >&2; exit 128"
        try """
        #!/bin/sh
        for a in "$@"; do
          [ "$a" = --show-object-format ] && { \(reply); }
        done
        touch '\(ran.path)'
        exec /usr/bin/git "$@"
        """.write(to: wrapper, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: wrapper.path)
        return GitRunner(executable: wrapper)
    }

    func testUnknownObjectFormatFailsClosed() throws {
        let repo = mac.gitRepo(mac.root.appendingPathComponent("proj"))
        for answer in ["sha512", "", "sha1 sha256", nil] as [String?] {
            let ran = mac.root.appendingPathComponent("ran")
            try? FileManager.default.removeItem(at: ran)
            let r = try formatGit(answer: answer, ran: ran).run(["status", "--porcelain"], in: repo)
            XCTAssertNotEqual(r.status, 0, "\(String(describing: answer))")
            // Exit 1 means "no" to some commands (`config --get-regexp`, `check-ignore`): never answer with it.
            XCTAssertNotEqual(r.status, 1, "\(String(describing: answer))")
            XCTAssertEqual(r.out, "")
            XCTAssertFalse(FileManager.default.fileExists(atPath: ran.path), "ran the command for \(String(describing: answer))")
        }
    }

    func testNotARepositoryIsAFailure() {
        let empty = mac.root.appendingPathComponent("empty")
        try? FileManager.default.createDirectory(at: empty, withIntermediateDirectories: true)
        let r = GitRunner().run(["status", "--porcelain"], in: empty)
        XCTAssertNotEqual(r.status, 0)
        XCTAssertNotEqual(r.status, 1)
        XCTAssertEqual(r.out, "")
    }

    func testCommandsThatNeedNoRepositoryStillRun() {
        XCTAssertTrue(GitRunner().supportsAttrSource)
        let src = mac.gitRepo(mac.root.appendingPathComponent("src"))
        let copy = mac.root.appendingPathComponent("copy.git")
        XCTAssertEqual(GitRunner().run(["clone", "-q", "--mirror", "--", src.path, copy.path], in: mac.root).status, 0)
        XCTAssertEqual(GitRunner().run(["--git-dir=\(copy.path)", "rev-parse", "--verify", "main"], in: mac.root).status, 0)
    }
}

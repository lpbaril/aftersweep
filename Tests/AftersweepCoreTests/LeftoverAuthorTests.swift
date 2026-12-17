import XCTest
@testable import AftersweepCore

final class LeftoverAuthorTests: XCTestCase {
    private func item(_ path: String, markers: Set<AgentKindTag> = [], author: LeftoverAuthor? = nil,
                      project: String? = nil) -> AgentLeftover {
        AgentLeftover(url: URL(fileURLWithPath: path), size: 1, lastModified: nil, kind: .worktree,
                      project: project.map { URL(fileURLWithPath: $0) }, markers: markers, author: author)
    }

    private func sources(codex: [URL] = [], claude: URL, bb: (@Sendable (String) -> [String])? = nil) -> AgentHistorySources {
        AgentHistorySources(codexFiles: codex, claudeProjects: claude, bbSearch: bb)
    }

    func testCodexConversationFoundNearPath() throws {
        let mac = FakeMac()
        let path = "/Users/x/proj/.codex-worktrees/fix-1"
        let id = "019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e6"
        let state = mac.root.appendingPathComponent("codex/state_5.sqlite")
        try FileManager.default.createDirectory(at: state.deletingLastPathComponent(), withIntermediateDirectories: true)
        var bytes = Data(repeating: 0, count: 5000)
        bytes.append(Data("junk\"cwd\":\"\(path)\"\u{0}\u{1}\(id)\u{0}tail".utf8))
        try bytes.write(to: state)
        let finder = LeftoverAuthorFinder(sources: sources(codex: [state], claude: mac.root.appendingPathComponent("none")))
        let a = try XCTUnwrap(finder.author(for: item(path)))
        XCTAssertEqual(a.agent, .codex)
        XCTAssertEqual(a.conversationID, id)
        XCTAssertEqual(a.safeOpenCommand, "codex resume \(id)")
    }

    func testClaudeSessionIsTheFileName() throws {
        let mac = FakeMac()
        let path = "/Users/x/proj/.claude/worktrees/a"
        let projects = mac.root.appendingPathComponent("claude-projects")
        let f = projects.appendingPathComponent("-x/abc-123.jsonl")
        try FileManager.default.createDirectory(at: f.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("{\"cwd\":\"\(path)\"}\n".utf8).write(to: f)
        let finder = LeftoverAuthorFinder(sources: sources(claude: projects))
        let a = try XCTUnwrap(finder.author(for: item(path)))
        XCTAssertEqual(a.agent, .claude)
        XCTAssertEqual(a.conversationID, "abc-123")
        XCTAssertEqual(a.safeOpenCommand, "claude --resume abc-123")
    }

    func testMarkerOnlyGivesAuthorWithoutConversation() {
        let mac = FakeMac()
        let finder = LeftoverAuthorFinder(sources: sources(claude: mac.root.appendingPathComponent("none")))
        let a = finder.author(for: item("/Users/x/p/.bb-env-1", markers: [.bb]))
        XCTAssertEqual(a?.agentName, "bb")
        XCTAssertEqual(a?.agent, .bb)
        XCTAssertNil(a?.conversationID)
        XCTAssertNil(a?.safeOpenCommand)
    }

    func testNothingFoundGivesNil() {
        let mac = FakeMac()
        let finder = LeftoverAuthorFinder(sources: sources(claude: mac.root.appendingPathComponent("none")))
        XCTAssertNil(finder.author(for: item("/Users/x/p/nothing")))
    }

    func testBbSearchGivesThreadId() throws {
        let mac = FakeMac()
        let finder = LeftoverAuthorFinder(sources: sources(claude: mac.root.appendingPathComponent("none"), bb: { q in AgentBrief.allSignatures.contains(q) ? [] : ["t-42"] }))
        let a = try XCTUnwrap(finder.author(for: item("/Users/x/p/w")))
        XCTAssertEqual(a.agent, .bb)
        XCTAssertEqual(a.safeOpenCommand, "bb thread open t-42")
    }

    func testHugeFileIsReadInChunksAndCapped() throws {
        let mac = FakeMac()
        let path = "/Users/x/proj/.codex-worktrees/big"
        let big = mac.root.appendingPathComponent("state_9.sqlite")
        FileManager.default.createFile(atPath: big.path, contents: nil)
        let h = try FileHandle(forWritingTo: big)
        try h.truncate(atOffset: 300 << 20)
        try h.seek(toOffset: 299 << 20)
        try h.write(contentsOf: Data("\(path) 019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e6".utf8))
        try h.close()
        let finder = LeftoverAuthorFinder(sources: sources(codex: [big], claude: mac.root.appendingPathComponent("none")),
                                          maxBytesPerFile: 1 << 20)
        let start = Date()
        XCTAssertNil(finder.author(for: item(path)))
        XCTAssertLessThan(Date().timeIntervalSince(start), 2)
        // With a larger cap the same far-away match is found (so the cap, not the search, was what hid it).
        let uncapped = LeftoverAuthorFinder(sources: sources(codex: [big], claude: mac.root.appendingPathComponent("none")),
                                            maxBytesPerFile: 400 << 20)
        XCTAssertEqual(uncapped.author(for: item(path))?.conversationID, "019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e6")
    }

    func testSuggestedAgentIsMajorityInstalled() {
        func a(_ t: AgentKindTag) -> LeftoverAuthor { LeftoverAuthor(agent: t, agentName: "\(t)", conversationID: nil) }
        let items = [item("/a/1", author: a(.codex)), item("/a/2", author: a(.codex)), item("/a/3", author: a(.codex)),
                     item("/a/4", author: a(.claude))]
        let group = AgentLeftoverGroup(title: "t", project: nil, items: items)
        let codex = InstalledAgent(kind: .codex, executable: URL(fileURLWithPath: "/bin/codex"))
        let claude = InstalledAgent(kind: .claude, executable: URL(fileURLWithPath: "/bin/claude"))
        // Fallback is always the other agent, so a pass means the majority rule chose it.
        XCTAssertEqual(group.suggestedAgent(installed: [claude, codex], fallback: .claude)?.kind, .codex)
        XCTAssertEqual(group.suggestedAgent(installed: [claude], fallback: .codex)?.kind, .claude)
        let bbOnly = AgentLeftoverGroup(title: "t", project: nil, items: [item("/a/1", author: a(.bb)), item("/a/2", author: a(.bb))])
        XCTAssertEqual(bbOnly.suggestedAgent(installed: [claude, codex], fallback: .claude)?.kind, .claude)
        XCTAssertEqual(bbOnly.suggestedAgent(installed: [claude, codex], fallback: .codex)?.kind, .codex)
        let tie = AgentLeftoverGroup(title: "t", project: nil, items: [item("/a/1", author: a(.codex)), item("/a/2", author: a(.claude))])
        XCTAssertEqual(tie.suggestedAgent(installed: [claude, codex], fallback: .claude)?.kind, .claude)
        XCTAssertEqual(tie.suggestedAgent(installed: [claude, codex], fallback: .codex)?.kind, .codex)
    }

    // MARK: Fix round 1

    func testNewestMatchingClaudeSessionWinsByModificationDate() throws {
        let mac = FakeMac()
        let path = "/Users/x/proj/.claude/worktrees/a"
        let projects = mac.root.appendingPathComponent("claude-projects")
        let older = projects.appendingPathComponent("-x/aaa-older.jsonl")   // sorts first by name, and is older
        let newer = projects.appendingPathComponent("-x/zzz-newer.jsonl")  // sorts last by name, and is newer
        try FileManager.default.createDirectory(at: older.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("{\"cwd\":\"\(path)\"}".utf8).write(to: older)
        try Data("{\"cwd\":\"\(path)\"}".utf8).write(to: newer)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: 1_000)], ofItemAtPath: older.path)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: 2_000)], ofItemAtPath: newer.path)
        let a = LeftoverAuthorFinder(sources: sources(claude: projects)).author(for: item(path))
        XCTAssertEqual(a?.conversationID, "zzz-newer")
    }

    private func codexFile(_ mac: FakeMac, _ parts: [Data]) throws -> URL {
        let f = mac.root.appendingPathComponent("state_\(UUID().uuidString.prefix(4)).sqlite")
        try parts.reduce(Data(), +).write(to: f)
        return f
    }

    func testPathStraddlingChunkEdgeIsFound() throws {
        let mac = FakeMac()
        let path = "/Users/x/proj/w1"
        let id = "019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e6"
        let chunk = 64
        // Path starts 5 bytes before the first chunk edge, so it is split across chunks 1 and 2.
        let f = try codexFile(mac, [Data(repeating: 0x20, count: chunk - 5), Data(path.utf8), Data(" \(id)".utf8)])
        let finder = LeftoverAuthorFinder(sources: sources(codex: [f], claude: mac.root.appendingPathComponent("none")),
                                          maxBytesPerFile: 1 << 20, chunkSize: chunk)
        XCTAssertEqual(finder.author(for: item(path))?.conversationID, id)
    }

    func testUUIDWindowReachesBackIntoPreviousChunk() throws {
        let mac = FakeMac()
        let path = "/Users/x/proj/w2"
        let id = "019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e6"
        let chunk = 64
        // The id sits entirely before the path, and the path begins in a later chunk.
        let f = try codexFile(mac, [Data(id.utf8), Data(repeating: 0x20, count: 2 * chunk), Data(path.utf8)])
        let finder = LeftoverAuthorFinder(sources: sources(codex: [f], claude: mac.root.appendingPathComponent("none")),
                                          maxBytesPerFile: 1 << 20, chunkSize: chunk)
        XCTAssertEqual(finder.author(for: item(path))?.conversationID, id)
    }

    func testUUIDWindowCoversIDSpanningChunkEdge() throws {
        let mac = FakeMac()
        let path = "/Users/x/proj/w3"
        let id = "019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e6"
        let chunk = 64
        // Path ends at byte 20; the id starts at byte chunk - 10, crossing the chunk edge.
        let f = try codexFile(mac, [Data(path.utf8), Data(repeating: 0x20, count: chunk - 10 - path.utf8.count), Data(id.utf8)])
        let finder = LeftoverAuthorFinder(sources: sources(codex: [f], claude: mac.root.appendingPathComponent("none")),
                                          maxBytesPerFile: 1 << 20, chunkSize: chunk)
        XCTAssertEqual(finder.author(for: item(path))?.conversationID, id)
    }

    func testLongerPathIsNotAMatchEvenAtChunkEnd() throws {
        let mac = FakeMac()
        let id = "019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e6"
        let chunk = 64
        let finder = { (f: URL) in
            LeftoverAuthorFinder(sources: self.sources(codex: [f], claude: mac.root.appendingPathComponent("none")),
                                 maxBytesPerFile: 1 << 20, chunkSize: chunk)
        }
        // "/a/bc" mid-chunk, and "/a/b" followed by "c" as the first byte of the next chunk.
        let mid = try codexFile(mac, [Data("/a/bc \(id)".utf8)])
        XCTAssertNil(finder(mid).author(for: item("/a/b")))
        let edge = try codexFile(mac, [Data(repeating: 0x20, count: chunk - 4), Data("/a/b".utf8), Data("c \(id)".utf8)])
        XCTAssertNil(finder(edge).author(for: item("/a/b")))
        // A real match for "/a/b" followed by a separator at the chunk end still works.
        let ok = try codexFile(mac, [Data(repeating: 0x20, count: chunk - 4), Data("/a/b".utf8), Data("/sub \(id)".utf8)])
        XCTAssertEqual(finder(ok).author(for: item("/a/b"))?.conversationID, id)
    }

    func testParseBbSearch() {
        let active = Data(#"{"active":{"total":1,"totalCapped":false,"results":[{"id":"t-1"}]},"archived":{"total":0,"totalCapped":false,"results":[]}}"#.utf8)
        XCTAssertEqual(AgentHistorySources.parseBbSearch(active), ["t-1"])
        let archivedOnly = Data(#"{"active":{"results":[]},"archived":{"results":[{"threadId":"t-9"}]}}"#.utf8)
        XCTAssertEqual(AgentHistorySources.parseBbSearch(archivedOnly), ["t-9"])
        let empty = Data(#"{"active":{"results":[]},"archived":{"results":[]}}"#.utf8)
        XCTAssertEqual(AgentHistorySources.parseBbSearch(empty), [])
        XCTAssertEqual(AgentHistorySources.parseBbSearch(Data(#"{"ok":false,"error":{"code":"x","message":"y"}}"#.utf8)), [])
        XCTAssertEqual(AgentHistorySources.parseBbSearch(Data("not json".utf8)), [])
    }
}

// MARK: Aftersweep's own review sessions are never the author (R24)

extension LeftoverAuthorTests {
    /// The brief Aftersweep really writes for a one-item review of `path`.
    private func reviewBrief(_ mac: FakeMac, _ path: String) -> String {
        let leftover = item(path, project: "/Users/x/proj")
        let request = AgentRequest(title: "x", purpose: .leftoverReview, items: [], leftovers: [leftover],
                                   workingDirectory: leftover.project)
        return AgentBrief.markdown(request, historyFolder: mac.layout.historyFolder,
                                   helper: mac.layout.agentFolder.appendingPathComponent("aftersweep-trash"))
    }

    func testBriefStartsWithItsSignature() {
        let mac = FakeMac()
        XCTAssertTrue(reviewBrief(mac, "/Users/x/proj/.worktrees/a").hasPrefix(AgentBrief.signature + "\n"))
        for bad in ["\"", "\\", "/", "\n"] { XCTAssertFalse(AgentBrief.signature.contains(bad), "stored as-is in JSON: \(bad)") }
    }

    func testNewerClaudeReviewSessionIsNotTheAuthor() throws {
        let mac = FakeMac()
        let path = "/Users/x/proj/.claude/worktrees/a"
        let projects = mac.root.appendingPathComponent("claude-projects")
        let real = projects.appendingPathComponent("-Users-x-proj/real-session.jsonl")
        let review = projects.appendingPathComponent("-Users-x-proj/review-session.jsonl")
        try FileManager.default.createDirectory(at: real.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("{\"cwd\":\"\(path)\"}\n".utf8).write(to: real)
        // A review session stores the brief as a JSON string (as Claude Code does: slashes are not escaped).
        let line = try JSONSerialization.data(withJSONObject: ["type": "user", "message": reviewBrief(mac, path)],
                                              options: [.withoutEscapingSlashes])
        try (line + Data("\n{\"cwd\":\"\(path)\"}\n".utf8)).write(to: review)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: 1_000)], ofItemAtPath: real.path)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: 2_000)], ofItemAtPath: review.path)

        let a = LeftoverAuthorFinder(sources: sources(claude: projects)).author(for: item(path, project: "/Users/x/proj"))
        XCTAssertEqual(a?.conversationID, "real-session")
    }

    func testCodexReviewSessionIsNotTheAuthor() throws {
        let mac = FakeMac()
        let path = "/Users/x/proj/.codex-worktrees/fix-1"
        let reviewID = "11111111-2222-4333-8444-555555555555", realID = "019e9d06-0bb7-7df2-9f4f-1a8cdd21e7e6"
        // The review's row comes first in the file and its id sits right next to the path.
        let brief = reviewBrief(mac, path)
        let state = mac.root.appendingPathComponent("state_5.sqlite")
        var bytes = Data(brief.utf8) + Data("\u{0}\(reviewID)\u{0}".utf8)
        bytes += Data(repeating: 0, count: 200_000)
        bytes += Data("junk\"cwd\":\"\(path)\"\u{0}\u{1}\(realID)\u{0}tail".utf8)
        try bytes.write(to: state)
        let finder = LeftoverAuthorFinder(sources: sources(codex: [state], claude: mac.root.appendingPathComponent("none")))
        XCTAssertEqual(finder.author(for: item(path))?.conversationID, realID)
    }

    func testReviewSessionFromBeforeTheRenameIsNotTheAuthor() throws {
        let mac = FakeMac()
        let path = "/Users/x/proj/.claude/worktrees/a"
        let projects = mac.root.appendingPathComponent("claude-projects")
        let real = projects.appendingPathComponent("-Users-x-proj/real-session.jsonl")
        let review = projects.appendingPathComponent("-Users-x-proj/old-review.jsonl")
        try FileManager.default.createDirectory(at: real.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("{\"cwd\":\"\(path)\"}\n".utf8).write(to: real)
        let oldBrief = reviewBrief(mac, path).replacingOccurrences(of: AgentBrief.signature, with: AgentBrief.legacySignature)
        XCTAssertTrue(oldBrief.hasPrefix(AgentBrief.legacySignature))
        let line = try JSONSerialization.data(withJSONObject: ["type": "user", "message": oldBrief],
                                              options: [.withoutEscapingSlashes])
        try (line + Data("\n".utf8)).write(to: review)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: 1_000)], ofItemAtPath: real.path)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: 2_000)], ofItemAtPath: review.path)

        let a = LeftoverAuthorFinder(sources: sources(claude: projects)).author(for: item(path, project: "/Users/x/proj"))
        XCTAssertEqual(a?.conversationID, "real-session")
        let bb = LeftoverAuthorFinder(sources: sources(claude: mac.root.appendingPathComponent("none"), bb: { query in
            query == AgentBrief.legacySignature ? ["t-old-review"] : (query == AgentBrief.signature ? [] : ["t-old-review", "t-real"])
        }))
        XCTAssertEqual(bb.author(for: item("/Users/x/p/w"))?.conversationID, "t-real")
    }

    func testBbReviewThreadIsNotTheAuthor() {
        let mac = FakeMac()
        let finder = LeftoverAuthorFinder(sources: sources(claude: mac.root.appendingPathComponent("none"), bb: { query in
            AgentBrief.allSignatures.contains(query) ? ["t-review"] : ["t-review", "t-real"]
        }))
        XCTAssertEqual(finder.author(for: item("/Users/x/p/w"))?.conversationID, "t-real")
    }
}

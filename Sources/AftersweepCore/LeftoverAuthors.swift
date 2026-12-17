import Foundation

/// Who made a leftover, and (when found) in which conversation.
public struct LeftoverAuthor: Hashable, Sendable {
    public var agent: AgentKindTag?
    public var agentName: String
    public var conversationID: String?

    /// The command that reopens the conversation is never stored: `safeOpenCommand` builds it from `agent` and the
    /// validated `conversationID`.
    public init(agent: AgentKindTag?, agentName: String, conversationID: String?) {
        self.agent = agent
        self.agentName = agentName
        self.conversationID = conversationID
    }
}

/// Where agents keep their histories. Read only: files are opened as plain bytes, never with SQLite.
public struct AgentHistorySources: Sendable {
    public var codexFiles: [URL]
    public var claudeProjects: URL
    /// Returns the ids of bb threads whose conversation mentions the text, best match first; empty when bb isn't
    /// running or finds nothing.
    public var bbSearch: (@Sendable (String) -> [String])?

    public init(codexFiles: [URL], claudeProjects: URL, bbSearch: (@Sendable (String) -> [String])?) {
        self.codexFiles = codexFiles; self.claudeProjects = claudeProjects; self.bbSearch = bbSearch
    }

    /// Only lists file names (nothing is read here). Codex's `archived_sessions/*.jsonl.zst` are compressed, so
    /// a byte search can't see inside them; they are included but will not match.
    public static func live(home: URL) -> AgentHistorySources {
        let fm = FileManager.default
        let codex = home.appendingPathComponent(".codex")
        func list(_ dir: URL) -> [URL] {
            ((try? fm.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)) ?? [])
                .sorted { $0.lastPathComponent < $1.lastPathComponent }
        }
        let top = list(codex).filter {
            let n = $0.lastPathComponent
            return n.hasSuffix(".sqlite") && (n.hasPrefix("state_") || n.hasPrefix("thread_history_"))
        }
        let files = top + list(codex.appendingPathComponent("archived_sessions"))
        let bb = home.appendingPathComponent(".local/bin/bb")
        var runner: (@Sendable (String) -> [String])?
        if fm.isExecutableFile(atPath: bb.path) {
            runner = { path in AgentHistorySources.runBbSearch(bb, path) }
        }
        return AgentHistorySources(codexFiles: files, claudeProjects: home.appendingPathComponent(".claude/projects"),
                                   bbSearch: runner)
    }

    /// `bb thread search <text> --json --limit 50` with no shell, no stdin and a 3 second limit.
    static func runBbSearch(_ bb: URL, _ text: String) -> [String] {
        let p = Process()
        p.executableURL = bb
        p.arguments = ["thread", "search", text, "--json", "--limit", "50"]
        let pipe = Pipe()
        p.standardOutput = pipe
        p.standardError = FileHandle.nullDevice
        p.standardInput = FileHandle.nullDevice
        let done = DispatchSemaphore(value: 0)
        p.terminationHandler = { _ in done.signal() }
        guard (try? p.run()) != nil else { return [] }
        final class Box: @unchecked Sendable { var data = Data() }
        let box = Box(), read = DispatchGroup()
        read.enter()
        DispatchQueue.global().async { box.data = pipe.fileHandleForReading.readDataToEndOfFile(); read.leave() }
        if done.wait(timeout: .now() + 3) == .timedOut {
            p.terminate()
            return []
        }
        read.wait()
        guard p.terminationStatus == 0 else { return [] }
        return parseBbSearch(box.data)
    }

    /// Thread ids in `bb thread search --json` output, `{active: {results}, archived: {results}}`, active first.
    /// bb's docs don't show the shape of one result, so `id` and `threadId` are both accepted.
    static func parseBbSearch(_ data: Data) -> [String] {
        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [] }
        return ["active", "archived"].flatMap { group -> [String] in
            let results = (obj[group] as? [String: Any])?["results"] as? [[String: Any]] ?? []
            return results.compactMap { ($0["id"] ?? $0["threadId"]) as? String }.filter { !$0.isEmpty }
        }
    }
}

/// Works out which agent made a leftover by searching histories for its absolute path as plain bytes.
/// Aftersweep's own review sessions are skipped (R24): every brief starts with an `AgentBrief.allSignatures` line and a review
/// brief names every item's path, so a Claude session file, a Codex window around a match, or a bb thread that holds
/// the signature is never taken for the author.
public struct LeftoverAuthorFinder {
    public let sources: AgentHistorySources
    public let maxBytesPerFile: Int

    let chunkSize: Int
    static let idWindow = 4096
    /// How far around a Codex match the signature is looked for: a review brief's paths sit a few KB after its
    /// first line, and one SQLite history holds every conversation, so the whole file can't be skipped.
    static let signatureWindow = 64 << 10
    private static let signatures = AgentBrief.allSignatures.map { Data($0.utf8) }
    private static let uuid = try! NSRegularExpression(
        pattern: "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")

    public init(sources: AgentHistorySources, maxBytesPerFile: Int = 256 << 20) {
        self.init(sources: sources, maxBytesPerFile: maxBytesPerFile, chunkSize: 4 << 20)
    }

    /// `chunkSize` is injectable so tests can put matches on chunk edges.
    init(sources: AgentHistorySources, maxBytesPerFile: Int = 256 << 20, chunkSize: Int) {
        self.sources = sources; self.maxBytesPerFile = maxBytesPerFile; self.chunkSize = max(1, chunkSize)
    }

    public func author(for item: AgentLeftover) -> LeftoverAuthor? {
        let path = item.url.path
        let needle = Data(path.utf8)
        guard !needle.isEmpty else { return nil }

        for file in sources.codexFiles {
            if let id = codexID(in: file, needle: needle) {
                return LeftoverAuthor(agent: .codex, agentName: "Codex", conversationID: id)
            }
        }
        if let id = claudeSession(for: item, needle: needle) {
            return LeftoverAuthor(agent: .claude, agentName: "Claude Code", conversationID: id)
        }
        if let search = sources.bbSearch {
            let reviews = Set(AgentBrief.allSignatures.flatMap(search))
            if let id = search(path).first(where: { !reviews.contains($0) }) {
                return LeftoverAuthor(agent: .bb, agentName: "bb", conversationID: id)
            }
        }
        // Markers give the author without a conversation, in the same order as the searches.
        for (tag, name) in [(AgentKindTag.codex, "Codex"), (.claude, "Claude Code"), (.bb, "bb")] where item.markers.contains(tag) {
            return LeftoverAuthor(agent: tag, agentName: name, conversationID: nil)
        }
        return nil
    }

    // MARK: Codex

    /// The UUID closest to the first match of the path that is followed by one and has no brief signature within
    /// `signatureWindow` bytes, or nil.
    private func codexID(in file: URL, needle: Data) -> String? {
        guard let h = try? FileHandle(forReadingFrom: file) else { return nil }
        defer { try? h.close() }
        var from = 0
        while let hit = firstMatch(of: needle, in: h, startingAt: from) {
            from = hit + 1
            if signatureNear(in: h, matchOffset: hit, matchLength: needle.count) { continue }
            if let id = nearestUUID(in: h, matchOffset: hit, matchLength: needle.count) { return id }
        }
        return nil
    }

    /// True when Aftersweep's brief signature is within `signatureWindow` bytes of the match (or can't be read).
    private func signatureNear(in h: FileHandle, matchOffset: Int, matchLength: Int) -> Bool {
        let lo = max(0, matchOffset - Self.signatureWindow)
        guard (try? h.seek(toOffset: UInt64(lo))) != nil,
              let window = try? h.read(upToCount: (matchOffset - lo) + matchLength + Self.signatureWindow) else { return true }
        return Self.signatures.contains { window.range(of: $0) != nil }
    }

    /// Offset of the first occurrence at or after `start`, scanning 4 MB at a time (overlapping by the path's length)
    /// and never looking past `maxBytesPerFile`. With `wholePath`, a match must not run into more path characters
    /// ("/a/b" vs "/a/bc").
    private func firstMatch(of needle: Data, in h: FileHandle, startingAt start: Int, wholePath: Bool = true) -> Int? {
        var offset = start
        let limit = maxBytesPerFile
        while offset < limit {
            guard (try? h.seek(toOffset: UInt64(offset))) != nil else { return nil }
            let want = min(chunkSize, limit - offset)
            guard let chunk = try? h.read(upToCount: want), !chunk.isEmpty else { return nil }
            var searchFrom = chunk.startIndex
            while let r = chunk.range(of: needle, in: searchFrom..<chunk.endIndex) {
                let end = r.upperBound
                let next: UInt8? = end < chunk.endIndex ? chunk[end] : peekByte(h, at: offset + (end - chunk.startIndex))
                if !wholePath || next.map(Self.isPathChar) != true { return offset + (r.lowerBound - chunk.startIndex) }
                searchFrom = r.lowerBound + 1
            }
            if chunk.count < want { return nil }
            offset += max(1, chunk.count - (needle.count - 1))
        }
        return nil
    }

    private func peekByte(_ h: FileHandle, at offset: Int) -> UInt8? {
        guard (try? h.seek(toOffset: UInt64(offset))) != nil else { return nil }
        return (try? h.read(upToCount: 1))?.first
    }

    private static func isPathChar(_ b: UInt8) -> Bool {
        (b >= 0x30 && b <= 0x39) || (b >= 0x41 && b <= 0x5A) || (b >= 0x61 && b <= 0x7A) || b == 0x2D || b == 0x5F || b == 0x2E
    }

    private func nearestUUID(in h: FileHandle, matchOffset: Int, matchLength: Int) -> String? {
        let lo = max(0, matchOffset - Self.idWindow)
        guard (try? h.seek(toOffset: UInt64(lo))) != nil,
              let window = try? h.read(upToCount: (matchOffset - lo) + matchLength + Self.idWindow), !window.isEmpty else { return nil }
        // Non-ASCII bytes become "?" so every byte is one character and string offsets equal byte offsets.
        let text = String(decoding: window.map { $0 < 0x80 ? $0 : 0x3F }, as: UTF8.self)
        let ns = text as NSString
        let matchStart = matchOffset - lo, matchEnd = matchStart + matchLength
        var best: (distance: Int, id: String)?
        Self.uuid.enumerateMatches(in: text, range: NSRange(location: 0, length: ns.length)) { m, _, _ in
            guard let r = m?.range else { return }
            let d = r.location >= matchEnd ? r.location - matchEnd : (r.location + r.length <= matchStart ? matchStart - (r.location + r.length) : 0)
            if best == nil || d < best!.distance { best = (d, ns.substring(with: r)) }
        }
        return best?.id
    }

    // MARK: Claude Code

    private func claudeSession(for item: AgentLeftover, needle: Data) -> String? {
        let fm = FileManager.default
        let folders = ((try? fm.contentsOfDirectory(at: sources.claudeProjects, includingPropertiesForKeys: nil)) ?? [])
            .filter { (try? $0.resourceValues(forKeys: [.isDirectoryKey]))?.isDirectory == true }
            .sorted { $0.lastPathComponent < $1.lastPathComponent }
        guard !folders.isEmpty else { return nil }
        // Claude names a project folder after its path with "/" and spaces (and ".") turned into "-".
        let paths = [item.url.path, item.project?.path].compactMap { $0 }
        let encoded = Set(paths.flatMap { p in
            [p.map { "/ ".contains($0) ? "-" : String($0) }.joined(), p.map { "/ .".contains($0) ? "-" : String($0) }.joined()]
        })
        let matching = folders.filter { f in encoded.contains { f.lastPathComponent.contains($0) } }
        // Several sessions may mention the path: the most recently modified one is the best guess,
        // so look newest first and stop at the first match that isn't an Aftersweep review session.
        var candidates: [(date: Date, url: URL)] = []
        for folder in matching.isEmpty ? folders : matching {
            let files = (try? fm.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.contentModificationDateKey])) ?? []
            for f in files where f.pathExtension == "jsonl" {
                let date = (try? f.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate ?? .distantPast
                candidates.append((date, f))
            }
        }
        candidates.sort { $0.date != $1.date ? $0.date > $1.date : $0.url.lastPathComponent < $1.url.lastPathComponent }
        for (_, f) in candidates {
            guard let h = try? FileHandle(forReadingFrom: f) else { continue }
            defer { try? h.close() }
            guard firstMatch(of: needle, in: h, startingAt: 0) != nil else { continue }
            if Self.signatures.contains(where: { firstMatch(of: $0, in: h, startingAt: 0, wholePath: false) != nil }) { continue }
            return f.deletingPathExtension().lastPathComponent
        }
        return nil
    }
}

extension AgentLeftoverGroup {
    /// The installed agent that authored the most items. bb doesn't count (it isn't a Terminal agent).
    /// Ties, and groups without a usable author, give the fallback agent if it is installed.
    public func suggestedAgent(installed: [InstalledAgent], fallback: AgentKind) -> InstalledAgent? {
        var counts: [AgentKind: Int] = [:]
        for item in items {
            switch item.author?.agent {
            case .codex?: if installed.contains(where: { $0.kind == .codex }) { counts[.codex, default: 0] += 1 }
            case .claude?: if installed.contains(where: { $0.kind == .claude }) { counts[.claude, default: 0] += 1 }
            default: break
            }
        }
        let top = counts.values.max() ?? 0
        let winners = counts.filter { $0.value == top }.map(\.key)
        let kind = (top > 0 && winners.count == 1) ? winners[0] : fallback
        return installed.first { $0.kind == kind }
    }
}

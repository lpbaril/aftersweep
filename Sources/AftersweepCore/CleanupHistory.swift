import Foundation

/// One thing Aftersweep (or an agent through `aftersweep-trash`) removed.
public struct HistoryEntry: Codable, Sendable, Equatable, Identifiable {
    public enum Status: String, Codable, Sendable {
        /// In the Trash: can still be put back.
        case inTrash
        /// Put back from the Trash (the original path exists again).
        case restored
        /// The Trash was emptied: gone for good.
        case deleted
        /// An action that wasn't a file move, e.g. a Docker cleanup command.
        case record
    }

    public var id = UUID()
    public var date: Date
    public var path: String
    public var size: Int64
    /// What it belonged to: "Dia 1.4 (company.thebrowser.dia)", "npm cache"...
    public var owner: String
    /// Why it was removed.
    public var reason: String
    /// "Aftersweep" or "agent".
    public var removedBy: String
    /// How to get it back.
    public var recovery: String
    public var trashPath: String?
    public var status: Status
    public var statusDate: Date?
    /// The agent brief this came from, if any.
    public var brief: String?

    public init(date: Date, path: String, size: Int64, owner: String, reason: String, removedBy: String,
                recovery: String, trashPath: String?, status: Status, statusDate: Date? = nil, brief: String? = nil) {
        self.date = date
        self.path = path
        self.size = size
        self.owner = owner
        self.reason = reason
        self.removedBy = removedBy
        self.recovery = recovery
        self.trashPath = trashPath
        self.status = status
        self.statusDate = statusDate
        self.brief = brief
    }
}

/// The permanent record of removals: `history.jsonl` (one JSON entry per line, for Aftersweep)
/// and `history.md` (the same, readable by people and AI agents).
public struct CleanupHistory: Sendable {
    public let folder: URL
    public var jsonlURL: URL { folder.appendingPathComponent("history.jsonl") }
    public var markdownURL: URL { folder.appendingPathComponent("history.md") }

    public init(folder: URL) { self.folder = folder }

    private static let encoder: JSONEncoder = {
        let e = JSONEncoder()
        e.dateEncodingStrategy = .iso8601
        e.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return e
    }()
    private static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.dateDecodingStrategy = .iso8601
        return d
    }()

    public func append(_ entries: [HistoryEntry]) throws {
        guard !entries.isEmpty else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var data = Data()
        for e in entries {
            data.append(try Self.encoder.encode(e))
            data.append(0x0A)
        }
        if let h = FileHandle(forUpdatingAtPath: jsonlURL.path) {
            defer { try? h.close() }
            let end = try h.seekToEnd()
            // A previous write cut short leaves a line without its newline: start on a fresh line.
            if end > 0 {
                try h.seek(toOffset: end - 1)
                if h.readData(ofLength: 1) != Data([0x0A]) { data.insert(0x0A, at: 0) }
                try h.seekToEnd()
            }
            try h.write(contentsOf: data)
        } else {
            try data.write(to: jsonlURL, options: .atomic)
        }
        try writeMarkdown()
    }

    /// All entries, oldest first. Lines that can't be read are skipped.
    public func load() -> [HistoryEntry] {
        guard let data = try? Data(contentsOf: jsonlURL) else { return [] }
        return data.split(separator: 0x0A).compactMap { try? Self.decoder.decode(HistoryEntry.self, from: Data($0)) }
    }

    /// Updates entries still marked "in the Trash": deleted if the Trash copy is gone, restored if the
    /// original is back. Returns how many changed.
    @discardableResult
    public func reconcile(now: Date = Date()) throws -> Int {
        let fm = FileManager.default
        var entries = load()
        var changed = 0
        for i in entries.indices where entries[i].status == .inTrash {
            guard let tp = entries[i].trashPath else { continue }
            if fm.fileExists(atPath: tp) || isSymlink(tp) { continue }
            entries[i].status = fm.fileExists(atPath: entries[i].path) ? .restored : .deleted
            entries[i].statusDate = now
            changed += 1
        }
        guard changed > 0 else { return 0 }
        var data = Data()
        for e in entries {
            data.append(try Self.encoder.encode(e))
            data.append(0x0A)
        }
        try data.write(to: jsonlURL, options: .atomic)
        try writeMarkdown()
        return changed
    }

    private func isSymlink(_ path: String) -> Bool {
        (try? FileManager.default.destinationOfSymbolicLink(atPath: path)) != nil
    }

    private func writeMarkdown() throws {
        try markdown(load()).write(to: markdownURL, atomically: true, encoding: .utf8)
    }

    /// Readable history, newest first, grouped by day.
    public func markdown(_ entries: [HistoryEntry]) -> String {
        let day = DateFormatter()
        day.dateStyle = .full
        day.timeStyle = .none
        let time = DateFormatter()
        time.dateStyle = .none
        time.timeStyle = .short
        let short = DateFormatter()
        short.dateStyle = .medium
        short.timeStyle = .none

        var out = """
        # Aftersweep cleanup history

        Everything Aftersweep removed, and everything an AI agent removed through Aftersweep's
        `aftersweep-trash` helper, newest first. Each entry says what it belonged to, why it was removed
        and how to get it back. Items marked "in the Trash" can still be put back with Finder › Trash ›
        Put Back. The same data, one JSON object per line, is in `history.jsonl`.

        """
        let sorted = entries.sorted { $0.date > $1.date }
        var currentDay = ""
        for e in sorted {
            let d = day.string(from: e.date)
            if d != currentDay {
                out += "\n## \(d)\n\n"
                currentDay = d
            }
            let status: String
            switch e.status {
            case .inTrash: status = "in the Trash"
            case .restored: status = "put back" + (e.statusDate.map { " on \(short.string(from: $0))" } ?? "")
            case .deleted: status = "permanently deleted" + (e.statusDate.map { " on \(short.string(from: $0))" } ?? "")
            case .record: status = "action recorded"
            }
            let size = e.size > 0 ? " (\(ByteCountFormatter.string(fromByteCount: e.size, countStyle: .file)))" : ""
            // Paths, owners and reasons can come from an agent or from file names: one escaped line each.
            out += "- **\(UntrustedText.cell(e.path))**\(size), \(time.string(from: e.date)), removed by \(UntrustedText.cell(e.removedBy)) — \(status)\n"
            out += "  - Belonged to: \(UntrustedText.cell(e.owner))\n"
            out += "  - Why: \(UntrustedText.cell(e.reason))\n"
            // Recovery text carries Aftersweep's own commands (with backticks), so it is only made single-line.
            out += "  - To get it back: \(UntrustedText.line(e.recovery, limit: 1000))\n"
            if let b = e.brief { out += "  - Agent brief: \(UntrustedText.cell(b))\n" }
        }
        if sorted.isEmpty { out += "\nNothing removed yet.\n" }
        return out
    }
}

public enum HistoryDescriber {
    /// History entries for everything `result` removed.
    public static func entries(for result: RemovalResult, owner: (FoundItem) -> String, reason: (FoundItem) -> String,
                               recovery: (FoundItem) -> String, removedBy: String, brief: String? = nil,
                               now: Date = Date()) -> [HistoryEntry] {
        result.removed.map { item in
            HistoryEntry(date: now, path: item.url.path, size: item.size, owner: owner(item), reason: reason(item),
                         removedBy: removedBy, recovery: recovery(item),
                         trashPath: result.trashLocations[item.id]?.path,
                         status: result.trashLocations[item.id] == nil ? .deleted : .inTrash,
                         statusDate: result.trashLocations[item.id] == nil ? now : nil,
                         brief: brief)
        }
    }

    public static let putBack = "Put it back from the Trash (Finder › Trash › Put Back) until the Trash is emptied"
}

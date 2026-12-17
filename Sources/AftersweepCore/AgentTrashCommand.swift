import Foundation

/// `aftersweep-trash`: the only way an AI agent launched by Aftersweep removes things.
/// It applies Aftersweep's safety rules, moves items to the Trash and records each one in the cleanup history.
public struct AgentTrashCommand {
    public let layout: Layout
    public var remover: Remover
    public var currentDirectory: String
    /// Re-checks agent leftovers (worktrees, task folders, build output) at removal time. Without it, `--worktree`
    /// is refused and every path takes the ordinary route.
    public var detector: AgentLeftoverDetector?

    /// Never asks for an administrator password: an agent could swap a folder in a path between the check and a
    /// move made as root. Items that need the password are refused and left for the app.
    public init(layout: Layout, policy: SafetyPolicy,
                currentDirectory: String = FileManager.default.currentDirectoryPath,
                detector: AgentLeftoverDetector? = nil) {
        self.layout = layout
        var r = Remover(layout: layout, policy: policy)
        r.allowAdmin = false
        self.remover = r
        self.currentDirectory = currentDirectory
        self.detector = detector
    }

    public static let usage = """
    aftersweep-trash: move files to the Trash and record why in Aftersweep's cleanup history.

      aftersweep-trash <path>... --reason "why" [--owner "what it belonged to"]
          Moves each path to the Trash (only paths Aftersweep's safety rules allow).

      aftersweep-trash --worktree <path> --reason "why" [--save-changes] [--owner "agent and conversation"]
          Removes a git worktree an agent left behind. Aftersweep checks it again itself, keeps its branch (a
          detached head gets a new local branch aftersweep/kept/<folder-name>), and moves the folder and only
          its own worktree entry to the Trash. Uncommitted or new files that aren't ignored are refused unless
          --save-changes is given; then they are saved first. Plain paths that Aftersweep recognises as agent
          leftovers (worktrees, task folders and clones, ignored build output) follow the same rules.

      aftersweep-trash --record "what you did" --reason "why" [--owner "…"] [--size <bytes>]
          Records an action that isn't a file move, e.g. a Docker cleanup command you ran.

    Exit status: 0 = all done, 1 = something was refused or failed, 2 = wrong arguments.
    """

    public func run(_ args: [String], now: Date = Date()) -> (status: Int32, output: String) {
        var targets: [(path: String, worktree: Bool)] = []
        var reason: String?, owner: String?, record: String?, brief: String?
        var size: Int64 = 0
        var saveChanges = false
        var i = 0
        func value() -> String? {
            i += 1
            return i < args.count ? args[i] : nil
        }
        while i < args.count {
            let a = args[i]
            switch a {
            case "--help", "-h": return (0, Self.usage)
            case "--reason": reason = value()
            case "--owner": owner = value()
            case "--record": record = value()
            case "--brief": brief = value()
            case "--size": size = value().flatMap { Int64($0) } ?? 0
            case "--save-changes": saveChanges = true
            case "--worktree":
                guard let p = value() else { return (2, "--worktree needs a path.\n\n" + Self.usage) }
                targets.append((p, true))
            case "--": targets += args[(i + 1)...].map { ($0, false) }; i = args.count
            default:
                if a.hasPrefix("--") { return (2, "Unknown option \(a)\n\n" + Self.usage) }
                targets.append((a, false))
            }
            i += 1
        }
        guard let reason, !reason.trimmingCharacters(in: .whitespaces).isEmpty else {
            return (2, "Missing --reason: say why this is being removed.\n\n" + Self.usage)
        }
        let brief2 = brief.flatMap { $0.isEmpty ? nil : $0 }
        let history = CleanupHistory(folder: layout.historyFolder)

        if let record {
            guard targets.isEmpty else { return (2, "Use either paths or --record, not both.\n\n" + Self.usage) }
            let e = HistoryEntry(date: now, path: record, size: size, owner: owner ?? "Not a file",
                                 reason: reason, removedBy: "agent",
                                 recovery: "Not a file move: it can't be put back from the Trash", trashPath: nil,
                                 status: .record, brief: brief2)
            do { try history.append([e]) } catch { return (1, "Could not write the history: \(error.localizedDescription)") }
            return (0, "Recorded: \(record)")
        }
        guard !targets.isEmpty else { return (2, "No paths given.\n\n" + Self.usage) }

        var lines: [String] = []
        var items: [FoundItem] = []
        var leftoverFailed = false
        let leftovers = detector.map { LeftoverRemoval(layout: layout, remover: remover, detector: $0) }
        for t in targets {
            let url = absoluteURL(t.path)
            if t.worktree || mayBeLeftover(url) {
                if let leftovers, let o = leftovers.remove(url, saveChanges: saveChanges, reason: reason, owner: owner,
                                                           brief: brief2, now: now, worktreeFlag: t.worktree,
                                                           fallBack: !t.worktree) {
                    lines += o.lines
                    if o.status != 0 { leftoverFailed = true }
                    continue
                }
                if t.worktree {
                    lines.append("Refused: \(url.path) — --worktree needs Aftersweep's leftover checks")
                    leftoverFailed = true
                    continue
                }
            }
            guard FileManager.default.fileExists(atPath: url.path) || isSymlink(url) else {
                lines.append("Not found: \(url.path)")
                continue
            }
            let stats = FileMeasure.stats(of: url)
            items.append(FoundItem(url: url, size: stats.size, lastModified: stats.lastModified, kind: "Agent",
                                   preselected: true, requiresAdmin: !FileManager.default.isWritableItem(url)))
        }
        let result = remover.moveToTrash(items)
        let owners = Dictionary(uniqueKeysWithValues: items.map { ($0.id, owner ?? Self.owner(of: $0.url)) })
        let entries = HistoryDescriber.entries(for: result, owner: { owners[$0.id] ?? "" }, reason: { _ in reason },
                                               recovery: { Self.recovery(for: $0.url) }, removedBy: "agent",
                                               brief: brief2, now: now)
        do { try history.append(entries) } catch { lines.append("Warning: could not write the history: \(error.localizedDescription)") }

        for item in result.removed {
            lines.append("Moved to Trash: \(item.url.path) (\(ByteCountFormatter.string(fromByteCount: item.size, countStyle: .file)))")
        }
        for f in result.failed {
            lines.append("Refused: \(f.item.url.path) — \(f.reason)")
        }
        let ok = result.failed.isEmpty && !leftoverFailed && lines.allSatisfy { !$0.hasPrefix("Not found") }
        let recorded = "Recorded in \(history.markdownURL.path)"
        if !result.removed.isEmpty && !lines.contains(recorded) {
            lines.append(recorded)
        }
        return (ok ? 0 : 1, lines.joined(separator: "\n"))
    }

    func absoluteURL(_ p: String) -> URL {
        var s = (p as NSString).expandingTildeInPath
        if !s.hasPrefix("/") { s = currentDirectory + "/" + s }
        // Drop "." components but keep ".." so the safety rules refuse it.
        let parts = s.split(separator: "/", omittingEmptySubsequences: true).filter { $0 != "." }
        return URL(fileURLWithPath: "/" + parts.joined(separator: "/"))
    }

    /// Folders the leftover rules must see first: any folder the ordinary allow-list refuses, and any git checkout or
    /// worktree even where the allow-list would take it (a worktree in ~/Downloads still needs the worktree rules).
    func mayBeLeftover(_ url: URL) -> Bool {
        guard detector != nil, !isSymlink(url) else { return false }
        var dir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: url.path, isDirectory: &dir), dir.boolValue else { return false }
        return !remover.policy.isAllowListed(url)
            || FileManager.default.fileExists(atPath: url.appendingPathComponent(".git").path)
            || isSymlink(url.appendingPathComponent(".git"))
    }

    func isSymlink(_ url: URL) -> Bool {
        (try? FileManager.default.destinationOfSymbolicLink(atPath: url.path)) != nil
    }

    static func appInfo(_ url: URL) -> (name: String, version: String?, id: String?)? {
        guard url.pathExtension == "app",
              let info = NSDictionary(contentsOf: url.appendingPathComponent("Contents/Info.plist")) as? [String: Any]
        else { return nil }
        let name = (info["CFBundleDisplayName"] ?? info["CFBundleName"]) as? String
            ?? url.deletingPathExtension().lastPathComponent
        return (name, info["CFBundleShortVersionString"] as? String, info["CFBundleIdentifier"] as? String)
    }

    static func owner(of url: URL) -> String {
        if let a = appInfo(url) {
            return [a.name, a.version].compactMap { $0 }.joined(separator: " ") + (a.id.map { " (\($0))" } ?? "")
        }
        return "Not stated (named \(Matcher.stripExtensions(url.lastPathComponent)))"
    }

    static func recovery(for url: URL) -> String {
        if let a = appInfo(url) {
            return HistoryDescriber.putBack + ", or reinstall \(a.name)" + (a.version.map { " \($0)" } ?? "")
        }
        return HistoryDescriber.putBack
    }
}

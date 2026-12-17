import Foundation

public struct RemovalResult: Sendable {
    public var removed: [FoundItem] = []
    public var failed: [(item: FoundItem, reason: String)] = []
    public var freedBytes: Int64 { removed.reduce(0) { $0 + $1.size } }
    public var cancelled = false
    /// Where each removed item landed in the Trash (item id -> URL), when known.
    public var trashLocations: [String: URL] = [:]
}

/// Moves items to the Trash. Items the user can't move (owned by root, under /Library) are moved
/// in one batch after macOS asks for an administrator password.
public struct Remover: Sendable {
    public let layout: Layout
    public let policy: SafetyPolicy
    /// Lets tests skip the password prompt.
    public var allowAdmin = true
    /// Moves one item to the Trash and returns where it went. Tests swap in a fake Trash.
    public var trashMover: @Sendable (URL) throws -> URL? = { url in
        var out: NSURL?
        try FileManager.default.trashItem(at: url, resultingItemURL: &out)
        return out as URL?
    }

    public init(layout: Layout, policy: SafetyPolicy) {
        self.layout = layout
        self.policy = policy
    }

    public func moveToTrash(_ items: [FoundItem]) -> RemovalResult {
        let fm = FileManager.default
        var result = RemovalResult()
        var needAdmin: [FoundItem] = []

        for item in items {
            guard policy.isRemovable(item.url) else {
                result.failed.append((item, "Blocked by Aftersweep's safety rules"))
                continue
            }
            guard fm.fileExists(atPath: item.url.path) || isBrokenSymlink(item.url) else {
                result.removed.append(item) // already gone
                continue
            }
            if item.url.path.hasPrefix(layout.user("LaunchAgents").path + "/") {
                unloadUserLaunchItem(item.url)
            }
            do {
                if let dest = try trashMover(item.url) { result.trashLocations[item.id] = dest }
                result.removed.append(item)
            } catch {
                needAdmin.append(item)
            }
        }

        if !needAdmin.isEmpty {
            let (script, destinations) = adminTrashPlan(needAdmin)
            if allowAdmin {
                switch runAdmin(script: script) {
                case .ok:
                    break
                case .cancelled:
                    result.cancelled = true
                case .failed:
                    break
                }
            }
            for item in needAdmin {
                if fm.fileExists(atPath: item.url.path) {
                    let reason = !allowAdmin ? "Needs an administrator password: remove it in the Aftersweep app"
                        : result.cancelled ? "Needs your administrator password" : "Could not be moved (permission denied)"
                    result.failed.append((item, reason))
                } else {
                    result.removed.append(item)
                    if let d = destinations[item.id] { result.trashLocations[item.id] = d }
                }
            }
        }
        return result
    }

    /// Size of the Trash, or nil if Aftersweep can't read it (no Full Disk Access).
    public func trashSize() -> Int64? {
        guard (try? FileManager.default.contentsOfDirectory(atPath: layout.trash.path)) != nil else { return nil }
        return FileMeasure.stats(of: layout.trash).size
    }

    /// Permanently deletes everything in the Trash.
    public func emptyTrash() -> (freed: Int64, failures: Int, cancelled: Bool) {
        let fm = FileManager.default
        let before = trashSize() ?? 0
        guard let names = try? fm.contentsOfDirectory(atPath: layout.trash.path) else { return (0, 0, false) }
        var leftover: [URL] = []
        for n in names {
            let u = layout.trash.appendingPathComponent(n)
            do { try fm.removeItem(at: u) } catch { leftover.append(u) }
        }
        var cancelled = false
        if !leftover.isEmpty && allowAdmin {
            let lines = leftover.filter { $0.deletingLastPathComponent().path == layout.trash.path }
                .map { "/bin/rm -rf \(shellQuote($0.path))" }
            if case .cancelled = runAdmin(script: lines.joined(separator: "\n")) { cancelled = true }
        }
        let remaining = ((try? fm.contentsOfDirectory(atPath: layout.trash.path)) ?? []).filter { $0 != ".DS_Store" }.count
        let after = trashSize() ?? 0
        return (max(0, before - after), remaining, cancelled)
    }

    // MARK: - Helpers

    func isBrokenSymlink(_ url: URL) -> Bool {
        (try? FileManager.default.destinationOfSymbolicLink(atPath: url.path)) != nil
    }

    func unloadUserLaunchItem(_ plist: URL) {
        run("/bin/launchctl", ["bootout", "gui/\(getuid())", plist.path])
    }

    func adminTrashScript(_ items: [FoundItem]) -> String { adminTrashPlan(items).script }

    /// The root script that moves `items` into the user's Trash, and where each one will end up.
    /// Just before each move, as root, it checks again that the item's folder and the Trash still resolve to the
    /// folders that were checked (no symlink swapped in since) and that the destination name is still free, so root
    /// never moves something into a folder a link points to. Only the moved item itself is given back to the user
    /// (`chown -h`, not `-R`): a recursive chown as root could take ownership of files hard-linked into the tree.
    func adminTrashPlan(_ items: [FoundItem]) -> (script: String, destinations: [String: URL]) {
        let trash = layout.trash.path
        let realTrash = realpath(trash, nil).map { p in defer { free(p) }; return String(cString: p) } ?? trash
        let stamp = ISO8601DateFormatter().string(from: Date()).replacingOccurrences(of: ":", with: ".")
        var lines = ["set -u"]
        var destinations: [String: URL] = [:]
        for item in items {
            let src = item.url.path
            var name = item.url.lastPathComponent
            if FileManager.default.fileExists(atPath: trash + "/" + name) { name += " \(stamp)" }
            let dest = trash + "/" + name
            destinations[item.id] = URL(fileURLWithPath: dest)
            if src.hasPrefix(layout.system("LaunchDaemons").path + "/") {
                lines.append("/bin/launchctl bootout system \(shellQuote(src)) 2>/dev/null")
            } else if src.hasPrefix(layout.system("LaunchAgents").path + "/") {
                lines.append("/bin/launchctl bootout gui/\(getuid()) \(shellQuote(src)) 2>/dev/null")
            }
            let parent = (src as NSString).deletingLastPathComponent
            let checkedParent = (SafetyPolicy.resolvingParents(src) as NSString).deletingLastPathComponent
            let (s, d) = (shellQuote(src), shellQuote(dest))
            lines.append("if [ \"$(/bin/realpath \(shellQuote(parent)))\" = \(shellQuote(checkedParent)) ]"
                + " && [ \"$(/bin/realpath \(shellQuote(trash)))\" = \(shellQuote(realTrash)) ]"
                + " && [ ! -e \(d) ] && [ ! -L \(d) ]; then /bin/mv -f \(s) \(d) && /usr/sbin/chown -h \(getuid()):\(getgid()) \(d); fi")
        }
        return (lines.joined(separator: "\n"), destinations)
    }

    enum AdminOutcome { case ok, cancelled, failed }

    /// Runs a shell script as root after macOS's standard password prompt.
    func runAdmin(script: String) -> AdminOutcome {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("aftersweep-\(UUID().uuidString).sh")
        guard (try? script.write(to: file, atomically: true, encoding: .utf8)) != nil else { return .failed }
        defer { try? FileManager.default.removeItem(at: file) }
        try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
        let apple = "do shell script \"/bin/sh \(file.path)\" with administrator privileges"
        let (status, err) = run("/usr/bin/osascript", ["-e", apple])
        if status == 0 { return .ok }
        return err.contains("-128") ? .cancelled : .failed
    }

    @discardableResult
    func run(_ tool: String, _ args: [String]) -> (Int32, String) {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: tool)
        p.arguments = args
        let errPipe = Pipe()
        p.standardError = errPipe
        p.standardOutput = FileHandle.nullDevice
        guard (try? p.run()) != nil else { return (-1, "") }
        let err = String(decoding: errPipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        p.waitUntilExit()
        return (p.terminationStatus, err)
    }
}

func shellQuote(_ s: String) -> String {
    "'" + s.replacingOccurrences(of: "'", with: "'\\''") + "'"
}

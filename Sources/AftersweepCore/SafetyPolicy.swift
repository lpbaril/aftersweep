import Foundation

/// The last line of defence: every path is checked here before anything is moved or deleted.
/// Only paths strictly inside a known set of app-data, cache and app folders are allowed.
public struct SafetyPolicy: Sendable {
    public let layout: Layout
    public let selfBundlePath: String?
    /// Extra paths the helper may remove (agent leftovers Aftersweep verified itself). Consulted only for paths that
    /// already passed the `..`, `com.apple.*`, denied-name and self-bundle checks and that the allow-list refuses.
    public var additionallyAllowed: (@Sendable (URL) -> Bool)? = nil

    public init(layout: Layout, selfBundlePath: String? = Bundle.main.bundlePath) {
        self.layout = layout
        self.selfBundlePath = selfBundlePath
    }

    /// Top-level folders of ~/Library whose contents may be removed, with the minimum depth below ~/Library.
    static let userLibraryRules: [String: Int] = [
        "Application Support": 2, "Caches": 2, "Containers": 2, "Group Containers": 2, "Preferences": 2,
        "Saved Application State": 2, "HTTPStorages": 2, "WebKit": 2, "Logs": 2, "LaunchAgents": 2,
        "Application Scripts": 2, "Cookies": 2, "Internet Plug-Ins": 2, "PreferencePanes": 2, "Services": 2,
        "QuickLook": 2, "Screen Savers": 2, "Developer": 3, "Audio": 4,
    ]

    /// Same for /Library (these need an admin password).
    static let systemLibraryRules: [String: Int] = [
        "Application Support": 2, "Caches": 2, "LaunchAgents": 2, "LaunchDaemons": 2, "PrivilegedHelperTools": 2,
        "Preferences": 2, "Logs": 2, "Internet Plug-Ins": 2, "PreferencePanes": 2, "Screen Savers": 2,
        "QuickLook": 2, "Services": 2, "Audio": 4,
    ]

    /// Hidden tool folders in the home folder that only hold re-downloadable data.
    static let homeDotFolders: Set<String> = [
        ".cache", ".npm", ".yarn", ".gradle", ".cargo", ".ollama", ".lmstudio", ".pnpm-store", ".bun", ".m2",
    ]

    /// Folder names that are never removed, wherever they appear, in any letter case (APFS ignores case).
    static let deniedNames: Set<String> = [
        "Apple", "Keychains", "Mobile Documents", "CloudStorage", "SystemConfiguration", "Managed Preferences",
        "MobileSync", "com.apple.TCC",
    ]
    private static let deniedLowercased = Set(deniedNames.map { $0.lowercased() })

    /// True if `url` may be moved to the Trash: it passes the deny rules and is in the allow-list or
    /// `additionallyAllowed`. Every rule is applied both to the path as given and to the path with its parent
    /// folders' symlinks resolved, so a symlinked folder can't lead an allowed-looking path somewhere protected.
    public func isRemovable(_ url: URL) -> Bool { check(url, additional: true) }

    /// Like `isRemovable`, without `additionallyAllowed`: only Aftersweep's own allow-list.
    public func isAllowListed(_ url: URL) -> Bool { check(url, additional: false) }

    private func check(_ url: URL, additional: Bool) -> Bool {
        let raw = url.path
        guard raw.hasPrefix("/"), !raw.split(separator: "/").contains(where: { $0 == ".." || $0 == "." }) else {
            return false
        }
        let resolved = Self.resolvingParents(raw)
        return rules(raw, additional: additional) && (resolved == raw || rules(resolved, additional: additional))
    }

    /// `path` with every symlink in its parent folders resolved; the last component itself is not followed.
    /// Missing folders at the end are kept as written below the deepest folder that exists.
    static func resolvingParents(_ path: String) -> String {
        var parents = path.split(separator: "/").map(String.init)
        guard let last = parents.popLast() else { return path }
        var missing: [String] = []
        while true {
            let dir = "/" + parents.joined(separator: "/")
            if let r = realpath(dir, nil) {
                defer { free(r) }
                let base = String(cString: r)
                return ([base == "/" ? "" : base] + missing + [last]).joined(separator: "/")
            }
            guard let up = parents.popLast() else { return path }
            missing.insert(up, at: 0)
        }
    }

    private func rules(_ path: String, additional: Bool) -> Bool {
        let comps = path.split(separator: "/").map(String.init)
        guard let last = comps.last else { return false }

        if let me = selfBundlePath, me.hasSuffix(".app"), path == me || path.hasPrefix(me + "/") { return false }
        // Aftersweep's own data (cleanup history, saved changes), under its current and its earlier name,
        // in any letter case (APFS ignores case).
        let lowerPath = path.lowercased()
        for own in [layout.supportFolder.path, layout.legacySupportFolder.path].map({ $0.lowercased() })
            where lowerPath == own || lowerPath.hasPrefix(own + "/") {
            return false
        }
        for c in comps {
            let lc = c.lowercased()
            if lc.hasPrefix("com.apple.") || lc.hasPrefix("group.com.apple.") { return false }
        }
        // MobileSync itself is protected, but individual device backups inside it may be removed.
        let mobileSyncBackup = layout.user("Application Support/MobileSync/Backup").path
        let insideBackups = path.hasPrefix(mobileSyncBackup + "/")
        if !insideBackups, comps.contains(where: { Self.deniedLowercased.contains($0.lowercased()) }) { return false }

        if allowListed(path, comps: comps, last: last) { return true }
        guard additional, let extra = additionallyAllowed else { return false }
        return extra(URL(fileURLWithPath: path))
    }

    private func allowListed(_ path: String, comps: [String], last: String) -> Bool {
        // Apps
        for root in layout.appRoots {
            if let rel = relative(path, to: root.path) {
                guard last.hasSuffix(".app"), rel.count >= 1, rel.last == last,
                      !rel.dropLast().contains(where: { $0.hasSuffix(".app") }) else { return false }
                return appBundleIsRemovable(URL(fileURLWithPath: path))
            }
        }
        // ~/Library
        if let rel = relative(path, to: layout.userLibrary.path) {
            guard let top = rel.first, let minDepth = Self.userLibraryRules[top] else { return false }
            return rel.count >= minDepth
        }
        // /Library
        if let rel = relative(path, to: layout.systemLibrary.path) {
            guard let top = rel.first, let minDepth = Self.systemLibraryRules[top] else { return false }
            return rel.count >= minDepth
        }
        // ~/Downloads and tool caches
        if let rel = relative(path, to: layout.home.path) {
            guard let top = rel.first else { return false }
            if top == "Downloads" { return rel.count >= 2 }
            if Self.homeDotFolders.contains(top) { return rel.count >= 2 }
            if top == ".Trash" { return rel.count == 2 }
            return false
        }
        return false
    }

    /// Path components of `path` below `root`, or nil if it is not strictly inside it.
    private func relative(_ path: String, to root: String) -> [String]? {
        let r = root.hasSuffix("/") ? String(root.dropLast()) : root
        guard path.hasPrefix(r + "/") else { return nil }
        let rest = path.dropFirst(r.count + 1).split(separator: "/").map(String.init)
        return rest.isEmpty ? nil : rest
    }

    private func appBundleIsRemovable(_ url: URL) -> Bool {
        let plist = url.appendingPathComponent("Contents/Info.plist")
        guard let info = NSDictionary(contentsOf: plist) as? [String: Any],
              let bid = (info["CFBundleIdentifier"] as? String)?.lowercased() else {
            // Not a readable app bundle (e.g. a broken one): allow only if it at least exists.
            return FileManager.default.fileExists(atPath: url.path)
        }
        if bid.hasPrefix("com.apple.") {
            return FileManager.default.fileExists(atPath: url.appendingPathComponent("Contents/_MASReceipt").path)
        }
        return true
    }
}

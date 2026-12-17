import Foundation

/// Where things live on disk. `live` is the real Mac; tests build one on a temp folder.
public struct Layout: Sendable {
    public let home: URL
    public let systemLibrary: URL
    public let appRoots: [URL]
    /// Whether to ask macOS for an app's display name (localized, as Finder shows it). Asking registers the
    /// app with macOS, which is harmless for real apps but leaves fake test apps in macOS's app list.
    public let asksMacOSForAppNames: Bool

    public init(home: URL, systemLibrary: URL, appRoots: [URL], asksMacOSForAppNames: Bool = true) {
        self.home = home
        self.systemLibrary = systemLibrary
        self.appRoots = appRoots.map { $0 }
        self.asksMacOSForAppNames = asksMacOSForAppNames
    }

    public static var live: Layout {
        let home = URL(fileURLWithPath: NSHomeDirectory())
        return Layout(
            home: home,
            systemLibrary: URL(fileURLWithPath: "/Library"),
            appRoots: [URL(fileURLWithPath: "/Applications"), home.appendingPathComponent("Applications")]
        )
    }

    public var userLibrary: URL { home.appendingPathComponent("Library") }
    public var trash: URL { home.appendingPathComponent(".Trash") }

    public func user(_ rel: String) -> URL { userLibrary.appendingPathComponent(rel) }
    public func system(_ rel: String) -> URL { systemLibrary.appendingPathComponent(rel) }
    public func dot(_ rel: String) -> URL { home.appendingPathComponent(rel) }

    /// Aftersweep's own data: cleanup history and agent briefs.
    public var supportFolder: URL { user("Application Support/Aftersweep") }
    public var historyFolder: URL { supportFolder.appendingPathComponent("History") }
    /// Where the data lived when the app was called MacSweep; `LegacyData` moves it to `supportFolder`.
    public var legacySupportFolder: URL { user("Application Support/" + LegacyData.previousName) }
    public var agentFolder: URL { supportFolder.appendingPathComponent("Agent") }
}

public struct AppInfo: Identifiable, Hashable, Sendable {
    public var id: String { url.path }
    public let url: URL
    public let name: String
    public let bundleName: String?
    public let bundleID: String?
    public let version: String?
    public let executable: String?
    public let isAppStoreApp: Bool

    public init(url: URL, name: String, bundleName: String? = nil, bundleID: String?, version: String? = nil,
                executable: String? = nil, isAppStoreApp: Bool = false) {
        self.url = url
        self.name = name
        self.bundleName = bundleName
        self.bundleID = bundleID
        self.version = version
        self.executable = executable
        self.isAppStoreApp = isAppStoreApp
    }

    public var isApple: Bool { bundleID?.lowercased().hasPrefix("com.apple.") ?? false }
    /// Apple apps that came from the App Store (GarageBand, iMovie, Pages...) can be removed; built-in ones cannot.
    public var isRemovable: Bool { !isApple || isAppStoreApp }
}

public struct FoundItem: Identifiable, Hashable, Sendable {
    public var id: String { url.path }
    public let url: URL
    public var size: Int64
    public var lastModified: Date?
    /// Short label of where/what it is, e.g. "Application Support", "Cache", "Launch agent".
    public let kind: String
    public let note: String?
    public var preselected: Bool
    public var requiresAdmin: Bool

    public init(url: URL, size: Int64 = 0, lastModified: Date? = nil, kind: String, note: String? = nil,
                preselected: Bool, requiresAdmin: Bool = false) {
        self.url = url
        self.size = size
        self.lastModified = lastModified
        self.kind = kind
        self.note = note
        self.preselected = preselected
        self.requiresAdmin = requiresAdmin
    }
}

public enum FileMeasure {
    public struct Stats: Sendable {
        public let size: Int64
        public let lastModified: Date?
    }

    private static let keys: [URLResourceKey] = [
        .isDirectoryKey, .isSymbolicLinkKey, .totalFileAllocatedSizeKey, .fileAllocatedSizeKey, .contentModificationDateKey,
    ]

    /// On-disk size (allocated, so sparse files like Docker.raw count correctly) and the newest modification date inside.
    public static func stats(of url: URL) -> Stats {
        guard let rv = try? url.resourceValues(forKeys: Set(keys)) else { return Stats(size: 0, lastModified: nil) }
        var latest = rv.contentModificationDate
        let own = Int64(rv.totalFileAllocatedSize ?? rv.fileAllocatedSize ?? 0)
        guard rv.isDirectory == true, rv.isSymbolicLink != true else { return Stats(size: own, lastModified: latest) }
        var total: Int64 = 0
        let en = FileManager.default.enumerator(at: url, includingPropertiesForKeys: keys, options: [],
                                                errorHandler: { _, _ in true })
        while let f = en?.nextObject() as? URL {
            guard let v = try? f.resourceValues(forKeys: [.totalFileAllocatedSizeKey, .fileAllocatedSizeKey,
                                                          .contentModificationDateKey]) else { continue }
            total += Int64(v.totalFileAllocatedSize ?? v.fileAllocatedSize ?? 0)
            if let d = v.contentModificationDate, d > (latest ?? .distantPast) { latest = d }
        }
        return Stats(size: total, lastModified: latest)
    }

    /// Fills in size + lastModified for many items in parallel.
    public static func measure(_ items: [FoundItem]) -> [FoundItem] {
        var out = items
        let lock = NSLock()
        DispatchQueue.concurrentPerform(iterations: items.count) { i in
            let s = stats(of: items[i].url)
            lock.lock()
            out[i].size = s.size
            out[i].lastModified = s.lastModified
            lock.unlock()
        }
        return out
    }
}

public extension FileManager {
    /// Children of a folder, skipping dot-files. Empty if unreadable.
    func children(of url: URL) -> [URL] {
        ((try? contentsOfDirectory(at: url, includingPropertiesForKeys: [.isDirectoryKey],
                                   options: [.skipsHiddenFiles])) ?? [])
            .sorted { $0.lastPathComponent.localizedStandardCompare($1.lastPathComponent) == .orderedAscending }
    }

    func isDirectory(_ url: URL) -> Bool {
        var d: ObjCBool = false
        return fileExists(atPath: url.path, isDirectory: &d) && d.boolValue
    }

    func isWritableItem(_ url: URL) -> Bool {
        isWritableFile(atPath: url.deletingLastPathComponent().path)
    }
}

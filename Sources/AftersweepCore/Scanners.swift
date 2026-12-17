import Foundation

// MARK: - Uninstaller

/// Finds everything that belongs to one app: the bundle plus its files across the Library folders.
public struct FootprintScanner: Sendable {
    public let layout: Layout
    public let policy: SafetyPolicy

    public init(layout: Layout, policy: SafetyPolicy) {
        self.layout = layout
        self.policy = policy
    }

    public func scan(app: AppInfo, otherApps: [AppInfo]) -> [FoundItem] {
        let fm = FileManager.default
        let sig = AppSignature(app)
        let others = otherApps.filter { $0.url.path != app.url.path && $0.bundleID != app.bundleID }
            .map(AppSignature.init)
        let companyShared = sig.company != nil && others.contains { $0.company == sig.company }
        func wordShared(_ w: String) -> Bool { others.contains { $0.vendorWords.contains(w) || $0.words.contains(w) } }

        var found: [FoundItem] = [
            FoundItem(url: app.url, kind: "Application", preselected: true,
                      requiresAdmin: !fm.isWritableItem(app.url)),
        ]

        func add(_ url: URL, _ loc: LibraryLocation, note: String? = nil) {
            found.append(FoundItem(url: url, kind: loc.kind, note: note, preselected: true,
                                   requiresAdmin: loc.requiresAdmin || !fm.isWritableItem(url)))
        }

        for loc in layout.appDataLocations {
            for child in fm.children(of: loc.url) {
                let name = child.lastPathComponent
                var strength = Matcher.match(entryName: name, app: sig)
                if strength == .none, name.hasSuffix(".plist"), loc.kind.contains("Launch") || loc.kind.contains("service"),
                   launchItem(child, pointsInto: app) {
                    strength = .strong
                }
                switch strength {
                case .strong:
                    add(child, loc)
                case .vendor:
                    let shared: Bool
                    if Matcher.canonicalID(name) != nil {
                        shared = companyShared
                    } else {
                        shared = Matcher.significantWords(Matcher.stripExtensions(name)).first.map(wordShared) ?? true
                    }
                    if !shared {
                        add(child, loc, note: "Developer folder (no other apps from this developer are installed)")
                    } else if loc.searchVendorFolders, fm.isDirectory(child) {
                        for inner in fm.children(of: child) where Matcher.match(entryName: inner.lastPathComponent, app: sig) == .strong {
                            add(inner, loc)
                        }
                    }
                case .none:
                    break
                }
            }
        }

        // Crash reports are named "<executable>-2026-12-01-101010.ips".
        let prefixes = [app.executable, app.name].compactMap { $0 }.filter { $0.count >= 3 }
        let reports = layout.user("Logs/DiagnosticReports")
        for child in fm.children(of: reports) {
            let n = child.lastPathComponent
            if prefixes.contains(where: { n.hasPrefix($0 + "-") || n.hasPrefix($0 + "_") }) {
                found.append(FoundItem(url: child, kind: "Crash report", preselected: true))
            }
        }

        return FileMeasure.measure(cleaned(found))
    }

    /// Removes duplicates, anything nested inside another item, and anything the safety rules refuse.
    func cleaned(_ items: [FoundItem]) -> [FoundItem] {
        var seen = Set<String>()
        let unique = items.filter { seen.insert($0.url.path).inserted && policy.isRemovable($0.url) }
        let paths = unique.map(\.url.path)
        return unique.filter { item in
            !paths.contains { $0 != item.url.path && item.url.path.hasPrefix($0 + "/") }
        }
    }

    /// True if a launchd plist runs a program inside the app (or named after the app's bundle id).
    func launchItem(_ plist: URL, pointsInto app: AppInfo) -> Bool {
        guard let dict = NSDictionary(contentsOf: plist) as? [String: Any] else { return false }
        var programs: [String] = []
        if let p = dict["Program"] as? String { programs.append(p) }
        if let args = dict["ProgramArguments"] as? [String], let first = args.first { programs.append(first) }
        let appPath = app.url.path + "/"
        let bid = app.bundleID?.lowercased()
        return programs.contains { p in
            p.hasPrefix(appPath) || (bid.map { p.lowercased().hasSuffix("/" + $0) || p.lowercased().contains("/\($0).") } ?? false)
        }
    }
}

// MARK: - Leftovers

public struct LeftoverGroup: Identifiable, Sendable {
    public let id: String
    public let title: String
    public var items: [FoundItem]
    public let relation: Matcher.Relation
    public var total: Int64 { items.reduce(0) { $0 + $1.size } }
    public var lastModified: Date? { items.compactMap(\.lastModified).max() }
    public var recentlyActive: Bool {
        guard let d = lastModified else { return false }
        return d > Date().addingTimeInterval(-14 * 86_400)
    }
}

/// Finds data in the Library folders that no installed app (or command-line tool) uses any more.
public struct LeftoverScanner: Sendable {
    public let layout: Layout
    public let policy: SafetyPolicy

    public init(layout: Layout, policy: SafetyPolicy) {
        self.layout = layout
        self.policy = policy
    }

    public func scan(installed: [AppInfo], tools: [String]) -> [LeftoverGroup] {
        let fm = FileManager.default
        let sigs = installed.map(AppSignature.init) + tools.map { AppSignature(toolName: $0) }
        var buckets: [String: [(FoundItem, Matcher.Relation, Bool)]] = [:]
        let userCaches = layout.user("Caches").path

        // Audio plug-ins are used by other apps (DAWs, video editors), so they're only removed via the Uninstaller.
        // First pass: what each entry relates to. Vendors whose files belong to an installed app
        // (e.g. "com.4kdownload.4K Tokkit.plist" for 4K Tokkit, whose bundle ID is com.openmedia.*)
        // are learned here, so their other folders aren't mistaken for leftovers.
        var entries: [(LibraryLocation, URL, Matcher.Relation)] = []
        var vendorsInUse = Set(sigs.compactMap(\.company))
        for loc in layout.appDataLocations where !loc.kind.contains("plug-in") && !loc.kind.contains("driver") {
            for child in fm.children(of: loc.url) {
                let name = child.lastPathComponent
                if CleanupScanner.devCacheNames.contains(name) { continue }
                if let bid = Self.bundleID(of: child), bid.lowercased().hasPrefix("com.apple") { continue }
                let rel = Matcher.relation(of: name, to: sigs)
                if rel == .inUse, let id = Matcher.canonicalID(name), let c = Matcher.company(id),
                   !Matcher.genericCompanies.contains(c) {
                    vendorsInUse.insert(c)
                }
                entries.append((loc, child, rel))
            }
        }

        for (loc, child, firstRel) in entries {
            let name = child.lastPathComponent
            var rel = firstRel
            if rel == .orphan, let id = Matcher.canonicalID(name), let c = Matcher.company(id), vendorsInUse.contains(c) {
                // The vendor's own folder ("4kdownload.com") is shared by its installed apps.
                if id == c { continue }
                rel = .sameDeveloperInstalled
            }
            do {
                guard rel != .inUse, policy.isRemovable(child) else { continue }
                var note: String?
                if rel == .sameDeveloperInstalled {
                    note = "Another app from this developer is still installed — check before removing"
                } else if loc.requiresAdmin {
                    note = "Shared by all users — may belong to plug-ins used by other apps"
                }
                let item = FoundItem(url: child, kind: loc.kind, note: note, preselected: false,
                                     requiresAdmin: loc.requiresAdmin || !fm.isWritableItem(child))
                let isToolCache = loc.url.path == userCaches && Matcher.canonicalID(name) == nil
                buckets[Matcher.groupKey(name), default: []].append((item, rel, isToolCache))
            }
        }

        var groups: [LeftoverGroup] = []
        for (key, entries) in buckets {
            // A cache folder alone, named like a tool ("pip", "electron"), is handled by Cleanup instead.
            if entries.allSatisfy({ $0.2 }) { continue }
            let relation: Matcher.Relation = entries.contains { $0.1 == .sameDeveloperInstalled }
                ? .sameDeveloperInstalled : .orphan
            let measured = FileMeasure.measure(entries.map(\.0)).sorted { $0.size > $1.size }
            let human = measured.map(\.url.lastPathComponent).first { Matcher.canonicalID($0) == nil }
            let title = Matcher.stripExtensions(human ?? measured.first?.url.lastPathComponent ?? key)
            var group = LeftoverGroup(id: key, title: title, items: measured, relation: relation)
            let preselect = relation == .orphan && !group.recentlyActive
            group.items = group.items.map { var i = $0; i.preselected = preselect && !i.requiresAdmin; return i }
            groups.append(group)
        }
        return groups.sorted { $0.total > $1.total }
    }

    static func bundleID(of url: URL) -> String? {
        let info = NSDictionary(contentsOf: url.appendingPathComponent("Contents/Info.plist")) as? [String: Any]
        return info?["CFBundleIdentifier"] as? String
    }
}

// MARK: - Cleanup

public struct CleanupCategory: Identifiable, Sendable {
    public let id: String
    public let title: String
    public let explanation: String
    public var items: [FoundItem]
    /// Something worth knowing that the app can't safely do itself (e.g. Docker).
    public var advisory: String?
    public var total: Int64 { items.reduce(0) { $0 + $1.size } }
}

public struct CleanupScanner: Sendable {
    public let layout: Layout
    public let policy: SafetyPolicy
    public var now = Date()

    public init(layout: Layout, policy: SafetyPolicy) {
        self.layout = layout
        self.policy = policy
    }

    static let devCacheNames: Set<String> = [
        "pip", "Homebrew", "Yarn", "pnpm", "node-gyp", "ms-playwright", "go-build", "typescript", "deno", "Cypress",
        "CocoaPods", "org.carthage.CarthageKit", "electron", "electron-builder", "JetBrains", "pypoetry",
        "org.swift.swiftpm", "bun",
    ]
    static let installerExtensions: Set<String> = ["dmg", "pkg", "mpkg", "xip"]

    public func scan() -> [CleanupCategory] {
        let fm = FileManager.default
        func item(_ url: URL, _ kind: String, pre: Bool, note: String? = nil, admin: Bool = false) -> FoundItem? {
            guard fm.fileExists(atPath: url.path), policy.isRemovable(url) else { return nil }
            return FoundItem(url: url, kind: kind, note: note, preselected: pre,
                             requiresAdmin: admin || !fm.isWritableItem(url))
        }

        // App caches
        var appCaches: [FoundItem] = []
        var devCaches: [FoundItem] = []
        for c in fm.children(of: layout.user("Caches")) {
            let n = c.lastPathComponent
            if Matcher.isAppleOwned(n) && !Self.devCacheNames.contains(n) { continue }
            if Self.devCacheNames.contains(n) {
                if let i = item(c, "Developer cache", pre: true) { devCaches.append(i) }
            } else if let i = item(c, "App cache", pre: true) {
                appCaches.append(i)
            }
        }
        for c in fm.children(of: layout.system("Caches")) where !Matcher.isAppleOwned(c.lastPathComponent) {
            if let i = item(c, "App cache (all users)", pre: false, admin: true) { appCaches.append(i) }
        }

        // Logs
        let logs = fm.children(of: layout.user("Logs"))
            .filter { !Matcher.isAppleOwned($0.lastPathComponent) || $0.lastPathComponent == "DiagnosticReports" }
            .flatMap { $0.lastPathComponent == "DiagnosticReports" ? fm.children(of: $0) : [$0] }
            .compactMap { item($0, "Logs", pre: true) }

        // Developer
        let dev = layout.user("Developer")
        devCaches += [
            item(dev.appendingPathComponent("Xcode/DerivedData"), "Xcode build files", pre: true,
                 note: "Rebuilt automatically the next time you build"),
            item(dev.appendingPathComponent("Xcode/iOS DeviceSupport"), "Xcode device support", pre: true,
                 note: "Re-created when you connect a device"),
            item(dev.appendingPathComponent("Xcode/Archives"), "Xcode archives", pre: false,
                 note: "Your exported app builds — keep any you still need"),
            item(dev.appendingPathComponent("CoreSimulator/Caches"), "Simulator caches", pre: true),
            item(dev.appendingPathComponent("CoreSimulator/Devices"), "All iOS Simulator devices", pre: false,
                 note: "Removes every simulator and its data; Xcode re-creates them when needed"),
            item(layout.dot(".npm/_cacache"), "npm cache", pre: true),
            item(layout.dot(".yarn/berry/cache"), "Yarn cache", pre: true),
            item(layout.dot(".gradle/caches"), "Gradle cache", pre: true),
            item(layout.dot(".cargo/registry/cache"), "Rust crate cache", pre: true),
            item(layout.dot(".pnpm-store"), "pnpm store", pre: true),
            item(layout.dot(".bun/install/cache"), "Bun cache", pre: true),
        ].compactMap { $0 }

        // AI models
        var models: [FoundItem] = []
        let modelNote = "Downloaded AI model — remove only models you no longer use (re-downloading can take a while)"
        for c in fm.children(of: layout.dot(".cache/huggingface/hub")) where c.lastPathComponent.hasPrefix("models--") || c.lastPathComponent.hasPrefix("datasets--") {
            if let i = item(c, "Hugging Face", pre: false, note: modelNote) { models.append(i) }
        }
        for base in [layout.dot(".cache/lm-studio/models"), layout.dot(".lmstudio/models")] {
            for publisher in fm.children(of: base) where fm.isDirectory(publisher) {
                for m in fm.children(of: publisher) {
                    if let i = item(m, "LM Studio", pre: false, note: modelNote) { models.append(i) }
                }
            }
        }
        if let i = item(layout.dot(".ollama/models"), "Ollama (all models)", pre: false, note: modelNote) { models.append(i) }

        // Other tool caches in ~/.cache
        let knownCacheDirs: Set<String> = ["huggingface", "lm-studio"]
        let safeCacheDirs: Set<String> = ["uv", "pip", "puppeteer", "pre-commit", "node-gyp", "yarn", "go-build"]
        let toolCaches = fm.children(of: layout.dot(".cache"))
            .filter { !knownCacheDirs.contains($0.lastPathComponent) }
            .compactMap { c in
                item(c, "Tool cache", pre: safeCacheDirs.contains(c.lastPathComponent),
                     note: safeCacheDirs.contains(c.lastPathComponent) ? "Re-downloaded automatically when needed" : nil)
            }

        // Downloads
        let cutoff = now.addingTimeInterval(-90 * 86_400)
        var downloads: [FoundItem] = []
        for c in fm.children(of: layout.dot("Downloads")) {
            let isInstaller = Self.installerExtensions.contains(c.pathExtension.lowercased())
            if isInstaller {
                if let i = item(c, "Installer", pre: true, note: "App installer — the app itself is already installed or can be downloaded again") {
                    downloads.append(i)
                }
            } else if FileMeasure.stats(of: c).lastModified.map({ $0 < cutoff }) ?? false,
                      let i = item(c, "Old download", pre: false, note: "Not changed in over 90 days") {
                downloads.append(i)
            }
        }

        // Device backups
        let backups = fm.children(of: layout.user("Application Support/MobileSync/Backup"))
            .compactMap { item($0, "iPhone/iPad backup", pre: false, note: "Delete only backups of devices you no longer need") }

        var categories = [
            CleanupCategory(id: "caches", title: "App caches",
                            explanation: "Temporary files apps rebuild on their own. Quit apps first for best results.",
                            items: appCaches),
            CleanupCategory(id: "logs", title: "Logs & crash reports",
                            explanation: "Diagnostic text files nobody reads after the fact.", items: logs),
            CleanupCategory(id: "dev", title: "Developer caches",
                            explanation: "Package-manager and Xcode caches. They are re-created when needed.",
                            items: devCaches),
            CleanupCategory(id: "toolcache", title: "Other tool caches (~/.cache)",
                            explanation: "Caches from command-line tools. Safe ones are pre-selected.",
                            items: toolCaches),
            CleanupCategory(id: "models", title: "AI models",
                            explanation: "Large downloaded models. Nothing is selected — pick the ones you don't use.",
                            items: models),
            CleanupCategory(id: "downloads", title: "Downloads",
                            explanation: "App installers (.dmg/.pkg) and files untouched for 90+ days.",
                            items: downloads),
            CleanupCategory(id: "backups", title: "iPhone & iPad backups",
                            explanation: "Local device backups made by Finder.", items: backups),
        ]

        let docker = layout.user("Containers/com.docker.docker")
        if fm.fileExists(atPath: docker.path) {
            let size = FileMeasure.stats(of: docker).size
            categories.append(CleanupCategory(
                id: "docker", title: "Docker", explanation: "Docker keeps images, containers and volumes in one disk file.",
                items: [],
                advisory: "Docker is using \(ByteCountFormatter.string(fromByteCount: size, countStyle: .file)). "
                    + "Aftersweep won't touch it directly. To reclaim space, run “docker system prune -a” in Terminal "
                    + "(removes unused images and stopped containers), or use Docker Desktop › Troubleshoot › Clean / Purge data."
            ))
        }

        return categories.map { var c = $0; c.items = FileMeasure.measure(c.items).sorted { $0.size > $1.size }; return c }
    }
}

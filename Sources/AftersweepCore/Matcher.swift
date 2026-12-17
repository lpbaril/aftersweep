import Foundation

public enum MatchStrength: Int, Comparable, Sendable {
    case none = 0
    /// Belongs to the same developer (e.g. com.docker.vmnetd for com.docker.docker, or a "Citro Labs" folder for Citro).
    case vendor = 1
    /// Clearly this app's (its bundle id, a sub-id, or its exact name).
    case strong = 2
    public static func < (a: Self, b: Self) -> Bool { a.rawValue < b.rawValue }
}

/// Everything we know that identifies one installed app (or command-line tool) by name.
public struct AppSignature: Sendable {
    public let bundleID: String?
    public let company: String?
    public let names: Set<String>
    public let words: Set<String>
    public let vendorWords: Set<String>

    public init(_ app: AppInfo) {
        let bid = app.bundleID?.lowercased()
        bundleID = bid
        company = bid.flatMap(Matcher.company).flatMap { Matcher.genericCompanies.contains($0) ? nil : $0 }
        let rawNames = [app.name, app.bundleName, app.executable, app.url.deletingPathExtension().lastPathComponent]
            .compactMap { $0 }
        names = Set(rawNames.map(Matcher.normalize).filter { $0.count >= 3 && !Matcher.genericNames.contains($0) })
        var w = Set(rawNames.flatMap(Matcher.significantWords))
        if let bid {
            w.formUnion(bid.split(separator: ".").dropFirst().flatMap { Matcher.significantWords(String($0)) })
        }
        words = w.subtracting(Matcher.genericNames)
        var v = Set<String>()
        if let first = Matcher.significantWords(app.name).first, first.count >= 4 { v.insert(first) }
        if let c = company, let cw = c.split(separator: ".").last.map(String.init),
           let first = Matcher.significantWords(cw).first, first.count >= 4 { v.insert(first) }
        vendorWords = v.subtracting(Matcher.genericNames)
    }

    /// A command-line tool found on PATH: treated as "installed" so its data is not called a leftover.
    public init(toolName: String) {
        bundleID = nil
        company = nil
        let n = Matcher.normalize(toolName)
        names = n.count >= 3 ? [n] : []
        words = names
        vendorWords = []
    }
}

public enum Matcher {
    static let tlds: Set<String> = [
        "com", "org", "net", "io", "co", "app", "dev", "me", "ai", "de", "uk", "fr", "ca", "jp", "us", "ru", "cn",
        "tv", "info", "xyz", "so", "sh", "it", "nl", "ch", "se", "no", "fi", "be", "at", "au", "pl", "cz", "eu",
        "es", "br", "in", "kr", "tw", "hk", "nz", "dk", "is", "im", "cc", "gg", "to", "edu", "gov", "biz", "pro",
        "studio", "tech", "page", "fm", "ly", "md", "ink", "one", "inc", "ltd", "llc",
    ]

    /// Bundle-id prefixes used by app frameworks rather than one developer (e.g. Electron's default id).
    static let genericCompanies: Set<String> = [
        "com.electron", "io.electron", "com.github", "com.todesktop", "org.chromium", "com.squirrel", "org.nwjs",
        "com.tauri", "app.tauri", "com.example", "com.company", "com.yourcompany", "org.qt-project",
    ]

    /// Words that say nothing about which app something belongs to.
    static let genericNames: Set<String> = [
        "com", "org", "net", "app", "apps", "mac", "macos", "osx", "inc", "llc", "ltd", "labs", "lab", "software",
        "the", "desktop", "helper", "helpers", "electron", "main", "launcher", "updater", "update", "updates",
        "setup", "installer", "install", "python", "java", "node", "corp", "corporation", "gmbh", "group", "data",
        "cache", "caches", "support", "plugin", "plugins", "agent", "daemon", "service", "services", "shared",
        "preferences", "settings", "beta", "free", "lite", "plus", "edition", "version", "team", "tools", "tool",
        "client", "server", "pro", "studio", "ai", "for", "and",
    ]

    /// Folder names (normalized) that belong to macOS itself, never reported as leftovers.
    static let appleNames: Set<String> = [
        "apple", "addressbook", "callhistorydb", "callhistorytransactions", "clouddocs", "knowledge",
        "crashreporter", "fileprovider", "icloud", "dock", "syncservices", "diskimages", "animoji", "coremlcache",
        "mobilesync", "accounts", "homekit", "siri", "safari", "quicklook", "spotlight", "contacts", "calendars",
        "mail", "messages", "photos", "facetime", "podcasts", "news", "stocks", "weather", "maps", "notes",
        "reminders", "freeform", "music", "tv", "books", "networkserviceproxy", "familycircle",
        "identityservices", "trial", "biome", "dmd", "assistant", "colorsync", "keyboardservices", "speech",
        "voicetrigger", "cloudkit", "geoservices", "sharedfilelist", "askpermission", "appstore", "icdd",
        "metadata", "translation", "shortcuts", "passkit", "wallet", "fontregistry", "ckassetcache", "gamekit",
        "avfoundation", "coreparsec", "storeassets", "homeenergyd", "sesh", "applepushservice", "familysettings",
        "screentime", "audiounits", "sounds", "fonts", "keyboard", "inputmethods", "spellings", "dictionaries",
        "autosaveinformation", "mobiledocuments", "containers", "groupcontainers", "launchagents", "launchdaemons",
        "logs", "diagnosticreports", "caches", "preferences", "byhost", "cookies", "httpstorages", "webkit",
        "savedapplicationstate", "applicationscripts", "privilegedhelpertools", "internetplugins", "screensavers",
        "xcode", "coresimulator", "developer", "xctestdevices", "dvtdownloads", "com.apple", "systemextensions",
        "printers", "managedpreferences", "audio", "midi", "midiconfigurations", "ubiquity", "homebrew", "pip",
        "yarn", "pnpm", "nodegyp", "goobuild", "gobuild", "typescript", "deno", "cocoapods", "msplaywright",
        "electronbuilder", "clang", "llvm", "swiftpm", "orgswiftswiftpm", "jetbrains", "desktoppictures",
        "screensavers", "wallpapers", "ilifemediabrowser", "intent", "intents", "askpermissiond", "familycircled", "aerials", "videosubscriptions", "coreparsecd", "callservices",
    ]

    /// Lowercase and keep only letters and digits: "Topaz Labs, LLC" -> "topazlabsllc".
    public static func normalize(_ s: String) -> String {
        String(s.lowercased().unicodeScalars.filter { CharacterSet.alphanumerics.contains($0) })
    }

    /// Words of a name, lowercased, splitting on punctuation/spaces, dropping generic and tiny words.
    public static func significantWords(_ s: String) -> [String] {
        s.lowercased()
            .split(whereSeparator: { !$0.isLetter && !$0.isNumber })
            .map(String.init)
            .filter { $0.count >= 3 && !genericNames.contains($0) && !tlds.contains($0) }
    }

    static let strippedExtensions = [
        ".plist", ".savedstate", ".binarycookies", ".lockfile", ".lock", ".log", ".sfl2", ".sfl3", ".db",
    ]

    public static func stripExtensions(_ name: String) -> String {
        var s = name
        var changed = true
        while changed {
            changed = false
            for ext in strippedExtensions where s.lowercased().hasSuffix(ext) && s.count > ext.count {
                s = String(s.dropLast(ext.count))
                changed = true
            }
        }
        return s
    }

    public static func isReverseDNS(_ s: String) -> Bool {
        let comps = s.lowercased().split(separator: ".", omittingEmptySubsequences: false)
        guard comps.count >= 2, comps.allSatisfy({ !$0.isEmpty }) else { return false }
        return tlds.contains(String(comps[0]))
    }

    /// "com.foo" for "com.foo.bar.baz".
    public static func company(_ id: String) -> String? {
        let comps = id.lowercased().split(separator: ".")
        guard comps.count >= 2 else { return nil }
        return "\(comps[0]).\(comps[1])"
    }

    /// The reverse-DNS identifier hiding in a file name, if any:
    /// "com.foo.App.plist" -> "com.foo.app", "group.com.foo" -> "com.foo", "ABCDE12345.com.foo.x" -> "com.foo.x",
    /// "4kdownload.com" -> "com.4kdownload".
    public static func canonicalID(_ name: String) -> String? {
        var s = stripExtensions(name)
        if s.lowercased().hasPrefix("group.") { s = String(s.dropFirst(6)) }
        let parts = s.split(separator: ".", maxSplits: 1).map(String.init)
        if parts.count == 2, parts[0].count == 10,
           parts[0].allSatisfy({ ($0.isUppercase && $0.isLetter) || $0.isNumber }) {
            s = parts[1]
        }
        let lower = s.lowercased()
        if isReverseDNS(lower) { return lower }
        let comps = lower.split(separator: ".").map(String.init)
        if (2...3).contains(comps.count), let last = comps.last, tlds.contains(last),
           comps.allSatisfy({ !$0.isEmpty && !$0.contains(" ") }) {
            return comps.reversed().joined(separator: ".")
        }
        return nil
    }

    /// The app name after the vendor in an identifier: "com.4kdownload.4k tokkit" -> "4ktokkit".
    /// Some developers name files after the app's display name instead of its bundle ID.
    public static func nameAfterVendor(_ id: String) -> String? {
        let comps = id.split(separator: ".").map(String.init)
        guard comps.count >= 3 else { return nil }
        let n = normalize(comps[2...].joined())
        return n.count >= 3 && !genericNames.contains(n) ? n : nil
    }

    /// Does a file/folder called `entryName` belong to `app`?
    public static func match(entryName: String, app: AppSignature) -> MatchStrength {
        if let id = canonicalID(entryName) {
            if let n = nameAfterVendor(id), app.names.contains(n) { return .strong }
            guard let bid = app.bundleID else { return .none }
            if id == bid || id.hasPrefix(bid + ".") { return .strong }
            if let c = company(id), c == app.company { return .vendor }
            return .none
        }
        let base = stripExtensions(entryName)
        let n = normalize(base)
        if n.count >= 3, !genericNames.contains(n), app.names.contains(n) { return .strong }
        if let w = significantWords(base).first, w.count >= 4, app.vendorWords.contains(w) { return .vendor }
        return .none
    }

    public enum Relation: Sendable, Equatable {
        /// Belongs to macOS, or to something still installed.
        case inUse
        /// Same developer still has an app installed; probably safe but double-check.
        case sameDeveloperInstalled
        /// Nothing installed matches.
        case orphan
    }

    /// Is `entryName` (a folder or file in a Library location) related to anything still installed?
    public static func relation(of entryName: String, to installed: [AppSignature]) -> Relation {
        if isAppleOwned(entryName) { return .inUse }
        if let id = canonicalID(entryName) {
            var sameCompany = false
            let tail = nameAfterVendor(id)
            for sig in installed {
                if let tail, sig.names.contains(tail) { return .inUse }
                guard let bid = sig.bundleID else { continue }
                if id == bid || id.hasPrefix(bid + ".") || bid.hasPrefix(id + ".") { return .inUse }
                if let c = company(id), c == sig.company { sameCompany = true }
            }
            return sameCompany ? .sameDeveloperInstalled : .orphan
        }
        let base = stripExtensions(entryName)
        let n = normalize(base)
        guard n.count >= 2 else { return .inUse }
        let words = significantWords(base)
        for sig in installed {
            if sig.names.contains(n) { return .inUse }
            if let first = words.first, sig.words.contains(first) { return .inUse }
        }
        // Names made only of generic words (e.g. "Helper") can't be attributed: leave them alone.
        if words.isEmpty { return .inUse }
        return .orphan
    }

    public static func isAppleOwned(_ entryName: String) -> Bool {
        let lower = entryName.lowercased()
        if lower.hasPrefix("com.apple") || lower.hasPrefix("group.com.apple") || lower.hasPrefix("apple") {
            return true
        }
        if let id = canonicalID(entryName), id.hasPrefix("com.apple") { return true }
        let n = normalize(stripExtensions(entryName))
        if appleNames.contains(n) { return true }
        // Lowercase single words are usually macOS daemons (e.g. "accountsd"): check for a system binary.
        if entryName == lower, !lower.contains("."), !lower.contains(" ") {
            if lower.hasSuffix("d"), lower.count >= 6, lower.allSatisfy(\.isLetter), lower.hasSuffix("agentd") || lower.hasSuffix("serviced")
                || lower.hasSuffix("helperd") || lower.hasSuffix("syncd") || lower.hasSuffix("managerd") { return true }
            for dir in ["/usr/libexec", "/usr/sbin", "/usr/bin", "/System/Library/CoreServices"] {
                if FileManager.default.fileExists(atPath: "\(dir)/\(entryName)") { return true }
            }
        }
        return false
    }

    /// Short human label that groups leftovers of one app together ("citro" for both
    /// "Citro Labs" and "com.citrolabs.citro").
    public static func groupKey(_ entryName: String) -> String {
        if let id = canonicalID(entryName) {
            let comps = id.split(separator: ".").map(String.init)
            let candidates = comps.count >= 3 ? [comps[2], comps[1]] : [comps[1]]
            for part in candidates {
                if let w = significantWords(part).first { return w }
            }
            return normalize(comps[1])
        }
        return significantWords(stripExtensions(entryName)).first ?? normalize(entryName)
    }
}

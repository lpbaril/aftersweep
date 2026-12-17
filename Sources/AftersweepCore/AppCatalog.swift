import Foundation

public enum AppCatalog {
    /// - Parameter asksMacOSForName: use macOS's display name (localized, as Finder shows it) instead of the
    ///   file name. Asking registers the app with macOS, so fake apps in tests pass false.
    public static func readApp(at url: URL, asksMacOSForName: Bool = true) -> AppInfo? {
        guard url.pathExtension == "app" else { return nil }
        let info = NSDictionary(contentsOf: url.appendingPathComponent("Contents/Info.plist")) as? [String: Any]
        let display = asksMacOSForName ? FileManager.default.displayName(atPath: url.path) : url.lastPathComponent
        let name = display.hasSuffix(".app") ? String(display.dropLast(4)) : display
        return AppInfo(
            url: url,
            name: name,
            bundleName: info?["CFBundleName"] as? String,
            bundleID: info?["CFBundleIdentifier"] as? String,
            version: (info?["CFBundleShortVersionString"] as? String) ?? (info?["CFBundleVersion"] as? String),
            executable: info?["CFBundleExecutable"] as? String,
            isAppStoreApp: FileManager.default.fileExists(atPath: url.appendingPathComponent("Contents/_MASReceipt").path)
        )
    }

    /// Apps in the app folders, looking one folder deep (e.g. /Applications/Adobe Photoshop 2026/…app, Utilities).
    public static func installedApps(layout: Layout) -> [AppInfo] {
        let fm = FileManager.default
        var out: [AppInfo] = []
        for root in layout.appRoots {
            for child in fm.children(of: root) {
                if child.pathExtension == "app" {
                    if let a = readApp(at: child, asksMacOSForName: layout.asksMacOSForAppNames) { out.append(a) }
                } else if fm.isDirectory(child) {
                    for inner in fm.children(of: child) where inner.pathExtension == "app" {
                        if let a = readApp(at: inner, asksMacOSForName: layout.asksMacOSForAppNames) { out.append(a) }
                    }
                }
            }
        }
        return out.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    /// Every app Spotlight knows about anywhere on the Mac (system apps, apps inside other apps, other volumes),
    /// except ones sitting in the Trash. Used so that "leftovers" are only reported when truly nothing uses them.
    public static func spotlightApps() -> [AppInfo] {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/mdfind")
        p.arguments = ["kMDItemContentType == 'com.apple.application-bundle'"]
        let pipe = Pipe()
        p.standardOutput = pipe
        p.standardError = FileHandle.nullDevice
        guard (try? p.run()) != nil else { return [] }
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        let paths = String(decoding: data, as: UTF8.self).split(separator: "\n").map(String.init)
        return paths
            .filter { !$0.contains("/.Trash/") && !$0.contains("/.Trashes/") }
            .compactMap { readApp(at: URL(fileURLWithPath: $0)) }
    }

    /// Names of command-line tools on the usual PATH folders.
    public static func commandLineTools(layout: Layout) -> [String] {
        let dirs = ["/usr/local/bin", "/opt/homebrew/bin", layout.home.path + "/.local/bin",
                    layout.home.path + "/bin", layout.home.path + "/.cargo/bin", layout.home.path + "/.bun/bin"]
        return dirs.flatMap { (try? FileManager.default.contentsOfDirectory(atPath: $0)) ?? [] }
    }
}

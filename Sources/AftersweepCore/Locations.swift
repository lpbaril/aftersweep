import Foundation

/// A Library folder where apps leave things, with the label shown in the app.
public struct LibraryLocation: Sendable {
    public let url: URL
    public let kind: String
    public let requiresAdmin: Bool
    /// Look one level deeper inside vendor folders (e.g. Application Support/Adobe/<app>).
    public let searchVendorFolders: Bool
}

public extension Layout {
    var appDataLocations: [LibraryLocation] {
        func u(_ p: String, _ k: String, deep: Bool = false) -> LibraryLocation {
            LibraryLocation(url: user(p), kind: k, requiresAdmin: false, searchVendorFolders: deep)
        }
        func s(_ p: String, _ k: String, deep: Bool = false) -> LibraryLocation {
            LibraryLocation(url: system(p), kind: k, requiresAdmin: true, searchVendorFolders: deep)
        }
        return [
            u("Application Support", "Application Support", deep: true),
            u("Caches", "Cache", deep: true),
            u("Containers", "Sandbox container"),
            u("Group Containers", "Shared container"),
            u("Preferences", "Preferences"),
            u("Preferences/ByHost", "Preferences"),
            u("Saved Application State", "Saved window state"),
            u("HTTPStorages", "Web storage"),
            u("WebKit", "Web data"),
            u("Cookies", "Cookies"),
            u("Logs", "Logs", deep: true),
            u("LaunchAgents", "Launch agent (runs at login)"),
            u("Application Scripts", "App scripts"),
            u("Internet Plug-Ins", "Browser plug-in"),
            u("PreferencePanes", "Settings pane"),
            u("Services", "Service"),
            u("QuickLook", "Quick Look plug-in"),
            u("Audio/Plug-Ins/Components", "Audio plug-in"),
            u("Audio/Plug-Ins/VST", "Audio plug-in"),
            u("Audio/Plug-Ins/VST3", "Audio plug-in"),
            s("Application Support", "Application Support (all users)", deep: true),
            s("Caches", "Cache (all users)"),
            s("Preferences", "Preferences (all users)"),
            s("LaunchAgents", "Launch agent (all users)"),
            s("LaunchDaemons", "Background service"),
            s("PrivilegedHelperTools", "Privileged helper"),
            s("Logs", "Logs (all users)", deep: true),
            s("Internet Plug-Ins", "Browser plug-in"),
            s("PreferencePanes", "Settings pane"),
            s("Audio/Plug-Ins/Components", "Audio plug-in"),
            s("Audio/Plug-Ins/HAL", "Audio driver"),
            s("Audio/Plug-Ins/VST", "Audio plug-in"),
            s("Audio/Plug-Ins/VST3", "Audio plug-in"),
        ]
    }
}

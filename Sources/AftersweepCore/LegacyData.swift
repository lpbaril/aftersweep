import Foundation

/// Aftersweep was called MacSweep before it was published. Its data moves to the new folder once, and the old
/// folder becomes a link to the new one, so recovery commands recorded in the history and agents pointed at the
/// old path keep working.
public enum LegacyData {
    public static let previousName = "MacSweep"
    public static let previousBundleID = "local.macsweep.app"

    /// Moves `legacySupportFolder` to `supportFolder` and leaves a relative link in its place. Does nothing unless
    /// the old path is a real folder (not a link this already left) and nothing exists at the new path.
    @discardableResult
    public static func migrateFolder(_ layout: Layout, fm: FileManager = .default) -> Bool {
        let old = layout.legacySupportFolder, new = layout.supportFolder
        guard (try? fm.attributesOfItem(atPath: old.path))?[.type] as? FileAttributeType == .typeDirectory,
              (try? fm.attributesOfItem(atPath: new.path)) == nil else { return false }
        do {
            try fm.moveItem(at: old, to: new)
        } catch {
            NSLog("Aftersweep: could not move \(old.path) to \(new.path): \(error)")
            return false
        }
        do {
            try fm.createSymbolicLink(atPath: old.path, withDestinationPath: new.lastPathComponent)
        } catch {
            NSLog("Aftersweep: moved data to \(new.path) but could not link the old folder: \(error)")
        }
        return true
    }

    /// Copies `keys` from the old app's settings when the new app has no value for them yet.
    public static func migrateSettings(keys: [String], to defaults: UserDefaults = .standard,
                                       from old: UserDefaults? = UserDefaults(suiteName: previousBundleID)) {
        guard let old else { return }
        for key in keys where defaults.object(forKey: key) == nil {
            if let value = old.object(forKey: key) { defaults.set(value, forKey: key) }
        }
    }
}

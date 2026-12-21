import Foundation

/// Where a published build looks for updates: the feed (`SUFeedURL`) and the Sparkle public key that signs
/// each update (`SUPublicEDKey`), as `build.sh` writes them into `Info.plist`. Builds made without them (local
/// builds and CI) have neither, and then don't check for updates at all.
public struct UpdateConfiguration: Equatable, Sendable {
    public let feedURL: URL
    /// As written in Info.plist, whitespace trimmed: base64 of a 32-byte ed25519 public key.
    public let publicEDKey: String

    /// nil unless both keys are present and valid: an `https` feed URL with a host (or, for test builds only, an
    /// `http` feed on this Mac: host `127.0.0.1` or `localhost`), and a key that is base64 for exactly 32 bytes.
    public init?(infoDictionary: [String: Any]?) {
        guard let feed = infoDictionary?["SUFeedURL"] as? String,
              let url = URL(string: feed),
              let host = url.host, !host.isEmpty,
              let scheme = url.scheme?.lowercased(),
              scheme == "https" || (scheme == "http" && ["127.0.0.1", "localhost"].contains(host.lowercased())),
              let rawKey = infoDictionary?["SUPublicEDKey"] as? String
        else { return nil }
        let key = rawKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let bytes = Data(base64Encoded: key), bytes.count == 32 else { return nil }
        feedURL = url
        publicEDKey = key
    }
}

/// Holds back the relaunch that installs an update while Aftersweep is busy (removing, uninstalling, waiting on
/// the administrator prompt), so an update never interrupts that work.
@MainActor public final class UpdateGate {
    /// Jobs can overlap (Empty Trash while a removal waits on the administrator prompt), so they are counted.
    private var running = 0
    private var pending: [@MainActor () -> Void] = []

    public init() {}

    public var isBusy: Bool { running > 0 }

    public func beginWork() {
        running += 1
    }

    /// When the last running job ends, every postponed relaunch runs once, in the order they were asked for.
    public func endWork() {
        running = max(0, running - 1)
        guard running == 0, !pending.isEmpty else { return }
        let run = pending
        pending = []
        for proceed in run { proceed() }
    }

    /// true = postponed: `proceed` runs once, on the main actor, when the app stops being busy.
    /// false = not busy: the caller relaunches now and `proceed` is never stored.
    public func shouldPostponeRelaunch(_ proceed: @escaping @MainActor () -> Void) -> Bool {
        guard isBusy else { return false }
        pending.append(proceed)
        return true
    }
}

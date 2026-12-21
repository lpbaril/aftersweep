import AftersweepCore
import AppKit
import Observation
import Sparkle

/// In-app updates through Sparkle. Only a build with an update configuration (a published release) creates an
/// updater; other builds never contact the network and say so when asked to check.
@MainActor @Observable
final class UpdaterModel {
    @ObservationIgnored private let controller: SPUStandardUpdaterController?
    @ObservationIgnored private let delegate: UpdaterDelegate
    @ObservationIgnored private var observations: [NSKeyValueObservation] = []

    var isAvailable: Bool { controller != nil }
    private(set) var canCheckForUpdates = false
    /// Sparkle's own setting. Turning it on also answers Sparkle's "check automatically?" question.
    var automaticallyChecksForUpdates = false {
        didSet {
            guard let updater = controller?.updater else {
                if automaticallyChecksForUpdates { automaticallyChecksForUpdates = false }
                return
            }
            if updater.automaticallyChecksForUpdates != automaticallyChecksForUpdates {
                updater.automaticallyChecksForUpdates = automaticallyChecksForUpdates
            }
        }
    }

    init(configuration: UpdateConfiguration?, gate: UpdateGate) {
        delegate = UpdaterDelegate(gate: gate)
        guard configuration != nil else {
            controller = nil
            return
        }
        let controller = SPUStandardUpdaterController(startingUpdater: true, updaterDelegate: delegate,
                                                      userDriverDelegate: nil)
        self.controller = controller
        let updater = controller.updater
        canCheckForUpdates = updater.canCheckForUpdates
        automaticallyChecksForUpdates = updater.automaticallyChecksForUpdates
        observations = [
            updater.observe(\.canCheckForUpdates, options: [.new]) { [weak self] updater, _ in
                let value = updater.canCheckForUpdates
                Task { @MainActor in self?.canCheckForUpdates = value }
            },
            updater.observe(\.automaticallyChecksForUpdates, options: [.new]) { [weak self] updater, _ in
                let value = updater.automaticallyChecksForUpdates
                Task { @MainActor in
                    if self?.automaticallyChecksForUpdates != value { self?.automaticallyChecksForUpdates = value }
                }
            },
        ]
    }

    func checkForUpdates() {
        guard let controller else {
            let alert = NSAlert()
            alert.messageText = "Updates aren't available in this copy"
            alert.informativeText = "This copy of Aftersweep was built on this Mac. Only published releases check for updates."
            alert.addButton(withTitle: "OK")
            alert.runModal()
            return
        }
        controller.checkForUpdates(nil)
    }
}

/// Holds back the relaunch that installs an update while Aftersweep is busy.
private final class UpdaterDelegate: NSObject, SPUUpdaterDelegate {
    private let gate: UpdateGate

    init(gate: UpdateGate) {
        self.gate = gate
    }

    // Sparkle calls this on the main thread.
    func updater(_ updater: SPUUpdater, shouldPostponeRelaunchForUpdate item: SUAppcastItem,
                 untilInvokingBlock installHandler: @escaping () -> Void) -> Bool {
        MainActor.assumeIsolated {
            gate.shouldPostponeRelaunch { installHandler() }
        }
    }
}

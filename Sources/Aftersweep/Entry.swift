import Foundation
import AftersweepCore

/// Aftersweep normally opens its window. Run as `Aftersweep --agent-trash …` it is the `aftersweep-trash`
/// helper that AI agents use (same safety rules and history as the app), then exits.
@main
enum Entry {
    static func main() {
        let args = Array(CommandLine.arguments.dropFirst())
        // The helper's usage needs no data: answer it before anything is read or moved, so it is safe to run
        // anywhere (CI uses it to check that the built app still starts as the helper).
        if args.first == "--agent-trash", args.dropFirst().contains(where: { $0 == "--help" || $0 == "-h" }) {
            print(AgentTrashCommand.usage)
            exit(0)
        }
        // Before anything reads the history: bring over data and settings from when the app was called MacSweep.
        LegacyData.migrateFolder(Layout.live)
        LegacyData.migrateSettings(keys: ["agentKind"])
        if args.first == "--agent-trash" {
            let layout = Layout.live
            // Agent leftovers outside the usual allow-list are accepted only when the detector, run again now,
            // verifies them (and they pass every deny rule first).
            let detector = AgentLeftoverDetector(layout: layout)
            var policy = SafetyPolicy(layout: layout)
            policy.additionallyAllowed = LeftoverRemoval.verifier(detector: detector)
            let command = AgentTrashCommand(layout: layout, policy: policy, detector: detector)
            let (status, output) = command.run(Array(args.dropFirst()))
            print(output)
            exit(status)
        }
        AftersweepApp.main()
    }
}

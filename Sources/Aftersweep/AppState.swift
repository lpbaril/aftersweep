import AppKit
import AftersweepCore
import Observation

enum Pane: String, CaseIterable, Identifiable {
    case overview, uninstaller, leftovers, cleanup, agentLeftovers
    var id: String { rawValue }
    var title: String {
        switch self {
        case .overview: "Overview"
        case .uninstaller: "Uninstall Apps"
        case .leftovers: "Leftovers"
        case .cleanup: "Cleanup"
        case .agentLeftovers: "Agent Leftovers"
        }
    }
    var icon: String {
        switch self {
        case .overview: "gauge.with.dots.needle.33percent"
        case .uninstaller: "xmark.app"
        case .leftovers: "shippingbox"
        case .cleanup: "wind"
        case .agentLeftovers: "arrow.triangle.branch"
        }
    }
}

struct DiskInfo {
    let total: Int64
    let free: Int64
    var used: Int64 { total - free }
    var fraction: Double { total > 0 ? Double(used) / Double(total) : 0 }
}

/// A finished removal, shown as a banner.
struct Outcome: Identifiable {
    let id = UUID()
    let message: String
    let isError: Bool
}

@MainActor @Observable
final class AppState {
    let layout = Layout.live
    let policy: SafetyPolicy
    var pane: Pane = .overview

    var disk: DiskInfo?
    var hasFullDiskAccess = false
    var trashSize: Int64?
    var outcome: Outcome?
    /// Removing, uninstalling or waiting on the administrator prompt. An update never relaunches the app meanwhile.
    var busy: Bool { workCount > 0 }
    private var workCount = 0
    @ObservationIgnored let updateGate = UpdateGate()

    private func beginWork() {
        workCount += 1
        updateGate.beginWork()
    }

    private func endWork() {
        workCount -= 1
        updateGate.endWork()
    }

    // Uninstaller
    var apps: [AppInfo] = []
    var selectedAppID: String?
    var footprint: [FoundItem] = []
    var footprintSelection = Set<String>()
    var scanningFootprint = false

    // Leftovers
    var leftovers: [LeftoverGroup] = []
    var leftoverSelection = Set<String>()
    var scanningLeftovers = false
    var leftoversScanned = false

    // Cleanup
    var cleanup: [CleanupCategory] = []
    var cleanupSelection = Set<String>()
    var scanningCleanup = false
    var cleanupScanned = false

    // Agent leftovers (read-only: nothing here removes anything)
    var agentLeftovers: AgentLeftoverScan?
    var scanningAgentLeftovers = false
    /// True while authors are still being looked up in the background.
    var lookingUpAuthors = false
    /// Set when an agent was opened from the Agent Leftovers section, so only then does it rescan on return.
    var agentLeftoversUsed = false
    private var agentLeftoversGeneration = 0
    private var agentLeftoversTask: Task<Void, Never>?

    // Agent helper
    var agents: [InstalledAgent] = []
    var agentKind: AgentKind? {
        didSet { UserDefaults.standard.set(agentKind?.rawValue, forKey: "agentKind") }
    }
    /// Set when an agent was opened, so Aftersweep rescans when the user comes back.
    var pendingAgentSession = false

    var history: CleanupHistory { CleanupHistory(folder: layout.historyFolder) }

    init() {
        policy = SafetyPolicy(layout: layout)
        refreshStatus()
        loadApps()
        loadAgents()
    }

    var remover: Remover { Remover(layout: layout, policy: policy) }

    // MARK: Status

    func refreshStatus() {
        let home = URL(fileURLWithPath: NSHomeDirectory())
        if let v = try? home.resourceValues(forKeys: [.volumeTotalCapacityKey, .volumeAvailableCapacityForImportantUsageKey]),
           let total = v.volumeTotalCapacity, let free = v.volumeAvailableCapacityForImportantUsage {
            disk = DiskInfo(total: Int64(total), free: free)
        }
        hasFullDiskAccess = Self.checkFullDiskAccess()
        let remover = self.remover, history = self.history
        Task.detached {
            try? history.reconcile()
            let size = remover.trashSize()
            await MainActor.run { self.trashSize = size }
        }
    }

    static func checkFullDiskAccess() -> Bool {
        if FileHandle(forReadingAtPath: "/Library/Application Support/com.apple.TCC/TCC.db") != nil { return true }
        let safari = NSHomeDirectory() + "/Library/Safari"
        return (try? FileManager.default.contentsOfDirectory(atPath: safari)) != nil
    }

    func openFullDiskAccessSettings() {
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")!)
    }

    // MARK: Uninstaller

    func loadApps() {
        let layout = self.layout
        Task.detached {
            let me = Bundle.main.bundlePath
            let list = AppCatalog.installedApps(layout: layout).filter { $0.isRemovable && $0.url.path != me }
            await MainActor.run { self.apps = list }
        }
    }

    var selectedApp: AppInfo? { apps.first { $0.id == selectedAppID } }

    func scanFootprint() {
        guard let app = selectedApp else { footprint = []; return }
        scanningFootprint = true
        footprint = []
        let scanner = FootprintScanner(layout: layout, policy: policy)
        let others = apps
        Task.detached {
            let items = scanner.scan(app: app, otherApps: others)
            await MainActor.run {
                guard self.selectedAppID == app.id else { return }
                self.footprint = items
                self.footprintSelection = Set(items.filter(\.preselected).map(\.id))
                self.scanningFootprint = false
            }
        }
    }

    func isRunning(_ app: AppInfo) -> Bool {
        guard let bid = app.bundleID else { return false }
        return !NSRunningApplication.runningApplications(withBundleIdentifier: bid).isEmpty
    }

    /// Asks the app to quit, waiting up to 10 seconds. Returns true once it is no longer running.
    func quit(_ app: AppInfo) async -> Bool {
        guard let bid = app.bundleID else { return true }
        let running = NSRunningApplication.runningApplications(withBundleIdentifier: bid)
        running.forEach { $0.terminate() }
        for _ in 0..<40 {
            if running.allSatisfy(\.isTerminated) { return true }
            try? await Task.sleep(for: .milliseconds(250))
        }
        return running.allSatisfy(\.isTerminated)
    }

    func uninstallSelectedApp() async {
        guard let app = selectedApp else { return }
        if isRunning(app), !(await quit(app)) {
            outcome = Outcome(message: "\(app.name) is still running. Quit it, then try again.", isError: true)
            return
        }
        let items = footprint.filter { footprintSelection.contains($0.id) }
        let owner = [app.name, app.version].compactMap { $0 }.joined(separator: " ") + (app.bundleID.map { " (\($0))" } ?? "")
        let result = await remove(items, owner: { _ in owner }, reason: { _ in "Uninstalled \(app.name)" },
                                  recovery: { item in
                                      item.url.path == app.url.path
                                          ? HistoryDescriber.putBack + ", or reinstall \(app.name)" + (app.version.map { " \($0)" } ?? "")
                                          : HistoryDescriber.putBack
                                  })
        if !result.removed.contains(where: { $0.url.path == app.url.path }) {
            // App bundle wasn't removed; keep it selected so the user sees what's left.
            scanFootprint()
        } else {
            selectedAppID = nil
            footprint = []
        }
        loadApps()
        report(result, verb: "Uninstalled \(app.name)")
    }

    // MARK: Leftovers

    func scanLeftovers() {
        scanningLeftovers = true
        let layout = self.layout, policy = self.policy
        Task.detached {
            let installed = AppCatalog.installedApps(layout: layout) + AppCatalog.spotlightApps()
            let tools = AppCatalog.commandLineTools(layout: layout)
            let groups = LeftoverScanner(layout: layout, policy: policy).scan(installed: installed, tools: tools)
            await MainActor.run {
                self.leftovers = groups
                self.leftoverSelection = Set(groups.flatMap(\.items).filter(\.preselected).map(\.id))
                self.scanningLeftovers = false
                self.leftoversScanned = true
            }
        }
    }

    func removeSelectedLeftovers() async {
        let items = leftovers.flatMap(\.items).filter { leftoverSelection.contains($0.id) }
        var groupOf: [String: LeftoverGroup] = [:]
        for g in leftovers { for i in g.items { groupOf[i.id] = g } }
        let result = await remove(items, owner: { groupOf[$0.id]?.title ?? $0.url.lastPathComponent }, reason: { item in
            let rel = groupOf[item.id]?.relation == .sameDeveloperInstalled
                ? "another app from the same developer was still installed" : "no installed app used it"
            return "Leftover from a deleted app (\(rel)), removed with Aftersweep's Leftovers scan"
        }, recovery: { _ in HistoryDescriber.putBack })
        let gone = Set(result.removed.map(\.id))
        leftovers = leftovers.compactMap { g in
            var g = g
            g.items.removeAll { gone.contains($0.id) }
            return g.items.isEmpty ? nil : g
        }
        leftoverSelection.subtract(gone)
        report(result, verb: "Removed leftovers")
    }

    // MARK: Cleanup

    func scanCleanup() {
        scanningCleanup = true
        let scanner = CleanupScanner(layout: layout, policy: policy)
        Task.detached {
            let cats = scanner.scan()
            await MainActor.run {
                self.cleanup = cats
                self.cleanupSelection = Set(cats.flatMap(\.items).filter(\.preselected).map(\.id))
                self.scanningCleanup = false
                self.cleanupScanned = true
            }
        }
    }

    func removeSelectedCleanup() async {
        let items = cleanup.flatMap(\.items).filter { cleanupSelection.contains($0.id) }
        var catOf: [String: CleanupCategory] = [:]
        for c in cleanup { for i in c.items { catOf[i.id] = c } }
        let result = await remove(items, owner: { $0.kind }, reason: { item in
            "Cleanup: \(catOf[item.id]?.title ?? "")" + (item.note.map { " — \($0)" } ?? "")
        }, recovery: { item in
            switch catOf[item.id]?.id {
            case "caches", "logs", "dev", "toolcache": "Rebuilt automatically when needed. " + HistoryDescriber.putBack
            case "models": "Download the model again from \(item.kind), or " + HistoryDescriber.putBack.lowercased()
            default: HistoryDescriber.putBack
            }
        })
        let gone = Set(result.removed.map(\.id))
        cleanup = cleanup.map { c in var c = c; c.items.removeAll { gone.contains($0.id) }; return c }
        cleanupSelection.subtract(gone)
        report(result, verb: "Cleaned up")
    }

    // MARK: Agent leftovers

    /// Scans off the main actor, shows the groups at once, then fills in authors one item at a time.
    func scanAgentLeftovers() {
        agentLeftoversTask?.cancel()
        agentLeftoversGeneration += 1
        let generation = agentLeftoversGeneration
        scanningAgentLeftovers = true
        lookingUpAuthors = false
        let layout = self.layout
        agentLeftoversTask = Task.detached(priority: .userInitiated) {
            let scan = AgentLeftoverDetector(layout: layout).scan()
            if Task.isCancelled { return }
            await MainActor.run {
                guard generation == self.agentLeftoversGeneration else { return }
                self.agentLeftovers = scan
                self.scanningAgentLeftovers = false
                self.lookingUpAuthors = true
            }
            let finder = LeftoverAuthorFinder(sources: .live(home: layout.home))
            for item in scan.groups.flatMap(\.items) {
                if Task.isCancelled { return }
                let author = finder.author(for: item)
                if Task.isCancelled { return }
                await MainActor.run {
                    guard generation == self.agentLeftoversGeneration else { return }
                    self.setAuthor(author, forItemAt: item.id)
                }
            }
            await MainActor.run {
                if generation == self.agentLeftoversGeneration { self.lookingUpAuthors = false }
            }
        }
    }

    private func setAuthor(_ author: LeftoverAuthor?, forItemAt id: String) {
        guard let author, var scan = agentLeftovers else { return }
        scan.groups = scan.groups.map { g in
            guard g.items.contains(where: { $0.id == id }) else { return g }
            let items = g.items.map { i -> AgentLeftover in
                guard i.id == id, i.author == nil else { return i }
                var i = i
                i.author = author
                return i
            }
            return AgentLeftoverGroup(title: g.title, project: g.project, items: items)
        }
        agentLeftovers = scan
    }

    /// Agents a leftover review may open: only those whose launch has a confirmed approval gate
    /// (Claude Code, Codex and Gemini CLI in strict mode). OpenCode and Cursor Agent are left out.
    static let reviewAgentKinds: [AgentKind] = [.claude, .codex, .gemini]
    var reviewAgents: [InstalledAgent] { agents.filter { Self.reviewAgentKinds.contains($0.kind) } }

    /// The agent Aftersweep suggests for a group: whoever authored most of it, else the one chosen in Settings.
    func suggestedAgent(for group: AgentLeftoverGroup) -> InstalledAgent? {
        let installed = reviewAgents
        let fallback = agentKind.flatMap { k in installed.contains { $0.kind == k } ? k : nil } ?? .claude
        return group.suggestedAgent(installed: installed, fallback: fallback) ?? installed.first
    }

    private func currentGroup(id: String) -> AgentLeftoverGroup? { agentLeftovers?.groups.first { $0.id == id } }

    /// Leftover reviews get a generic title: folder and project names are agent-made (see `AgentBrief.reviewHeading`).
    private func reviewRequest(title: String, items: [AgentLeftover], project: URL?) -> AgentRequest {
        AgentRequest(title: title, purpose: .leftoverReview, items: [], leftovers: items,
                     workingDirectory: project ?? layout.home)
    }

    /// Opens a briefed review session in Terminal. The agent proposes; the user approves; nothing is removed here.
    /// The group is re-read by id, so authors found since the click was drawn are included.
    func reviewAgentLeftovers(_ group: AgentLeftoverGroup, agent: InstalledAgent) {
        guard !lookingUpAuthors, reviewAgents.contains(agent) else { return }
        let current = currentGroup(id: group.id) ?? group
        let request = reviewRequest(title: AgentBrief.reviewHeading, items: current.items, project: current.project)
        if askAgent(request, agent: agent) { agentLeftoversUsed = true }
    }

    /// Per-item review: a one-item leftover review.
    func askAboutAgentLeftover(_ item: AgentLeftover) {
        guard !lookingUpAuthors else { return }
        let current = agentLeftovers?.groups.flatMap(\.items).first { $0.id == item.id } ?? item
        let one = AgentLeftoverGroup(title: current.url.lastPathComponent, project: current.project, items: [current])
        guard let agent = suggestedAgent(for: one) else { return }
        let request = reviewRequest(title: AgentBrief.reviewHeading, items: [current], project: current.project)
        if askAgent(request, agent: agent) { agentLeftoversUsed = true }
    }

    /// Reopens the conversation that created an item (no prompt is sent).
    func openConversation(_ item: AgentLeftover) {
        guard let author = item.author else { return }
        do {
            let launch = try AgentLauncher.prepareOpenConversation(author, in: item.project ?? layout.home, layout: layout)
            openInTerminal(launch)
            agentLeftoversUsed = true
            pendingAgentSession = true
        } catch {
            outcome = Outcome(message: "Couldn't open the conversation: \(error.localizedDescription)", isError: true)
        }
    }

    // MARK: Removal

    /// Moves items to the Trash and records each one in the cleanup history.
    private func remove(_ items: [FoundItem], owner: (FoundItem) -> String, reason: (FoundItem) -> String,
                        recovery: (FoundItem) -> String) async -> RemovalResult {
        beginWork()
        defer { endWork() }
        let remover = self.remover
        let result = await Task.detached { remover.moveToTrash(items) }.value
        let entries = HistoryDescriber.entries(for: result, owner: owner, reason: reason, recovery: recovery,
                                               removedBy: "Aftersweep")
        do {
            try history.append(entries)
        } catch {
            NSLog("Aftersweep: could not write cleanup history: \(error)")
        }
        refreshStatus()
        return result
    }

    private func report(_ r: RemovalResult, verb: String) {
        let size = r.freedBytes.formattedSize
        var msg = "\(verb): \(r.removed.count) item\(r.removed.count == 1 ? "" : "s") (\(size)) moved to the Trash."
        if !r.failed.isEmpty {
            msg += " \(r.failed.count) couldn't be removed"
            msg += r.cancelled ? " (administrator password not given)." : "."
        } else {
            msg += " Empty the Trash to free the space."
        }
        outcome = Outcome(message: msg, isError: !r.failed.isEmpty && r.removed.isEmpty)
    }

    func emptyTrash() async {
        beginWork()
        let remover = self.remover
        let history = self.history
        let r = await Task.detached { let r = remover.emptyTrash(); try? history.reconcile(); return r }.value
        endWork()
        refreshStatus()
        if r.cancelled {
            outcome = Outcome(message: "Some items in the Trash need your administrator password to delete.", isError: true)
        } else if r.failures > 0 {
            outcome = Outcome(message: "Freed \(r.freed.formattedSize). \(r.failures) item(s) couldn't be deleted.", isError: true)
        } else {
            outcome = Outcome(message: "Trash emptied — \(r.freed.formattedSize) freed.", isError: false)
        }
    }
}

extension Int64 {
    var formattedSize: String { ByteCountFormatter.string(fromByteCount: self, countStyle: .file) }
}

extension URL {
    var tildePath: String {
        let home = NSHomeDirectory()
        return path.hasPrefix(home + "/") ? "~" + path.dropFirst(home.count) : path
    }
}

import AppKit
import AftersweepCore
import SwiftUI

extension AppState {
    func loadAgents() {
        let home = layout.home, folder = layout.agentFolder
        Task.detached {
            AgentLauncher.removeOldLaunchScripts(in: folder)
            let found = AgentCatalog.installed(searchDirs: AgentCatalog.searchDirs(home: home))
            await MainActor.run {
                self.agents = found
                let saved = UserDefaults.standard.string(forKey: "agentKind").flatMap(AgentKind.init(rawValue:))
                if let saved, found.contains(where: { $0.kind == saved }) {
                    self.agentKind = saved
                } else {
                    self.agentKind = found.first { $0.kind == .claude }?.kind ?? found.first?.kind
                }
            }
        }
    }

    var selectedAgent: InstalledAgent? { agents.first { $0.kind == agentKind } ?? agents.first }

    /// Writes the brief and opens the chosen agent in Terminal.
    @discardableResult
    func askAgent(_ request: AgentRequest, agent chosen: InstalledAgent? = nil) -> Bool {
        guard let agent = chosen ?? selectedAgent else {
            outcome = Outcome(message: "No AI agent command-line tool found (Claude Code, Codex, Gemini CLI, OpenCode or Cursor Agent).",
                              isError: true)
            return false
        }
        do {
            let exe = Bundle.main.executableURL ?? URL(fileURLWithPath: "/Applications/Aftersweep.app/Contents/MacOS/Aftersweep")
            let launch = try AgentLauncher.prepare(request, agent: agent, layout: layout, appExecutable: exe)
            openInTerminal(launch)
            pendingAgentSession = true
            return true
        } catch {
            outcome = Outcome(message: "Couldn't prepare the agent: \(error.localizedDescription)", isError: true)
            return false
        }
    }

    /// Opens a launch script in Terminal (the only way Aftersweep starts an agent).
    func openInTerminal(_ launch: URL) {
        let terminal = URL(fileURLWithPath: "/System/Applications/Utilities/Terminal.app")
        NSWorkspace.shared.open([launch], withApplicationAt: terminal, configuration: NSWorkspace.OpenConfiguration()) { _, error in
            guard let error else { return }
            Task { @MainActor in
                self.outcome = Outcome(message: "Couldn't open Terminal: \(error.localizedDescription)", isError: true)
            }
        }
    }

    /// Called when Aftersweep becomes active again: after an agent session, refresh what's on screen.
    func refreshAfterAgentSession() {
        guard pendingAgentSession else { return }
        pendingAgentSession = false
        if agentLeftoversUsed {
            agentLeftoversUsed = false
            scanAgentLeftovers()
        }
        if leftoversScanned { scanLeftovers() }
        if cleanupScanned { scanCleanup() }
        loadApps()
        if selectedAppID != nil { scanFootprint() }
    }

    // MARK: Building requests

    private func context(for key: String) -> (apps: [String], processes: [String]) {
        let k = Matcher.normalize(key)
        guard k.count >= 3 else { return ([], []) }
        let apps = apps.filter {
            Matcher.normalize($0.name).contains(k) || ($0.bundleID.map { Matcher.normalize($0).contains(k) } ?? false)
        }.map { [$0.name, $0.version].compactMap { $0 }.joined(separator: " ") }
        let procs = NSWorkspace.shared.runningApplications.compactMap { app -> String? in
            let name = app.localizedName ?? ""
            let id = app.bundleIdentifier ?? ""
            return Matcher.normalize(name).contains(k) || Matcher.normalize(id).contains(k) ? name : nil
        }
        return (Array(Set(apps)).sorted(), Array(Set(procs)).sorted())
    }

    func request(for group: LeftoverGroup) -> AgentRequest {
        var flags: [String] = []
        flags.append(group.relation == .sameDeveloperInstalled
                     ? "another app from the same developer is still installed"
                     : "no installed app seems to use it")
        if group.recentlyActive { flags.append("it changed in the last two weeks, so it may still be in use") }
        let ctx = context(for: group.id)
        return AgentRequest(title: "Leftovers of “\(group.title)”", purpose: .decide, items: group.items, flags: flags,
                            relatedApps: ctx.apps, runningProcesses: ctx.processes)
    }

    func request(for item: FoundItem) -> AgentRequest {
        let ctx = context(for: Matcher.groupKey(item.url.lastPathComponent))
        return AgentRequest(title: item.url.lastPathComponent, purpose: .decide, items: [item],
                            flags: item.note.map { [$0] } ?? [], relatedApps: ctx.apps, runningProcesses: ctx.processes)
    }

    func request(for category: CleanupCategory) -> AgentRequest {
        if category.id == "docker" {
            return AgentRequest(title: "Docker disk space", purpose: .dockerCleanup, items: [],
                                flags: ["Docker keeps everything in one disk image Aftersweep can't safely clean"],
                                relatedApps: context(for: "docker").apps, runningProcesses: context(for: "docker").processes,
                                extra: category.advisory)
        }
        return AgentRequest(title: category.title, purpose: .decide, items: category.items,
                            flags: ["Aftersweep doesn't pre-select these: only I know which ones I still use"])
    }
}

/// "Ask an Agent…" button; disabled when no agent CLI is installed.
struct AskAgentButton: View {
    @Environment(AppState.self) private var state
    var title = "Ask an Agent…"
    let request: () -> AgentRequest

    var body: some View {
        Button { state.askAgent(request()) } label: {
            Label(title, systemImage: "terminal")
        }
        .disabled(state.agents.isEmpty)
        .help(state.agents.isEmpty
              ? "No AI agent command-line tool found"
              : "Opens \(state.selectedAgent?.kind.displayName ?? "an agent") in Terminal with what Aftersweep found")
    }
}

struct SettingsView: View {
    @Environment(AppState.self) private var state
    @Environment(UpdaterModel.self) private var updater

    var body: some View {
        @Bindable var state = state
        Form {
            Section("AI agent") {
                if state.agents.isEmpty {
                    Text("No agent command-line tool found. Install Claude Code, Codex, Gemini CLI, OpenCode or Cursor Agent.")
                        .foregroundStyle(.secondary)
                } else {
                    Picker("Open with", selection: $state.agentKind) {
                        ForEach(state.agents) { a in
                            Text(a.kind.displayName).tag(Optional(a.kind))
                        }
                    }
                    if let a = state.selectedAgent {
                        Text(a.kind.usesSettingsFile
                             ? "Aftersweep gives Claude Code a settings file that lists common delete commands and asks before every command. That is a speed bump, not a sandbox: read each command before approving it."
                             : "Rules are given as instructions only: \(a.kind.displayName) is asked to use Aftersweep's Trash-first helper, but Aftersweep can't block other delete commands. Read each command before approving it.")
                            .font(.callout).foregroundStyle(a.kind.usesSettingsFile ? Color.secondary : Color.orange)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        Text("Leftover reviews start other agents in their strict mode")
                            .font(.callout).foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        LabeledContent("Command", value: a.executable.path).font(.caption)
                    }
                }
            }
            Section("Cleanup history") {
                Text("Every removal (by Aftersweep or an agent) is recorded with what it belonged to, why it was removed and how to get it back. To let any AI agent use it, point it at this folder.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                LabeledContent("Folder", value: state.layout.historyFolder.tildePath).textSelection(.enabled)
                HStack {
                    Button("Open History") {
                        let md = state.history.markdownURL
                        if FileManager.default.fileExists(atPath: md.path) { NSWorkspace.shared.open(md) }
                    }
                    .disabled(!FileManager.default.fileExists(atPath: state.history.markdownURL.path))
                    Button("Show in Finder") {
                        try? FileManager.default.createDirectory(at: state.layout.historyFolder, withIntermediateDirectories: true)
                        NSWorkspace.shared.activateFileViewerSelecting([state.layout.historyFolder])
                    }
                    Button("Copy Path") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(state.layout.historyFolder.path, forType: .string)
                    }
                }
            }
            Section("Updates") {
                @Bindable var updater = updater
                Toggle("Check for updates automatically", isOn: $updater.automaticallyChecksForUpdates)
                    .disabled(!updater.isAvailable)
                Text(updater.isAvailable
                     ? "When this is on, Aftersweep asks GitHub about once a day whether a new version is out."
                     : "Only published releases check for updates.")
                    .font(.callout).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .formStyle(.grouped)
        .frame(width: 520)
        .fixedSize(horizontal: false, vertical: true)
    }
}

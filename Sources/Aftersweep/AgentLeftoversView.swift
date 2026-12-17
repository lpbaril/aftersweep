import AppKit
import AftersweepCore
import SwiftUI

/// Worktrees, task folders and build output that AI agents left behind. Read-only: there is nothing to select and
/// nothing here removes anything. The only way forward is to open an agent, which proposes and asks the user.
struct AgentLeftoversView: View {
    @Environment(AppState.self) private var state

    var body: some View {
        if state.agentLeftovers == nil {
            ScanPrompt(title: "Find what AI agents left behind",
                       text: "Aftersweep looks for git worktrees, agent task folders and build output in idle projects. It only lists and measures them: nothing is selected or removed here. An agent you choose reviews each project with you.",
                       scanning: state.scanningAgentLeftovers) { state.scanAgentLeftovers() }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            VStack(spacing: 0) {
                HStack {
                    Text("Nothing here is selected or removed by Aftersweep. Use an agent to review a project, then approve what it proposes.")
                        .font(.caption).foregroundStyle(.secondary)
                        .lineLimit(2).frame(maxWidth: .infinity, alignment: .leading)
                    if state.lookingUpAuthors {
                        ProgressView().controlSize(.small)
                        Text("Finding authors…").font(.caption).foregroundStyle(.secondary)
                    }
                    Button { state.scanAgentLeftovers() } label: { Label("Rescan", systemImage: "arrow.clockwise") }
                        .disabled(state.scanningAgentLeftovers)
                }
                .padding(12)
                Divider()
                if state.scanningAgentLeftovers {
                    ProgressView("Scanning…").frame(maxHeight: .infinity)
                } else if let scan = state.agentLeftovers {
                    if scan.groups.isEmpty && scan.protected.isEmpty {
                        ContentUnavailableView("No agent leftovers found", systemImage: "checkmark.seal",
                                               description: Text("No worktrees, task folders or idle build output to review."))
                    } else {
                        List {
                            ForEach(scan.groups.sorted { $0.size != $1.size ? $0.size > $1.size : $0.id < $1.id }) { g in
                                AgentGroupSection(group: g)
                            }
                            if !scan.protected.isEmpty {
                                ProtectedSection(protected: scan.protected)
                            }
                        }
                    }
                }
            }
        }
    }
}

private struct AgentGroupSection: View {
    @Environment(AppState.self) private var state
    let group: AgentLeftoverGroup

    var body: some View {
        Section {
            ForEach(group.items.sorted { $0.size != $1.size ? $0.size > $1.size : $0.id < $1.id }) { item in
                AgentLeftoverRow(item: item, project: group.project)
            }
        } header: {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(group.title).font(.headline).lineLimit(1).truncationMode(.middle)
                    Text("\(group.size.formattedSize) · \(group.items.count) item\(group.items.count == 1 ? "" : "s")")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                reviewButton
            }
            .padding(.vertical, 4)
        }
    }

    @ViewBuilder private var reviewButton: some View {
        if let suggested = state.suggestedAgent(for: group) {
            HStack(spacing: 2) {
                Button("Ask \(suggested.kind.displayName) to Review…") {
                    state.reviewAgentLeftovers(group, agent: suggested)
                }
                .disabled(state.lookingUpAuthors)
                .help(state.lookingUpAuthors ? "Finding who made these…"
                      : "Opens \(suggested.kind.displayName) in Terminal in its strict mode; it asks before running commands, and removals go through Aftersweep's helper.")
                let others = state.reviewAgents.filter { $0.kind != suggested.kind }
                if !others.isEmpty {
                    Menu {
                        ForEach(others) { a in
                            Button(a.kind.displayName) { state.reviewAgentLeftovers(group, agent: a) }
                        }
                    } label: { Text("Other agents") }
                    .menuStyle(.borderlessButton).menuIndicator(.visible).fixedSize()
                    .disabled(state.lookingUpAuthors)
                    .help("Review with a different agent")
                }
            }
        } else {
            Button("Ask an Agent to Review…") {}
                .disabled(true)
                .help("No agent with an approval prompt found (Claude Code, Codex or Gemini CLI)")
        }
    }
}

private struct AgentLeftoverRow: View {
    @Environment(AppState.self) private var state
    let item: AgentLeftover
    let project: URL?

    private var location: String {
        guard let project, item.url.path.hasPrefix(project.path + "/") else { return item.url.tildePath }
        return String(item.url.path.dropFirst(project.path.count + 1))
    }

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(nsImage: NSWorkspace.shared.icon(forFile: item.url.path))
                .resizable().frame(width: 22, height: 22)
            VStack(alignment: .leading, spacing: 3) {
                Text(location).lineLimit(1).truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: 6) {
                    Text(branchText)
                    if let d = item.lastModified {
                        Text("· ") + Text(d, format: .dateTime.month(.abbreviated).day())
                    }
                    Text("· " + authorText)
                }
                .font(.caption).foregroundStyle(.secondary).lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: 6) {
                    if item.inUse { badge("in use", color: .orange) }
                    if !item.dirtyFiles.isEmpty {
                        badge("\(item.dirtyFiles.count) uncommitted", color: .orange)
                    }
                    if item.unpushedCommits > 0 {
                        badge("\(item.unpushedCommits) not on GitHub", color: .orange)
                    }
                    if item.hasStash { badge("has stash", color: .orange) }
                    if let problem = item.gitProblem {
                        Text("can't verify").font(.caption).padding(.horizontal, 5).padding(.vertical, 1)
                            .background(.quaternary, in: .capsule).foregroundStyle(.secondary)
                            .help(problem)
                    }
                }
            }
            Text(item.size.formattedSize).monospacedDigit()
        }
        .padding(.vertical, 3)
        .contentShape(.rect)
        .contextMenu {
            Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([item.url]) }
            Button("Copy Path") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(item.url.path, forType: .string)
            }
            Divider()
            Button("Open Original Conversation") { state.openConversation(item) }
                .disabled(item.author?.safeOpenCommand == nil)
            Button("Ask an Agent About This…") { state.askAboutAgentLeftover(item) }
                .disabled(state.reviewAgents.isEmpty || state.lookingUpAuthors)
                .help(state.lookingUpAuthors ? "Finding who made these…" : "Opens an agent in Terminal in its strict mode; it asks before running commands, and removals go through Aftersweep's helper.")
        }
    }

    private var branchText: String {
        if item.detached { return "detached" }
        return item.branch ?? item.kind.label
    }

    private var authorText: String {
        guard let a = item.author else { return state.lookingUpAuthors ? "looking for author…" : "no conversation found" }
        return a.conversationID != nil ? "\(a.agentName) conversation" : "\(a.agentName) (no conversation found)"
    }

    private func badge(_ text: String, color: Color) -> some View {
        Text(text).font(.caption).foregroundStyle(color)
    }
}

private struct ProtectedSection: View {
    let protected: [ProtectedData]

    var body: some View {
        Section {
            ForEach(protected, id: \.url) { p in
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: "lock.shield").foregroundStyle(.secondary)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(p.url.lastPathComponent).lineLimit(1).truncationMode(.middle)
                        Text("named in " + p.namedIn.joined(separator: ", "))
                            .font(.caption).foregroundStyle(.secondary).lineLimit(2)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Text(p.size.formattedSize).monospacedDigit().foregroundStyle(.secondary)
                }
                .contextMenu {
                    Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([p.url]) }
                    Button("Copy Path") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(p.url.path, forType: .string)
                    }
                }
            }
        } header: {
            HStack {
                Text("Project data, kept").font(.headline)
                Spacer()
                Text(protected.reduce(0) { $0 + $1.size }.formattedSize).foregroundStyle(.secondary).monospacedDigit()
            }
            .padding(.vertical, 4)
        }
    }
}

private extension AgentLeftover.Kind {
    var label: String {
        switch self {
        case .worktree, .orphanWorktree: "worktree"
        case .taskFolder: "task folder"
        case .taskClone: "task clone"
        case .regenerable: "build output"
        }
    }
}

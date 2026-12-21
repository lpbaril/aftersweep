import AftersweepCore
import SwiftUI

struct AftersweepApp: App {
    @State private var state: AppState
    @State private var updater: UpdaterModel

    init() {
        let state = AppState()
        _state = State(initialValue: state)
        _updater = State(initialValue: UpdaterModel(
            configuration: UpdateConfiguration(infoDictionary: Bundle.main.infoDictionary), gate: state.updateGate))
    }

    var body: some Scene {
        Window("Aftersweep", id: "main") {
            ContentView()
                .environment(state)
                .frame(minWidth: 980, minHeight: 640)
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                    state.refreshStatus()
                    state.refreshAfterAgentSession()
                }
        }
        .defaultSize(width: 1180, height: 760)
        .windowResizability(.contentMinSize)
        .commands {
            CommandGroup(after: .appInfo) {
                Button("Check for Updates…") { updater.checkForUpdates() }
                    .disabled(updater.isAvailable && !updater.canCheckForUpdates)
            }
        }

        Settings {
            SettingsView().environment(state).environment(updater)
        }
    }
}

struct ContentView: View {
    @Environment(AppState.self) private var state

    var body: some View {
        @Bindable var state = state
        NavigationSplitView {
            List(Pane.allCases, selection: Binding(get: { state.pane }, set: { if let p = $0 { state.pane = p } })) { pane in
                Label(pane.title, systemImage: pane.icon).tag(pane)
            }
            .navigationSplitViewColumnWidth(min: 190, ideal: 210)
            .safeAreaInset(edge: .bottom) { SidebarFooter().padding(12) }
        } detail: {
            VStack(spacing: 0) {
                if let o = state.outcome {
                    OutcomeBanner(outcome: o) { state.outcome = nil }
                }
                if !state.hasFullDiskAccess && state.pane != .overview {
                    FullDiskAccessStrip()
                }
                Group {
                    switch state.pane {
                    case .overview: OverviewView()
                    case .uninstaller: UninstallerView()
                    case .leftovers: LeftoversView()
                    case .cleanup: CleanupView()
                    case .agentLeftovers: AgentLeftoversView()
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .disabled(state.busy)
            .overlay {
                if state.busy {
                    ProgressView("Working…").padding(24).background(.regularMaterial, in: .rect(cornerRadius: 12))
                }
            }
        }
    }
}

struct SidebarFooter: View {
    @Environment(AppState.self) private var state
    @State private var confirmEmpty = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let d = state.disk {
                Text("\(d.free.formattedSize) free").font(.headline)
                ProgressView(value: d.fraction).tint(d.fraction > 0.9 ? .red : d.fraction > 0.75 ? .orange : .accentColor)
                Text("of \(d.total.formattedSize)").font(.caption).foregroundStyle(.secondary)
            }
            Divider().padding(.vertical, 2)
            HStack {
                Image(systemName: "trash")
                Text(state.trashSize.map { "Trash: \($0.formattedSize)" } ?? "Trash")
                    .font(.callout)
                Spacer()
            }
            Button("Empty Trash…") { confirmEmpty = true }
                .disabled(state.trashSize == 0)
                .confirmationDialog("Permanently delete everything in the Trash?", isPresented: $confirmEmpty) {
                    Button("Empty Trash", role: .destructive) { Task { await state.emptyTrash() } }
                } message: {
                    Text("This frees \(state.trashSize?.formattedSize ?? "the space") and can't be undone.")
                }
        }
    }
}

struct OutcomeBanner: View {
    let outcome: Outcome
    let dismiss: () -> Void
    @Environment(AppState.self) private var state

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: outcome.isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .foregroundStyle(outcome.isError ? .orange : .green)
            Text(outcome.message).lineLimit(3).frame(maxWidth: .infinity, alignment: .leading)
            Spacer()
            if !outcome.isError, (state.trashSize ?? 0) > 0 {
                Button("Empty Trash Now") { Task { await state.emptyTrash() } }
            }
            Button(action: dismiss) { Image(systemName: "xmark") }.buttonStyle(.borderless)
        }
        .padding(.horizontal, 16).padding(.vertical, 10)
        .background(outcome.isError ? Color.orange.opacity(0.12) : Color.green.opacity(0.12))
    }
}

struct FullDiskAccessStrip: View {
    @Environment(AppState.self) private var state
    var body: some View {
        HStack {
            Image(systemName: "lock.shield").foregroundStyle(.orange)
            Text("Without Full Disk Access some folders can't be scanned, so results may be incomplete.")
            Spacer()
            Button("Grant Access…") { state.openFullDiskAccessSettings() }
        }
        .font(.callout)
        .padding(.horizontal, 16).padding(.vertical, 8)
        .background(Color.orange.opacity(0.1))
    }
}

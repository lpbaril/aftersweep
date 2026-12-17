import AppKit
import AftersweepCore
import SwiftUI

struct UninstallerView: View {
    @Environment(AppState.self) private var state
    @State private var search = ""

    var filtered: [AppInfo] {
        search.isEmpty ? state.apps : state.apps.filter {
            $0.name.localizedCaseInsensitiveContains(search) || ($0.bundleID ?? "").localizedCaseInsensitiveContains(search)
        }
    }

    var body: some View {
        @Bindable var state = state
        HSplitView {
            VStack(spacing: 0) {
                TextField("Search apps", text: $search)
                    .textFieldStyle(.roundedBorder)
                    .padding(10)
                List(filtered, selection: $state.selectedAppID) { app in
                    HStack(spacing: 8) {
                        Image(nsImage: NSWorkspace.shared.icon(forFile: app.url.path)).resizable().frame(width: 24, height: 24)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(app.name).lineLimit(1)
                            if let v = app.version { Text(v).font(.caption).foregroundStyle(.secondary) }
                        }
                    }
                    .tag(app.id)
                }
                .overlay { if state.apps.isEmpty { ProgressView() } }
                Text("Tip: drop an app from Finder here").font(.caption).foregroundStyle(.secondary).padding(8)
            }
            .frame(minWidth: 230, idealWidth: 270, maxWidth: 340)
            .dropDestination(for: URL.self) { urls, _ in
                guard let url = urls.first(where: { $0.pathExtension == "app" }) else { return false }
                if let match = state.apps.first(where: { $0.url.path == url.path }) {
                    state.selectedAppID = match.id
                    return true
                }
                return false
            }

            Group {
                if let app = state.selectedApp {
                    AppDetail(app: app)
                } else {
                    ContentUnavailableView("Choose an app to uninstall", systemImage: "xmark.app",
                                           description: Text("Aftersweep finds the app plus everything it left in your Library folders."))
                }
            }
            .frame(minWidth: 520, maxWidth: .infinity, maxHeight: .infinity)
        }
        .onChange(of: state.selectedAppID) { state.scanFootprint() }
    }
}

struct AppDetail: View {
    @Environment(AppState.self) private var state
    let app: AppInfo

    var body: some View {
        @Bindable var state = state
        VStack(spacing: 0) {
            HStack(spacing: 14) {
                Image(nsImage: NSWorkspace.shared.icon(forFile: app.url.path)).resizable().frame(width: 56, height: 56)
                VStack(alignment: .leading, spacing: 3) {
                    Text(app.name).font(.title2.bold())
                    Text([app.version.map { "Version \($0)" }, app.bundleID].compactMap { $0 }.joined(separator: " · "))
                        .font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                    Text(app.url.deletingLastPathComponent().tildePath).font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                if state.isRunning(app) {
                    Label("Running — will be quit first", systemImage: "play.circle.fill")
                        .font(.callout).foregroundStyle(.orange)
                }
            }
            .padding(20)
            Divider()

            if state.scanningFootprint {
                ProgressView("Looking for \(app.name)'s files…").frame(maxHeight: .infinity)
            } else {
                List {
                    ForEach(state.footprint) { item in
                        ItemRow(item: item, selected: state.footprintSelection.contains(item.id)) {
                            state.footprintSelection.toggle(item.id)
                        }
                    }
                }
                ActionBar(items: state.footprint, selection: state.footprintSelection,
                          actionTitle: "Uninstall \(app.name)",
                          confirmTitle: "Uninstall \(app.name)?") {
                    await state.uninstallSelectedApp()
                }
            }
        }
    }
}

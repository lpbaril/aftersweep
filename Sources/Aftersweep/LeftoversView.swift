import AftersweepCore
import SwiftUI

struct LeftoversView: View {
    @Environment(AppState.self) private var state
    @State private var filter: Filter = .all
    @State private var hideSmall = true
    @State private var expanded = Set<String>()

    enum Filter: String, CaseIterable, Identifiable {
        case all = "All"
        case orphans = "No app installed"
        case sameDeveloper = "Same developer installed"
        var id: String { rawValue }
    }

    var groups: [LeftoverGroup] {
        state.leftovers.filter { g in
            switch filter {
            case .all: true
            case .orphans: g.relation == .orphan
            case .sameDeveloper: g.relation == .sameDeveloperInstalled
            }
        }
        .filter { !hideSmall || $0.total >= 1_000_000 }
    }

    var body: some View {
        @Bindable var state = state
        if !state.leftoversScanned {
            ScanPrompt(title: "Find leftovers from deleted apps",
                       text: "Aftersweep compares your Library folders with every app and command-line tool on this Mac and lists data nothing uses any more.",
                       scanning: state.scanningLeftovers) { state.scanLeftovers() }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            VStack(spacing: 0) {
                HStack {
                    Picker("Show", selection: $filter) {
                        ForEach(Filter.allCases) { Text($0.rawValue).tag($0) }
                    }
                    .pickerStyle(.segmented).frame(maxWidth: 420)
                    Toggle("Hide items under 1 MB", isOn: $hideSmall)
                    Spacer()
                    Button("Select None") { state.leftoverSelection.removeAll() }
                    Button { state.scanLeftovers() } label: { Label("Rescan", systemImage: "arrow.clockwise") }
                        .disabled(state.scanningLeftovers)
                }
                .padding(12)
                Text("Pre-selected: data from apps that are gone and that hasn't changed in two weeks. Check anything marked in orange before removing it.")
                    .font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 14).padding(.bottom, 8)
                Divider()
                if state.scanningLeftovers {
                    ProgressView("Scanning…").frame(maxHeight: .infinity)
                } else if groups.isEmpty {
                    ContentUnavailableView("No leftovers found", systemImage: "checkmark.seal",
                                           description: Text("Nothing here matches the current filter."))
                } else {
                    List {
                        ForEach(groups) { g in
                            let ids = g.items.map(\.id)
                            DisclosureGroup(isExpanded: Binding(get: { expanded.contains(g.id) },
                                                                set: { if $0 { expanded.insert(g.id) } else { expanded.remove(g.id) } })) {
                                ForEach(g.items) { item in
                                    ItemRow(item: item, selected: state.leftoverSelection.contains(item.id),
                                            askAgent: { state.askAgent(state.request(for: item)) }) {
                                        state.leftoverSelection.toggle(item.id)
                                    }
                                }
                            } label: {
                                HStack(spacing: 10) {
                                    CheckBox(state: state.leftoverSelection.checkState(ids)) {
                                        state.leftoverSelection.toggleAll(ids)
                                    }
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(g.title).font(.headline)
                                        HStack(spacing: 6) {
                                            Text("\(g.items.count) item\(g.items.count == 1 ? "" : "s")")
                                            if g.relation == .sameDeveloperInstalled {
                                                Text("· same developer has other apps installed").foregroundStyle(.orange)
                                            }
                                            if g.recentlyActive {
                                                Text("· changed recently — may still be in use").foregroundStyle(.orange)
                                            }
                                        }
                                        .font(.caption).foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    if g.relation == .sameDeveloperInstalled || g.recentlyActive {
                                        AskAgentButton { state.request(for: g) }
                                            .buttonStyle(.borderless).controlSize(.small)
                                    }
                                    Text(g.total.formattedSize).font(.headline).monospacedDigit()
                                }
                                .contextMenu {
                                    Button("Ask an Agent About This…") { state.askAgent(state.request(for: g)) }
                                        .disabled(state.agents.isEmpty)
                                }
                            }
                        }
                    }
                }
                ActionBar(items: state.leftovers.flatMap(\.items), selection: state.leftoverSelection,
                          actionTitle: "Remove Leftovers", confirmTitle: "Remove the selected leftovers?") {
                    await state.removeSelectedLeftovers()
                }
            }
        }
    }
}

import AftersweepCore
import SwiftUI

struct CleanupView: View {
    @Environment(AppState.self) private var state
    @State private var expanded = Set<String>()

    var body: some View {
        @Bindable var state = state
        if !state.cleanupScanned {
            ScanPrompt(title: "Clean up caches and junk",
                       text: "Caches, logs, developer files, old installers and AI models. Safe items are pre-selected; everything else is up to you.",
                       scanning: state.scanningCleanup) { state.scanCleanup() }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            VStack(spacing: 0) {
                HStack {
                    Text("Review each category. Open one to pick individual items.").foregroundStyle(.secondary)
                    Spacer()
                    Button("Select None") { state.cleanupSelection.removeAll() }
                    Button { state.scanCleanup() } label: { Label("Rescan", systemImage: "arrow.clockwise") }
                        .disabled(state.scanningCleanup)
                }
                .padding(12)
                Divider()
                if state.scanningCleanup {
                    ProgressView("Scanning…").frame(maxHeight: .infinity)
                } else {
                    List {
                        ForEach(state.cleanup) { cat in
                            categoryRow(cat)
                        }
                    }
                }
                ActionBar(items: state.cleanup.flatMap(\.items), selection: state.cleanupSelection,
                          actionTitle: "Clean Up", confirmTitle: "Move the selected items to the Trash?") {
                    await state.removeSelectedCleanup()
                }
            }
        }
    }

    @ViewBuilder
    func categoryRow(_ cat: CleanupCategory) -> some View {
        let ids = cat.items.map(\.id)
        let selectedSize = cat.items.filter { state.cleanupSelection.contains($0.id) }.reduce(Int64(0)) { $0 + $1.size }
        DisclosureGroup(isExpanded: Binding(get: { expanded.contains(cat.id) },
                                            set: { if $0 { expanded.insert(cat.id) } else { expanded.remove(cat.id) } })) {
            if let advisory = cat.advisory {
                VStack(alignment: .leading, spacing: 8) {
                    Text(advisory).font(.callout).textSelection(.enabled)
                    AskAgentButton(title: "Ask an Agent to Help…") { state.request(for: cat) }
                }
                .padding(.vertical, 6)
            }
            ForEach(cat.items) { item in
                ItemRow(item: item, selected: state.cleanupSelection.contains(item.id),
                        askAgent: { state.askAgent(state.request(for: item)) }) {
                    state.cleanupSelection.toggle(item.id)
                }
            }
        } label: {
            HStack(spacing: 10) {
                if cat.items.isEmpty {
                    Image(systemName: cat.advisory == nil ? "checkmark.circle" : "info.circle")
                        .font(.title3).foregroundStyle(.secondary)
                } else {
                    CheckBox(state: state.cleanupSelection.checkState(ids)) { state.cleanupSelection.toggleAll(ids) }
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(cat.title).font(.headline)
                    Text(cat.items.isEmpty && cat.advisory == nil ? "Nothing to clean" : cat.explanation)
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                if cat.id == "models" && !cat.items.isEmpty {
                    AskAgentButton { state.request(for: cat) }.buttonStyle(.borderless).controlSize(.small)
                }
                VStack(alignment: .trailing, spacing: 2) {
                    Text(cat.items.isEmpty && cat.advisory != nil ? "See note" : cat.total.formattedSize).font(.headline).monospacedDigit()
                    if selectedSize > 0, selectedSize != cat.total {
                        Text("\(selectedSize.formattedSize) selected").font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
        }
    }
}

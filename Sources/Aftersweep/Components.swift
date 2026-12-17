import AppKit
import AftersweepCore
import SwiftUI

enum CheckState { case on, off, mixed }

struct CheckBox: View {
    let state: CheckState
    let toggle: () -> Void
    var body: some View {
        Button(action: toggle) {
            Image(systemName: state == .on ? "checkmark.square.fill" : state == .mixed ? "minus.square.fill" : "square")
                .font(.title3)
                .foregroundStyle(state == .off ? Color.secondary : Color.accentColor)
        }
        .buttonStyle(.plain)
    }
}

extension Set where Element == String {
    func checkState(_ ids: [String]) -> CheckState {
        let n = ids.filter(contains).count
        return n == 0 ? .off : n == ids.count ? .on : .mixed
    }

    mutating func toggleAll(_ ids: [String]) {
        if checkState(ids) == .on { subtract(ids) } else { formUnion(ids) }
    }

    mutating func toggle(_ id: String) {
        if contains(id) { remove(id) } else { insert(id) }
    }
}

/// One file or folder, with checkbox, icon, path, note and size.
struct ItemRow: View {
    let item: FoundItem
    let selected: Bool
    var askAgent: (() -> Void)? = nil
    let toggle: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            CheckBox(state: selected ? .on : .off, toggle: toggle)
            Image(nsImage: NSWorkspace.shared.icon(forFile: item.url.path))
                .resizable().frame(width: 22, height: 22)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(item.url.lastPathComponent).lineLimit(1).truncationMode(.middle)
                    Text(item.kind).font(.caption).padding(.horizontal, 5).padding(.vertical, 1)
                        .background(.quaternary, in: .capsule)
                    if item.requiresAdmin {
                        Image(systemName: "lock.fill").font(.caption).foregroundStyle(.secondary)
                            .help("Needs your administrator password to remove")
                    }
                }
                Text(item.url.deletingLastPathComponent().tildePath)
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                if let note = item.note {
                    Text(note).font(.caption).foregroundStyle(.orange).lineLimit(2)
                }
            }
            Spacer()
            VStack(alignment: .trailing, spacing: 2) {
                Text(item.size.formattedSize).monospacedDigit()
                if let d = item.lastModified {
                    Text(d, format: .relative(presentation: .named)).font(.caption).foregroundStyle(.secondary)
                }
            }
            Button { NSWorkspace.shared.activateFileViewerSelecting([item.url]) } label: {
                Image(systemName: "magnifyingglass")
            }
            .buttonStyle(.borderless)
            .help("Show in Finder")
        }
        .padding(.vertical, 3)
        .contentShape(.rect)
        .contextMenu {
            Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([item.url]) }
            Button("Copy Path") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(item.url.path, forType: .string)
            }
            if let askAgent {
                Divider()
                Button("Ask an Agent About This…", action: askAgent)
            }
        }
    }
}

/// Bottom bar: "Selected: 12 items · 4.2 GB" + the main action button with confirmation.
struct ActionBar: View {
    let items: [FoundItem]
    let selection: Set<String>
    let actionTitle: String
    let confirmTitle: String
    let action: () async -> Void
    @State private var confirming = false

    var selected: [FoundItem] { items.filter { selection.contains($0.id) } }
    var selectedSize: Int64 { selected.reduce(0) { $0 + $1.size } }

    var body: some View {
        HStack {
            VStack(alignment: .leading) {
                Text("\(selected.count) of \(items.count) selected").font(.callout)
                Text(selectedSize.formattedSize).font(.title2.bold()).monospacedDigit()
            }
            if selected.contains(where: \.requiresAdmin) {
                Label("Some items need your password", systemImage: "lock.fill")
                    .font(.caption).foregroundStyle(.secondary).padding(.leading, 12)
            }
            Spacer()
            Button(actionTitle, role: .destructive) { confirming = true }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .disabled(selected.isEmpty)
                .confirmationDialog(confirmTitle, isPresented: $confirming) {
                    Button("Move \(selected.count) item\(selected.count == 1 ? "" : "s") to Trash", role: .destructive) {
                        Task { await action() }
                    }
                } message: {
                    Text("\(selectedSize.formattedSize) will go to the Trash. You can put things back from the Trash until you empty it.")
                }
        }
        .padding(.horizontal, 20).padding(.vertical, 12)
        .background(.bar)
    }
}

struct ScanPrompt: View {
    let title: String
    let text: String
    let scanning: Bool
    let scan: () -> Void

    var body: some View {
        VStack(spacing: 14) {
            if scanning {
                ProgressView().controlSize(.large)
                Text("Scanning… this can take a minute on a full disk.").foregroundStyle(.secondary)
            } else {
                Image(systemName: "magnifyingglass").font(.system(size: 40)).foregroundStyle(.secondary)
                Text(title).font(.title2.bold())
                Text(text).foregroundStyle(.secondary).multilineTextAlignment(.center).frame(maxWidth: 440)
                Button("Scan", action: scan).buttonStyle(.borderedProminent).controlSize(.large)
            }
        }
        .padding(40)
    }
}

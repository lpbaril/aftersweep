import AftersweepCore
import SwiftUI

struct OverviewView: View {
    @Environment(AppState.self) private var state

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Aftersweep").font(.largeTitle.bold())
                    Text("Free up space safely. Everything you remove goes to the Trash first, so you can put it back.")
                        .foregroundStyle(.secondary)
                }

                if let d = state.disk { DiskCard(disk: d) }

                if !state.hasFullDiskAccess { AccessCard() }

                LazyVGrid(columns: [GridItem(.adaptive(minimum: 260), spacing: 16)], spacing: 16) {
                    ActionCard(pane: .uninstaller,
                               text: "Pick an app and remove it together with its settings, caches, background helpers and crash reports.")
                    ActionCard(pane: .leftovers,
                               text: "Find data left behind by apps you already deleted by dragging them to the Trash.")
                    ActionCard(pane: .cleanup,
                               text: "Clear caches, logs, developer junk, old installers and AI models you no longer need.")
                    ActionCard(pane: .agentLeftovers,
                               text: "See worktrees and task folders AI agents left behind. Nothing is removed here: an agent reviews each one with you.")
                }

                SafetyNotes()
            }
            .padding(28)
            .frame(maxWidth: 900, alignment: .leading)
        }
    }
}

struct DiskCard: View {
    let disk: DiskInfo
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline) {
                Text("Macintosh HD").font(.headline)
                Spacer()
                Text("\(disk.free.formattedSize) available of \(disk.total.formattedSize)").foregroundStyle(.secondary)
            }
            ProgressView(value: disk.fraction)
                .tint(disk.fraction > 0.9 ? .red : disk.fraction > 0.75 ? .orange : .accentColor)
                .scaleEffect(x: 1, y: 2.2, anchor: .center)
                .padding(.vertical, 6)
            if disk.fraction > 0.9 {
                Label("Your disk is almost full. Start with Leftovers — it usually finds the most.",
                      systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.orange)
            }
        }
        .padding(18)
        .background(.background.secondary, in: .rect(cornerRadius: 14))
    }
}

struct AccessCard: View {
    @Environment(AppState.self) private var state
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("Give Aftersweep Full Disk Access", systemImage: "lock.shield").font(.headline)
            Text("macOS hides some app folders (sandbox containers, the Trash) unless you allow it. Without access, Aftersweep can still clean what it can see, but it will miss some leftovers.")
                .foregroundStyle(.secondary)
            Text("1. Click the button below.  2. Turn on Aftersweep in the list (use + if it's missing).  3. Come back here.")
                .font(.callout)
            Button("Open Privacy & Security Settings") { state.openFullDiskAccessSettings() }
                .buttonStyle(.borderedProminent)
        }
        .padding(18)
        .background(Color.orange.opacity(0.1), in: .rect(cornerRadius: 14))
    }
}

struct ActionCard: View {
    @Environment(AppState.self) private var state
    let pane: Pane
    let text: String

    var body: some View {
        Button { state.pane = pane } label: {
            VStack(alignment: .leading, spacing: 10) {
                Image(systemName: pane.icon).font(.title).foregroundStyle(Color.accentColor)
                Text(pane.title).font(.title3.bold())
                Text(text).font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.leading)
                Spacer(minLength: 0)
            }
            .frame(maxWidth: .infinity, minHeight: 150, alignment: .topLeading)
            .padding(18)
            .background(.background.secondary, in: .rect(cornerRadius: 14))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
    }
}

struct SafetyNotes: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("How Aftersweep keeps you safe").font(.headline)
            Label("Nothing is deleted without you reviewing it first.", systemImage: "checklist")
            Label("Removed items go to the Trash. Empty the Trash only when you're sure.", systemImage: "arrow.uturn.backward")
            Label("macOS system files and Apple's own data are never touched.", systemImage: "apple.logo")
            Label("Big things you might still want (AI models, backups, old downloads) are never pre-selected.",
                  systemImage: "hand.raised")
        }
        .font(.callout)
        .foregroundStyle(.secondary)
    }
}

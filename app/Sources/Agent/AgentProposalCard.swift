// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// The image intentionally intercepts editing gestures during comparison.
/// Empty overlay space passes through when no proposal is presented.
struct AgentProposalOverlay: View {
    @Bindable var model: AgentProposalModel
    var body: some View {
        if model.hasProposal {
            ZStack(alignment: .bottomTrailing) {
                if let image = model.image {
                    Image(nsImage: image).resizable().scaledToFill().clipped()
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .contentShape(Rectangle()).onTapGesture { model.showCard() }
                        .accessibilityLabel(model.showingAfter ? "Proposed map, not applied" : "Map before proposal")
                }
                VStack(alignment: .trailing, spacing: 8) {
                    Button("Previewing — not applied") { model.showCard() }
                        .buttonStyle(.bordered).accessibilityHint("Show the proposal card")
                    if model.isCardVisible, let record = model.record {
                        VStack(alignment: .leading, spacing: 10) {
                            HStack { Text(record.title).font(.headline).lineLimit(2); Spacer(); Button("Hide", systemImage: "xmark") { model.hideCard() }.labelStyle(.iconOnly) }
                            Text(record.rationale).font(.callout).lineLimit(4).help(record.rationale)
                            Picker("Compare", selection: $model.showingAfter) {
                                Text("Before").tag(false); Text("After").tag(true)
                            }.pickerStyle(.segmented).disabled(model.isBusy)
                            ScrollView {
                                VStack(alignment: .leading, spacing: 8) {
                                    ForEach(record.displayChanges) { change in
                                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                                            Text(change.label).font(.caption)
                                            Spacer(minLength: 4)
                                            Text(change.before).foregroundStyle(.secondary)
                                            Image(systemName: "arrow.right").font(.caption2).foregroundStyle(.tertiary)
                                            Text(change.after).fontWeight(.semibold)
                                        }.font(.caption).textSelection(.enabled)
                                    }
                                }
                            }.frame(maxHeight: 160)
                            if model.isBusy { ProgressView("Preparing comparison…").controlSize(.small) }
                            if let message = model.message { Text(message).font(.callout).lineLimit(3).foregroundStyle(.secondary).accessibilityLabel(message) }
                            HStack {
                                Button("Discard") { Task { await model.discard() } }.disabled(model.isBusy)
                                Spacer()
                                Button("Apply") { Task { await model.apply() } }.buttonStyle(.borderedProminent)
                                    .keyboardShortcut(.return, modifiers: .command)
                                    .disabled(model.isBusy || model.afterImage == nil)
                            }
                        }.padding(14).frame(maxWidth: 420).glassEffect(.regular, in: .rect(cornerRadius: 22))
                            .onExitCommand { model.hideCard() }
                    }
                }.padding(12)
            }
        }
    }
}

final class AgentProposalHostingView: NSHostingView<AgentProposalOverlay> {
    override func hitTest(_ point: NSPoint) -> NSView? {
        rootView.model.hasProposal ? super.hitTest(point) : nil
    }
}

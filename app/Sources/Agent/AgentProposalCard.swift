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
                        CartoFloatingCard(title: record.title) {
                            Text(record.rationale).font(.callout).lineLimit(4).help(record.rationale)
                            HStack {
                                CartoBeforeAfterControl(selection: Binding(
                                    get: { model.showingAfter ? .after : .before },
                                    set: { model.showingAfter = $0 == .after }), isEnabled: !model.isBusy)
                                Button("Hide", systemImage: "xmark") { model.hideCard() }.labelStyle(.iconOnly)
                            }
                            ScrollView {
                                CartoProposalChangeTable(changes: record.displayChanges.map {
                                    CartoProposalChange(id: $0.id, label: $0.label, before: $0.before, after: $0.after)
                                })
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
                        }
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

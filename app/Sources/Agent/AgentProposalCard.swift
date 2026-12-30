// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Current comparison pixels intercept the canvas; stale/applied cards leave
/// the live canvas and manual editing available (boards 01/08, COLLAB-003/005).
struct AgentProposalOverlay: View {
    @Bindable var model: AgentProposalModel
    @State private var compareSizes = false
    var bottomInset: CGFloat = 0
    @State private var confirming: ProposalRefreshReview?
    var body: some View {
        if model.hasCard {
            ZStack(alignment: .bottomTrailing) {
                if let image = model.image {
                    Color.clear.overlay {
                        Image(nsImage: image).resizable().aspectRatio(contentMode: model.record?.isLayout == true ? .fit : .fill)
                    }.clipped()
                        .contentShape(Rectangle()).onTapGesture { model.showCard() }
                        .accessibilityLabel(model.record?.isLayout == true
                            ? (model.showingAfter ? "Proposed page " + model.selectedVariant : "Original page")
                            : (model.showingAfter ? "Proposed map, not applied" : "Map before proposal"))
                }
                VStack(alignment: .trailing, spacing: 8) {
                    if !model.isCardVisible {
                        Button(model.hasProposal ? "Resume proposal" : model.badge, systemImage: "rectangle.on.rectangle") {
                            model.showCard()
                        }
                        .buttonStyle(.bordered).accessibilityHint(model.badge)
                    }
                    if model.isCardVisible, let record = model.record {
                        CartoFloatingCard(title: record.title, subtitle: model.badge) {
                            let steps = record.displayedSteps(model.selectedVariant)
                            let count = AgentProposalRecord.targets(of: steps).count
                            Text("\(count) \(count == 1 ? "target" : "targets") · \(steps.count) \(steps.count == 1 ? "step" : "steps")")
                                .font(.caption.weight(.medium)).foregroundStyle(.secondary)
                            HStack {
                                if model.hasProposal {
                                    CartoBeforeAfterControl(selection: Binding(
                                        get: { model.showingAfter ? .after : .before },
                                        set: { model.showingAfter = $0 == .after }), isEnabled: model.hasComparison && !model.isBusy)
                                }
                                Spacer()
                                Button(model.hasProposal ? "Park" : "Hide", systemImage: "xmark") { model.hideCard() }
                                    .labelStyle(.titleOnly).controlSize(.small).disabled(model.applying)
                                    .help("Return to the map without discarding this review")
                            }
                            if model.hasComparison, !record.isLayout, !model.comparesVariants,
                               let before = model.beforeImage, let after = model.afterImage {
                                Button("Compare at two sizes…") { compareSizes = true }
                                    .sheet(isPresented: $compareSizes) {
                                        AgentMapScaleComparison(before: before, after: after, targets: record.targets.sorted())
                                    }
                            }
                            ScrollView {
                                VStack(alignment: .leading, spacing: 8) {
                                    Text(record.rationale).font(.callout).fixedSize(horizontal: false, vertical: true)
                                    if model.hasComparison, model.comparesVariants,
                                       let a = model.afterImage, let b = model.alternativeImage {
                                        HStack(spacing: 10) {
                                            treatment("A", a)
                                            treatment("B", b)
                                        }.disabled(model.isBusy)
                                    }
                                    if model.hasAppliedCard, let status = model.status {
                                        VStack(alignment: .leading, spacing: 8) {
                                            if status.record.steps.count == 1, status.record.steps.first?.operation == "terrain.pipeline.set" {
                                                Button("Check relief") { Task { await model.checkRelief() } }
                                                    .disabled(model.isBusy)
                                            }
                                            ForEach(status.rows) { row in
                                                VStack(alignment: .leading, spacing: 4) {
                                                    CartoProposalChangeTable(changes: [CartoProposalChange(id: String(row.rowID), label: AgentProposalRecord.layoutLabel(row.path) ?? row.path,
                                                        before: row.before.stringValue ?? row.before.jsonText,
                                                        after: row.after?.stringValue ?? row.after?.jsonText ??
                                                            (row.operation == "label.override.remove" && row.before != .null ? "Removed" : "Unchanged"))])
                                                    HStack {
                                                        Text(row.revertState == "conflict" ? "Keep current — later edit conflicts" : row.revertState.capitalized).font(.caption)
                                                        Spacer()
                                                        Button("Revert change") { Task { await model.revert(rowID: row.rowID) } }
                                                            .disabled(model.isBusy || row.revertState != "available")
                                                    }
                                                }
                                            }
                                        }
                                    } else {
                                        CartoProposalChangeTable(changes: model.shownChanges.map {
                                            CartoProposalChange(id: $0.id, label: $0.label, before: $0.before, after: $0.after)
                                        })
                                    }
                                }
                            }.frame(minHeight: 44, maxHeight: 190)
                            if model.isBusy { ProgressView(model.applying ? "Applying proposal…" : "Updating preview and change status…").controlSize(.small) }
                            if model.locked && model.hasProposal {
                                Label("Unlock the document to apply.", systemImage: "lock").font(.callout)
                            }
                            if let message = model.message { Text(message).font(.callout).lineLimit(3).foregroundStyle(.secondary).accessibilityLabel(message).help(message) }
                            HStack {
                                if model.hasProposal {
                                    Button("Discard") { Task { await model.discard() } }.disabled(model.isBusy)
                                    Button("Re-prepare") {
                                        if let review = model.refreshReview, review.requiresDecision {
                                            confirming = review
                                        } else {
                                            let review = model.refreshReview
                                            Task { await model.reprepare(confirming: review) }
                                        }
                                    }
                                    .disabled(model.isBusy || model.requiredTargetsMismatch ||
                                              (model.isOutOfDate && model.refreshReview?.replay == nil))
                                    .confirmationDialog("Review the changes", isPresented: Binding(
                                        get: { confirming != nil }, set: { if !$0 { confirming = nil } }),
                                        presenting: confirming) { review in
                                            Button("Prepare Another Preview") {
                                                Task { await model.reprepare(confirming: review) }
                                            }
                                            Button("Keep My Edit", role: .cancel) {}
                                        } message: { review in Text(review.summary) }
                                    if !model.hasComparison && !model.isOutOfDate {
                                        Button("Retry preview") { model.refreshStatus() }.disabled(model.isBusy)
                                    }
                                    Spacer()
                                    let review = model.review
                                    Button(model.applyTitle) { Task { await model.apply(review: review) } }.buttonStyle(.borderedProminent)
                                        .disabled(!model.canApply)
                                } else {
                                    Button("Refresh status") { model.refreshStatus() }.disabled(model.isBusy)
                                }
                            }
                        }.onExitCommand { model.hideCard() }
                    }
                }
                .onGeometryChange(for: CGRect.self, of: { $0.frame(in: .named("proposalOverlay")) }) { bounds in
                    model.interactionBounds = bounds
                }
                .padding(12).padding(.bottom, bottomInset)
            }.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                .coordinateSpace(name: "proposalOverlay")
        }
    }

    private func treatment(_ id: String, _ image: NSImage) -> some View {
        let selected = model.selectedVariant == id
        return Button {
            model.selectedVariant = id
            model.showingAfter = true
        } label: {
            VStack(spacing: 5) {
                Image(nsImage: image).resizable().scaledToFit().frame(maxWidth: .infinity).frame(height: 76)
                Label("Treatment " + id, systemImage: selected ? "checkmark.circle.fill" : "circle")
                    .font(.caption).foregroundStyle(selected ? Color.accentColor : Color.secondary)
            }
            .padding(6)
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(selected ? Color.accentColor : Color.secondary.opacity(0.3), lineWidth: selected ? 2 : 1))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Review treatment " + id)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

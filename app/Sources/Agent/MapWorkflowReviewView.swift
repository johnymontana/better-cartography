// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// Native decisions only. An answer in the composer cannot press a button.
struct MapWorkflowReviewView: View {
    let review: MapWorkflowReview
    let model: AgentChatModel
    let document: MapDocument
    @State private var editingTitle = false
    @State private var title = ""

    private var needsCheck: Bool {
        if model.pausedWorkflow != nil { return true }
        if [.adding, .blocked, .exported, .coverage].contains(review.phase) { return false }
        return review.needsCheck || review.stopped || review.revision != UInt64(clamping: document.state.revision)
    }

    private var canRecheck: Bool {
        ![.exported, .blocked, .coverage].contains(review.phase) &&
            (!review.layers.isEmpty || [.exporting, .adding].contains(review.phase))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack {
                Label("Workflow", systemImage: "checklist").font(.headline)
                Spacer()
                Button("Close") { model.dismissWorkflow(review.id) }
                    .help("Close this workflow. Existing jobs and proposals are unchanged.")
            }
            if let data = review.data { Text(data.status).font(.callout.bold()) }
            if !review.title.isEmpty { Text(review.title).bold() }
            if model.hasInFlightEffect {
                Text("Results pending. Check History for issued work before continuing.")
            } else if needsCheck {
                if review.needsRecheck(at: document.state.revision) {
                    Label(review.checkpoint(at: document.state.revision), systemImage: "exclamationmark.triangle")
                    if !canRecheck { Text("Close the workflow and recheck the brief or request a fresh plan.") }
                }
                Text("Saved workflow · revision \(review.revision) · \(review.layers.count) layer(s)")
                Text("Nothing restarts automatically.")
                if review.phase == .cancelled { Text("Stopped before completion.") }
                if review.phase == .exported { Text("Export previously confirmed. No file will be written.") }
                if let reason = review.reason { Text(reason) }
                if canRecheck {
                    Text("Continue checks current layers and recorded results.")
                    Button("Continue") { model.continueWorkflow(review.id, document: document) }
                }
            } else {
                action
                if [.waitingForApply, .applied, .reviewed, .dataReady].contains(review.phase) {
                    if editingTitle {
                        TextField("Working title", text: $title)
                        Text("Plan only. Edit the page title in Layout.").font(.caption)
                        HStack {
                            Button("Save title") {
                                model.changeWorkflowTitle(review.id, title: title)
                                editingTitle = false
                            }.disabled(title.count > 120)
                            Button("Cancel") { editingTitle = false }
                        }
                    } else {
                        HStack {
                            Button("Edit title…") { title = review.title; editingTitle = true }
                            Button("Stop") { model.stopWorkflow(review.id, document: document) }
                        }
                    }
                }
            }
            if !review.layers.isEmpty {
                DisclosureGroup("Layer IDs (\(review.layers.count))") {
                    Text(review.layers.joined(separator: "\n")).textSelection(.enabled).font(.caption.monospaced())
                }
            }
        }
        .font(.callout).controlSize(.small)
        .fixedSize(horizontal: false, vertical: true)
        .disabled(!model.canResume)
        .padding(9)
        .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
    }

    @ViewBuilder private var action: some View {
        switch review.phase {
        case .suggested:
            Text("Review a suggested source in Catalog. Choose Add to Map there to continue.")
            Button("Show suggestion") {
                let card = document.catalogPlanProposal
                if card.runID == review.runID, model.ownsWorkflow(review.id) { card.showCard() }
            }
        case .adding:
            Text(review.stopped ? "Stopping Add to Map and checking its result…" : "Waiting for Add to Map to finish.")
            Button("Stop") { model.stopWorkflow(review.id, document: document) }.disabled(review.stopped)
        case .dataReady:
            if model.sourceBrief != nil {
                Text("Source verified. Check the updated brief and its remaining steps.")
                Button("Review refreshed plan") { model.refreshBrief(review.id, document: document) }
            } else {
                Text("Inputs verified. The next step prepares a design for you to compare.")
                Button("Prepare design for review") { model.designWorkflow(review.id, document: document) }
            }
        case .designing, .exporting:
            Text("Waiting for the result of this step.")
        case .waitingForApply:
            Text("Compare the design. Apply to continue or discard to stop here.")
            Button("Show design") {
                let card = document.proposalModel
                if card.record?.operationID == review.designProposalID, model.ownsWorkflow(review.id) { card.showCard() }
            }
        case .applied:
            Text(review.reason ?? "Design applied. Check the current view, label legibility and required credits before export.")
            Button("I reviewed the map") { model.reviewWorkflow(review.id, document: document) }
        case .reviewed:
            Text("Current view · PNG. Choose a destination, then review the exact request before allowing the export.")
            Button("Choose PNG destination…") {
                guard model.ownsWorkflow(review.id), model.workflow?.phase == .reviewed,
                      model.canResume, !review.needsRecheck(at: document.state.revision) else { return }
                let panel = NSSavePanel()
                panel.allowedContentTypes = [.png]
                panel.title = "Choose the requested PNG destination"
                panel.prompt = "Review Request"
                panel.nameFieldStringValue = "Map.png"
                if panel.runModal() == .OK, let url = panel.url {
                    model.exportWorkflow(review.id, document: document, destination: url)
                }
            }
        case .currentDesign:
            Text(review.reason ?? "Review the design already on this map.")
            Button("Keep current design") { model.keepWorkflowDesign(review.id, document: document) }
                .disabled(document.proposalModel.hasProposal)
        case .coverage: Text(review.reason ?? "Review coverage for the current area.")
        case .exported: Label(review.reason ?? "PNG export confirmed", systemImage: "checkmark.circle")
        case .blocked: Text(review.reason ?? "Review this step before continuing.")
        case .cancelled: Text("Continuation cancelled. Check History for work already issued.")
        }
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// Native decisions only. An answer in the composer cannot press a button.
struct MapWorkflowReviewView: View {
    let review: MapWorkflowReview
    let model: AgentChatModel
    let document: MapDocument

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack {
                Label("Workflow", systemImage: "checklist").font(.headline)
                Spacer()
                Button("Close") { model.dismissWorkflow(review.id) }
                    .help("Close this workflow. Existing jobs and proposals are unchanged.")
            }
            if model.hasInFlightEffect {
                Text("Results pending. Check History for issued work before continuing.")
            } else if review.needsRecheck(at: document.state.revision) {
                Label(review.checkpoint(at: document.state.revision), systemImage: "exclamationmark.triangle")
                Text("Close this workflow and recheck the brief or request a fresh plan. Existing jobs and proposals are unchanged.")
            } else {
                action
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
            Text("Waiting for Add to Map to finish. You can cancel the job in Catalog.")
        case .dataReady:
            Text("Layer verified. The next step prepares a design for you to compare.")
            Button("Prepare design for review") { model.designWorkflow(review.id, document: document) }
        case .designing, .exporting:
            Text("Waiting for the result of this step.")
        case .waitingForApply:
            Text("Compare the design. Apply to continue or discard to stop here.")
            Button("Show design") {
                let card = document.proposalModel
                if card.record?.operationID == review.designProposalID, model.ownsWorkflow(review.id) { card.showCard() }
            }
        case .applied:
            Text("Design applied. Check the current view, label legibility and required credits before export.")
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
        case .exported: Label("PNG export confirmed", systemImage: "checkmark.circle")
        case .blocked: Text(review.reason ?? "Review this step before continuing.")
        case .cancelled: Text("Continuation cancelled. Check History for work already issued.")
        }
    }
}

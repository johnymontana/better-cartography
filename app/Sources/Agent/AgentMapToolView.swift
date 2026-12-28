// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import SwiftUI

struct AgentMapToolView: View {
    let request: GuidedMapTool
    let document: MapDocument
    let chat: AgentChatModel

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let review = chat.contourReview, review.request == request {
                AgentContourView(review: review, document: document, chat: chat)
            } else if UInt64(clamping: document.state.revision) != request.revision {
                Text("The map changed. Inspect the current inputs again.")
            } else {
                switch request.kind {
                case .coverage: coverage
                case .contours: EmptyView()
                }
            }
        }.font(.caption)
    }

    @ViewBuilder private var coverage: some View {
        Label("Scale representations", systemImage: "square.on.square").font(.headline)
        if let plan = CoverageScalePlan(request.goal) {
            Text("\(plan.tolerance.formatted()) mm at 1∶\(plan.denominator.formatted()) gives \(plan.groundMetres.formatted()) m on the projected grid.")
            Text("Check the printed frame width, stable key and protected neighbours. Compare Detail and Overview before applying each range.")
            if let layer = document.state.selectedLayerID, request.layerIDs.contains(layer),
               document.state.layers.contains(where: { $0.id == layer && $0.kind == "vector" }) {
                Button("Review scale representations…") {
                    document.reviewCoverage(request, chat: chat)
                }.disabled(!chat.canReviewTool(request, document: document))
            } else { Text("Select one imported polygon layer.") }
        } else { Text("Specify an overview scale and paper tolerance, for example 0.3 mm at 1∶10,000.") }
    }
}

extension MapDocument {
    @discardableResult
    func reviewCoverage(_ request: GuidedMapTool, chat: AgentChatModel) -> ScaleRepresentationModel? {
        guard request.kind == .coverage, let plan = CoverageScalePlan(request.goal),
              chat.canReviewTool(request, document: self),
              let selected = state.selectedLayerID, request.layerIDs.contains(selected),
              state.layers.contains(where: { $0.id == selected && $0.kind == "vector" }) else { return nil }
        return presentScaleRepresentations(plan: plan)
    }
}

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
            } else if let review = chat.classReview, review.request == request {
                AgentClassView(review: review, document: document, chat: chat)
            } else if UInt64(clamping: document.state.revision) != request.revision {
                Text("The map changed. Inspect the current inputs again.")
            } else {
                switch request.kind {
                case .coverage: coverage
                case .profile: profile
                case .contours, .classes: EmptyView()
                }
            }
        }.font(.caption)
    }

    @State private var profileProblem: String?

    @ViewBuilder private var profile: some View {
        Label("Route profile", systemImage: "chart.xyaxis.line").font(.headline)
        Text("Select a route layer or a linked profile on a Layout page. Check the exact route key, DEM band, spacing and gaps before adding artwork.")
        if let profileProblem { Text(profileProblem).foregroundStyle(.secondary) }
        Button("Review route profile…") {
            profileProblem = nil
            _ = document.reviewProfile(request, chat: chat) { profileProblem = $0 }
        }.disabled(!chat.canReviewTool(request, document: document))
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
    func reviewProfile(_ request: GuidedMapTool, chat: AgentChatModel,
                       problem: (String) -> Void = { _ in }) -> RouteProfileModel? {
        guard request.kind == .profile, chat.canReviewTool(request, document: self),
              let window = windowForSheet, window.attachedSheet == nil,
              let controller = window.windowController as? MapWindowController,
              let presenter = window.contentViewController,
              let layout = controller.layoutWorkspace?.model, let page = layout.selectedPage else {
            problem("Add or select a Layout page, then inspect the inputs again.")
            return nil
        }
        guard layout.textDraft == nil, !layout.typographyDraftPending, layout.penDraft == nil else {
            problem("Finish the current Layout edit first.")
            return nil
        }
        let refresh = request.goal.hasPrefix("refresh ") || request.goal.hasPrefix("update ")
        let model = RouteProfileModel(layout: layout, pageID: page.id,
                                      reviewedLayers: request.layerIDs, refresh: refresh)
        guard !refresh || model.saved != nil else {
            problem("In Layout, select one linked profile group to refresh.")
            return nil
        }
        guard !model.routes.isEmpty, !model.rasters.isEmpty else {
            problem("Import a line layer and a local elevation raster, then inspect the inputs again.")
            return nil
        }
        controller.showLayout()
        guard controller.isLayoutVisible else {
            problem("Enable Layout and finish any pending edits before continuing.")
            return nil
        }
        let sheet = NSHostingController(rootView: RouteProfileSheet(model: model))
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
        return model
    }

    @discardableResult
    func reviewCoverage(_ request: GuidedMapTool, chat: AgentChatModel) -> ScaleRepresentationModel? {
        guard request.kind == .coverage, let plan = CoverageScalePlan(request.goal),
              chat.canReviewTool(request, document: self),
              let selected = state.selectedLayerID, request.layerIDs.contains(selected),
              state.layers.contains(where: { $0.id == selected && $0.kind == "vector" }) else { return nil }
        return presentScaleRepresentations(plan: plan)
    }
}

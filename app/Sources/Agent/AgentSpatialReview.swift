// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import SwiftUI

/// This fills a new native recipe. No pasted result, transcript or model
/// confirmation can replace the job Geoprocessing retains for review.
struct AgentSpatialReview: View {
    let document: MapDocument
    let model: AgentChatModel
    let review: SpatialReview
    @State private var message: String?

    var current: Bool {
        let state = document.state
        guard model.canReviewSpatial(review), UInt64(clamping: state.revision) == review.revision,
              document.engine.revision() == review.revision else { return false }
        if let row = review.feature {
            return state.selectedFeatureLayerID == review.source && state.selectedFeatureIDs == [row]
        }
        if let rows = review.selectedRows,
           rows != state.selectedFeatureIDs || (!rows.isEmpty && state.selectedFeatureLayerID != review.source) { return false }
        if let second = review.request?["process"]?["operation"]?["other"]?["layer"]?.stringValue,
           !state.layers.contains(where: { $0.id == second }) || state.isProtectedFromAssistant(second) { return false }
        return !model.retainedConstraints && !document.isLocked && state.selectedLayerID == review.source
            && !state.isProtectedFromAssistant(review.source) && !state.isLocked(review.source)
    }

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 4) {
                if current {
                    Text(review.title).font(.headline).textSelection(.enabled)
                    Text(review.detail).font(.caption).textSelection(.enabled)
                    if review.request != nil {
                        Button("Review in Geoprocessing") {
                            if !open() { message = "Check the selection and finish any open preview first." }
                        }
                        if let message { Text(message).font(.caption) }
                    }
                } else {
                    Text("The selection or map changed. Ask again for a current reading.").font(.caption)
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    func open() -> Bool {
        guard current, let request = review.request,
              let input = try? CatalogJSON.decode(DerivedVectorRequest.self, from: request.jsonText),
              input.source == review.source, input.replace == nil, input.sample == nil,
              let controller = document.windowForSheet?.windowController as? MapWindowController,
              let workspace = controller.processingWorkspace else { return false }
        let recipe: TerrainWorkspaceRecipe = input.repair == true ? .repair : .vectorTools
        let settings = input.process.flatMap { SpatialOptions(reviewing: $0) }
        guard recipe == .repair ? review.geometryCheck != nil && input.process == nil : settings != nil else { return false }
        let form = workspace.derived
        guard !form.request.isLoading, form.plan == nil, form.preview == nil,
              !controller.isProcessingVisible || form.keyColumn.isEmpty else { return false }
        controller.showProcessing(recipe, sourceID: review.source)
        guard controller.isProcessingVisible, workspace.recipe == recipe, current else { return false }
        form.resultID = ""
        form.sourceID = input.source
        form.keyColumn = input.keyColumn
        form.name = input.name
        form.useKeys = input.keys != nil
        form.keys = input.keys?.joined(separator: "\n") ?? ""
        if let settings { form.spatial = settings }
        if let geometry = review.geometryCheck {
            let width = geometry["coverage_tolerance"]?.doubleValue
            form.coverage = width != nil
            form.tolerance = String(width ?? 0)
        }
        return true
    }
}

extension SpatialOptions {
    init?(reviewing process: SpatialProcessInput) {
        self.init()
        let op = process.operation
        kind = op.kind
        epsg = String(process.processingEpsg)
        decimals = process.decimalPlaces.map(Int.init) ?? -1
        if let second = op.other {
            other = second.layer
            otherKey = second.keyColumn
        }
        switch kind {
        case "clip", "difference", "merge": break
        case "dissolve":
            guard let fields = op.groupBy, let summaries = op.aggregates else { return nil }
            groups = fields
            aggregates = summaries
        case "intersect":
            guard let fieldPrefix = op.prefix else { return nil }
            prefix = fieldPrefix
        case "by_location":
            guard let predicate = op.predicate, let output = op.output else { return nil }
            location.predicate = predicate
            location.mode = output.mode
            if let fieldPrefix = output.prefix { location.prefix = fieldPrefix }
            location.aggregates = output.aggregates ?? []
            location.keepUnmatched = output.keepUnmatched ?? true
        case "nearest", "nearest_join":
            guard op.method == "planar", let unit = op.unit else { return nil }
            distance.method = "planar"
            distance.unit = unit
            distance.maximum = op.maximum.map { String($0) } ?? ""
            if kind == "nearest_join" {
                guard let fieldPrefix = op.prefix else { return nil }
                location.prefix = fieldPrefix
                location.keepUnmatched = op.keepUnmatched ?? true
            }
        case "buffer":
            guard let settings = op.settings, !settings.allowErosion,
                  let limit = Int(exactly: settings.mitreLimit) else { return nil }
            distance.mode = settings.radius.type
            distance.radius = settings.radius.value.map { String($0) } ?? ""
            distance.field = settings.radius.field ?? ""
            distance.expression = settings.radius.expression ?? ""
            distance.unit = settings.unit
            distance.cap = settings.cap
            distance.join = settings.join
            distance.limit = limit
            distance.segments = Int(settings.segments)
            distance.dissolve = settings.dissolve
        case "measure":
            guard let unit = op.unit, let method = op.method else { return nil }
            distance.unit = unit
            distance.method = method
        default: return nil
        }
        guard input == process else { return nil }
    }
}

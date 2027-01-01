// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

/// Only opens an unused Generate Class Polygons editor. Its native controls
/// own all computation, cancellation, result retention, Add and Undo.
@MainActor @Observable
final class AgentClassReview {
    let request: GuidedMapTool
    let plan: TerrainClassPlan
    private(set) var checking = false
    private(set) var evidence = ""
    private(set) var message: String?
    private(set) var output: String?
    private(set) var revision: UInt64?

    init?(_ request: GuidedMapTool) {
        guard request.kind == .classes, let plan = TerrainClassPlan(request.goal) else { return nil }
        self.request = request
        self.plan = plan
    }

    @discardableResult
    func open(document: MapDocument, chat: AgentChatModel) async -> StudioTerrainVectors? {
        guard !checking, output == nil, chat.canReviewTool(request, document: document),
              let source = document.state.selectedLayerID, request.layerIDs.contains(source),
              !document.state.isProtectedFromAssistant(source),
              document.state.layers.contains(where: { $0.id == source && $0.kind == "terrain" }) else {
            message = "Select a prepared local terrain layer. Use terrain intake to prepare a DEM first."
            return nil
        }
        checking = true
        defer { checking = false }
        let engine = document.engine
        do {
            let detail = try await Task.detached { try Self.sourceDetail(source, engine: engine) }.value
            guard chat.canReviewTool(request, document: document), document.state.selectedLayerID == source,
                  let controller = document.windowForSheet?.windowController as? MapWindowController,
                  let workspace = controller.processingWorkspace,
                  !workspace.needsChoice(.classes, sourceID: source), workspace.terrain?.pending != true else {
                message = "Check the current selection and finish any open recipe first."
                return nil
            }
            controller.showProcessing(.classes, sourceID: source)
            guard controller.isProcessingVisible, workspace.recipe == .classes,
                  let editor = workspace.terrain, editor.sourceID == source, !editor.generated,
                  !editor.pending, engine.revision() == request.revision else {
                message = "Choose a fresh class recipe for the inspected surface."
                return nil
            }
            evidence = detail
            message = nil
            editor.draft.aspect = plan == .aspect
            editor.draft.boundaries = plan.boundaries
            editor.name = plan.title
            editor.guidance = self
            return editor
        } catch {
            message = tableErrorMessage(error)
            return nil
        }
    }

    nonisolated static func sourceDetail(_ source: String, engine: Engine) throws -> String {
        let info = try engine.classSourceInfo(layerId: source)
        guard !info.generated, info.width >= 3, info.height >= 3 else {
            throw EngineError.Failed(message: "Choose a prepared physical surface with at least a 3 × 3 grid.")
        }
        return try AgentImportReview.terrainDetail(source, engine: engine)
    }

    func published(engine: Engine, layer: String, source: String, count: UInt64, aspect: Bool, boundaries: [Double]) {
        output = layer
        checking = true
        let approved = engine.revision()
        revision = approved
        Task {
            defer { checking = false }
            do {
                let receipt = try await Task.detached {
                    try Self.verify(engine: engine, layer: layer, source: source, count: count, aspect: aspect, boundaries: boundaries)
                }.value
                guard engine.revision() == approved else {
                    message = "The map changed after Add. Check the current key."
                    return
                }
                message = receipt
            } catch {
                message = "Layer added. Check the class labels, symbols and source before using it. " + tableErrorMessage(error)
            }
        }
    }

    nonisolated static func verify(engine: Engine, layer: String, source: String, count: UInt64,
                                   aspect: Bool, boundaries: [Double]) throws -> String {
        let settings = try engine.classSourceInfo(layerId: layer)
        let style = try JSONValue.parse(engine.getStyle(layerId: layer))
        let fail = EngineError.Failed(message: "The layer does not match the reviewed physical classes.")
        guard let lineage = try engine.terrainVectorLineage(layerId: layer), !lineage.contour,
              lineage.sourceLayerId == source, lineage.featureCount == count, count > 0,
              settings.generated, settings.kind == (aspect ? .aspect : .slope), settings.boundariesDeg == boundaries,
              let rules = style["rules"]?.arrayValue,
              rules.count == boundaries.count + (aspect ? 1 : -1), !rules.isEmpty else { throw fail }
        var colors = Set<JSONValue>()
        var labels = [String]()
        var predicates = [String]()
        for (index, rule) in rules.enumerated() {
            guard rule["filter"] == .string("class_id = \(index)"),
                  let name = rule["name"]?.stringValue, !name.isEmpty,
                  let fill = rule["symbol"]?["layers"]?.arrayValue?.first, fill["type"] == .string("fill"),
                  let color = fill["color"], colors.insert(color).inserted else { throw fail }
            let flat = aspect && index == boundaries.count
            let wraps = aspect && index == boundaries.count - 1
            let limits: String
            if flat {
                guard name == "Flat / undefined aspect" else { throw fail }
                limits = "lower_deg IS NULL AND upper_deg IS NULL AND class_kind = 'flat'"
            } else {
                let upper = boundaries[(index + 1) % boundaries.count]
                limits = "lower_deg = \(boundaries[index]) AND upper_deg = \(upper) AND class_kind = 'range'"
            }
            labels.append(name)
            let literal = name.replacingOccurrences(of: "'", with: "''")
            predicates.append("(class_id = \(index) AND class_label = '\(literal)' AND wraps = \(wraps) AND \(limits))")
        }
        // The page carries the total even at limit 1. Check all polygons
        // against the printed rule labels, including wrapped and flat rows.
        let filter = predicates.joined(separator: " OR ")
        let matched = try engine.queryTable(layerId: layer, query: .init(offset: 0, limit: 1, sort: nil, filter: filter))
        guard matched.total == Int64(clamping: count) else { throw fail }
        return "\(count) polygons verified against their source and \(labels.count) distinct swatches. "
            + labels.joined(separator: " · ") + ". Check the printed legend and gaps at reading scale."
    }
}

struct AgentClassView: View {
    let review: AgentClassReview
    let document: MapDocument
    let chat: AgentChatModel

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label("Generate Class Polygons", systemImage: "square.3.layers.3d").font(.headline)
            if UInt64(clamping: document.state.revision) != (review.revision ?? review.request.revision) {
                Text("The map changed. Review the current terrain again.")
            } else if review.checking {
                ProgressView("Checking terrain and classes…").controlSize(.small)
            } else {
                if let message = review.message { Text(message).textSelection(.enabled) }
                if review.output == nil {
                    Text(review.plan.explanation)
                    Text("Use physical elevation. Missing neighbours stay gaps. Check grid resolution before drawing conclusions.")
                    Button("Review class polygons…") {
                        Task { await review.open(document: document, chat: chat) }
                    }.disabled(!chat.canReviewTool(review.request, document: document))
                }
            }
        }
    }
}

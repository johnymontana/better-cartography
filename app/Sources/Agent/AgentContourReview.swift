// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

struct ContourPlan: Sendable, Equatable {
    let interval: Double
    let feet: Bool
    let frequency: UInt32

    init?(_ text: String) {
        let matches = text.matches(of: #/(?:^|\s)(\d+(?:\.\d+)?)\s*(m|metres?|meters?|ft|feet|foot)\b/#)
        guard matches.count == 1, let match = matches.first, let interval = Double(match.1),
              interval > 0, interval.isFinite else { return nil }
        let value: UInt32
        if let number = text.firstMatch(of: #/\b(?:each|every)\s+(\d+)(?:st|nd|rd|th)?\b/#) {
            guard let parsed = UInt32(number.1), parsed > 0 else { return nil }
            value = parsed
        } else if let word = text.firstMatch(of: #/\b(?:each|every)\s+([a-z]+)\b/#) {
            let words = ["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"]
            guard let index = words.firstIndex(of: String(word.1)) else { return nil }
            value = UInt32(index + 1)
        } else { value = 5 }
        guard (interval * Double(value)).isFinite else { return nil }
        self.interval = interval
        feet = match.2.hasPrefix("f")
        frequency = value
    }

    var unit: String { feet ? "ft" : "m" }
    var indexInterval: Double { interval * Double(frequency) }

    func options(_ source: String) -> ContourOptions {
        ContourOptions(sourceLayerId: source, interval: interval, base: 0, feet: feet,
                       indexEvery: frequency, indexOffset: 0, simplifyToleranceM: nil,
                       aoi: nil, replaceLayerId: nil, parentId: nil)
    }
}

/// Use the same private preparation, cancellation and one-use publication
/// as Generate Contours. Never regenerate an existing layer by implication.
@MainActor @Observable
final class AgentContourReview {
    let request: GuidedMapTool
    let plan: ContourPlan?
    let stage = TerrainVectorRecipeRun()
    private(set) var detail: String?
    private(set) var message: String?
    private(set) var source: String?
    private(set) var resultID: String?
    private(set) var verifying = false
    private var attempt = UUID()

    init(_ request: GuidedMapTool) {
        self.request = request
        plan = ContourPlan(request.goal)
    }

    func discard() {
        attempt = UUID()
        source = nil
        stage.discard()
        detail = nil
        verifying = false
    }

    nonisolated static func evidence(_ id: String, plan: ContourPlan, engine: Engine) throws -> String {
        let terrain = try AgentImportReview.terrainDetail(id, engine: engine)
        let report = try CatalogJSON.decode(TerrainSourceConflicts.self,
            from: engine.terrainSourceConflicts(layerId: id, sourcesJson: nil))
        let facts = report.recorded
        guard facts.verticalUnit != nil, facts.extent?.count == 4 else {
            throw EngineError.Failed(message: "Check the DEM units and bounds before preparing contours.")
        }
        let current = report.currentDerivedLayerIDs
        for item in engine.listLayers() where item.kind == "vector" {
            guard let lineage = try engine.terrainVectorLineage(layerId: item.id),
                  lineage.contour, lineage.sourceLayerId == id else { continue }
            let settings = try engine.contourSourceInfo(layerId: item.id)
            if settings.interval == plan.interval, settings.feet == plan.feet,
               settings.indexEvery == plan.frequency, settings.base == 0, settings.indexOffset == 0 {
                if !current.contains(item.id) {
                    guard !item.visible else {
                        throw EngineError.Failed(message: "Hide the contours from an earlier DEM in \(item.name) before adding new ones.")
                    }
                    continue
                }
                throw EngineError.Failed(message: "Review the existing contours in \(item.name) before adding another set.")
            }
        }
        let summary = try engine.terrainSummary(layerId: id)
        let scale = summary.mapScaleDenominator.map { " Check at 1∶\($0.formatted())." } ?? " Confirm the print scale."
        return terrain + scale
    }

    func prepare(document: MapDocument, chat: AgentChatModel) async {
        guard let plan, !verifying, resultID == nil, chat.canReviewTool(request, document: document),
              let id = document.state.selectedLayerID, request.layerIDs.contains(id),
              document.state.layers.contains(where: { $0.id == id && $0.kind == "terrain" }) else { return }
        discard()
        verifying = true
        message = nil
        let engine = document.engine, token = attempt
        do {
            let data = try await Task.detached { try Self.evidence(id, plan: plan, engine: engine) }.value
            guard token == attempt else { return }
            verifying = false
            guard chat.canReviewTool(request, document: document), document.state.selectedLayerID == id else { return }
            source = id
            detail = data
            await stage.run(.contours(plan.options(id)), in: document)?.value
            guard token == attempt else { return }
            if stage.featureCount == 0 {
                stage.discard("No contours cross this surface at the requested interval.")
            }
        } catch {
            guard token == attempt else { return }
            verifying = false
            message = tableErrorMessage(error)
        }
    }

    @discardableResult
    func add(document: MapDocument, chat: AgentChatModel) -> Bool {
        guard let plan, let source, source == document.state.selectedLayerID, resultID == nil,
              chat.canReviewTool(request, document: document),
              let count = stage.featureCount, count > 0,
              stage.add(to: document, name: "Contours \(plan.interval.formatted()) \(plan.unit)", action: "Generate Contours"),
              let target = document.state.selectedLayerID else { return false }
        resultID = target
        do { message = try Self.verify(document.engine, layer: target, source: source, plan: plan, count: count) }
        catch { message = "Layer added. Check its lineage, attributes and style before use. " + tableErrorMessage(error) }
        return true
    }

    nonisolated static func verify(_ engine: Engine, layer: String, source: String, plan: ContourPlan, count: UInt64) throws -> String {
        let settings = try engine.contourSourceInfo(layerId: layer)
        let schema = try engine.describeLayer(layerId: layer)
        let rules = try engine.styleRules(layerId: layer).rules
        func weight(_ filter: String) -> Double? {
            guard let rule = rules.first(where: { $0.filter == filter }),
                  case .stroke(let stroke)? = rule.layers.first, case .constant(let value) = stroke.width else { return nil }
            return value
        }
        guard let lineage = try engine.terrainVectorLineage(layerId: layer), lineage.contour,
              lineage.sourceLayerId == source, lineage.featureCount == count,
              settings.interval == plan.interval, settings.indexEvery == plan.frequency, settings.feet == plan.feet,
              settings.indexOffset == 0, settings.base == 0, schema.rowCount == Int64(clamping: count),
              Set(schema.columns.map(\.name)).isSuperset(of: ["is_index", "display_elevation", "elevation_m"]),
              let heavy = weight("is_index"), let light = weight("NOT is_index"), heavy > light else {
            throw EngineError.Failed(message: "The output could not be matched to the prepared surface and line weights.")
        }
        return "\(count) contours verified. Index \(heavy.formatted()) pt, intermediate \(light.formatted()) pt. Check trails at print size."
    }
}

struct AgentContourView: View {
    let review: AgentContourReview
    let document: MapDocument
    let chat: AgentChatModel

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label("Elevation contours", systemImage: "mountain.2").font(.headline)
            if let plan = review.plan {
                Text("Every \(plan.interval.formatted()) \(plan.unit) · index every \(plan.frequency) lines (\(plan.indexInterval.formatted()) \(plan.unit)) · base 0")
                if review.resultID == nil, chat.canReviewTool(review.request, document: document) {
                    Text("Use the original elevation and keep gaps. Fine spacing can imply false precision or obscure trails on steep slopes.")
                    if let detail = review.detail { Text(detail) }
                    if review.verifying || review.stage.request.isLoading {
                        ProgressView().controlSize(.small)
                        Button("Stop") { review.discard() }
                    } else if let count = review.stage.featureCount {
                        Text("\(count) lines ready for review")
                        HStack {
                            Button("Discard") { review.discard() }
                            Button("Add contours") { review.add(document: document, chat: chat) }
                                .disabled(review.source != document.state.selectedLayerID)
                        }
                    } else if let id = document.state.selectedLayerID, review.request.layerIDs.contains(id),
                              let terrain = document.state.layers.first(where: { $0.id == id && $0.kind == "terrain" }) {
                        Text("Source · " + terrain.name)
                        Button("Prepare contours") { Task { await review.prepare(document: document, chat: chat) } }
                    } else { Text("Select a prepared local terrain layer.") }
                } else if review.resultID == nil {
                    Text("The map changed. Check the current elevation input again.")
                }
                if let message = review.message ?? review.stage.message { Text(message) }
            } else { Text("Specify a positive interval in metres or feet and how often to emphasize a line.") }
        }
    }
}

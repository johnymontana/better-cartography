// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct CompoundLayerCandidatesTests {
    @Test func aRequestedCoastlineGlowOffersTheLayerEffectEditAndLayerRead() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "Add an inner glow to the coastline layer.")
        let tools = bridge.generationTools(phase: bridge.router.initialPhase(for: request), request: request)
        let names = Set(tools.map(\.name))
        #expect(names.isSuperset(of: ["layer_effect_set", "layer_tree_list"]))
        #expect(tools.count <= PhaseRouter.maximumTools)
    }

    @Test func compoundStrokeAndOpacityKeepBothActionsAndActualReadsWithinTenTools() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "Set Countries stroke color to '#E11D48', stroke width to 3 points, and layer opacity to 70 percent. Keep its fill unchanged. Then report all three resulting values.")
        let tools = bridge.generationTools(phase: .styleLabels, request: request)
        let names = tools.map(\.name)
        #expect(Set(["style_simple_set", "style_simple_get", "layer_opacity_set", "layer_tree_list"]).isSubset(of: Set(names)))
        #expect(names.count <= PhaseRouter.maximumTools)
        #expect(Array(names.prefix(5)) == ControlToolName.all)
        #expect(Set(names).count == names.count)
        #expect(!names.contains("layer_name_set") && !names.contains("export_raster_run"))
    }

    @Test func onlyRelatedImplementedLayerOperationsCanCrossAPhaseBoundary() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let ranking = bridge.router.ranking
        let request = RoutingRequest(text: "Use style.simple.set and layer.opacity.set; then export a PNG.")
        let ids = Set(ranking.layerTargetCandidates(for: .styleLabels, request: request).map(\.id))
        #expect(ids.contains("layer.opacity.set"))
        #expect(!ids.contains("layer.name.set") && !ids.contains("export.raster.run"))
        #expect(!ranking.layerTargetCandidates(for: .styleLabels,
            request: RoutingRequest(text: "Change the stroke width.")).contains { $0.id == "layer.opacity.set" })
        #expect(!ranking.layerTargetCandidates(for: .styleLabels,
            request: RoutingRequest(text: "Use style.simple.set and layer.opacity.set_extra.")).contains { $0.id == "layer.opacity.set" })
        // A request without layer work in the active phase still needs a switch.
        #expect(!ranking.layerTargetCandidates(for: .control,
            request: RoutingRequest(text: "Set the stroke and opacity.")).contains { $0.id == "layer.opacity.set" })
    }

    @Test func aHostFilteredOrUnavailableLayerActionNeverBecomesACandidate() throws {
        let engine = Engine()
        let manifest = try CapabilityManifest.load(from: engine)
        let style = try #require(manifest.row(id: "style.simple.set"))
        let opacity = try #require(manifest.row(id: "layer.opacity.set"))
        let read = try #require(manifest.row(id: "layer.tree.list"))
        let request = RoutingRequest(text: "Set the stroke width and layer opacity.", requestedOperationIDs: [opacity.id])
        let unavailable = CapabilityRow(id: opacity.id, domain: opacity.domain,
            kind: opacity.kind, summary: opacity.summary, arguments: opacity.arguments,
            availability: .init(state: "pending-adapter"))
        let foreignRows: [CapabilityRow?] = [nil, unavailable]
        for foreign in foreignRows {
            let catalog = try ToolCatalog(manifest: CapabilityManifest(rows: [style, read] + [foreign].compactMap { $0 }),
                invoker: engine, turn: TurnContext(runID: UUID(), startingRevision: 0))
            let ranking = PhaseRanking(catalog: catalog)
            #expect(!ranking.layerTargetCandidates(for: .styleLabels, request: request).contains { $0.id == opacity.id })
            #expect(!ranking.domainTools(for: .styleLabels, request: request).contains { $0.row.id == opacity.id })
        }
    }
}

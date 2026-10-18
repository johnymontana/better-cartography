// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct SimpleStyleCandidatesTests {
    @Test func ordinarySimpleFieldsKeepTheirToolsAndReadsWithoutTheWholeStyleSchema() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let full = try #require(bridge.catalog.tool(named: "layer_style_set"))
        let fullBytes = try JSONEncoder().encode(full.parameters).count
        for text in [
            "Change Countries stroke width to 5 points and preserve its fill and color.",
            "Set Countries stroke color and width, and its opacity to 70 percent.",
            "Set Countries opacity to 70 percent, then change its stroke width.",
            "Make rivers blue.",
        ] {
            let request = RoutingRequest(text: text)
            let phase = bridge.router.initialPhase(for: request)
            let tools = bridge.generationTools(phase: phase, request: request)
            let names = tools.map(\.name)
            #expect(Array(names.prefix(5)) == ControlToolName.all)
            #expect(names.contains("style_simple_set") && names.contains("style_simple_get"))
            #expect(names.contains("layer_tree_list"))
            if text.contains("opacity") { #expect(names.contains("layer_opacity_set")) }
            #expect(!names.contains("layer_style_set") && !names.contains("layer_style_get"))
            #expect(!names.contains("label_override_set") && !names.contains("style_preset_apply"))
            #expect(names.count <= PhaseRouter.maximumTools && Set(names).count == names.count)
            let bytes = try tools.reduce(0) { try $0 + JSONEncoder().encode($1.parameters).count }
            #expect(bytes < fullBytes / 2, "Simple request: \(bytes) schema bytes; whole style alone: \(fullBytes)")
        }
    }

    @Test func explicitAndAdvancedVectorStyleWorkKeepsTheUnchangedTypedTool() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        for text in ["Use layer.style.set to change the stroke.", "Use layer_style_set to change the fill.",
                     "Set a SQL expression for stroke width.", "Set the marker symbol color to red.",
                     "Set the fill color in every rule.", "Set a dashed stroke.", "Set label color to red.",
                     "Change the stroke cap to butt.", "Replace the whole style with a new fill."] {
            let tools = bridge.generationTools(phase: .styleLabels, request: RoutingRequest(text: text))
            let full = try #require(tools.compactMap { $0 as? ManifestTool }.first { $0.name == "layer_style_set" },
                                    "Precise advanced style request: \(text) \(tools.map(\.name))")
            #expect(full.bridged.jsonTextProperties.isEmpty)
            #expect(try SchemaBridgeTests.encoded(full.parameters)["$defs"]?.objectValue?.isEmpty == false)
        }
        let requested = RoutingRequest(text: "Change the stroke.", requestedOperationIDs: ["layer.style.set"])
        #expect(bridge.generationTools(phase: .styleLabels, request: requested).contains { $0.name == "layer_style_set" })
    }

    @Test func mixedRenameStyleAndOpacityKeepEveryActionAndActualReadWithinBudget() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "Rename Countries to QA Countries, change its stroke color and width, and set opacity to 70 percent.")
        let phase = bridge.router.initialPhase(for: request)
        let tools = bridge.generationTools(phase: phase, request: request)
        let names = Set(tools.map(\.name))
        #expect(names.isSuperset(of: ["layer_name_set", "style_simple_set", "layer_opacity_set",
                                     "style_simple_get", "layer_tree_list"]))
        #expect(!names.contains("layer_style_set"))
        #expect(tools.count == PhaseRouter.maximumTools && names.count == tools.count)

        // Lock is selected by the existing row-word ranking, not a special hint.
        let lock = RoutingRequest(text: "Change the stroke width, then lock the layer.")
        let lockNames = Set(bridge.generationTools(phase: .documentData, request: lock).map(\.name))
        #expect(lockNames.contains("layer_lock_set"))
    }

    @Test func opacityAloneNeedsNoWholeStyleOrUnrelatedStyleSetter() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "Set Countries opacity to 70 percent.")
        let tools = bridge.generationTools(phase: bridge.router.initialPhase(for: request), request: request)
        let names = Set(tools.map(\.name))
        #expect(names.contains("layer_opacity_set") && names.contains("layer_tree_list"))
        #expect(!names.contains("layer_style_set") && !names.contains("layer_style_get"))
        #expect(!names.contains("style_simple_set"))
        #expect(tools.count <= PhaseRouter.maximumTools)
    }

    @Test func anExplicitSimpleReadKeepsItsTypedContractWithoutAddingAMutation() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "Use style.simple.get.")
        let tools = bridge.generationTools(phase: bridge.router.initialPhase(for: request), request: request)
        let names = Set(tools.map(\.name))
        #expect(names.contains("style_simple_get") && names.contains("layer_tree_list"))
        #expect(!names.contains("style_simple_set") && !names.contains("layer_style_set"))
        let read = try #require(tools.compactMap { $0 as? ManifestTool }.first { $0.name == "style_simple_get" })
        #expect(read.bridged.jsonTextProperties.isEmpty)
        #expect(try SchemaBridgeTests.encoded(read.parameters)["required"] == .array([.string("layer_id")]))
    }

    @Test func missingShorthandDoesNotHideTheAvailableFullStyleTool() throws {
        let engine = Engine()
        let manifest = try CapabilityManifest.load(from: engine)
        let full = try #require(manifest.row(id: "layer.style.set"))
        let setter = try #require(manifest.row(id: "style.simple.set"))
        let unavailable = CapabilityRow(id: "style.simple.set", domain: "style", kind: "action",
            summary: "Unavailable shorthand", availability: .init(state: "unavailable"))
        for rows in [[full], [full, unavailable], [full, setter]] {
            let catalog = try ToolCatalog(manifest: CapabilityManifest(rows: rows), invoker: engine,
                                          turn: TurnContext(runID: UUID(), startingRevision: 0))
            let tools = PhaseRanking(catalog: catalog).domainTools(for: .styleLabels,
                request: RoutingRequest(text: "Change the stroke color and width."))
            #expect(tools.contains { $0.name == "layer_style_set" })
            #expect(!tools.contains { $0.name == "layer_opacity_set" })
        }
    }
}

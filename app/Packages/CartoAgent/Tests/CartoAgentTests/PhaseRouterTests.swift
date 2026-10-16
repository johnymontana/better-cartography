// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Phase routing over the real manifest (#502): 6 to 10 tools a phase, the control tools
/// always, and no capability a multi-domain request names lost to the first phase.
struct PhaseRouterTests {
    @Test func hostWindowPreservesRankAndInspectionSwitchPromisesMatchTheNextWindow() throws {
        for window in DomainToolWindow.allCases {
            let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), domainWindow: window)
            let request = RoutingRequest(text: "List the layers and report their names without changing the map.")
            let initial = bridge.generationTools(phase: .documentData, request: request, presentation: .frozen(epoch: 0))
            let allRanked = bridge.router.ranking.domainTools(for: .documentData, request: request)
            #expect(initial.map(\.name) == ControlToolName.all + allRanked.prefix(window.rawValue).map(\.name))
            #expect(PhaseRouter.maximumDomainTools == 5 && PhaseRouter.maximumTools == 10)
            #expect(initial.count == ControlToolName.all.count + window.rawValue)
            #expect(!initial.contains { $0.name == "layer_name_set" })
            let inspect = try #require(initial.compactMap { $0 as? InspectTool }.first)
            let description = inspect.inspect(toolName: "layer_name_set")
            let promised = try #require(bridge.controls.pendingPhaseSwitch)
            #expect(description.contains("Next turn presents the inspected tool"))
            #expect(promised.toolNames.contains("layer_name_set"))
            let actual = bridge.nextTurnTools(phase: .documentData, request: request, presentation: .frozen(epoch: 0))
            #expect(actual.map(\.name) == promised.toolNames)
            #expect(actual.count == ControlToolName.all.count + window.rawValue)
            let switcher = try #require(initial.compactMap { $0 as? SwitchPhaseTool }.first)
            let answer = switcher.switchPhase(to: "style_labels", reason: "style_simple_set style_simple_get")
            let switched = try #require(bridge.controls.pendingPhaseSwitch)
            #expect(answer.contains(switched.toolNames.joined(separator: ", ")))
            #expect(bridge.nextTurnTools(phase: .documentData, request: request, presentation: .frozen(epoch: 0)).map(\.name) == switched.toolNames)
        }
    }

    static func bridge() throws -> ToolBridge {
        try ToolBridge(invoker: Engine(), runID: UUID())
    }

    static func names(_ tools: [any Tool]) -> [String] { tools.map(\.name) }

    @Test func everyPhasePresentsSixToTenToolsWithTheControlsFirst() throws {
        let bridge = try Self.bridge()
        for phase in ToolPhase.allCases {
            for text in ["", "make it nicer", "reproject to EPSG:8857, make rivers blue, export a PNG"] {
                let names = Self.names(bridge.generationTools(phase: phase, request: RoutingRequest(text: text), presentation: .frozen(epoch: 0)))
                #expect((6...PhaseRouter.maximumTools).contains(names.count), "\(phase) \(text): \(names)")
                #expect(Array(names.prefix(5)) == ControlToolName.all, "\(phase)")
                #expect(Set(names).count == names.count)
                // Domain tools belong to the phase: its domains or its pinned defaults.
                for name in names.dropFirst(5) {
                    let row = try #require(bridge.catalog.tool(named: name)).row
                    #expect(phase.domains.contains(row.domain) || phase.defaults.contains(row.id), "\(name) in \(phase)")
                }
            }
        }
    }

    @Test func aMultiDomainRequestLosesNoCapability() throws {
        let bridge = try Self.bridge()
        let text = "reproject to EPSG:8857, make rivers blue, export a PNG"
        let plan = bridge.router.plan(for: text)
        #expect(plan == [.documentData, .styleLabels, .output])
        let union = Set(plan.flatMap { Self.names(bridge.generationTools(phase: $0, request: RoutingRequest(text: text), presentation: .frozen(epoch: 0))) })
        for needed in ["projection_crs_set", "layer_style_set", "export_raster_run"] {
            #expect(union.contains(needed), "\(needed) in \(union.sorted())")
        }
        // The first phase alone would not have them all: routing, not luck.
        let first = Set(Self.names(bridge.generationTools(phase: plan[0], request: RoutingRequest(text: text), presentation: .frozen(epoch: 0))))
        #expect(!first.contains("export_raster_run"))
    }

    @Test func requestedAndCitedOperationsRankFirst() throws {
        let bridge = try Self.bridge()
        let requested = RoutingRequest(text: "", requestedOperationIDs: ["view.scale_hidden.list", "layer.tree.ungroup"])
        let names = Self.names(bridge.generationTools(phase: .documentData, request: requested, presentation: .frozen(epoch: 0))).dropFirst(5)
        // Styling is the style phase's work although `layer.style.set` is a layer row.
        let style = Self.names(bridge.generationTools(phase: .styleLabels, request: RoutingRequest(text: "make rivers blue"), presentation: .frozen(epoch: 0)))
        #expect(style[5] == "layer_style_set")
        #expect(Array(names.prefix(2)) == ["layer_tree_ungroup", "view_scale_hidden_list"])
        let cited = Self.names(bridge.generationTools(phase: .terrain, request: RoutingRequest(text: "use terrain_mask_list"), presentation: .frozen(epoch: 0)))
        #expect(cited[5] == "terrain_mask_list")
        // A cited tool name plans its phase.
        #expect(bridge.router.plan(for: "call `terrain_mask_list` then `export_svg_run`") == [.terrain, .output])
        #expect(bridge.router.plan(for: "hello") == [.documentData])
    }

    @Test func aSwitchPhaseChangesTheNextTurnsTools() async throws {
        let bridge = try Self.bridge()
        let before = Self.names(bridge.generationTools(phase: .documentData, request: RoutingRequest(text: "export a PNG"), presentation: .frozen(epoch: 0)))
        #expect(!before.contains("export_raster_run"))
        let tool = try #require(bridge.router.controlTools.compactMap { $0 as? SwitchPhaseTool }.first).presenting(.frozen(epoch: 0))
        let answer = tool.switchPhase(to: "output", reason: "export a PNG")
        #expect(answer.hasPrefix("phase output is active from the next turn; tools: discover_capabilities, inspect, switch_phase, ask_user, finish, "))
        #expect(answer.contains("export_raster_run"))
        let next = try #require(bridge.controls.takePhaseSwitch())
        #expect(next.phase == .output && next.reason == "export a PNG")
        #expect(bridge.controls.takePhaseSwitch() == nil)
        let after = Self.names(bridge.generationTools(phase: next.phase, request: RoutingRequest(text: next.reason), presentation: .frozen(epoch: 0)))
        #expect(after.contains("export_raster_run"))
        #expect(Array(after.prefix(5)) == ControlToolName.all)
        #expect(tool.switchPhase(to: "everything", reason: "x").hasPrefix("Unknown phase everything"))
    }

    @Test func thePhaseDefaultsAndHintsNameRealRows() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        for phase in ToolPhase.allCases {
            #expect(phase.defaults.count == PhaseRouter.maximumDomainTools)
            for id in phase.defaults {
                #expect(manifest.row(id: id) != nil, "\(phase) default \(id)")
            }
        }
        for (word, ids) in ToolPhase.hints {
            for id in ids { #expect(manifest.row(id: id) != nil, "hint \(word) → \(id)") }
        }
        // Every manifest domain has a phase.
        let unphased = Set(manifest.rows.map(\.domain)).subtracting(ToolPhase.allCases.flatMap(\.domains))
        #expect(unphased.isEmpty, "\(unphased)")
    }

    @Test func theInitialPhaseFallsBackToThePreviousOne() throws {
        let router = try Self.bridge().router
        #expect(router.initialPhase(for: RoutingRequest(text: "add a hillshade")) == .terrain)
        #expect(router.initialPhase(for: RoutingRequest(text: "and again", previousPhase: .output)) == .output)
        #expect(router.initialPhase(for: RoutingRequest(text: "and again")) == .documentData)
    }
}

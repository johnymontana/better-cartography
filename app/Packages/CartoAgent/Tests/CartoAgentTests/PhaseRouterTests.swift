// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Phase routing over the real manifest (#502): 6 to 10 tools a phase, the control tools
/// always, and no capability a multi-domain request names lost to the first phase.
struct PhaseRouterTests {
    static func bridge() throws -> ToolBridge {
        try ToolBridge(invoker: Engine(), runID: UUID())
    }

    static func names(_ tools: [any Tool]) -> [String] { tools.map(\.name) }

    @Test func everyPhasePresentsSixToTenToolsWithTheControlsFirst() throws {
        let bridge = try Self.bridge()
        for phase in ToolPhase.allCases {
            for text in ["", "reproject to EPSG:8857, make rivers blue, export a PNG"] {
                let names = Self.names(bridge.generationTools(phase: phase, request: RoutingRequest(text: text)))
                #expect((6...PhaseRouter.maximumTools).contains(names.count), "\(phase) \(text): \(names)")
                #expect(Array(names.prefix(5)) == ControlToolName.all, "\(phase)")
                #expect(Set(names).count == names.count)
                // Phase tools belong to its domains/defaults, or supply the actual
                // layer IDs its selected operations require.
                for name in names.dropFirst(5) {
                    let row = try #require(bridge.catalog.tool(named: name)).row
                    #expect(PhaseRouter.collaborationRoute(for: RoutingRequest(text: text)) == .proposal
                        || phase.domains.contains(row.domain) || phase.defaults.contains(row.id)
                        || (row.id == "layer.tree.list" && row.isImplemented && row.kind == "inspect")
                        || (phase == .styleLabels && row.id == "agent.proposal.begin"), "\(name) in \(phase)")
                }
            }
        }
    }

    @Test func inspectingLayerStyleKeepsTheStyleReadAndItsLayerLookup() throws {
        let bridge = try Self.bridge()
        let request = RoutingRequest(text: "Inspect the layer style", previousPhase: .documentData)
        let names = Self.names(bridge.generationTools(phase: .styleLabels, request: request))
        #expect(names.contains("layer_style_get"), "\(names)")
        #expect(names.contains("layer_tree_list"), "\(names)")
        #expect(names.count <= PhaseRouter.maximumTools)
    }

    @Test func subjectiveProposalRequestsExposeStagingWithinTheExistingToolBudget() throws {
        let bridge = try Self.bridge()
        for text in ["Make this trail stand out for print", "Create a proposal for a clearer trail style"] {
            let request = RoutingRequest(text: text)
            let phase = bridge.router.initialPhase(for: request)
            let tools = Self.names(bridge.generationTools(phase: phase, request: request))
            #expect(tools.contains("agent_proposal_begin"))
            #expect(tools.count <= PhaseRouter.maximumTools)
            #expect(!tools.contains("agent_proposal_apply"))
        }
        let style = Self.names(bridge.generationTools(phase: .styleLabels,
            request: RoutingRequest(text: "Make this trail stand out for print")))
        #expect(style.contains("agent_proposal_begin"))
    }

    @Test func aMultiDomainRequestLosesNoCapability() throws {
        let bridge = try Self.bridge()
        let text = "reproject to EPSG:8857, make rivers blue, export a PNG"
        let plan = bridge.router.plan(for: text)
        #expect(plan == [.documentData, .styleLabels, .output])
        let union = Set(plan.flatMap { Self.names(bridge.generationTools(phase: $0, request: RoutingRequest(text: text))) })
        for needed in ["projection_crs_set", "style_simple_set", "export_raster_run"] {
            #expect(union.contains(needed), "\(needed) in \(union.sorted())")
        }
        // The first phase alone would not have them all: routing, not luck.
        let first = Set(Self.names(bridge.generationTools(phase: plan[0], request: RoutingRequest(text: text))))
        #expect(!first.contains("export_raster_run"))
    }

    @Test func requestedAndCitedOperationsRankFirst() throws {
        let bridge = try Self.bridge()
        let requested = RoutingRequest(text: "", requestedOperationIDs: ["view.scale_hidden.list", "layer.tree.ungroup"])
        let names = Self.names(bridge.generationTools(phase: .documentData, request: requested)).dropFirst(5)
        // Styling is the style phase's work although `layer.style.set` is a layer row.
        let style = Self.names(bridge.generationTools(phase: .styleLabels, request: RoutingRequest(text: "make rivers blue")))
        #expect(style[5] == "style_simple_set")
        #expect(Array(names.prefix(2)) == ["layer_tree_ungroup", "view_scale_hidden_list"])
        let cited = Self.names(bridge.generationTools(phase: .terrain, request: RoutingRequest(text: "use terrain_mask_list")))
        #expect(cited[5] == "terrain_mask_list")
        // A cited tool name plans its phase.
        #expect(bridge.router.plan(for: "call `terrain_mask_list` then `export_svg_run`") == [.terrain, .output])
        #expect(bridge.router.plan(for: "hello") == [.documentData])
    }

    @Test func lockRequestsKeepTheLayerSetterAndTreeReadWithinTheBudget() throws {
        let bridge = try Self.bridge()
        for text in ["List layers and set the layer locked", "Unlock the selected layer"] {
            let names = Self.names(bridge.generationTools(phase: .documentData, request: RoutingRequest(text: text)))
            #expect(names.count <= PhaseRouter.maximumTools)
            #expect(names.contains("layer_tree_list"))
            #expect(names.contains("layer_lock_set"))
        }
        for target in ["page", "frame", "agent constraints"] {
            let text = "List layers and lock the \(target)"
            let names = Self.names(bridge.generationTools(phase: .documentData, request: RoutingRequest(text: text)))
            #expect(names.dropFirst(ControlToolName.all.count).first == "layer_tree_list")
            #expect(!names.dropFirst(ControlToolName.all.count).prefix(2).contains("layer_lock_set"))
        }
    }

    @Test func aSwitchPhaseChangesTheNextTurnsTools() async throws {
        let bridge = try Self.bridge()
        let before = Self.names(bridge.generationTools(phase: .documentData, request: RoutingRequest(text: "export a PNG")))
        #expect(!before.contains("export_raster_run"))
        let tool = try #require(bridge.router.controlTools.compactMap { $0 as? SwitchPhaseTool }.first)
        let answer = tool.switchPhase(to: "output", reason: "export a PNG")
        #expect(answer.hasPrefix("phase output is active from the next turn; tools: discover_capabilities, inspect, switch_phase, ask_user, finish, "))
        #expect(answer.contains("export_raster_run"))
        let next = try #require(bridge.controls.takePhaseSwitch())
        #expect(next.phase == .output && next.reason == "export a PNG")
        #expect(bridge.controls.takePhaseSwitch() == nil)
        let after = Self.names(bridge.generationTools(phase: next.phase, request: RoutingRequest(text: next.reason)))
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
        for (word, ids) in ToolPhase.rankingHints {
            for id in ids { #expect(manifest.row(id: id) != nil, "ranking hint \(word) → \(id)") }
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

    @Test func explicitConstraintOperationOutranksIncidentalMapAndLabelWords() throws {
        let bridge = try Self.bridge()
        let text = "Add an active preserve_manual_labels constraint for this map, lasting until revoked: keep my manual label placements. Use agent.constraint.add and verify its constraint ID. Do not edit the map."
        let request = RoutingRequest(text: text, previousPhase: .styleLabels)
        #expect(bridge.router.initialPhase(for: request) == .control)
        #expect(bridge.router.plan(for: text).first == .control)
        #expect(Self.names(bridge.generationTools(phase: .control, request: request))[5] == "agent_constraint_add")
        #expect(bridge.router.initialPhase(for: RoutingRequest(text: "Keep my labels unchanged",
            requestedOperationIDs: ["agent.constraint.add"])) == .control)
        let ordinary = RoutingRequest(text: "Add an active user constraint to preserve my manual labels in this document.")
        #expect(bridge.router.initialPhase(for: ordinary) == .control)
        #expect(bridge.router.plan(for: ordinary.text).first == .control)
        #expect(Self.names(bridge.generationTools(phase: .control, request: ordinary)).contains("agent_constraint_add"))
    }

    @Test func explicitOperationsKeepTextOrderAndRequireCompleteNames() throws {
        let router = try Self.bridge().router
        #expect(Array(router.plan(for: "Use export_svg_run, then terrain_mask_list for this layer.").prefix(2))
            == [.output, .terrain])
        #expect(router.initialPhase(for: RoutingRequest(text: "Use terrain_mask_list.", previousPhase: .output)) == .terrain)
        #expect(router.initialPhase(for: RoutingRequest(text: "Inspect the layer using agent_constraint_additional.")) == .documentData)
    }

    @Test func layerIDOperationsKeepARealTreeReadWithinTheSameToolBudget() throws {
        let bridge = try Self.bridge()
        for (phase, text, action) in [
            (ToolPhase.documentData, "Rename Countries to QA Countries and confirm its current name.", "layer_name_set"),
            (.styleLabels, "Set Countries stroke color and width.", "style_simple_set"),
            (.terrain, "Use terrain.pipeline.get for this map.", "terrain_pipeline_get"),
        ] {
            let request = RoutingRequest(text: text)
            let names = Self.names(bridge.generationTools(phase: phase, request: request))
            #expect(names.contains(action))
            #expect(names.contains("layer_tree_list"))
            #expect(names.count <= PhaseRouter.maximumTools)
            #expect(Set(names).count == names.count)
        }
        let query = RoutingRequest(text: "Use layer.tree.query then layer.name.set.")
        let names = bridge.router.ranking.domainTools(for: .documentData, request: query, limit: 2).map(\.name)
        #expect(names == ["layer_tree_query", "layer_name_set"], "An already-selected paged ID read needs no extra slot")
    }

    @Test func compoundStylingStartsWithTheFirstRequestedActionAndKeepsLaterPhases() throws {
        let bridge = try Self.bridge()
        let text = "Set Countries stroke color to '#E11D48', stroke width to 3 points, and layer opacity to 70 percent. Keep its fill unchanged. Then report all three resulting values."
        let request = RoutingRequest(text: text)
        #expect(bridge.router.initialPhase(for: request) == .styleLabels)
        #expect(bridge.router.plan(for: text).prefix(2) == [.styleLabels, .documentData])
        let names = Self.names(bridge.generationTools(phase: .styleLabels, request: request))
        #expect(names.contains("style_simple_set") && names.contains("layer_tree_list"))
        #expect(names.count <= PhaseRouter.maximumTools)
        #expect(bridge.router.plan(for: "Set opacity to 70 percent, then change the stroke color.").prefix(2)
            == [.documentData, .styleLabels])
        #expect(bridge.router.plan(for: "Export a PNG, then reproject the layer.").prefix(2)
            == [.output, .documentData])
    }

    @Test func prerequisiteReadsCannotEscapeTheHostCatalogOrAddUnavailableTools() throws {
        let engine = Engine()
        let manifest = try CapabilityManifest.load(from: engine)
        let rename = try #require(manifest.row(id: "layer.name.set"))
        let style = try #require(manifest.row(id: "style.simple.set"))
        let missing = try ToolCatalog(manifest: CapabilityManifest(rows: [rename]), invoker: engine,
                                      turn: TurnContext(runID: UUID(), startingRevision: 0))
        #expect(PhaseRanking(catalog: missing).domainTools(for: .documentData,
            request: RoutingRequest(text: "Rename Countries")).map(\.name) == ["layer_name_set"])
        let unavailableRead = CapabilityRow(id: "layer.tree.list", domain: "layer", kind: "inspect", summary: "Unavailable control",
            availability: .init(state: "unavailable"))
        let scoped = try ToolCatalog(manifest: CapabilityManifest(rows: [style, unavailableRead]), invoker: engine,
                                     turn: TurnContext(runID: UUID(), startingRevision: 0))
        #expect(PhaseRanking(catalog: scoped).domainTools(for: .styleLabels,
            request: RoutingRequest(text: "Set the stroke width")).map(\.name) == ["style_simple_set"])
        let availableRead = try #require(manifest.row(id: "layer.tree.list"))
        let unavailableQuery = CapabilityRow(id: "layer.tree.query", domain: "layer", kind: "inspect", summary: "Unavailable control",
            availability: .init(state: "unavailable"))
        let fillers = try ["asset.file.import", "asset.file.list", "data.file.import"].map { try #require(manifest.row(id: $0)) }
        let fallback = try ToolCatalog(manifest: CapabilityManifest(rows: [rename] + fillers + [unavailableQuery, availableRead]),
            invoker: engine, turn: TurnContext(runID: UUID(), startingRevision: 0))
        let names = PhaseRanking(catalog: fallback).domainTools(for: .documentData,
            request: RoutingRequest(text: "Use layer.name.set, asset.file.import, asset.file.list, data.file.import, then layer.tree.query.")).map(\.name)
        #expect(names.count == PhaseRouter.maximumDomainTools)
        #expect(names.first == "layer_name_set" && names.last == "layer_tree_list")
        #expect(!names.contains("layer_tree_query"), "An unavailable query cannot stand in for an actual ID read")
    }

    /// #911: "what is selected?" starts in the control phase with the host's
    /// selection and the project card first, which name the page items, their
    /// kinds, locks and frames by id; "this page" ranks them first in it too.
    /// The ranking hints choose no phase: a styling or catalog request that
    /// names the selection keeps its route.
    @Test func selectionAndPageQuestionsReadTheSelectionAndTheCard() throws {
        let bridge = try Self.bridge()
        for request in [RoutingRequest(text: "What is selected?"), RoutingRequest(text: "Describe my selection"),
                        RoutingRequest(text: "What is on this page?", previousPhase: .control)] {
            let text = request.text
            #expect(bridge.router.initialPhase(for: request) == .control, "\(text)")
            let names = Self.names(bridge.generationTools(phase: .control, request: request)).dropFirst(5)
            #expect(Array(names.prefix(2)) == ["host_selection_get", "agent_context_get"], "\(text): \(names)")
        }
        #expect(bridge.router.initialPhase(for: RoutingRequest(text: "Make the selected layer blue")) == .styleLabels)
        #expect(bridge.router.plan(for: "What is on this page?") == [.documentData], "no phase is chosen by a ranking hint")
        #expect(PhaseRouter.isCatalogDataRequest(.init(text: "Add data: elevation for the selected polygon")))
    }
}

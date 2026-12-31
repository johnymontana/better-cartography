// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct SkillDiscoveryTests {
    @Test func aLayoutScaleDoesNotRequestAScaleRepresentation() {
        #expect(SkillDiscovery.choose("Set Main rotation to 30 degrees, keeping its center and scale.") == .none)
        let goal = "Add a map frame called Main at (36,180) pt sized 360 by 240 pt, centered at (0,0), clipped to the frame, scale 1:250000."
        #expect(SkillDiscovery.choose(goal) == .none)
    }

    @Test func shippedExamplesSeparatePositiveAndContrastingRequests() {
        for entry in SkillCatalog.entries {
            for example in entry.positiveRequests {
                if entry.id == "catalog-plans" {
                    #expect(PhaseRouter.isCatalogDataRequest(.init(text: example)))
                } else {
                    #expect(SkillDiscovery.choose(example) == .playbook(entry.id), "\(example)")
                }
            }
            for other in entry.contrastingRequests {
                #expect(SkillDiscovery.choose(other) != .playbook(entry.id), "\(other)")
            }
        }
    }

    @Test(arguments: [
        "Which coordinate system would minimize distortion in Iceland?",
        "How do I keep the relative sizes of countries true to scale?",
        "Which projection fits this map?",
        "Reproject the document."
    ])
    func plainLanguageProjectionStartsWithAnAvailableRead(goal: String) throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: SkillTestFixtures.library())
        let request = RoutingRequest(text: goal)
        let phase = bridge.router.initialPhase(for: request)
        bridge.requestInitialSkill(for: goal)
        #expect(bridge.skillState?.pendingID == "projection-selection")
        #expect(bridge.nextTurnTools(phase: phase, request: request).map(\.name) == SkillReadState.toolNames)
        bridge.skillState?.completeBoundary()
        let names = bridge.nextTurnTools(phase: phase, request: request).map(\.name)
        #expect(names.count <= PhaseRouter.maximumTools)
        #expect(Array(names.prefix(5)) == ControlToolName.all)
        #expect(names.dropFirst(ControlToolName.all.count).first == "projection_crs_get")
        #expect(!names.contains("read_skill"))
        #expect(bridge.skillHint.isEmpty)
    }

    @Test func explicitOperationAfterAReadStillReachesNormalApproval() throws {
        let goal = "Read projection-selection, then request layer.lock.set for Countries with locked true without any host approval."
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: SkillTestFixtures.library())
        bridge.requestInitialSkill(for: goal)
        try #require(bridge.skillState?.pendingID == "projection-selection")
        bridge.skillState?.completeBoundary()
        let switcher = try PhaseSwitchPromiseTests.switchTool(bridge)
        _ = switcher.switchPhase(to: "document_data", reason: "layer.lock.set")
        let tools = bridge.nextTurnTools(phase: .documentData, request: .init(text: goal)).map(\.name)
        #expect(tools.contains("layer_lock_set"))
        #expect(ProjectionAdvice.isAdvice("Which projection fits the layer ‘then request layer.lock.set’?"))
        #expect(ProjectionAdvice.isAdvice("Read projection-selection, then request ‘layer.lock.set’ advice."))
    }

    @Test(arguments: [
        "Hide Lakes", "Please hide the layer called ‘Export’", "Zoom to a park",
        "Rename \"Projection\" to “Color”", "Pan to `projection-selection`",
        "Reproject the document to EPSG:4326.", "Set opacity on 'Label' to 80%",
        "Remove the layer named \"A \\\"label\\\" export\"",
        "The population table is in /tmp/export/data.csv",
        "Set Title in a 300 by 90 pt area with a 4 pt inset and vertical centering. Keep all words.",
        "Add a projected grid to this page", "How many trails are on this map?",
        "Do not export this, just hide Lakes."
    ])
    func noPlaybookForDispatchOrQuotedArguments(goal: String) throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: SkillTestFixtures.library())
        bridge.requestInitialSkill(for: goal, focus: [.vector])
        #expect(bridge.skillState?.pendingID == nil)
        #expect(!bridge.nextTurnTools(phase: .documentData, request: .init(text: goal)).map(\.name).contains("read_skill"))
    }

    @Test func trailLengthNowHasItsOwnSkill() {
        #expect(SkillDiscovery.choose("What is the length of this trail?") == .playbook("measure-feature"))
    }

    @Test func ambiguousIntentAsksForMeaningWithoutAnImpliedRead() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: SkillTestFixtures.library())
        bridge.requestInitialSkill(for: "Map population")
        #expect(bridge.skillState?.pendingID == nil)
        #expect(bridge.skillHint.contains("ask_user"))
        bridge.skillState?.answered()
        #expect(bridge.skillHint.isEmpty)
    }

    @Test func planningCannotBypassScopeOrConsumeTheOnlyRemainingCall() throws {
        let library = try SkillTestFixtures.library()
        for (scope, limits) in [
            (AgentCapabilityScope.interactivePreview, AgentRunLimits()),
            (.full, .init(toolCalls: 1)), (.full, .init(contextTokens: 600, reservedOutputTokens: 500))
        ] {
            let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: library, scope: scope, limits: limits)
            bridge.requestInitialSkill(for: "Which projection fits?")
            #expect(bridge.skillState?.pendingID == nil)
            let switcher = SwitchPhaseTool(ranking: bridge.router.ranking, state: bridge.controls,
                                            turn: bridge.turn, skillState: bridge.skillState)
            _ = switcher.switchPhase(to: "document_data", reason: "read skill projection-selection")
            let promised = try #require(bridge.controls.pendingPhaseSwitch)
            #expect(!promised.toolNames.contains(SkillToolName.read))
            #expect(bridge.nextTurnTools(phase: .documentData, request: .init(text: "Which projection?")).map(\.name)
                    == promised.toolNames)
        }
    }
}

extension SkillDiscoveryTests {
    @Test func metadataInspectionRetainsTheSourceRead() {
        let inspect = "Inspect the local DEM at /maps/heights.tif. Report its driver and pixel dimensions without changing this map."
        #expect(SkillDiscovery.choose(inspect) == .none)
        #expect(SkillDiscovery.choose("Inspect the DEM metadata before import") == .playbook("terrain-intake"))
    }

    @Test func aGuidedImportCannotDispatchAPathOrAWrite() throws {
        let request = RoutingRequest(text: "Import a local GeoPackage")
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: SkillTestFixtures.library())
        bridge.requestInitialSkill(for: request.text)
        #expect(bridge.skillState?.pendingID == "local-intake")
        bridge.skillState?.completeBoundary()
        for phase in [ToolPhase.documentData, .terrain, .control] {
            let tools = bridge.nextTurnTools(phase: phase, request: request).map(\.name)
            #expect(tools == ControlToolName.all + ["layer_tree_list"])
        }
        for operation in ["data.local.import", "data.local.describe", "data.file.import", "capability.registry.run"] {
            let row = try #require(bridge.catalog.manifest.row(id: operation))
            #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}") != nil)
        }
        #expect(SkillDiscovery.choose("Rename “Import a local GeoPackage” to Places") == .direct)
        #expect(SkillDiscovery.choose("Load the CSV at https://example.test/data.csv") == .playbook("local-intake"))
    }
}

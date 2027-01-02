// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// #564: the next turn's tool set is the one the `switch_phase` answer promised, ranked
/// for the same request, and a switch applies once.
struct PhaseSwitchPromiseTests {
    static func names(_ tools: [any Tool]) -> [String] { tools.map(\.name) }

    /// The tool names a `switch_phase` answer lists.
    static func promised(_ answer: String) throws -> [String] {
        let list = try #require(answer.components(separatedBy: "; tools: ").last)
        return list.components(separatedBy: ", ")
    }

    static func switchTool(_ bridge: ToolBridge) throws -> SwitchPhaseTool {
        try #require(bridge.router.controlTools.compactMap { $0 as? SwitchPhaseTool }.first)
    }

    @Test func theSwitchCarriesItsRequestAndTools() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        for (phase, reason) in [("output", "export a PNG"), ("terrain", "add a hillshade and contour lines"),
                                ("style_labels", "make rivers blue"), ("control", "")] {
            let answer = try Self.switchTool(bridge).switchPhase(to: phase, reason: reason)
            let next = try #require(bridge.controls.takePhaseSwitch())
            #expect(next.phase.rawValue == phase)
            #expect(next.request == RoutingRequest(text: reason))
            #expect(next.toolNames == (try Self.promised(answer)))
            #expect(Self.names(bridge.generationTools(for: next)) == next.toolNames)
            #expect(Array(next.toolNames.prefix(5)) == ControlToolName.all)
        }
    }

    @Test func guidedImportSwitchPromisesOnlyTheLayerListAfterPreflight() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: SkillTestFixtures.library())
        let goal = RoutingRequest(text: "Import a local GeoPackage")
        bridge.requestInitialSkill(for: goal.text)
        try #require(bridge.skillState?.pendingID == "local-intake")
        bridge.skillState?.completeBoundary()
        let answer = try Self.switchTool(bridge).switchPhase(to: "document_data", reason: "data.local.import")
        let promised = try Self.promised(answer)
        #expect(promised == ControlToolName.all + ["layer_tree_list"])
        #expect(bridge.controls.pendingPhaseSwitch?.toolNames == promised)
        #expect(Self.names(bridge.nextTurnTools(phase: .documentData, request: goal)) == promised)
    }

    @Test func schemaReviewsExposeOnlyTheirInspectionsAcrossPhaseSwitches() throws {
        let library = try SkillTestFixtures.library()
        let schema = ControlToolName.all + ["layer_tree_list", "data_layer_describe"]
        let classification = schema + ["style_thematic_list", "style_thematic_get"]
        for (text, skill, expected) in [
            ("Match this spreadsheet by district_id", "join-attributes", schema),
            (RateMapRequest.classify, "thematic-fill", classification),
            ("Size the town circles by the number of visitors", "proportional-symbols", classification)
        ] {
            let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: library)
            let goal = RoutingRequest(text: text)
            let phase = bridge.router.initialPhase(for: goal)
            bridge.turn.requireRoute(forGoal: goal, ranking: bridge.router.ranking)
            bridge.requestInitialSkill(for: text, focus: [.vector])
            try #require(bridge.skillState?.pendingID == skill)
            #expect(Self.names(bridge.nextTurnTools(phase: phase, request: goal)) == SkillReadState.toolNames)
            bridge.skillState?.completeBoundary()
            #expect(Self.names(bridge.nextTurnTools(phase: phase, request: goal)) == expected)
            for (next, reason) in [("style_labels", "data.layer.describe"), ("document_data", "data.layer.describe"),
                                   ("output", "export.raster.run")] {
                let answer = try Self.switchTool(bridge).switchPhase(to: next, reason: reason)
                #expect(try Self.promised(answer) == expected)
                #expect(Self.names(bridge.nextTurnTools(phase: phase, request: goal)) == expected)
            }
            for id in ["agent.proposal.begin", "data.join.apply", "style.thematic.apply", "export.raster.run"] {
                let row = try #require(bridge.catalog.manifest.row(id: id))
                #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}") != nil)
            }
        }
    }

    @Test func schemaReviewsNeedAMatchingHostRequestAndEligibleRead() throws {
        let library = try SkillTestFixtures.library()
        let goal = RoutingRequest(text: RateMapRequest.classify)
        let preview = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: library, scope: .interactivePreview)
        preview.turn.requireRoute(forGoal: goal, ranking: preview.router.ranking)
        preview.requestInitialSkill(for: goal.text)
        #expect(preview.skillState?.pendingID == nil)
        #expect(preview.turn.schemaReviewTools(preview.router.ranking, after: preview.skillState?.deliveredID) == nil)

        let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: library)
        bridge.turn.requireRoute(forGoal: goal, ranking: bridge.router.ranking)
        _ = try Self.switchTool(bridge).switchPhase(to: "document_data", reason: "read skill join-attributes")
        #expect(Self.names(bridge.nextTurnTools(phase: .documentData, request: goal)) == SkillReadState.toolNames)
        bridge.skillState?.completeBoundary()
        #expect(bridge.skillState?.deliveredID == "join-attributes")
        #expect(bridge.turn.schemaReviewTools(bridge.router.ranking, after: bridge.skillState?.deliveredID) == nil)

        let circles = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: library)
        circles.turn.requireRoute(forGoal: .init(text: "Size the town circles by the number of visitors"),
                                  ranking: circles.router.ranking)
        #expect(circles.turn.schemaReviewTools(circles.router.ranking, after: "thematic-fill") == nil)
        let apply = try #require(circles.catalog.manifest.row(id: "style.thematic.apply"))
        #expect(circles.turn.collaborationRefusal(row: apply, argumentsJSON: "{}") != nil)
    }

    @Test func nextTurnToolsConsumesTheSwitchOnce() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let fallback = RoutingRequest(text: "which layers are there?")
        let plain = Self.names(bridge.generationTools(phase: .documentData, request: fallback))
        #expect(Self.names(bridge.nextTurnTools(phase: .documentData, request: fallback)) == plain)
        let answer = try Self.switchTool(bridge).switchPhase(to: "output", reason: "export a PNG")
        let promised = try Self.promised(answer)
        #expect(promised.contains("export_raster_run"))
        #expect(Self.names(bridge.nextTurnTools(phase: .documentData, request: fallback)) == promised)
        // Taken: the turn after presents the given phase again.
        #expect(bridge.controls.takePhaseSwitch() == nil)
        #expect(Self.names(bridge.nextTurnTools(phase: .documentData, request: fallback)) == plain)
        // An unknown phase records nothing.
        #expect(try Self.switchTool(bridge).switchPhase(to: "nowhere", reason: "x").hasPrefix("Unknown phase"))
        #expect(Self.names(bridge.nextTurnTools(phase: .documentData, request: fallback)) == plain)
    }

    /// Through a real `LanguageModelSession`: the `switch_phase` output the model read
    /// names exactly the tools the next turn's session gets.
    @Test func aSessionsNextTurnGetsThePromisedTools() async throws {
        let engine = Engine()
        let directory = try TemporaryDirectory()
        let path = directory.url.appendingPathComponent("unapproved.png").path
        let arguments = JSONValue.object(["path": .string(path), "format": .string("png")]).jsonText
        let bridge = try ToolBridge(invoker: engine, runID: UUID())
        let first = try await FakeProviderRoutingTests.run([("switch_phase", #"{"phase": "output", "reason": "export a PNG"}"#)],
                                                            bridge: bridge, phase: .documentData,
                                                            text: "reproject, then export a PNG")
        let answer = try #require(FakeProviderRoutingTests.outputs(first).first).text
        let promised = try Self.promised(answer)

        bridge.beginTurn()
        let tools = bridge.nextTurnTools(phase: .documentData, request: RoutingRequest(text: "reproject, then export a PNG"))
        #expect(Self.names(tools) == promised)
        let provider = Fixtures.textProvider([
            FakeTurn(steps: [.toolCall(name: "export_raster_run", argumentsJSON: arguments)]),
            FakeTurn(steps: [.text("Done.")]),
        ])
        let result = try await provider.generate(GenerationRequest(instructions: "You edit a map.", prompt: Prompt("export a PNG"),
                                                                   tools: tools)).result()
        let output = try #require(FakeProviderRoutingTests.outputs(result).first)
        #expect(output.text.hasPrefix("outcome: needs_approval\noperation: export.raster.run\napproval_id: "))
        #expect(output.text.contains("effect: file_overwrite\nscope: export.raster.run"))
        #expect(engine.jobList().isEmpty && engine.revision() == 0)
        #expect(FileManager.default.fileExists(atPath: directory.url.path))
        #expect(!FileManager.default.fileExists(atPath: path))
    }
}

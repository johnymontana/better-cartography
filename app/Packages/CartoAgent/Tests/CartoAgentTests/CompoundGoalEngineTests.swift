// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// Production SDK/runner plus actual engine edits. The model is scripted, so this
/// proves shared execution and evidence mechanisms, not System/MLX goal quality.
@Suite(.timeLimit(.minutes(1)), .serialized)
struct CompoundGoalEngineTests {
    @Test func importThenStyleUsesTheActualNewIdentifierAndFreshValues() async throws {
        let directory = try TemporaryDirectory()
        let source = directory.url.appending(path: "rivers.geojson")
        try BridgeFixtures.squareGeoJSON.write(to: source, atomically: true, encoding: .utf8)
        let args = JSONValue.object(["path": .string(source.path), "name": .string("New Rivers")])
        let plan = try GoalScript.json(["version": 1, "steps": [
            ["id": "import", "description": "Import the requested local file", "kind": "effect", "operation_id": "data.file.import", "arguments": ["path": source.path, "name": "New Rivers"]],
            ["id": "style", "description": "Style the newly imported layer", "kind": "effect", "operation_id": "style.simple.set", "arguments": ["stroke": "#1D4ED8", "width": 2], "bindings": [["argument": "layer_id", "from_step": "import", "pointer": "/id"]]],
            ["id": "values", "description": "Verify the new layer's final style", "kind": "verification", "operation_id": "style.simple.get", "arguments": [:], "bindings": [["argument": "layer_id", "from_step": "import", "pointer": "/id"]], "result_checks": [["pointer": "/stroke", "equals": "#1d4ed8"], ["pointer": "/width", "equals": 2]], "verifies": ["import", "style"]],
            ["id": "answer", "description": "Report the actual imported layer and resulting values", "kind": "answer"],
        ]])
        let script: [FakeTurn] = [
            GoalScript.plan(plan, reason: "data_file_import"),
            FakeTurn(steps: [.toolCall(name: "data_file_import", argumentsJSON: args.jsonText)]),
            FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"style_labels","reason":"style_simple_set style_simple_get"}"#)]),
            FakeTurn(steps: [.toolCallWithArguments(name: "style_simple_set", arguments: { transcript in
                let id = try GoalScript.result("data_file_import", in: transcript)["id"]
                guard let id else { throw GoalScript.Missing(fact: "Created layer ID") }
                return JSONValue.object(["layer_id": id, "stroke": .string("#1D4ED8"), "width": .integer(2)]).jsonText
            })]),
            FakeTurn(steps: [.toolCallWithArguments(name: "style_simple_get", arguments: { transcript in
                let id = try GoalScript.result("data_file_import", in: transcript)["id"]
                guard let id else { throw GoalScript.Missing(fact: "Created layer ID") }
                return JSONValue.object(["layer_id": id]).jsonText
            })]),
            GoalScript.finish("Imported New Rivers and verified its blue 2-point stroke.", witnesses: [("import", 2), ("style", 4), ("values", 5)], answers: ["answer"]),
        ]
        let engine = Engine()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        defer { store.close() }
        let conversation = try store.createConversation(title: "Actual import then style")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider(script), role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator, store: store, conversationID: conversation)
        let events = runner.subscribe()
        _ = try await runner.start(goal: "Import the local rivers file as New Rivers, set its stroke to #1D4ED8 and width to2 points, then report the resulting values.", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(summary.goalEvidence?.isComplete == true)
        #expect(engine.listLayers().count == 1 && engine.revision() == 2)
        let layer = try #require(engine.listLayers().first)
        let style = Outcome.decode(try engine.invoke(operationId: "style.simple.get", argumentsJson: JSONValue.object(["layer_id": .string(layer.id)]).jsonText, expectedRevision: nil, idempotencyKey: nil))
        if case .success(_, let values, _) = style {
            #expect(values["stroke"] == .string("#1d4ed8"))
            #expect(values["width"] == .integer(2))
        } else { Issue.record("Actual final style must be inspectable") }
        #expect(summary.toolCompletions.filter { $0.operationID == "data.file.import" }.count == 1)
        #expect(summary.toolCompletions.filter { $0.operationID == "style.simple.set" }.count == 1)
    }
}

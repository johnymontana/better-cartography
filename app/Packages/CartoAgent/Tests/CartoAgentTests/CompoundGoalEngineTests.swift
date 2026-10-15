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
    @Test func groupThenRenameGroundsTheIDArrayAndBindsTheActualCreatedGroup() async throws {
        let directory = try TemporaryDirectory()
        let source = directory.url.appending(path: "two.geojson")
        try BridgeFixtures.squareGeoJSON.write(to: source, atomically: true, encoding: .utf8)
        let engine = Engine()
        _ = try engine.importVector(path: source.path, name: "Rivers A")
        _ = try engine.importVector(path: source.path, name: "Rivers B")
        let script: [FakeTurn] = [
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCallWithArguments(name: "switch_phase", arguments: { transcript in
                let rows = try GoalScript.result("layer_tree_list", in: transcript).arrayValue
                guard let rows, rows.count == 2, let a = rows[0]["id"]?.stringValue, let b = rows[1]["id"]?.stringValue else {
                    throw GoalScript.Missing(fact: "Actual existing layer IDs")
                }
                let read = try GoalScript.key(1, in: transcript)
                let plan = try GoalScript.json(["version": 1, "steps": [
                    ["id": "group", "description": "Group the inspected layers", "kind": "effect", "operation_id": "layer.tree.group",
                     "arguments": ["layer_ids": [a, b], "name": "Initial Group"], "grounding": [
                        ["argument": "/layer_ids/0", "operation_key": read, "pointer": "/0/id"],
                        ["argument": "/layer_ids/1", "operation_key": read, "pointer": "/1/id"]]],
                    ["id": "rename", "description": "Rename the actual new group", "kind": "effect", "operation_id": "layer.name.set",
                     "arguments": ["name": "Diagnostic Group"], "bindings": [["argument": "layer_id", "from_step": "group", "pointer": "/id"]]],
                    ["id": "values", "description": "Inspect final group name", "kind": "verification", "operation_id": "layer.tree.list", "arguments": [:],
                     "result_checks": [["pointer": "/0/name", "equals": "Diagnostic Group"]], "verifies": ["group", "rename"]],
                    ["id": "answer", "description": "Report the verified group", "kind": "answer"],
                ]])
                return JSONValue.object(["phase": .string("document_data"), "reason": .string("layer_tree_group layer_name_set layer_tree_list"), "goal_plan": try JSONValue.parse(plan)]).jsonText
            })]),
            FakeTurn(steps: [.toolCallWithArguments(name: "layer_tree_group", arguments: { transcript in
                let rows = try GoalScript.result("layer_tree_list", in: transcript).arrayValue
                guard let rows else { throw GoalScript.Missing(fact: "Actual layers") }
                return JSONValue.object(["layer_ids": .array(try rows.map { row in
                    guard let id = row["id"] else { throw GoalScript.Missing(fact: "Actual layer ID") }; return id
                }), "name": .string("Initial Group")]).jsonText
            })]),
            FakeTurn(steps: [.toolCallWithArguments(name: "layer_name_set", arguments: { transcript in
                guard let id = try GoalScript.result("layer_tree_group", in: transcript)["id"] else { throw GoalScript.Missing(fact: "Created group ID") }
                return JSONValue.object(["layer_id": id, "name": .string("Diagnostic Group")]).jsonText
            })]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            GoalScript.finish("Grouped the two layers and verified Diagnostic Group.", witnesses: [("group", 3), ("rename", 4), ("values", 5)], answers: ["answer"]),
        ]
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        defer { store.close() }
        let conversation = try store.createConversation(title: "Actual group then rename")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider(script), role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator, store: store, conversationID: conversation)
        let events = runner.subscribe()
        _ = try await runner.start(goal: "List layers, group Rivers A and Rivers B, rename the new group Diagnostic Group and verify the name.", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(engine.revision() == 4 && engine.listLayers().count == 3)
        #expect(engine.listLayers().first?.name == "Diagnostic Group")
        #expect(summary.toolCompletions.filter { $0.operationID == "layer.tree.group" }.count == 1)
        #expect(summary.toolCompletions.filter { $0.operationID == "layer.name.set" }.count == 1)
    }

}

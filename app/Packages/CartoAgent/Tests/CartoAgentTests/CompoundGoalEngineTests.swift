// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Production SDK/runner plus actual engine edits. The model is scripted, so this
/// proves shared execution and evidence mechanisms, not System/MLX goal quality.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(1)), .serialized)
struct CompoundGoalEngineTests {
    // Roomy scripted mechanism fixture only. This does not qualify the actual
    // installed model's unchanged 4096/512 default context/output budget.
    static let limits = AgentRunLimits(contextTokens: 65_536, reservedOutputTokens: 512)

    @Test func actualReadThenSuccessfulSDKTerminalTextAnswersWithoutFinishOrModelPlan() async throws {
        let directory = try TemporaryDirectory()
        let source = directory.url.appending(path: "actual-layers.geojson")
        try BridgeFixtures.squareGeoJSON.write(to: source, atomically: true, encoding: .utf8)
        let engine = Engine()
        _ = try engine.importVector(path: source.path, name: "Tetons Lakes")
        _ = try engine.importVector(path: source.path, name: "Waterways")
        let baseline = engine.revision()
        // Match the observed cycle11 response shape as literal generated text.
        // No parsing of its JSON-looking summary/outcome can grant completion.
        let answer = #"{"summary": "The layers and their names are:\n- Tetons Lakes\n- Waterways", "outcome": "done"}"#
        let script = [
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text(answer)]),
        ]
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Natural answer using actual layer facts")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider(script), role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator,
                                 store: store, conversationID: conversation, capabilityScope: .interactivePreview)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        let run = try await runner.start(goal: "Read layer_tree_list and report layer names", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(summary.completion == nil && summary.goalEvidence == nil && summary.finishSummary == nil)
        #expect(summary.toolCalls == 1 && summary.toolCompletions.map(\.operationID) == ["layer.tree.list"])
        #expect(summary.toolCompletions.first?.outcome.tag == "success")
        #expect(engine.listLayers().map(\.name) == ["Tetons Lakes", "Waterways"])
        #expect(summary.finalRevision == baseline && engine.revision() == baseline && !summary.hasInFlightEffect)
        #expect(store.effects(runID: run).isEmpty)
        #expect(store.events(conversationID: conversation).filter { $0.kind == .agentResponse }.map(\.text) == [answer])
        let metrics = store.events(conversationID: conversation).filter { event in
            guard let json = event.payload?.json else { return false }
            return (try? JSONValue.parse(json)["generation_metrics"]) != nil
        }
        #expect(metrics.count == 1 && metrics.allSatisfy { $0.capabilityID == nil && $0.operationKey == nil && $0.kind == .toolResult })
    }

    @Test(arguments: [0, 1, 2])
    func manualEditReplacementOrCloseAfterActualReadCannotComplete(change: Int) async throws {
        let replacement = change == 1
        let closing = change == 2
        let directory = try TemporaryDirectory()
        let source = directory.url.appending(path: "manual-rivers.geojson")
        try BridgeFixtures.squareGeoJSON.write(to: source, atomically: true, encoding: .utf8)
        let engine = Engine()
        let original = engine.documentId()
        let lifecycle = engine.documentLifecycleControl()
        let package = directory.url.appending(path: "original.bcarto", directoryHint: .isDirectory)
        try engine.savePackage(path: package.path)
        let script = [
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.observeRequest { _ in
                // Real native changes between model requests, outside model
                // dispatch. Same-UUID reopening advances revision and retires
                // the binding; host close retires it without changing revision.
                if replacement {
                    try engine.openPackage(path: package.path)
                    #expect(engine.documentId() == original)
                    #expect(engine.revision() == 1)
                } else if closing {
                    lifecycle.invalidate()
                    #expect(engine.documentId() == original)
                    #expect(engine.revision() == 0)
                } else { _ = try engine.importVector(path: source.path, name: "Manual Rivers") }
            }, .toolCall(name: "finish", argumentsJSON: #"{"summary":"The map has no layers.","outcome":"done"}"#)]),
            CompoundGoalRecoveryTests.observationFinish("The map has no layers."),
        ]
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Manual edit invalidates an observation")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider(script), role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator,
                                 store: store, conversationID: conversation, capabilityScope: .interactivePreview)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        let run = try await runner.start(goal: "Read layer_tree_list and report layer names", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == (replacement || closing ? .interrupted : .failed))
        #expect(summary.finishSummary == nil && summary.goalEvidence == nil)
        #expect(summary.toolCompletions.map(\.operationID) == ["layer.tree.list"])
        #expect(summary.toolCompletions.first?.outcome.revision == 0)
        #expect(summary.finalRevision == (closing ? 0 : 1))
        #expect(engine.revision() == (closing ? 0 : 1))
        #expect(engine.documentId() == original)
        #expect(engine.listLayers().map(\.name) == (replacement || closing ? [] : ["Manual Rivers"]), "Actual native state survives; no model effect is replayed")
        #expect(store.effects(runID: run).isEmpty)
    }

    @Test func unplannedWidthNeverReachesEngineAndTheExactStrokeEditPreservesManualValues() async throws {
        let directory = try TemporaryDirectory()
        let source = directory.url.appending(path: "manual-rivers.geojson")
        try BridgeFixtures.squareGeoJSON.write(to: source, atomically: true, encoding: .utf8)
        let host = RunnerHost()
        let engine = host.engine
        let layer = try engine.importVector(path: source.path, name: "Manual Rivers").id
        let initial = Outcome.decode(try engine.invoke(operationId: "style.simple.set", argumentsJson: JSONValue.object([
            "layer_id": .string(layer), "stroke": .string("#ff0000"), "width": .integer(4)]).jsonText,
            expectedRevision: engine.revision(), idempotencyKey: nil))
        guard case .success = initial else { Issue.record("Manual baseline style failed"); return }
        _ = try engine.setLayerOpacity(id: layer, opacity: 0.6)
        let baseline = engine.revision()
        let snapshots = Locked<[JSONValue]>([])
        let inspectActual: @Sendable (LanguageModelExecutorGenerationRequest) throws -> Void = { _ in
            let result = Outcome.decode(try engine.invoke(operationId: "style.simple.get",
                argumentsJson: JSONValue.object(["layer_id": .string(layer)]).jsonText,
                expectedRevision: nil, idempotencyKey: nil))
            guard case .success(let revision, let values, _) = result else { throw GoalScript.Missing(fact: "Actual style snapshot") }
            snapshots.withLock { $0.append(.object(["revision": .integer(Int64(revision)), "style": values,
                "opacity": .number(Double(engine.listLayers().first?.opacity ?? -1)),
                "host_style_calls": .integer(Int64(host.calls.filter { $0.operationID == "style.simple.set" }.count))])) }
        }
        let script: [FakeTurn] = [
            GoalScript.inspect("layer_tree_list"),
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCallWithArguments(name: "switch_phase", arguments: { transcript in
                let read = try GoalScript.key(2, in: transcript)
                guard let actual = try GoalScript.result("layer_tree_list", in: transcript).arrayValue?.first?["id"]?.stringValue,
                      actual == layer else { throw GoalScript.Missing(fact: "Actual current-run layer ID") }
                let grounding = [["argument": "layer_id", "operation_key": read, "pointer": "/0/id"]]
                let plan = try GoalScript.json(["version": 1, "steps": [
                    ["id": "stroke", "description": "Change stroke while preserving manual width and opacity", "kind": "effect",
                     "operation_id": "style.simple.set", "arguments": ["layer_id": actual, "stroke": "#1D4ED8"], "grounding": grounding],
                    ["id": "values", "description": "Read actual final stroke and preserved width", "kind": "verification",
                     "operation_id": "style.simple.get", "arguments": ["layer_id": actual], "verifies": ["stroke"], "grounding": grounding,
                     "result_checks": [["pointer": "/stroke", "equals": "#1d4ed8"], ["pointer": "/width", "equals": 4]]],
                    ["id": "answer", "description": "Report the verified change", "kind": "answer"],
                ]])
                return JSONValue.object(["phase": .string("style_labels"), "reason": .string("style_simple_set style_simple_get"),
                    "goal_plan": try JSONValue.parse(plan)]).jsonText
            })]),
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("style_simple_set", in: $0) },
                .toolCall(name: "style_simple_set", argumentsJSON: JSONValue.object([
                "layer_id": .string(layer), "stroke": .string("#1D4ED8"), "width": .integer(1)]).jsonText)]),
            FakeTurn(steps: [.observeRequest { request in
                try GoalScript.requireCallable("style_simple_set", in: request); try inspectActual(request)
            }, .toolCall(name: "style_simple_set", argumentsJSON: JSONValue.object([
                "layer_id": .string(layer), "stroke": .string("#1D4ED8")]).jsonText)]),
            FakeTurn(steps: [.observeRequest { request in
                try GoalScript.requireCallable("style_simple_get", in: request); try inspectActual(request)
            }, .toolCall(name: "style_simple_get", argumentsJSON: JSONValue.object(["layer_id": .string(layer)]).jsonText)]),
            GoalScript.finish("Changed the stroke to blue; actual width remains4 points.", witnesses: [("stroke", 5), ("values", 6)], answers: ["answer"]),
        ]
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Exact planned stroke, preserved manual width")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider(script), role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: host, coordinator: coordinator, store: store, conversationID: conversation)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        _ = try await runner.start(goal: "Change Manual Rivers stroke to #1D4ED8. Preserve its manual width and opacity.", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        let observed = snapshots.withLock { $0 }
        #expect(observed.count == 2)
        if let refused = observed.first, let committed = observed.last {
            #expect(refused["revision"] == .integer(Int64(baseline)) && refused["host_style_calls"] == .integer(0))
            #expect(refused["style"]?["stroke"] == .string("#ff0000") && refused["style"]?["width"] == .integer(4))
            #expect(committed["revision"] == .integer(Int64(baseline + 1)) && committed["host_style_calls"] == .integer(1))
            #expect(committed["style"]?["stroke"] == .string("#1d4ed8") && committed["style"]?["width"] == .integer(4))
            #expect(refused["opacity"] == committed["opacity"])
        }
        #expect(summary.stage == .completed && summary.goalEvidence?.isComplete == true, Comment(rawValue: summary.message))
        #expect(engine.revision() == baseline + 1 && engine.listLayers().first?.opacity == 0.6)
        #expect(host.calls.filter { $0.operationID == "style.simple.set" }.count == 1)
        #expect(summary.toolCompletions.filter { $0.operationID == "style.simple.set" }.map(\.outcome.tag) == ["denied", "success"])
    }

    @Test func compactRenameRunsThroughProductionAdmissionAndPersistsExpandedEvidenceWithoutChangingManualAppearance() async throws {
        let directory = try TemporaryDirectory()
        let source = directory.url.appending(path: "compact-rename.geojson")
        try BridgeFixtures.squareGeoJSON.write(to: source, atomically: true, encoding: .utf8)
        let host = RunnerHost()
        let engine = host.engine
        _ = try engine.importVector(path: source.path, name: "Tetons Lakes")
        let layer = try engine.importVector(path: source.path, name: "Waterways").id
        let manual = Outcome.decode(try engine.invoke(operationId: "style.simple.set", argumentsJson: JSONValue.object([
            "layer_id": .string(layer), "fill": .string("#abcdef"), "stroke": .string("#e11d48"), "width": .integer(4)]).jsonText,
            expectedRevision: engine.revision(), idempotencyKey: nil))
        guard case .success = manual else { throw GoalScript.Missing(fact: "Manual appearance baseline") }
        _ = try engine.setLayerOpacity(id: layer, opacity: 0.6)
        let manualStyle = Outcome.decode(try engine.invoke(operationId: "style.simple.get",
            argumentsJson: JSONValue.object(["layer_id": .string(layer)]).jsonText, expectedRevision: nil, idempotencyKey: nil))
        guard case .success(_, let beforeStyle, _) = manualStyle else { throw GoalScript.Missing(fact: "Actual manual style") }
        let baseline = engine.revision()
        let submitted = Locked<JSONValue?>(nil)
        let target: @Sendable (Transcript) throws -> (id: JSONValue, index: Int) = { transcript in
            guard let rows = try GoalScript.result("layer_tree_list", in: transcript).arrayValue,
                  let index = rows.firstIndex(where: { $0["name"] == .string("Waterways") }),
                  let id = rows[index]["id"], id == .string(layer) else {
                throw GoalScript.Missing(fact: "Actual current-run Waterways ID")
            }
            return (id, index)
        }
        let answer = "Renamed Waterways to Diagnostic Rivers and verified its current name."
        let script: [FakeTurn] = [
            GoalScript.inspect("layer_tree_list"),
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCallWithArguments(name: "switch_phase", arguments: { transcript in
                let actual = try target(transcript)
                let plan = JSONValue.object(["steps": .array([
                    .object(["operation_id": .string("layer_name_set"),
                        "arguments": .object(["layer_id": actual.id, "name": .string("Diagnostic Rivers")])]),
                    .object(["operation_id": .string("layer.tree.list"), "arguments": .object([:]), "verifies": .array([.string("1")]),
                        "result_checks": .array([
                            .object(["pointer": .string("/\(actual.index)/id"), "equals": actual.id]),
                            .object(["pointer": .string("/\(actual.index)/name"), "equals": .string("Diagnostic Rivers")]),
                        ])]),
                ])])
                submitted.withLock { $0 = plan }
                return JSONValue.object(["phase": .string("document_data"), "reason": .string("layer_name_set layer_tree_list"), "goal_plan": plan]).jsonText
            })]),
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_name_set", in: $0) },
                .toolCallWithArguments(name: "layer_name_set", arguments: { transcript in
                    JSONValue.object(["layer_id": try target(transcript).id, "name": .string("Diagnostic Rivers")]).jsonText
                })]),
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            GoalScript.finish(answer, witnesses: [("1", 4), ("2", 5)]),
        ]
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Compact plan through actual engine")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider(script), role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: host, coordinator: coordinator,
            store: store, conversationID: conversation, capabilityScope: .interactivePreview)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        let run = try await runner.start(goal: "Rename Waterways to Diagnostic Rivers and verify the name. Preserve manual appearance.",
            profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed && summary.completion == .done, Comment(rawValue: summary.message))
        #expect(summary.finishSummary == answer && summary.goalEvidence?.isComplete == true)
        #expect(summary.goalEvidence?.verifiedStepIDs == ["1", "2"])
        #expect(summary.finalRevision == baseline + 1 && engine.revision() == baseline + 1 && !summary.hasInFlightEffect)
        #expect(engine.listLayers().map(\.name) == ["Tetons Lakes", "Diagnostic Rivers"])
        #expect(engine.listLayers().first(where: { $0.id == layer })?.opacity == 0.6)
        let finalStyle = Outcome.decode(try engine.invoke(operationId: "style.simple.get",
            argumentsJson: JSONValue.object(["layer_id": .string(layer)]).jsonText, expectedRevision: nil, idempotencyKey: nil))
        guard case .success(_, let afterStyle, _) = finalStyle else { throw GoalScript.Missing(fact: "Actual final style") }
        #expect(afterStyle == beforeStyle, "Rename preserves every unrelated manual style property")
        #expect(host.calls.filter { $0.operationID == "layer.name.set" }.count == 1)
        #expect(host.calls.filter { $0.operationID == "style.simple.set" || $0.operationID == "layer.opacity.set" }.isEmpty)
        let rename = summary.toolCompletions.filter { $0.operationID == "layer.name.set" }
        #expect(rename.count == 1 && rename.first?.outcome.revision == baseline + 1)
        let reads = summary.toolCompletions.filter { $0.operationID == "layer.tree.list" }
        #expect(reads.count == 2 && reads.first?.outcome.revision == baseline && reads.last?.outcome.revision == baseline + 1)
        let effects = store.effects(runID: run)
        #expect(effects.count == 1 && effects.first?.status == .committed && effects.first?.revisionAfter == baseline + 1)
        let raw = try #require(submitted.withLock { $0 })
        #expect(raw["version"] == nil && raw["steps"]?.arrayValue?.count == 2)
        #expect(raw["steps"]?.arrayValue?.allSatisfy { $0["id"] == nil && $0["kind"] == nil && $0["grounding"] == nil } == true)
        let recorded = store.events(conversationID: conversation).compactMap { event -> JSONValue? in
            guard event.runID == run, let json = event.payload?.json else { return nil }
            return (try? JSONValue.parse(json))?["model_authored_goal_plan"]
        }
        try #require(recorded.count == 1)
        let expanded = try #require(recorded.first)
        #expect(expanded["version"] == .integer(1))
        let steps = try #require(expanded["steps"]?.arrayValue)
        #expect(steps.map { $0["id"] } == [.string("1"), .string("2")])
        #expect(steps[0]["operation_id"] == .string("layer.name.set") && steps[0]["kind"] == .string("effect"))
        #expect(steps[0]["arguments"] == raw["steps"]?.arrayValue?.first?["arguments"])
        #expect(steps[0]["grounding"]?.arrayValue?.first?["operation_key"] == reads.first.map { .string($0.key.description) })
        #expect(steps[1]["kind"] == .string("verification") && steps[1]["verifies"] == .array([.string("1")]))
    }

    @Test func explicitIdenticalSynchronousImportsUseSeparateActualKeysAndBothCommit() async throws {
        let directory = try TemporaryDirectory()
        let source = directory.url.appending(path: "twice.geojson")
        try BridgeFixtures.squareGeoJSON.write(to: source, atomically: true, encoding: .utf8)
        let arguments = JSONValue.object(["path": .string(source.path), "name": .string("Twice")])
        let plan = try GoalScript.json(["version": 1, "steps": [
            ["id": "first", "description": "Import the first requested copy", "kind": "effect", "operation_id": "data.file.import", "arguments": ["path": source.path, "name": "Twice"]],
            ["id": "second", "description": "Import the second requested copy", "kind": "effect", "operation_id": "data.file.import", "arguments": ["path": source.path, "name": "Twice"]],
            ["id": "values", "description": "Inspect both resulting copies", "kind": "verification", "operation_id": "layer.tree.list", "arguments": [:],
             "result_checks": [["pointer": "/0/name", "equals": "Twice"], ["pointer": "/1/name", "equals": "Twice"]], "verifies": ["first", "second"]],
            ["id": "answer", "description": "Report the inspected copies", "kind": "answer"],
        ]])
        let script: [FakeTurn] = [
            GoalScript.plan(plan, reason: "data_file_import layer_tree_list"),
            FakeTurn(steps: [.toolCall(name: "data_file_import", argumentsJSON: arguments.jsonText)]),
            FakeTurn(steps: [.toolCall(name: "data_file_import", argumentsJSON: arguments.jsonText)]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            GoalScript.finish("Imported and inspected both requested copies.", witnesses: [("first", 2), ("second", 3), ("values", 4)], answers: ["answer"]),
        ]
        let host = RunnerHost()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), host.documentID())
        let conversation = try store.createConversation(title: "Two explicit identical imports")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider(script), role: .text)
        let runner = AgentRunner(documentID: host.documentID(), host: host, coordinator: coordinator, store: store, conversationID: conversation)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        _ = try await runner.start(goal: "Import \(source.path) twice, naming both copies Twice, then report both copies.", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        let calls = host.calls.filter { $0.operationID == "data.file.import" }
        #expect(calls.count == 2 && Set(calls.compactMap(\.key)).count == 2)
        #expect(host.engine.revision() == 2 && host.engine.listLayers().count == 2)
        #expect(Set(host.engine.listLayers().map(\.id)).count == 2)
        #expect(summary.stage == .completed && summary.goalEvidence?.isComplete == true, Comment(rawValue: summary.message))
    }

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
        let conversation = try store.createConversation(title: "Actual import then style")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider(script), role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator, store: store, conversationID: conversation)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        _ = try await runner.start(goal: "Import the local rivers file as New Rivers, set its stroke to #1D4ED8 and width to2 points, then report the resulting values.", profile: AgentRunnerTests.profile, limits: Self.limits)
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
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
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
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_group", in: $0) },
                .toolCallWithArguments(name: "layer_tree_group", arguments: { transcript in
                let rows = try GoalScript.result("layer_tree_list", in: transcript).arrayValue
                guard let rows else { throw GoalScript.Missing(fact: "Actual layers") }
                return JSONValue.object(["layer_ids": .array(try rows.map { row in
                    guard let id = row["id"] else { throw GoalScript.Missing(fact: "Actual layer ID") }; return id
                }), "name": .string("Initial Group")]).jsonText
            })]),
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_name_set", in: $0) },
                .toolCallWithArguments(name: "layer_name_set", arguments: { transcript in
                guard let id = try GoalScript.result("layer_tree_group", in: transcript)["id"] else { throw GoalScript.Missing(fact: "Created group ID") }
                return JSONValue.object(["layer_id": id, "name": .string("Diagnostic Group")]).jsonText
            })]),
            GoalScript.inspect("layer_tree_list"),
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            GoalScript.finish("Grouped the two layers and verified Diagnostic Group.", witnesses: [("group", 3), ("rename", 4), ("values", 6)], answers: ["answer"]),
        ]
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Actual group then rename")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider(script), role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator, store: store, conversationID: conversation)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        _ = try await runner.start(goal: "List layers, group Rivers A and Rivers B, rename the new group Diagnostic Group and verify the name.", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(engine.revision() == 4 && engine.listLayers().count == 3)
        #expect(engine.listLayers().first?.name == "Diagnostic Group")
        #expect(summary.toolCompletions.filter { $0.operationID == "layer.tree.group" }.count == 1)
        #expect(summary.toolCompletions.filter { $0.operationID == "layer.name.set" }.count == 1)
    }

}

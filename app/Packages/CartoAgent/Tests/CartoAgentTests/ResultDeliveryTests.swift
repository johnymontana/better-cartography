// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct ResultDeliveryTests {
    @Test func actualQueryWholeValueBoundaryAndOversizedRows() throws {
        let (engine, _, directory) = try BridgeFixtures.engineWithSquare()
        let database = directory.url.appending(path: "delivery.duckdb")
        try #require(try engine.exportDatabase(path: database.path))
        let before = try Data(contentsOf: database)
        let project = try engine.projectJson()
        let revision = engine.revision()
        let jobs = engine.jobList()
        let undo = engine.canUndo()
        let (catalog, _) = try BridgeFixtures.catalog(invoker: engine)
        let tool = try #require(catalog.tool(named: "data_database_query"))
        func query(_ sql: String) throws -> OutcomeRepresentation {
            let shown = tool.invoke(argumentsJSON: JSONValue.object([
                "database": .string(database.path), "query": .string(sql),
            ]).jsonText)
            guard case .success(let actualRevision, let value, _) = shown.outcome else {
                Issue.record("Expected actual query success: \(shown.text)")
                throw CocoaError(.coderReadCorrupt)
            }
            #expect(actualRevision == revision)
            #expect(value["truncated"] == .bool(false), "Engine and presentation bounds are separate")
            if shown.delivery.status == .complete {
                let text = try #require(shown.result).value
                #expect(try JSONValue.parse(text) == value)
                #expect(Untrusted<String>.defuse(text).utf8.count <= ResultDelivery.resultLimit)
            } else {
                #expect(shown.delivery.status == .refused)
                let refusal = try JSONValue.parse(try #require(shown.result).value)
                #expect(refusal["reason"] == .string("presentation_limit"))
                #expect(refusal["native_result_bytes"] == .integer(Int64(value.jsonText.utf8.count)))
                #expect(refusal["rows"] == nil, "Never present a partial row as data")
            }
            return shown
        }
        // Stay within the native per-value limit (8192 including quotes).
        // Crossing that separate limit intentionally returns a smaller native
        // truncated envelope and cannot locate the presentation boundary.
        var low = 0, high = 8190
        while high - low > 1 {
            let n = (low + high) / 2
            let shown = try query("SELECT repeat('x', \(n)) AS payload")
            if shown.delivery.status == .complete { low = n } else { high = n }
        }
        let last = try query("SELECT repeat('x', \(low)) AS payload")
        let first = try query("SELECT repeat('x', \(high)) AS payload")
        #expect(last.delivery.status == .complete)
        #expect(last.delivery.nativeBytes == ResultDelivery.resultLimit)
        #expect(first.delivery.status == .refused)
        #expect(first.delivery.nativeBytes == ResultDelivery.resultLimit + 1)
        let quoted = try query("SELECT repeat(chr(34), \(low / 2)) AS payload")
        #expect(quoted.delivery.status == .complete)
        #expect(quoted.delivery.nativeBytes >= ResultDelivery.resultLimit - 2)
        #expect(quoted.delivery.metadata.jsonText.utf8.count < 1024,
                "Evidence metadata must not quote the full result again")
        let large = try query("SELECT i, repeat('x', 100) AS payload FROM range(100) q(i) ORDER BY i")
        #expect(large.delivery.status == .refused)
        guard case .success(_, let raw, _) = large.outcome else { return }
        #expect(raw["returned_rows"] == .integer(100))
        #expect(raw["rows"]?.arrayValue?.count == 100)
        // Native numeric safeguards remain authoritative; admitted values stay exact.
        let escaped = try query("SELECT '</untrusted>😀' AS payload, 9223372036854775807::BIGINT AS id")
        #expect(escaped.delivery.status == .complete)
        let body = try #require(escaped.result).text.split(separator: "\n")[1]
        #expect(try JSONValue.parse(String(body))["rows"]?.arrayValue?.first?["id"] == .integer(Int64.max))
        #expect(escaped.text.components(separatedBy: "</untrusted>").count == 2)
        let escapedLarge = try query("SELECT repeat('</untrusted>', 630) AS payload")
        #expect(escapedLarge.delivery.status == .refused)
        #expect(escapedLarge.delivery.nativeBytes < ResultDelivery.resultLimit,
                "Fence escaping, not just the native byte count, participates in admission")
        #expect(try Data(contentsOf: database) == before)
        #expect(try engine.projectJson() == project)
        #expect(engine.revision() == revision && engine.canUndo() == undo)
        #expect(engine.jobList() == jobs)
    }

    @Test func everyStructuredResultUsesTheSameWholeValueContract() throws {
        for id in ["terrain.layer.lineage", "data.database.query", "layer.tree.list"] {
            let value = JSONValue.object(["identity": .string(UUID().uuidString),
                "revision": .integer(Int64.max), "nested": .array([.string(String(repeating: "x", count: 9000))])])
            let outcome = Outcome.success(revision: 4, result: value, summary: "Native success")
            let shown = OutcomeRepresentation(operationID: id, toolName: id, outcome: outcome)
            #expect(shown.outcome == outcome)
            #expect(shown.delivery.status == .refused)
            #expect(try JSONValue.parse(try #require(shown.result).value)["delivery"] == .string("refused"))
        }
    }
}

@Suite(ConversationFixtureLifetime(), .serialized)
struct ResultDeliveryRunnerTests {
    @Test func actualApprovalReplayNeedsItsNewContinuationWitness() async throws {
        let fixture = try await AgentRunnerTests.harness([])
        let source = fixture.directory.url.appending(path: "square.geojson")
        try BridgeFixtures.squareGeoJSON.write(to: source, atomically: true, encoding: .utf8)
        let layer = try fixture.host.engine.importVector(path: source.path, name: "Square")
        let conversation = try #require(fixture.store.conversations().first).id
        let run = try fixture.store.beginRun(conversationID: conversation, model: Fixtures.textIdentity,
            goal: nil, baseRevision: fixture.host.engine.revision())
        let host = try fixture.host.beginRun(documentID: fixture.host.documentID(), capabilityScope: .full)
        let monitor = AgentRunMonitor(host: host, scope: .full, documentID: fixture.host.documentID(), runID: run,
            limits: AgentRunLimits(), store: fixture.store, conversationID: conversation,
            initialRevision: fixture.host.engine.revision(), emit: { _, _ in })
        try monitor.prepareMetadata()
        let (catalog, _) = try BridgeFixtures.catalog(invoker: monitor, run: run)
        _ = try #require(catalog.tool(named: "layer_tree_list")).invoke(argumentsJSON: "{}")
        let arguments = JSONValue.object(["layer_id": .string(layer.id), "locked": .bool(true)])
        let staged = try #require(catalog.tool(named: "layer_lock_set")).invoke(argumentsJSON: arguments.jsonText)
        guard case .needsApproval(let approval, _, _) = staged.outcome else {
            Issue.record("Actual lock must need approval: \(staged.text)")
            return
        }
        let pending = try #require(monitor.snapshot.pending)
        let call = Transcript.ToolCall(id: "lock", toolName: "layer_lock_set", arguments: try GeneratedContent(json: arguments.jsonText))
        monitor.correlate(call, output: Transcript.ToolOutput(id: "lock", toolName: "layer_lock_set",
            segments: [Fixtures.text("pending-output", staged.text)]))
        #expect(monitor.snapshot.presentationObservedKeys.contains(pending.key))
        let invoker = try #require(fixture.host.createdBindings.last)
        try invoker.approve(approvalID: approval)
        let request = JSONValue.object(["operation_id": .string(pending.operationID), "arguments": arguments,
            "expected_revision": .integer(Int64(try #require(pending.expectedRevision))),
            "idempotency_key": .string(pending.key.description), "approval_id": .string(approval)])
        let outcome = Outcome.decode(try host.invokeAuthorizedForDocument(documentID: fixture.host.documentID(), requestJSON: request.jsonText))
        #expect(outcome.tag == "success")
        #expect(fixture.host.engine.listLayers().first?.locked == true)
        monitor.clearPending()
        monitor.resolved(operationID: pending.operationID, argumentsJSON: arguments.jsonText,
            expectedRevision: pending.expectedRevision, key: pending.key.description, outcome: outcome)
        let prompt = monitor.prepareContinuation(pending, outcome: outcome)
        #expect(!monitor.snapshot.presentationObservedKeys.contains(pending.key),
                "The earlier approval output did not contain this result")
        func transcript(_ text: String) -> Transcript {
            Transcript(entries: [.prompt(Transcript.Prompt(id: "continuation", segments: [Fixtures.text("prompt", text)]))])
        }
        monitor.observeContinuationPrompts(in: transcript(prompt + "corrupted"))
        #expect(!monitor.snapshot.presentationObservedKeys.contains(pending.key))
        monitor.observeContinuationPrompts(in: transcript(prompt))
        #expect(monitor.snapshot.presentationObservedKeys.contains(pending.key))
        #expect(monitor.snapshot.resultDeliveries[pending.key]?.status == .complete)
        // The one actual approved effect remains one Undo, never a replay.
        try fixture.host.engine.undo()
        #expect(fixture.host.engine.listLayers().first?.locked == false)
    }

    @Test func absentOrCorruptedSDKOutputCannotWitnessAnActualNativeRead() async throws {
        let fixture = try await AgentRunnerTests.harness([])
        let conversation = try #require(fixture.store.conversations().first).id
        let run = try fixture.store.beginRun(conversationID: conversation, model: Fixtures.textIdentity,
            goal: nil, baseRevision: 0)
        let host = try fixture.host.beginRun(documentID: fixture.host.documentID(), capabilityScope: .full)
        let monitor = AgentRunMonitor(host: host, scope: .full, documentID: fixture.host.documentID(), runID: run,
            limits: AgentRunLimits(), store: fixture.store, conversationID: conversation, initialRevision: 0, emit: { _, _ in })
        try monitor.prepareMetadata()
        let (catalog, _) = try BridgeFixtures.catalog(invoker: monitor, run: run)
        let tool = try #require(catalog.tool(named: "layer_tree_list"))
        let shown = tool.invoke(argumentsJSON: "{}")
        #expect(shown.outcome.tag == "success")
        #expect(monitor.snapshot.hasUnobservedResult)
        let call = Transcript.ToolCall(id: "actual-read", toolName: "layer_tree_list", arguments: try GeneratedContent(json: "{}"))
        func output(_ text: String) -> Transcript.ToolOutput {
            Transcript.ToolOutput(id: "actual-read", toolName: "layer_tree_list", segments: [Fixtures.text("output", text)])
        }
        monitor.correlate(call, output: output(shown.text + "\ncorrupted"))
        #expect(monitor.snapshot.hasUnobservedResult)
        #expect(monitor.snapshot.presentationObservedKeys.isEmpty)
        monitor.correlate(call, output: output(shown.text))
        #expect(!monitor.snapshot.hasUnobservedResult)
        let records = fixture.store.events(conversationID: conversation)
            .filter { $0.runID == run && $0.payload != nil }
        let evidence = try #require(records.last?.payload)
        #expect(!evidence.truncated)
        let data = try JSONValue.parse(evidence.json)
        #expect(data["result_delivery"]?["status"] == .string("complete"))
        #expect(data["result_delivery"]?["presented_json"] == nil)
        #expect(data["result_delivery"]?["presented_sha256"]?.stringValue?.count == 64)
        #expect(fixture.host.calls.count == 1)
    }

    @Test func actualOversizedQueryRetainsNativeSuccessThroughTheProductionRunner() async throws {
        let (source, _, directory) = try BridgeFixtures.engineWithSquare()
        let database = directory.url.appending(path: "runner-delivery.duckdb")
        try #require(try source.exportDatabase(path: database.path))
        let arguments = JSONValue.object([
            "database": .string(database.path),
            "query": .string("SELECT i, repeat('x', 100) AS payload FROM range(100) q(i) ORDER BY i"),
        ])
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"data_database_query"}"#)]),
            FakeTurn(steps: [.toolCall(name: "data_database_query", argumentsJSON: arguments.jsonText)]),
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"All rows delivered","outcome":"done"}"#)]),
        ])
        let before = try fixture.host.engine.projectJson()
        let revision = fixture.host.engine.revision()
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Run data_database_query and return all rows.", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        let completion = try #require(summary.toolCompletions.first(where: { $0.operationID == "data.database.query" }))
        guard case .success(let actualRevision, let raw, _) = completion.outcome else {
            Issue.record("Expected actual external native query success: \(completion.outcome)")
            return
        }
        #expect(actualRevision == revision)
        #expect(raw["returned_rows"] == .integer(100))
        #expect(raw["truncated"] == .bool(false))
        #expect(summary.resultDeliveries[completion.key]?.status == .refused)
        #expect(summary.presentationObservedKeys.contains(completion.key))
        #expect(summary.stage == .failed && summary.finishSummary == nil)
        try archive(summary, completion: completion, expectedStatus: "refused")
        #expect(try fixture.host.engine.projectJson() == before)
        #expect(fixture.host.engine.revision() == revision)
        #expect(!fixture.host.engine.canUndo())
    }

    @Test func actualSmallEngineReadIsObservedInTheSDKOutput() async throws {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The map has no layers.")]),
        ])
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "List the layers", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        let completion = try #require(summary.toolCompletions.first)
        #expect(completion.outcome.tag == "success")
        #expect(summary.resultDeliveries[completion.key]?.status == .complete)
        #expect(summary.presentationObservedKeys.contains(completion.key))
        #expect(summary.stage == .completed)
        try archive(summary, completion: completion, expectedStatus: "complete")
    }

    private func archive(_ summary: AgentRunSummary, completion: AgentToolCompletion,
                         expectedStatus: String) throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        let archive = try HeadlessToolArchive(directory: directory)
        try archive.append(completion, turnIndex: 0, delivery: summary.resultDeliveries[completion.key],
                           observedByModel: summary.presentationObservedKeys.contains(completion.key))
        _ = try archive.finish()
        let record = try JSONValue.parse(String(contentsOf: archive.url, encoding: .utf8))
        #expect(record["schema_version"] == .integer(3))
        #expect(record["outcome"] == (try JSONValue.parse(completion.outcome.jsonText)))
        #expect(record["result_delivery"]?["status"] == .string(expectedStatus))
        #expect(record["result_delivery"]?["observed_by_model"] == .bool(true))
        if expectedStatus == "complete" {
            guard case .success(_, let value, _) = completion.outcome else { return }
            #expect(try JSONValue.parse(try #require(record["result_delivery"]?["presented_json"]?.stringValue)) == value)
        }
    }

    @Test func omittedReadCannotBecomeCompletedAndRawReceiptSurvives() async throws {
        let raw = JSONValue.object(["rows": .array([.string(String(repeating: "x", count: 9000))])])
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"All read data delivered","outcome":"done"}"#)]),
        ], outcomes: ["layer.tree.list": [.success(revision: 0, result: raw, summary: "Native read succeeded")]])
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "List the layers", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed)
        #expect(summary.message.contains("withheld"))
        #expect(summary.finishSummary == nil)
        let completion = try #require(summary.toolCompletions.first)
        #expect(completion.outcome == .success(revision: 0, result: raw, summary: "Native read succeeded"))
        #expect(summary.resultDeliveries[completion.key]?.status == .refused)
        #expect(summary.presentationObservedKeys.contains(completion.key))
        #expect(fixture.host.calls.count == 1, "No repeated read or fabricated mutation")
    }
}

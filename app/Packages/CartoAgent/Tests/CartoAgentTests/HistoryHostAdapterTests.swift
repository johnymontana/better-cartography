// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Actual SDK tools, Engine policy and private SQLite data. Native destination
/// decisions here are explicit fixture callbacks, not real-model/native QA.
@Suite(ConversationFixtureLifetime())
struct HistoryHostAdapterTests {
    @Test(arguments: [false, true])
    func composedModelAndHistoryAdaptersPreserveBothBoundDomains(headless: Bool) throws {
        let directory = try TemporaryDirectory(), engine = Engine()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, engine.documentId())
        let conversation = try store.createConversation(title: "Only this map's history")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let model = try ModelHostAdapter.live(rootDirectory: directory.url.appendingPathComponent("Models"), coordinator: coordinator)
        let host: any AgentRunHost = headless
            ? HeadlessDocumentHost(engine: engine, modelAdapter: model, historyService: service)
            : try NativeHostRouter(engine: engine, modelAdapter: model, historyService: service)
        let run = try host.beginRun(documentID: engine.documentId(), capabilityScope: .full)
        func call(_ operation: String, key: String) throws -> Outcome {
            let arguments = JSONValue.object(["id": .string(operation), "arguments": .object([:])])
            return Outcome.decode(try run.invoke(operationID: "capability.registry.run", argumentsJSON: arguments.jsonText,
                expectedRevision: 0, idempotencyKey: key))
        }
        guard case .success(_, let catalog, _) = try call("model.catalog.list", key: "composed-model"),
              case .success(_, let history, _) = try call("agent.history.list", key: "composed-history") else {
            Issue.record("Composed native/headless host must retain both typed runtime families"); return
        }
        #expect(catalog["entries"]?.arrayValue?.first?["state"]?["state"] == .string("missing"))
        #expect(history["document_id"] == .string(engine.documentId()) && history["total"] == .integer(1))
        let listedID = try #require(history["conversations"]?.arrayValue?.first?["id"]?.stringValue,
                                    Comment(rawValue: history.jsonText))
        #expect(UUID(uuidString: listedID) == conversation)
        #expect(engine.jobList().isEmpty && engine.revision() == 0 && !engine.canUndo())
        run.stopCommitAdmission()
        #expect(try call("model.catalog.list", key: "stopped-model").tag != "success")
        #expect(try call("agent.history.list", key: "stopped-history").tag != "success")
    }

    @Test(arguments: [false, true])
    func unreadableDirectoryIsATypedRefusalInsteadOfAnEmptyNativeOrHeadlessList(headless: Bool) throws {
        let directory = try TemporaryDirectory(), engine = Engine()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, engine.documentId())
        let conversation = try store.createConversation(title: "Retain this actual history")
        let host: any AgentRunHost = headless
            ? HeadlessDocumentHost(engine: engine, historyService: service)
            : try NativeHostRouter(engine: engine, historyService: service)
        let run = try host.beginRun(documentID: engine.documentId(), capabilityScope: .full)
        func call(_ key: String) throws -> Outcome {
            Outcome.decode(try run.invokeAuthorized(requestJSON: JSONValue.object([
                "operation_id": .string("agent.history.list"), "arguments": .object([:]),
                "expected_revision": .integer(0), "idempotency_key": .string(key)]).jsonText))
        }
        try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: service.rootDirectory.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: service.rootDirectory.path) }
        guard case .denied(let reason, let scope, _) = try call("unreadable-list") else {
            Issue.record("Inaccessible history must not be presented as an empty list"); return
        }
        #expect(reason == "history.protected_state_unknown" && scope == "agent.history.list")
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: service.rootDirectory.path)
        guard case .success(_, let result, _) = try call("readable-again") else {
            Issue.record("The same bound store must remain usable after path access is restored"); return
        }
        #expect(result["total"] == .integer(1))
        #expect(store.isCurrent && store.conversations().map(\.id) == [conversation])
        #expect(engine.revision() == 0 && !engine.canUndo())
    }

    @Test(arguments: [false, true])
    func productionNativeAndHeadlessHistoryRowsUseTheActualBoundStore(headless: Bool) async throws {
        let directory = try TemporaryDirectory(), engine = Engine()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, engine.documentId())
        let fixture = try ConversationFixtures.seed(store, prompt: "OwnerPrivatePrompt_540")
        try store.endRun(fixture.run, state: .completed, finalRevision: 0, transcript: nil)
        let other = try store.createConversation(title: "Another conversation in this map")
        let foreignDocument = ConversationFixtures.documentID()
        let (foreign, _) = try ConversationFixtures.open(service, foreignDocument)
        let secret = try ConversationFixtures.seed(foreign, prompt: "ForeignDocPrivate_540")
        try foreign.endRun(secret.run, state: .completed, finalRevision: 0, transcript: nil)
        let output = directory.url.appendingPathComponent("HistoryExports", isDirectory: true)
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        let native = headless ? nil : try NativeHostRouter(engine: engine, historyService: service)
        let host: any AgentRunHost
        if let native { host = native }
        else { host = HeadlessDocumentHost(engine: engine, historyService: service, historyOutputRoot: output) }
        let run = try host.beginRun(documentID: engine.documentId(), capabilityScope: .full)
        let turn = TurnContext(runID: UUID(), startingRevision: 0)
        let tools = try ToolCatalog(manifest: CapabilityManifest(json: engine.capabilitiesJson()), invoker: run, turn: turn)
        let original = try engine.projectJson()
        func call(_ name: String, _ arguments: JSONValue = .object([:])) async throws -> OutcomeRepresentation {
            let tool = try #require(tools.tool(named: name))
            return try await tool.call(arguments: GeneratedContent(json: arguments.jsonText))
        }
        func approved(_ operation: String, _ arguments: JSONValue) async throws -> String {
            let first = try await call(operation.replacingOccurrences(of: ".", with: "_"), arguments)
            guard case .needsApproval(let approval, _, _) = first.outcome else {
                Issue.record("Expected actual privacy/settings approval: \(first.outcome)")
                throw CocoaError(.coderInvalidValue)
            }
            let key = try #require(turn.calls.last?.key)
            try run.approve(approvalID: approval)
            let request = JSONValue.object(["operation_id": .string(operation), "arguments": arguments,
                "expected_revision": .integer(0), "idempotency_key": .string(key), "approval_id": .string(approval)])
            var answer = try run.invokeAuthorized(requestJSON: request.jsonText)
            if let native, ["agent.history.export", "agent.diagnostics.export"].contains(operation) {
                let pending = try #require(native.pendingRequests.first)
                let destination = URL(fileURLWithPath: try #require(arguments["path"]?.stringValue))
                let permission = try #require(native.authorize(requestID: pending.id, decision: .destination(destination)))
                let adapter = HistoryHostAdapter(documentID: engine.documentId(), service: service)
                answer = await native.completeAsync(permission: permission) { request, _, handle in
                    let prepared = try await handle.prepareEffect(key: "history-export")
                    return try adapter.completeExport(request: request, destination: destination,
                        admitPublication: { prepared.beginEffect() })
                }
            }
            #expect(Outcome.decode(answer).tag == "success", "\(operation): \(answer)")
            #expect(try run.invokeAuthorized(requestJSON: request.jsonText) == answer,
                "The exact completed operation must replay its actual outcome without another effect")
            return answer
        }
        for operation in HistoryHostAdapter.operationIDs {
            #expect(try #require(tools.manifest.rows.first { $0.id == operation }).isImplemented)
        }
        let listing = try await call("agent_history_list", .object(["offset": .integer(0), "limit": .integer(1)]))
        guard case .success(_, let page, _) = listing.outcome else { throw CocoaError(.coderInvalidValue) }
        #expect(page["document_id"] == .string(engine.documentId()) && page["total"] == .integer(2))
        #expect(page["next_offset"] == .integer(1) && page["conversations"]?.arrayValue?.count == 1)
        #expect(listing.delivery.status == .complete)
        #expect(!page.jsonText.contains(foreignDocument) && !page.jsonText.contains(secret.conversation.key))
        let second = try await call("agent_history_list", .object(["offset": .integer(1), "limit": .integer(1)]))
        guard case .success(_, let last, _) = second.outcome else { throw CocoaError(.coderInvalidValue) }
        #expect(last["next_offset"] == .null && last["truncated"] == .bool(false))
        let ids = (page["conversations"]?.arrayValue ?? []) + (last["conversations"]?.arrayValue ?? [])
        #expect(Set(ids.compactMap { $0["id"]?.stringValue?.lowercased() }) == Set([fixture.conversation.key, other.key]))
        let history = output.appendingPathComponent("owned-history.json")
        _ = try await approved("agent.history.export", .object(["conversation_id": .string(fixture.conversation.key), "path": .string(history.path)]))
        let historyText = try String(contentsOf: history, encoding: .utf8)
        #expect(historyText.contains("OwnerPrivatePrompt_540") && !historyText.contains("ForeignDocPrivate_540"))
        #expect(ConversationFixtures.posixMode(history) == 0o600)
        let diagnostics = output.appendingPathComponent("diagnostics.jsonl")
        _ = try await approved("agent.diagnostics.export", .object(["path": .string(diagnostics.path)]))
        let diagnosticText = try String(contentsOf: diagnostics, encoding: .utf8)
        #expect(!diagnosticText.contains("OwnerPrivatePrompt_540") && !diagnosticText.contains("ForeignDocPrivate_540"))
        #expect(!diagnosticText.contains(foreignDocument) && ConversationFixtures.posixMode(diagnostics) == 0o600)
        _ = try await approved("agent.retention.set", .object(["days": .integer(30)]))
        #expect(service.retention.days == 30)
        _ = try await approved("agent.history.remove", .object(["conversation_id": .string(fixture.conversation.key)]))
        #expect(store.conversations().map(\.id) == [other])
        #expect(foreign.conversations().map(\.id) == [secret.conversation])
        #expect(try engine.projectJson() == original && engine.revision() == 0 && !engine.canUndo())
    }

    @Test func malformedConversationNeverBecomesAllAndHeadlessDestinationsCannotOverwritePrivateEvidence() throws {
        let directory = try TemporaryDirectory(), engine = Engine()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, engine.documentId())
        let conversation = try store.createConversation(title: "Must survive invalid IDs")
        let output = directory.url.appendingPathComponent("HistoryExports", isDirectory: true)
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        let run = try HeadlessDocumentHost(engine: engine, historyService: service, historyOutputRoot: output)
            .beginRun(documentID: engine.documentId(), capabilityScope: .full)
        func approved(_ operation: String, _ arguments: JSONValue, key: String) throws -> String {
            var request: [String: JSONValue] = ["operation_id": .string(operation), "arguments": arguments,
                "expected_revision": .integer(0), "idempotency_key": .string(key)]
            let first = Outcome.decode(try run.invokeAuthorized(requestJSON: JSONValue.object(request).jsonText))
            guard case .needsApproval(let approval, _, _) = first else { throw CocoaError(.coderInvalidValue) }
            try run.approve(approvalID: approval); request["approval_id"] = .string(approval)
            let answer = try run.invokeAuthorized(requestJSON: JSONValue.object(request).jsonText)
            #expect(try run.invokeAuthorized(requestJSON: JSONValue.object(request).jsonText) == answer,
                "Refused completed calls cannot become indefinitely in-flight retries")
            return answer
        }
        let invalid = try approved("agent.history.remove", .object(["conversation_id": .string("not-a-uuid")]), key: "invalid-remove")
        #expect(Outcome.decode(invalid).tag == "failed")
        #expect(store.isCurrent && store.conversations().map(\.id) == [conversation])
        let privatePath = store.fileURL
        let before = try Data(contentsOf: privatePath)
        let refused = try approved("agent.history.export", .object(["conversation_id": .string(conversation.key), "path": .string(privatePath.path)]), key: "private-destination")
        #expect(Outcome.decode(refused).tag == "denied")
        #expect(try Data(contentsOf: privatePath) == before)
        #expect(store.conversations().map(\.id) == [conversation])
        let outside = directory.url.appendingPathComponent("Outside", isDirectory: true)
        try FileManager.default.createDirectory(at: outside, withIntermediateDirectories: false)
        let escape = output.appendingPathComponent("escape", isDirectory: true)
        try FileManager.default.createSymbolicLink(at: escape, withDestinationURL: outside)
        let escapedPath = escape.appendingPathComponent("escaped-history.json")
        let escaped = try approved("agent.history.export", .object(["conversation_id": .string(conversation.key),
            "path": .string(escapedPath.path)]), key: "symlink-parent-destination")
        #expect(Outcome.decode(escaped).tag == "denied")
        #expect(!FileManager.default.fileExists(atPath: outside.appendingPathComponent("escaped-history.json").path))
        let fileAlias = output.appendingPathComponent("source-alias.sqlite")
        try FileManager.default.createSymbolicLink(at: fileAlias, withDestinationURL: privatePath)
        let aliased = try approved("agent.history.export", .object(["conversation_id": .string(conversation.key),
            "path": .string(fileAlias.path)]), key: "symlink-file-destination")
        #expect(Outcome.decode(aliased).tag == "denied")
        #expect(try Data(contentsOf: privatePath) == before)
    }

    @Test func previewStopAndReplacementCannotBorrowHistoryRuntimeAuthority() throws {
        let directory = try TemporaryDirectory(), engine = Engine()
        let service = ConversationFixtures.service(directory)
        let router = try NativeHostRouter(engine: engine, historyService: service)
        let preview = try router.bindAgentRun(documentID: engine.documentId(),
            allowedOperationIDs: AgentCapabilityScope.interactivePreview.allowedOperationIDs.map { $0.sorted() }, refuseConstrainedMutations: true)
        #expect(Outcome.decode(try preview.invoke(operationID: "agent.history.list", argumentsJSON: "{}",
            expectedRevision: nil, idempotencyKey: "preview-history")).tag == "unavailable")
        let full = try router.bindAgentRun(documentID: engine.documentId())
        full.stopCommitAdmission()
        #expect(Outcome.decode(try full.invoke(operationID: "agent.history.list", argumentsJSON: "{}",
            expectedRevision: nil, idempotencyKey: "stopped-history")).tag != "success")
        let old = try router.bindAgentRun(documentID: engine.documentId())
        try engine.loadProjectJson(json: engine.projectJson())
        #expect(Outcome.decode(try old.invoke(operationID: "agent.history.list", argumentsJSON: "{}",
            expectedRevision: engine.revision(), idempotencyKey: "replaced-history")).tag == "denied")
    }
    @Test func actualApprovedRemovalReportsUnknownProtectedFactsWithoutClearingUnreadableBytes() throws {
        let directory = try TemporaryDirectory(), engine = Engine()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, engine.documentId())
        store.close()
        let damaged = Data("Owned unreadable history with unknown fact state".utf8)
        try damaged.write(to: store.fileURL)
        let run = try HeadlessDocumentHost(engine: engine, historyService: service)
            .beginRun(documentID: engine.documentId(), capabilityScope: .full)
        var request: [String: JSONValue] = ["operation_id": .string("agent.history.remove"), "arguments": .object([:]),
            "expected_revision": .integer(0), "idempotency_key": .string("protected-unreadable")]
        let initial = Outcome.decode(try run.invokeAuthorized(requestJSON: JSONValue.object(request).jsonText))
        guard case .needsApproval(let approval, _, _) = initial else { throw CocoaError(.coderInvalidValue) }
        try run.approve(approvalID: approval)
        request["approval_id"] = .string(approval)
        let actual = Outcome.decode(try run.invokeAuthorized(requestJSON: JSONValue.object(request).jsonText))
        guard case .denied(let reason, let scope, let diagnostic) = actual else {
            Issue.record("Unknown fact state must return a typed refusal, not a completed deletion"); return
        }
        #expect(reason == "history.protected_state_unknown" && scope == "agent.history.remove")
        #expect(diagnostic?.contains("files remain intact for recovery") == true)
        #expect(try Data(contentsOf: store.fileURL) == damaged)
        #expect(store.isCurrent && service.hasStore(documentID: engine.documentId()))
        #expect(engine.revision() == 0 && !engine.canUndo())
    }

}

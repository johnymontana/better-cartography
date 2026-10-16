// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

/// Actual external SQL through both production hosts. The provider scripts only
/// select the tool; they supply no query outcome and establish no model quality.
/// Native interrupt/held-worker proof lives in the paired owned-process FFI tests.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(1)), .serialized)
struct ExternalQueryRunnerTests {
    @Test func nativeAndHeadlessRunnersDeliverTheSameActualExternalRead() async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let (initial, _, directory) = try BridgeFixtures.engineWithSquare()
        let fixture = directory.url.appending(path: "fixture.bcarto")
        let database = directory.url.appending(path: "external.duckdb")
        try initial.savePackage(path: fixture.path)
        try #require(try initial.exportDatabase(path: database.path))
        let databaseBefore = try Data(contentsOf: database)
        let query = "SELECT 7::BIGINT AS value, 9223372036854775807::BIGINT AS exact"
        let arguments: JSONValue = .object([
            "database": .string(database.path), "query": .string(query),
        ])
        let configurationJSON: JSONValue = .object([
            "schema_version": .integer(1), "provider": .string("mock"),
            "capability_scope": .string("full"),
            "script": .array([
                .array([.object(["tool": .string("data_database_query"), "arguments": arguments])]),
                .array([.object(["text": .string("Continue from the actual recorded query result.")])]),
            ]),
        ])
        let configuration = try HeadlessConfiguration.decode(Data(configurationJSON.jsonText.utf8))
        let catalog = try ModelCatalog.shipped()
        let out = directory.url.appending(path: "run")
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: false,
            attributes: [.posixPermissions: 0o700])
        let protocolFile = directory.url.appending(path: "protocol.jsonl")
        #expect(FileManager.default.createFile(atPath: protocolFile.path, contents: nil))
        let file = try FileHandle(forWritingTo: protocolFile)
        defer { try? file.close() }
        let coordinator = ResourceCoordinator(profile: configuration.resourceProfile,
            pressure: FakeMemoryPressureSource())
        let runtime = HeadlessRuntime(configuration: configuration, output: HeadlessOutput(file: file),
            catalog: catalog, coordinator: coordinator)
        let (input, sender) = AsyncThrowingStream.makeStream(of: HeadlessRequest.self)
        let run = Task { [weak runtime] in
            guard let runtime else { throw CancellationError() }
            try await runtime.run(input: input)
        }
        let completed = Mutex(false)
        scope.settle(run)
        scope.beforeStop { [weak runtime] in runtime?.stop(); run.cancel(); sender.finish() }
        scope.whenQuiescent { [weak runtime] in
            try #require(completed.withLock { $0 }, "Actual headless query must settle before fixture removal")
            try #require(runtime == nil, "Private conversation owner must retire before fixture removal")
            for model in await coordinator.snapshot().residentModels.values {
                await coordinator.unload(reference: model.reference)
            }
            let resources = await coordinator.snapshot()
            try #require(resources.residentModels.isEmpty && resources.leases.isEmpty && resources.reservations.isEmpty
                && resources.liveJobIDs.isEmpty && resources.heldJobIDs.isEmpty)
        }
        defer { runtime.stop(); run.cancel(); sender.finish() }
        sender.yield(.start(taskID: "external-query-equivalence", package: fixture.path, outputDirectory: out.path,
            limits: .object(["wall_seconds": .integer(30), "tool_calls": .integer(4)])))
        _ = try await Self.message("ready", in: protocolFile)
        let goal = "Run data.database.query on the external database at \(database.path) using this SELECT: \(query)"
        sender.yield(.turn(index: 0, value: .object(["turn": .string("prompt"), "text": .string(goal)])))
        _ = try await Self.message("turn_ready", in: protocolFile)
        sender.yield(.finish)
        let done = try await Self.message("done", in: protocolFile)
        try await run.value
        completed.withLock { $0 = done["has_in_flight_effect"] == .bool(false) && done["unknown_effect"] == .bool(false) }
        #expect(done["outcome"] == .string("completed"))
        #expect(done["provider_kind"] == .string("mock"))
        #expect(done["verified_tool_records"] == .integer(1))
        let records = try String(contentsOf: out.appending(path: "verified-tools.jsonl"), encoding: .utf8)
            .split(separator: "\n").map { try JSONValue.parse(String($0)) }
        let record = try #require(records.first)
        #expect(record["operation_id"] == .string("data.database.query"))
        let headlessOutcome = Outcome.decode(try #require(record["outcome"]).jsonText)
        guard case .success(_, let headlessResult, _) = headlessOutcome else {
            Issue.record("Expected actual headless external query result: \(headlessOutcome)")
            throw CocoaError(.coderReadCorrupt)
        }
        #expect(headlessResult["rows"] == .array([.object([
            "value": .integer(7), "exact": .integer(Int64.max),
        ])]))
        #expect(headlessResult["truncated"] == .bool(false))
        let actual = Engine()
        try actual.openPackage(path: out.appending(path: "final.bcarto").path)
        #expect(try actual.projectJson() == initial.projectJson())

        let native = Engine()
        try native.openPackage(path: fixture.path)
        let nativeCoordinator = ResourceCoordinator(profile: configuration.resourceProfile,
            pressure: FakeMemoryPressureSource())
        let profile = try await configuration.prepare(on: nativeCoordinator, catalog: catalog)
        let service = ConversationService(rootDirectory: directory.url.appending(path: "native-conversations"))
        let (store, _) = try service.store(for: native.documentId(), parentDocumentID: nil,
            currentRevision: native.revision(), jobs: EngineJobOutcomeSource(engine: native), packagePath: fixture.path)
        scope.track(store)
        let conversation = try store.createConversation(title: "Native external read")
        let runner = AgentRunner(documentID: native.documentId(), host: try NativeHostRouter(engine: native),
            coordinator: nativeCoordinator, store: store, conversationID: conversation, capabilityScope: .full)
        scope.track(runner, coordinator: nativeCoordinator)
        let events = runner.subscribe()
        _ = try await runner.start(goal: goal, profile: profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed)
        #expect(summary.toolCompletions.map(\.operationID) == ["data.database.query"])
        #expect(summary.toolCompletions.first?.outcome == headlessOutcome)
        #expect(try native.projectJson() == initial.projectJson())
        #expect(!native.canUndo())
        #expect(native.jobList().isEmpty)
        #expect(try Data(contentsOf: database) == databaseBefore)
    }

    private static func message(_ type: String, in file: URL) async throws -> JSONValue {
        let deadline = ContinuousClock.now + .seconds(35)
        while ContinuousClock.now < deadline {
            let text = try String(contentsOf: file, encoding: .utf8)
            for line in text.split(separator: "\n") {
                if let value = try? JSONValue.parse(String(line)), value["type"] == .string(type) { return value }
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw WaitError.deadline
    }
    private enum WaitError: Error { case deadline }
}

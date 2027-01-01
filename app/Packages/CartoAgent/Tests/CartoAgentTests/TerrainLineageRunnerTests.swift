// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

/// The provider selects real tools, never supplies lineage or outcomes. These
/// production-runner checks establish transport, not local-model task quality.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(2)), .serialized)
struct TerrainLineageRunnerTests {
    @Test func generatedLineageReachesBothSDKHostsAndTheirDeliveryReceipts() async throws {
        let fixture = try TerrainLineageNativeTests.Generated()
        try await Self.paired(directory: fixture.directory.url, package: fixture.package,
            original: fixture.engine.projectJson(), ids: fixture.ids, descriptors: fixture.descriptors,
            deliveryStatus: .complete)
    }

    @Test(arguments: [8192, 8193])
    func actualEscapedBoundaryReachesBothSDKHostsWithoutChangingNativeSuccess(bytes: Int) async throws {
        let fixture = try TerrainLineageNativeTests.Generated()
        let id = try #require(fixture.ids.first)
        let baseline = try JSONValue.parse(fixture.engine.projectJson())
        let prefix = String(repeating: "</untrusted>", count: 128)
        func load(_ padding: Int) throws -> (Outcome, JSONValue) {
            var project = try #require(baseline.objectValue)
            var layers = try #require(project["layers"]?.arrayValue)
            let index = try #require(layers.firstIndex { $0["id"] == .string(id) })
            var layer = try #require(layers[index].objectValue)
            var source = try #require(layer["source"]?.objectValue)
            var descriptor = try #require(source["derived"]?.objectValue)
            var input = try #require(descriptor["input"]?.objectValue)
            var sources = try #require(input["sources"]?.arrayValue)
            var first = try #require(sources.first?.objectValue)
            var provenance = try #require(first["provenance"]?.objectValue)
            // This owned historical-metadata fixture retains actual generation,
            // managed inputs and typed settings, adding only adversarial text.
            provenance["dataset"] = .string(prefix + String(repeating: "x", count: padding))
            first["provenance"] = .object(provenance); sources[0] = .object(first)
            input["sources"] = .array(sources); descriptor["input"] = .object(input)
            source["derived"] = .object(descriptor); layer["source"] = .object(source)
            layers[index] = .object(layer); project["layers"] = .array(layers)
            try fixture.engine.loadProjectJson(json: JSONValue.object(project).jsonText)
            let outcome = Outcome.decode(try fixture.engine.invoke(operationId: TerrainLineageNativeTests.operation,
                argumentsJson: JSONValue.object(["layer_id": .string(id)]).jsonText,
                expectedRevision: nil, idempotencyKey: nil))
            return (outcome, .object(descriptor))
        }
        var low = 0, high = 8193
        while high - low > 1 {
            let candidate = (low + high) / 2
            let (outcome, _) = try load(candidate)
            if case .success(_, let value, _) = outcome,
               Untrusted<String>.defuse(value.jsonText).utf8.count <= bytes { low = candidate }
            else { high = candidate }
        }
        let (outcome, descriptor) = try load(low)
        guard case .success(_, let value, _) = outcome else { throw CocoaError(.coderReadCorrupt) }
        #expect(Untrusted<String>.defuse(value.jsonText).utf8.count == bytes)
        // Fixture authoring only: keep the actual generated package's database
        // and managed assets while replacing its owned metadata file. Neither
        // runner has authority to write this fixture or synthesize an outcome.
        let original = try fixture.engine.projectJson()
        try original.write(to: fixture.package.appending(path: "project.json"), atomically: true, encoding: .utf8)
        // This hand-authored input needs an unstamped manifest. The original
        // stamp describes the project before the boundary text was inserted.
        try fixture.engine.manifestJson().write(to: fixture.package.appending(path: "manifest.json"),
                                                atomically: true, encoding: .utf8)
        try await Self.paired(directory: fixture.directory.url, package: fixture.package,
            original: original, ids: [id], descriptors: [descriptor],
            deliveryStatus: bytes == 8192 ? .complete : .refused)
    }

    private static func paired(directory: URL, package: URL, original: String,
                               ids: [String], descriptors: [JSONValue],
                               deliveryStatus: ResultDelivery.Status) async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let calls: [JSONValue] = ids.map { id in
            .object(["tool": .string("terrain_vector_lineage_get"),
                "arguments": .object(["layer_id": .string(id)])])
        }
        let configuration = try HeadlessConfiguration.decode(Data(JSONValue.object([
            "schema_version": .integer(1), "provider": .string("mock"), "capability_scope": .string("full"),
            "script": .array([
                .array([.object(["tool": .string("switch_phase"), "arguments": .object([
                    "phase": .string("terrain"), "reason": .string("terrain_vector_lineage_get")])])]),
                .array(calls),
                .array([.object(["tool": .string("finish"), "arguments": .object([
                    "summary": .string("Read the requested stored lineage from the actual tool results."),
                    "outcome": .string("done")])])]),
            ]),
        ]).jsonText.utf8))
        let catalog = try ModelCatalog.shipped()
        let out = directory.appending(path: "run")
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: false,
            attributes: [.posixPermissions: 0o700])
        let protocolFile = directory.appending(path: "protocol.jsonl")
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
            try #require(completed.withLock { $0 }, "Actual headless reads must settle before fixture removal")
            try #require(runtime == nil, "Private conversation owner must retire before fixture removal")
            for model in await coordinator.snapshot().residentModels.values {
                await coordinator.unload(reference: model.reference)
            }
            let resources = await coordinator.snapshot()
            try #require(resources.residentModels.isEmpty && resources.leases.isEmpty && resources.reservations.isEmpty
                && resources.liveJobIDs.isEmpty && resources.heldJobIDs.isEmpty)
        }
        defer { runtime.stop(); run.cancel(); sender.finish() }
        sender.yield(.start(taskID: "generated-terrain-lineage", package: package.path,
            outputDirectory: out.path, limits: .object(["wall_seconds": .integer(45), "tool_calls": .integer(6)])))
        _ = try await Self.message("ready", in: protocolFile)
        let goal = "Read terrain.vector_lineage.get for the contour, slope and aspect layers "
            + ids.joined(separator: ", ") + ". Return their complete stored descriptors."
        sender.yield(.turn(index: 0, value: .object(["turn": .string("prompt"), "text": .string(goal)])))
        _ = try await Self.message("turn_ready", in: protocolFile)
        sender.yield(.finish)
        let done = try await Self.message("done", in: protocolFile)
        try await run.value
        completed.withLock { $0 = done["has_in_flight_effect"] == .bool(false) && done["unknown_effect"] == .bool(false) }
        #expect(done["outcome"] == .string(deliveryStatus == .complete ? "completed" : "refused"))
        #expect(done["provider_kind"] == .string("mock"))
        #expect(done["verified_tool_records"] == .integer(Int64(ids.count)))
        let records = try String(contentsOf: out.appending(path: "verified-tools.jsonl"), encoding: .utf8)
            .split(separator: "\n").map { try JSONValue.parse(String($0)) }
        try #require(records.count == ids.count)
        var headlessOutcomes: [String: Outcome] = [:]
        for record in records {
            #expect(record["schema_version"] == .integer(3))
            #expect(record["operation_id"] == .string(TerrainLineageNativeTests.operation))
            let id = try #require(record["arguments"]?["layer_id"]?.stringValue)
            let index = try #require(ids.firstIndex(of: id))
            #expect(headlessOutcomes[id] == nil, "one actual read per requested layer")
            let outcome = Outcome.decode(try #require(record["outcome"]).jsonText)
            guard case .success(_, let value, _) = outcome else {
                Issue.record("Expected actual headless lineage: \(outcome)")
                throw CocoaError(.coderReadCorrupt)
            }
            let expected: JSONValue = .object(["lineage": descriptors[index]])
            #expect(value == expected)
            let receipt = try #require(record["result_delivery"])
            #expect(receipt["status"] == .string(deliveryStatus.rawValue))
            #expect(receipt["observed_by_model"] == .bool(true))
            let body = try #require(receipt["presented_json"]?.stringValue)
            #expect(body.utf8.count <= ResultDelivery.resultLimit)
            try checkBody(body, expected: expected, status: deliveryStatus)
            headlessOutcomes[id] = outcome
        }
        let final = Engine()
        try final.openPackage(path: out.appending(path: "final.bcarto").path)
        #expect(try final.projectJson() == original)

        let native = Engine()
        try native.openPackage(path: package.path)
        let nativeCoordinator = ResourceCoordinator(profile: configuration.resourceProfile,
            pressure: FakeMemoryPressureSource())
        let profile = try await configuration.prepare(on: nativeCoordinator, catalog: catalog)
        let service = ConversationService(rootDirectory: directory.appending(path: "native-conversations"))
        let (store, _) = try service.store(for: native.documentId(), parentDocumentID: nil,
            currentRevision: native.revision(), jobs: EngineJobOutcomeSource(engine: native), packagePath: package.path)
        scope.track(store)
        let conversation = try store.createConversation(title: "Actual terrain lineage")
        let runner = AgentRunner(documentID: native.documentId(), host: try NativeHostRouter(engine: native),
            coordinator: nativeCoordinator, store: store, conversationID: conversation, capabilityScope: .full)
        scope.track(runner, coordinator: nativeCoordinator)
        let events = runner.subscribe()
        _ = try await runner.start(goal: goal, profile: profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == (deliveryStatus == .complete ? .completed : .failed))
        #expect(summary.toolCompletions.map(\.operationID) == Array(repeating: TerrainLineageNativeTests.operation, count: ids.count))
        for completion in summary.toolCompletions {
            let id = try #require(completion.arguments["layer_id"]?.stringValue)
            #expect(completion.outcome == headlessOutcomes[id])
            #expect(summary.presentationObservedKeys.contains(completion.key))
            #expect(summary.resultDeliveries[completion.key]?.status == deliveryStatus)
            let body = try #require(summary.resultDeliveries[completion.key]?.presentedJSON)
            guard case .success(_, let value, _) = completion.outcome else { continue }
            try checkBody(body, expected: value, status: deliveryStatus)
        }
        #expect(try native.projectJson() == original)
        #expect(!native.canUndo() && native.jobList().isEmpty)
    }

    private static func checkBody(_ body: String, expected: JSONValue, status: ResultDelivery.Status) throws {
        let value = try JSONValue.parse(body)
        if status == .complete { #expect(value == expected) }
        else {
            #expect(value["delivery"] == .string("refused"))
            #expect(value["reason"] == .string("presentation_limit"))
            #expect(value["lineage"] == nil, "a refusal is never partial regeneration evidence")
        }
    }

    static func message(_ type: String, in file: URL, index: Int? = nil) async throws -> JSONValue {
        let deadline = ContinuousClock.now + .seconds(50)
        while ContinuousClock.now < deadline {
            let text = try String(contentsOf: file, encoding: .utf8)
            for line in text.split(separator: "\n") {
                if let value = try? JSONValue.parse(String(line)), value["type"] == .string(type),
                   index.map({ value["index"] == .integer(Int64($0)) }) ?? true { return value }
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw WaitError.deadline
    }
    private enum WaitError: Error { case deadline }
}

// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

/// Actual controlled native jobs and SDK delivery through both production hosts.
/// The scripted provider selects tools; it never supplies results or model credit.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(2)), .serialized)
struct ControlledTerrainJobRuntimeTests {
    @Test(arguments: ["terrain.benchmark.run", "terrain.layer.import"])
    func controlledJobsReachBothProductionHostsWithObservedActualResults(operation: String) async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let fixture = try TerrainLineageNativeTests.Generated()
        let original = try fixture.engine.projectJson()
        let arguments: JSONValue
        if operation == "terrain.benchmark.run" {
            arguments = .object(["width": .integer(32), "height": .integer(32),
                "tile_size": .integer(16), "backend": .string("cpu")])
        } else {
            arguments = .object(["sources": .array([.object([
                "location": .object(["type": .string("linked_file"), "path": .string(fixture.source.path)]),
                "band": .integer(1), "vertical_unit": .string("metres")])]),
                "copy_into_map": .bool(true), "processing_crs": .string("EPSG:2056"),
                "resolution": .integer(10), "map_scale_denominator": .integer(25_000),
                "name": .string("Controlled runtime import")])
        }
        let description = try JSONValue.parse(fixture.engine.describeCapability(id: operation))
        let bridged = try SchemaBridge.generationSchema(
            argumentSchema: #require(description["argument_schema"]), rowID: operation)
        var providerProperties = try #require(arguments.objectValue)
        for property in bridged.jsonTextProperties {
            if let value = providerProperties[property] { providerProperties[property] = .string(value.jsonText) }
        }
        // Supply exactly the SDK schema's declared fallback, then assert the
        // production manifest tool decodes it back to the native arguments.
        if operation == "terrain.layer.import" { #expect(bridged.jsonTextProperties.contains("sources")) }
        let providerArguments = JSONValue.object(providerProperties)
        let name = operation.replacingOccurrences(of: ".", with: "_")
        let configuration = try HeadlessConfiguration.decode(Data(JSONValue.object([
            "schema_version": .integer(1), "provider": .string("mock"), "capability_scope": .string("full"),
            "script": .array([
                .array([.object(["tool": .string("switch_phase"), "arguments": .object([
                    "phase": .string("terrain"), "reason": .string(name)])])]),
                .array([.object(["tool": .string(name), "arguments": providerArguments])]),
                .array([.object(["tool": .string("finish"), "arguments": .object([
                    "summary": .string("Observed the actual completed controlled Terrain job result."),
                    "outcome": .string("done")])])]),
            ]),
        ]).jsonText.utf8))
        let directory = fixture.directory.url
        let out = directory.appending(path: "controlled-job-run")
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: false,
            attributes: [.posixPermissions: 0o700])
        let protocolFile = directory.appending(path: "controlled-job-protocol.jsonl")
        #expect(FileManager.default.createFile(atPath: protocolFile.path, contents: nil))
        let file = try FileHandle(forWritingTo: protocolFile)
        defer { try? file.close() }
        let catalog = try ModelCatalog.shipped()
        let coordinator = ResourceCoordinator(profile: configuration.resourceProfile, pressure: FakeMemoryPressureSource())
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
            try #require(completed.withLock { $0 }, "Real job and output must settle before fixture removal")
            try #require(runtime == nil)
            for model in await coordinator.snapshot().residentModels.values {
                await coordinator.unload(reference: model.reference)
            }
            let resources = await coordinator.snapshot()
            try #require(resources.residentModels.isEmpty && resources.leases.isEmpty && resources.reservations.isEmpty
                && resources.liveJobIDs.isEmpty && resources.heldJobIDs.isEmpty)
        }
        defer { runtime.stop(); run.cancel(); sender.finish() }
        sender.yield(.start(taskID: name, package: fixture.package.path, outputDirectory: out.path,
            limits: .object(["wall_seconds": .integer(45), "tool_calls": .integer(4)])))
        _ = try await TerrainLineageRunnerTests.message("ready", in: protocolFile)
        sender.yield(.turn(index: 0, value: .object(["turn": .string("prompt"),
            "text": .string("Run \(operation) with the specified arguments and report its actual result.")])))
        _ = try await TerrainLineageRunnerTests.message("turn_ready", in: protocolFile, index: 0)
        sender.yield(.finish)
        let done = try await TerrainLineageRunnerTests.message("done", in: protocolFile)
        try await run.value
        completed.withLock { $0 = done["has_in_flight_effect"] == .bool(false) && done["unknown_effect"] == .bool(false) }
        #expect(done["outcome"] == .string("completed"))
        #expect(done["provider_kind"] == .string("mock"))
        #expect(done["verified_tool_records"] == .integer(1))
        let records = try String(contentsOf: out.appending(path: "verified-tools.jsonl"), encoding: .utf8)
            .split(separator: "\n").map { try JSONValue.parse(String($0)) }
        try #require(records.count == 1, "one real job invocation")
        let record = try #require(records.first)
        #expect(record["operation_id"] == .string(operation))
        #expect(record["schema_version"] == .integer(3))
        #expect(record["arguments"] == arguments)
        let receipt = try #require(record["result_delivery"])
        #expect(receipt["status"] == .string("complete") && receipt["observed_by_model"] == .bool(true))
        let headlessOutcome = Outcome.decode(try #require(record["outcome"]).jsonText)
        let headlessValue = try Self.value(headlessOutcome, operation: operation)
        #expect(try JSONValue.parse(#require(receipt["presented_json"]?.stringValue)) == headlessValue)
        let headlessFinal = Engine()
        try headlessFinal.openPackage(path: out.appending(path: "final.bcarto").path)
        try Self.verifyDocument(headlessFinal, original: original, operation: operation)

        let native = Engine()
        try native.openPackage(path: fixture.package.path)
        let nativeCoordinator = ResourceCoordinator(profile: configuration.resourceProfile, pressure: FakeMemoryPressureSource())
        let profile = try await configuration.prepare(on: nativeCoordinator, catalog: catalog)
        let bridge = nativeCoordinator.attach(to: native)
        let service = ConversationService(rootDirectory: directory.appending(path: "native-controlled-conversations"))
        let (store, _) = try service.store(for: native.documentId(), parentDocumentID: nil,
            currentRevision: native.revision(), jobs: EngineJobOutcomeSource(engine: native), packagePath: fixture.package.path)
        scope.track(store)
        let conversation = try store.createConversation(title: "Actual controlled Terrain job")
        let runner = AgentRunner(documentID: native.documentId(), host: try NativeHostRouter(engine: native),
            coordinator: nativeCoordinator, store: store, conversationID: conversation, jobBridge: bridge, capabilityScope: .full)
        scope.track(runner, coordinator: nativeCoordinator)
        let events = runner.subscribe()
        _ = try await runner.start(goal: "Run \(operation) with the specified arguments and report its actual result.", profile: profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed)
        try #require(summary.toolCompletions.count == 1)
        let actual = try #require(summary.toolCompletions.first)
        #expect(actual.operationID == operation)
        let nativeValue = try Self.value(actual.outcome, operation: operation)
        #expect(summary.resultDeliveries[actual.key]?.status == .complete)
        #expect(summary.presentationObservedKeys.contains(actual.key))
        #expect(try JSONValue.parse(#require(summary.resultDeliveries[actual.key]?.presentedJSON)) == nativeValue)
        let jobs = native.jobList()
        try #require(jobs.count == 1)
        #expect(jobs[0].state == .completed)
        if operation == "terrain.layer.import" {
            #expect(nativeValue["job_id"] == .string(jobs[0].id))
        } else {
            #expect(try JSONValue.parse(#require(jobs[0].resultJson)) == nativeValue)
        }
        try Self.verifyDocument(native, original: original, operation: operation)
        if operation == "terrain.layer.import" {
            try #require(native.canUndo())
            _ = try native.undo()
            #expect(try Self.content(native.projectJson()) == Self.content(original))
            _ = try native.redo()
            try Self.verifyDocument(native, original: original, operation: operation)
            #expect(native.jobList() == jobs, "Undo/Redo must not repeat source acquisition as another job")
        }
    }

    private static func value(_ outcome: Outcome, operation: String) throws -> JSONValue {
        guard case .success(_, let value, _) = outcome else {
            Issue.record("Actual controlled \(operation) refused: \(outcome)")
            throw CocoaError(.coderReadCorrupt)
        }
        if operation == "terrain.benchmark.run" {
            #expect(value["cells"] == .integer(1024) && value["tiles"] == .integer(4))
            #expect(value["checksum"]?.doubleValue?.isFinite == true)
        } else {
            #expect(value["layer"]?["kind"] == .string("terrain"))
            #expect(value["layer"]?["name"] == .string("Controlled runtime import"))
        }
        return value
    }

    private static func content(_ text: String) throws -> JSONValue {
        var object = try #require(JSONValue.parse(text).objectValue)
        object.removeValue(forKey: "revision")
        return .object(object)
    }

    private static func verifyDocument(_ engine: Engine, original: String, operation: String) throws {
        if operation == "terrain.benchmark.run" {
            #expect(try engine.projectJson() == original)
        } else {
            let before = try #require(JSONValue.parse(original)["layers"]?.arrayValue)
            let after = try #require(JSONValue.parse(engine.projectJson())["layers"]?.arrayValue)
            #expect(after.count == before.count + 1)
            for layer in before { #expect(after.contains(layer)) }
            #expect(after.filter { $0["name"] == .string("Controlled runtime import") }.count == 1)
        }
    }
}

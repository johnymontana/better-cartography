// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(1)), .serialized) struct HeadlessRuntimeTests {
    /// Exercise the actual SDK loop/coordinator and final package, then compare
    /// the same script through the app's NativeHostRouter/runner. Process-global
    /// startup installation is separately exercised by executable IPC tests.
    @Test func productionRuntimeAndNativeRouterProduceTheSameActualEdit() async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let directory = try TemporaryDirectory()
        let fixture = directory.url.appending(path: "fixture.bcarto")
        let initial = Engine()
        try initial.savePackage(path: fixture.path)
        let out = directory.url.appending(path: "run")
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: false,
            attributes: [.posixPermissions:0o700])
        let protocolFile = directory.url.appending(path: "protocol.jsonl")
        #expect(FileManager.default.createFile(atPath: protocolFile.path, contents: nil))
        let file = try FileHandle(forWritingTo: protocolFile)
        defer { try? file.close() }
        let configuration = try HeadlessConfiguration.decode(Data(#"{"schema_version":1,"provider":"mock","capability_scope":"full","script":[[{"tool":"switch_phase","arguments":{"phase":"document_data","reason":"Use the document tools to reproject."}}],[{"tool":"projection_crs_set","arguments":{"crs":"EPSG:4326"}}],[{"text":"The verified CRS change completed."}],[{"tool":"finish","arguments":{"summary":"Reprojected to EPSG:4326.","outcome":"done"}}]]}"#.utf8))
        let catalog = try ModelCatalog.shipped()
        let runtimeCoordinator = ResourceCoordinator(profile:configuration.resourceProfile,pressure:FakeMemoryPressureSource())
        let runtime = HeadlessRuntime(configuration: configuration, output: HeadlessOutput(file:file), catalog:catalog,
            coordinator:runtimeCoordinator)
        let (input, sender) = AsyncThrowingStream.makeStream(of:HeadlessRequest.self)
        let run = Task { [weak runtime] in
            guard let runtime else { throw CancellationError() }
            try await runtime.run(input: input)
        }
        let completed = Mutex(false)
        scope.settle(run)
        scope.beforeStop { [weak runtime] in runtime?.stop(); run.cancel(); sender.finish() }
        scope.whenQuiescent { [weak runtime] in
            // Only the real done path proves physical engine settlement. A failed
            // setup/run retains its files instead of closing a live private store.
            try #require(completed.withLock { $0 }, "The actual headless run did not prove quiescent completion")
            try #require(runtime == nil, "The private headless conversation owner must be released before fixture removal")
            for model in await runtimeCoordinator.snapshot().residentModels.values {
                await runtimeCoordinator.unload(reference: model.reference)
            }
            let resources = await runtimeCoordinator.snapshot()
            try #require(resources.residentModels.isEmpty && resources.leases.isEmpty && resources.reservations.isEmpty
                && resources.liveJobIDs.isEmpty && resources.heldJobIDs.isEmpty,
                "The private headless coordinator must settle before fixture removal")
        }
        defer { runtime.stop(); run.cancel(); sender.finish() }
        sender.yield(.start(taskID:"runtime-equivalence",package:fixture.path,outputDirectory:out.path,
            limits:.object(["wall_seconds":.integer(30),"tool_calls":.integer(4)])))
        _ = try await Self.message("ready",in:protocolFile)
        let goal = "Reproject the document to EPSG:4326."
        sender.yield(.turn(index:0,value:.object(["turn":.string("prompt"),"text":.string(goal)])))
        _ = try await Self.message("turn_ready",in:protocolFile)
        sender.yield(.finish)
        let done = try await Self.message("done",in:protocolFile)
        try await run.value
        completed.withLock { $0 = done["has_in_flight_effect"] == .bool(false) && done["unknown_effect"] == .bool(false) }
        #expect(done["outcome"] == .string("completed"))
        #expect(done["provider_kind"] == .string("mock"))
        #expect(done["generation_started"] == .bool(true))
        #expect(done["unknown_effect"] == .bool(false))
        #expect(done["verified_tool_records"] == .integer(1))
        let measurements = try #require(done["metadata"]?["generation_measurements"]?.arrayValue)
        // #731: prose after the verified edit gets one finish nudge, so the phase
        // boundary, its continuation and the nudged finish each retain a measurement.
        #expect(measurements.count == 3, "The phase boundary, its continuation and the finish nudge each retain a measurement")
        #expect(measurements.allSatisfy { $0["turn_index"] == .integer(0) && $0["document_id"] == .string(initial.documentId()) })
        #expect(measurements.allSatisfy { $0["run_id"] == done["metadata"]?["effective_scopes"]?.arrayValue?.first?["run_id"] })
        #expect(measurements.map { $0["provider_stream"]?["terminal"] } == [.string("failed"), .string("completed"), .string("failed")])
        #expect(done["metadata"]?["provider_kind"] == .string("mock"),
                "SDK-reported scripted counts remain explicitly mock provenance, not actual-model evidence")
        let actual = Engine()
        try actual.openPackage(path: out.appending(path:"final.bcarto").path)
        #expect(actual.documentId() == initial.documentId())
        #expect(actual.revision() == 1)
        let records = try String(contentsOf:out.appending(path:"verified-tools.jsonl"),encoding:.utf8)
            .split(separator:"\n").map { try JSONValue.parse(String($0)) }
        #expect(records.first?["operation_id"] == .string("projection.crs.set"))
        #expect(records.first?["outcome"]?["outcome"] == .string("success"))
        let publicOutput = try String(contentsOf:protocolFile,encoding:.utf8)
        #expect(!publicOutput.contains(goal) && !publicOutput.contains("The verified CRS change completed."))

        let native = Engine()
        try native.openPackage(path:fixture.path)
        let coordinator = ResourceCoordinator(profile: configuration.resourceProfile, pressure:FakeMemoryPressureSource())
        let profile = try await configuration.prepare(on:coordinator,catalog:catalog)
        let service = ConversationService(rootDirectory:directory.url.appending(path:"native-conversations"))
        let (store,_) = try service.store(for:native.documentId(),parentDocumentID:nil,currentRevision:native.revision(),
            jobs:EngineJobOutcomeSource(engine:native),packagePath:fixture.path)
        scope.track(store)
        let conversation = try store.createConversation(title:"Native equivalence")
        let runner = AgentRunner(documentID:native.documentId(),host:try NativeHostRouter(engine:native),
            coordinator:coordinator,store:store,conversationID:conversation,capabilityScope:.full)
        scope.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        _ = try await runner.start(goal:goal,profile:profile)
        let (summary,nativeEvents) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed)
        #expect(summary.toolCompletions.map(\.operationID) == ["projection.crs.set"])
        #expect(summary.toolCompletions.first?.outcome.tag == "success")
        let nativeMeasurements = nativeEvents.compactMap { event -> GenerationMeasurement? in
            if case .generationMeasured(let measured) = event.value { return measured }
            return nil
        }
        #expect(nativeMeasurements.map(\.terminal) == [.failed, .completed, .failed])
        #expect(try native.projectJson() == actual.projectJson())
    }

    private static func message(_ type: String, in file: URL) async throws -> JSONValue {
        let deadline = ContinuousClock.now + .seconds(35)
        while ContinuousClock.now < deadline {
            let text = try String(contentsOf:file,encoding:.utf8)
            for line in text.split(separator:"\n") {
                if let value = try? JSONValue.parse(String(line)),value["type"] == .string(type) { return value }
            }
            try await Task.sleep(for:.milliseconds(10))
        }
        throw WaitError.deadline
    }
    private enum WaitError:Error { case deadline }
}

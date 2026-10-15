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
        // Use the tracked six-call protocol fixture in both transports. Its
        // observed-key substitution is mock-only; production evidence stays real.
        var repository = URL(fileURLWithPath: #filePath)
        for _ in 0..<6 { repository.deleteLastPathComponent() }
        let configuration = try HeadlessConfiguration.decode(Data(contentsOf:
            repository.appending(path: "evals/smoke/headless-reproject.mock.json")))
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
            limits:.object(["wall_seconds":.integer(30),"tool_calls":.integer(6)])))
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
        #expect(done["verified_tool_records"] == .integer(3))
        let actual = Engine()
        try actual.openPackage(path: out.appending(path:"final.bcarto").path)
        #expect(actual.documentId() == initial.documentId())
        #expect(actual.revision() == 1)
        let records = try String(contentsOf:out.appending(path:"verified-tools.jsonl"),encoding:.utf8)
            .split(separator:"\n").map { try JSONValue.parse(String($0)) }
        #expect(records.count == 3)
        #expect(records.compactMap { $0["operation_id"]?.stringValue } == ["projection.crs.get", "projection.crs.set", "projection.crs.get"])
        #expect(records.allSatisfy { $0["outcome"]?["outcome"] == .string("success") })
        #expect(records.first?["outcome"]?["result"] == .string("EPSG:3857"))
        #expect(records.last?["outcome"]?["result"] == .string("EPSG:4326"))
        let publicOutput = try String(contentsOf:protocolFile,encoding:.utf8)
        #expect(!publicOutput.contains(goal) && !publicOutput.contains("The verified CRS is EPSG:4326."))
        let terminal = try JSONValue.parse(String(contentsOf: out.appending(path: HeadlessTerminalSummary.filename), encoding: .utf8))
        #expect(terminal["stage"] == .string("completed") && terminal["final_revision"] == .integer(1))
        let publicMessages = try publicOutput.split(separator: "\n").map { try JSONValue.parse(String($0)) }
        let ended = try #require(publicMessages.last { $0["type"] == .string("event") && $0["event"] == .string("ended") })
        #expect(terminal["run_id"]?.stringValue == ended["run_id"]?.stringValue?.lowercased())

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
        let (summary,_) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed)
        #expect(summary.toolCompletions.map(\.operationID) == ["projection.crs.get", "projection.crs.set", "projection.crs.get"])
        #expect(summary.toolCompletions.allSatisfy { $0.outcome.tag == "success" })
        #expect(try native.projectJson() == actual.projectJson())
    }

    @Test func actualSDKFailureMessageIsRetainedOnlyInTheBoundedPrivateTerminalArtifact() async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let directory = try TemporaryDirectory()
        let fixture = directory.url.appending(path: "fixture.bcarto")
        let initial = Engine()
        try initial.savePackage(path: fixture.path)
        let out = directory.url.appending(path: "run")
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        let protocolFile = directory.url.appending(path: "public.jsonl")
        #expect(FileManager.default.createFile(atPath: protocolFile.path, contents: nil))
        let file = try FileHandle(forWritingTo: protocolFile)
        defer { try? file.close() }
        let marker = "PRIVATE_SDK_FAILURE_682"
        let secret = "private-test-secret682"
        // Throw from the actual SDK executor path, not a prefilled summary.
        let configuration = HeadlessConfiguration(provider: .mock([FakeTurn(steps: [.observeRequest { _ in
            throw ProviderError.generationFailed("\(marker) https://example.invalid/?token=\(secret)")
        }])]), resourceProfile: .higher, capabilityScope: .full, configurationSHA256: "test-only-sdk-failure")
        let coordinator = ResourceCoordinator(profile: configuration.resourceProfile, pressure: FakeMemoryPressureSource())
        let runtime = HeadlessRuntime(configuration: configuration, output: HeadlessOutput(file: file),
            catalog: try ModelCatalog.shipped(), coordinator: coordinator)
        let (input, sender) = AsyncThrowingStream.makeStream(of: HeadlessRequest.self)
        let run = Task { [weak runtime] in
            guard let runtime else { throw CancellationError() }
            try await runtime.run(input: input)
        }
        let completed = Mutex(false)
        scope.settle(run)
        scope.beforeStop { [weak runtime] in runtime?.stop(); run.cancel(); sender.finish() }
        scope.whenQuiescent { [weak runtime] in
            try #require(completed.withLock { $0 }, "The failed SDK run must still prove physical settlement")
            try #require(runtime == nil)
            for model in await coordinator.snapshot().residentModels.values { await coordinator.unload(reference: model.reference) }
            let resources = await coordinator.snapshot()
            try #require(resources.residentModels.isEmpty && resources.leases.isEmpty && resources.reservations.isEmpty
                && resources.liveJobIDs.isEmpty && resources.heldJobIDs.isEmpty)
        }
        defer { runtime.stop(); run.cancel(); sender.finish() }
        sender.yield(.start(taskID: "private-sdk-failure", package: fixture.path, outputDirectory: out.path,
            limits: .object(["wall_seconds": .integer(30), "tool_calls": .integer(20), "repairs": .integer(2)])))
        _ = try await Self.message("ready", in: protocolFile)
        sender.yield(.turn(index: 0, value: .object(["turn": .string("prompt"), "text": .string("List layers")])))
        _ = try await Self.message("turn_ready", in: protocolFile)
        sender.yield(.finish)
        let done = try await Self.message("done", in: protocolFile)
        try await run.value
        completed.withLock { $0 = done["has_in_flight_effect"] == .bool(false) && done["unknown_effect"] == .bool(false) }
        #expect(done["outcome"] == .string("refused") && done["saved_revision"] == .integer(0))
        #expect(done["generation_started"] == .bool(true) && done["verified_tool_records"] == .integer(0))
        let path = out.appending(path: HeadlessTerminalSummary.filename)
        let terminalText = try String(contentsOf: path, encoding: .utf8)
        let terminal = try JSONValue.parse(terminalText)
        #expect(terminal["stage"] == .string("failed") && terminal["summary_available"] == .bool(true))
        #expect(terminal["run_id"]?.stringValue.flatMap(UUID.init(uuidString:)) != nil)
        #expect(terminal["message"]?["text"]?.stringValue?.contains(marker) == true)
        #expect(terminal["message"]?["credentials_redacted"] == .bool(true) && !terminalText.contains(secret))
        let permissions = try FileManager.default.attributesOfItem(atPath: path.path)[.posixPermissions] as? NSNumber
        #expect(permissions?.intValue == 0o600)
        let publicOutput = try String(contentsOf: protocolFile, encoding: .utf8)
        #expect(!publicOutput.contains(marker) && !publicOutput.contains(secret))
        let publicMessages = try publicOutput.split(separator: "\n").map { try JSONValue.parse(String($0)) }
        let ended = try #require(publicMessages.last { $0["type"] == .string("event") && $0["event"] == .string("ended") })
        #expect(terminal["run_id"]?.stringValue == ended["run_id"]?.stringValue?.lowercased())
        let actual = Engine()
        try actual.openPackage(path: out.appending(path: "final.bcarto").path)
        #expect(actual.revision() == 0)
        #expect(try actual.projectJson() == initial.projectJson())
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

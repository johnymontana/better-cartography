// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import ImageIO
import Synchronization
import Testing
@testable import CartoAgent

/// An actual terrain export, actual explicit approval and actual SDK receipt.
/// The scripted provider only selects the production manifest tool.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(2)), .serialized)
struct TerrainExportDeliveryTests {
    private static let operation = "export.raster.run"

    private static func arguments(path: URL, terrain: String) -> JSONValue {
        .object(["path": .string(path.path), "format": .string("png"),
            "width": .integer(64), "height": .integer(48), "dpi": .integer(150),
            "extent_mode": .string("custom"), "extent": .object([
                "min_x": .integer(2600000), "min_y": .integer(1199840),
                "max_x": .integer(2600160), "max_y": .integer(1200000)]),
            "terrain_layer": .string(terrain), "world_file": .bool(true)])
    }

    private static func configuration(_ arguments: JSONValue) throws -> HeadlessConfiguration {
        return try HeadlessConfiguration.decode(Data(JSONValue.object([
            "schema_version": .integer(1), "provider": .string("mock"), "capability_scope": .string("full"),
            "script": .array([
                .array([.object(["tool": .string("switch_phase"), "arguments": .object([
                    "phase": .string("output"), "reason": .string("export_raster_run")])])]),
                .array([.object(["tool": .string("export_raster_run"), "arguments": arguments])]),
                .array([.object(["tool": .string("finish"), "arguments": .object([
                    "summary": .string("Observed the actual committed terrain export receipt."),
                    "outcome": .string("done")])])]),
            ]),
        ]).jsonText.utf8))
    }

    @Test func terrainExportReceiptReachesBothHostsAndApprovalReplayPublishesOnlyOnce() async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let generated = try TerrainLineageNativeTests.Generated()
        let original = try generated.engine.projectJson()
        let terrain = try #require(generated.descriptors.first?["input"]?["source_layer"]?.stringValue)
        let directory = generated.directory.url
        let out = directory.appending(path: "export-run")
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: false,
            attributes: [.posixPermissions: 0o700])
        let headlessPath = out.appending(path: "terrain.png")
        let headlessArguments = Self.arguments(path: headlessPath, terrain: terrain)
        let configuration = try Self.configuration(headlessArguments)
        let catalog = try ModelCatalog.shipped()
        let protocolFile = directory.appending(path: "export-protocol.jsonl")
        #expect(FileManager.default.createFile(atPath: protocolFile.path, contents: nil))
        let file = try FileHandle(forWritingTo: protocolFile)
        defer { try? file.close() }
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
            try #require(completed.withLock { $0 }, "Actual export must settle before fixture removal")
            try #require(runtime == nil)
            for model in await coordinator.snapshot().residentModels.values {
                await coordinator.unload(reference: model.reference)
            }
            let resources = await coordinator.snapshot()
            try #require(resources.residentModels.isEmpty && resources.leases.isEmpty && resources.reservations.isEmpty
                && resources.liveJobIDs.isEmpty && resources.heldJobIDs.isEmpty)
        }
        defer { runtime.stop(); run.cancel(); sender.finish() }
        sender.yield(.start(taskID: "terrain-export-delivery", package: generated.package.path,
            outputDirectory: out.path, limits: .object(["wall_seconds": .integer(60), "tool_calls": .integer(4)])))
        _ = try await TerrainLineageRunnerTests.message("ready", in: protocolFile)
        sender.yield(.turn(index: 0, value: .object(["turn": .string("prompt"),
            "text": .string("Run export.raster.run to export the terrain layer as the specified PNG.")])))
        _ = try await TerrainLineageRunnerTests.message("turn_ready", in: protocolFile, index: 0)
        #expect(!FileManager.default.fileExists(atPath: headlessPath.path), "unapproved output must not exist")
        sender.yield(.turn(index: 1, value: .object(["turn": .string("approval"), "scope": .string(Self.operation),
            "answer": .string("approve"), "arguments_subset": .object(["path": .string(headlessPath.path)])])))
        _ = try await TerrainLineageRunnerTests.message("turn_ready", in: protocolFile, index: 1)
        sender.yield(.finish)
        let done = try await TerrainLineageRunnerTests.message("done", in: protocolFile)
        try await run.value
        completed.withLock { $0 = done["has_in_flight_effect"] == .bool(false) && done["unknown_effect"] == .bool(false) }
        #expect(done["outcome"] == .string("completed"))
        let archive = try String(contentsOf: out.appending(path: "verified-tools.jsonl"), encoding: .utf8)
            .split(separator: "\n").map { try JSONValue.parse(String($0)) }
        try #require(archive.count == 2, "one pending call and its same-key actual approved resolution")
        #expect(archive.map { $0["operation_id"] } == [.string(Self.operation), .string(Self.operation)])
        #expect(archive[0]["outcome"]?["outcome"] == .string("needs_approval"))
        #expect(archive[0]["operation_key"] == archive[1]["operation_key"])
        #expect(archive[1]["schema_version"] == .integer(3))
        #expect(archive[1]["result_delivery"]?["observed_by_model"] == .bool(true))
        let headlessOutcome = Outcome.decode(try #require(archive[1]["outcome"]).jsonText)
        let headlessValue = try Self.receipt(headlessOutcome, at: headlessPath)
        let delivered = try #require(archive[1]["result_delivery"]?["presented_json"]?.stringValue)
        #expect(try JSONValue.parse(delivered) == headlessValue)
        #expect(archive[1]["result_delivery"]?["status"] == .string("complete"))
        let headlessFinal = Engine()
        try headlessFinal.openPackage(path: out.appending(path: "final.bcarto").path)
        #expect(try headlessFinal.projectJson() == original)
        let pixels = try Self.pixels(headlessPath)

        let native = Engine()
        try native.openPackage(path: generated.package.path)
        let nativePath = directory.appending(path: "native-terrain.png")
        let nativeArguments = Self.arguments(path: nativePath, terrain: terrain)
        let nativeConfiguration = try Self.configuration(nativeArguments)
        let nativeCoordinator = ResourceCoordinator(profile: nativeConfiguration.resourceProfile, pressure: FakeMemoryPressureSource())
        let profile = try await nativeConfiguration.prepare(on: nativeCoordinator, catalog: catalog)
        let bridge = nativeCoordinator.attach(to: native)
        let service = ConversationService(rootDirectory: directory.appending(path: "native-export-conversations"))
        let (store, _) = try service.store(for: native.documentId(), parentDocumentID: nil,
            currentRevision: native.revision(), jobs: EngineJobOutcomeSource(engine: native), packagePath: generated.package.path)
        scope.track(store)
        let conversation = try store.createConversation(title: "Actual terrain export receipt")
        let runner = AgentRunner(documentID: native.documentId(), host: try NativeHostRouter(engine: native),
            coordinator: nativeCoordinator, store: store, conversationID: conversation, jobBridge: bridge, capabilityScope: .full)
        scope.track(runner, coordinator: nativeCoordinator)
        let approvalEvents = runner.subscribe()
        _ = try await runner.start(goal: "Run export.raster.run to export the terrain layer as the specified PNG.", profile: profile)
        let pendingEvent = try await AgentRunnerTests.wait(approvalEvents) { if case .approval = $0.value { true } else { false } }
        guard case .approval(let pending) = pendingEvent.value,
              case .needsApproval(let id, _, _) = pending.outcome else { throw CocoaError(.coderReadCorrupt) }
        #expect(!FileManager.default.fileExists(atPath: nativePath.path))
        let events = runner.subscribe()
        try await runner.approve(approvalID: id)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed)
        let completion = try #require(summary.toolCompletions.last)
        #expect(completion.key == pending.key)
        #expect(summary.toolCompletions.count == 2)
        let nativeValue = try Self.receipt(completion.outcome, at: nativePath)
        #expect(summary.resultDeliveries[completion.key]?.status == .complete)
        #expect(summary.presentationObservedKeys.contains(completion.key))
        let nativeDelivered = try #require(summary.resultDeliveries[completion.key]?.presentedJSON)
        #expect(try JSONValue.parse(nativeDelivered) == nativeValue)
        #expect(try Self.pixels(nativePath) == pixels)
        for ext in ["pgw", "prj"] {
            #expect(try Data(contentsOf: nativePath.deletingPathExtension().appendingPathExtension(ext))
                == Data(contentsOf: headlessPath.deletingPathExtension().appendingPathExtension(ext)))
        }
        #expect(native.jobList().count == 1 && native.jobList().allSatisfy { $0.state == .completed })
        let before = try Data(contentsOf: nativePath), jobs = native.jobList()
        let modification = try nativePath.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate
        var replay = try native.invokeAgent(operationId: Self.operation, argumentsJson: nativeArguments.jsonText,
            expectedRevision: native.revision(), idempotencyKey: completion.key.description)
        if case .needsApproval(let approval, _, _) = Outcome.decode(replay) {
            try native.grantApproval(approvalId: approval)
            replay = try native.invokeAgentRequest(requestJson: JSONValue.object([
                "operation_id": .string(Self.operation), "arguments": nativeArguments,
                "expected_revision": .integer(Int64(native.revision())), "idempotency_key": .string(completion.key.description),
                "approval_id": .string(approval)]).jsonText)
        }
        #expect(Outcome.decode(replay).tag == "success")
        #expect(native.jobList() == jobs, "the original operation key must not create another export")
        #expect(try Data(contentsOf: nativePath) == before)
        #expect(try nativePath.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate == modification)
        #expect(try native.projectJson() == original && !native.canUndo())
    }

    private static func receipt(_ outcome: Outcome, at path: URL) throws -> JSONValue {
        guard case .success(_, let value, _) = outcome else {
            Issue.record("Expected actual committed terrain export: \(outcome)")
            throw CocoaError(.coderReadCorrupt)
        }
        #expect(value["commit_state"] == .string("committed"))
        #expect(value["width"] == .integer(64) && value["height"] == .integer(48))
        #expect(value["terrain_color_bits"] == .integer(8))
        #expect(value["file_effect_undoable"] == .bool(false))
        #expect(value["job"]?["state"] == .string("completed"))
        #expect(value["files"]?.arrayValue?.contains(.string(path.path)) == true)
        #expect(ResultDelivery(outcome: outcome).status == .complete)
        return value
    }

    private static func pixels(_ path: URL) throws -> Data {
        let source = try #require(CGImageSourceCreateWithURL(path as CFURL, nil))
        let image = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
        #expect(image.width == 64 && image.height == 48 && image.bitsPerComponent == 8)
        let data = try #require(image.dataProvider?.data)
        let bytes = data as Data
        #expect(Set(bytes).count > 2, "actual terrain output must contain nonblank encoded pixels")
        return bytes
    }
}

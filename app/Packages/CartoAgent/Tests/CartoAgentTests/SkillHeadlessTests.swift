// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct SkillHeadlessTests {
    @Test func actualHeadlessProtocolRecordsTrustedPromptSkillMetadataOnly() async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let directory = try TemporaryDirectory(); let engine = Engine()
        let package = directory.url.appending(path: "fixture.bcarto"); try engine.savePackage(path: package.path)
        let out = directory.url.appending(path: "out"); try FileManager.default.createDirectory(at: out, withIntermediateDirectories: false)
        let protocolFile = directory.url.appending(path: "protocol.jsonl")
        #expect(FileManager.default.createFile(atPath: protocolFile.path, contents: nil))
        let file = try FileHandle(forWritingTo: protocolFile); defer { try? file.close() }
        let configuration = try HeadlessConfiguration.decode(Data(JSONValue.object([
            "schema_version": .integer(1), "provider": .string("mock"), "capability_scope": .string("full"),
            "script": SkillTestFixtures.scriptJSON]).jsonText.utf8))
        let coordinator = ResourceCoordinator(profile: configuration.resourceProfile, pressure: FakeMemoryPressureSource())
        let library = try SkillTestFixtures.library()
        let runtime = HeadlessRuntime(configuration: configuration, output: HeadlessOutput(file: file),
            catalog: try ModelCatalog.shipped(), coordinator: coordinator, skillLibrary: library)
        let (input, sender) = AsyncThrowingStream.makeStream(of: HeadlessRequest.self)
        let completed = Mutex(false)
        let run = Task { [weak runtime] in
            guard let runtime else { throw CancellationError() }
            try await runtime.run(input: input)
        }
        scope.settle(run)
        scope.beforeStop { [weak runtime] in runtime?.stop(); run.cancel(); sender.finish() }
        scope.whenQuiescent { [weak runtime] in
            try #require(completed.withLock { $0 })
            try #require(runtime == nil)
            for model in await coordinator.snapshot().residentModels.values { await coordinator.unload(reference: model.reference) }
        }
        defer { runtime.stop(); run.cancel(); sender.finish() }
        sender.yield(.start(taskID: "skill-iceland", package: package.path, outputDirectory: out.path,
            limits: .object(["wall_seconds": .integer(30), "tool_calls": .integer(8)])))
        _ = try await Self.message("ready", in: protocolFile)
        sender.yield(.turn(index: 0, value: .object(["turn": .string("prompt"), "text": .string("Which projection for Iceland?")])))
        _ = try await Self.message("turn_ready", in: protocolFile); sender.yield(.finish)
        let done = try await Self.message("done", in: protocolFile); try await run.value
        completed.withLock { $0 = done["has_in_flight_effect"] == .bool(false) && done["unknown_effect"] == .bool(false) }
        #expect(done["outcome"] == .string("completed"))
        let metadata = try JSONValue.parse(String(contentsOf: out.appending(path: "metadata.json"), encoding: .utf8))
        let reads = try #require(metadata["skill_reads"]?.arrayValue); try #require(reads.count == 1)
        let read = reads[0]; let identity = try library.read(id: "projection-selection").identity
        #expect(read["identity"] == identity.jsonValue)
        #expect(read["turn_index"] == .integer(0) && read["observed_by_model"] == .bool(true))
        #expect(read["result_delivery"]?["status"] == .string("complete"))
        #expect(read["key"]?.stringValue.flatMap(OperationKey.init(string:))?.index == 1)
        #expect(metadata["skill_identities"] == .array([identity.jsonValue]))
        #expect(!read.jsonText.contains("presented_json") && !read.jsonText.contains("Markdown"))
        let records = try String(contentsOf: out.appending(path: "verified-tools.jsonl"), encoding: .utf8)
            .split(separator: "\n").map { try JSONValue.parse(String($0)) }
        #expect(records.map { $0["operation_id"] } == [.string("projection.crs.query"), .string("projection.crs.get")])
        #expect(!records.contains { $0["operation_id"] == .string("read_skill") })
        let final = Engine(); try final.openPackage(path: out.appending(path: "final.bcarto").path)
        #expect(final.documentId() == engine.documentId() && final.revision() == engine.revision())
    }
    private static func message(_ type: String, in file: URL) async throws -> JSONValue {
        let deadline = ContinuousClock.now + .seconds(25)
        while ContinuousClock.now < deadline {
            let text = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
            for line in text.split(separator: "\n") {
                if let value = try? JSONValue.parse(String(line)), value["type"] == .string(type) { return value }
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw HeadlessRuntimeError.deadlineExceeded
    }
}

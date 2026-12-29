// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct SkillHeadlessTests {
    @Test(arguments: [false, true])
    func actualHeadlessProtocolRecordsEachReadsOriginatingPrompt(readAfterAnswer: Bool) async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let directory = try TemporaryDirectory(); let engine = Engine()
        let package = directory.url.appending(path: "fixture.bcarto"); try engine.savePackage(path: package.path)
        let out = directory.url.appending(path: "out"); try FileManager.default.createDirectory(at: out, withIntermediateDirectories: false)
        let protocolFile = directory.url.appending(path: "protocol.jsonl")
        #expect(FileManager.default.createFile(atPath: protocolFile.path, contents: nil))
        let file = try FileHandle(forWritingTo: protocolFile); defer { try? file.close() }
        let initialProject = try engine.projectJson()
        let baseScript = try #require(SkillTestFixtures.scriptJSON.arrayValue)
        func call(_ tool: String, _ arguments: [String: JSONValue]) -> JSONValue {
            .array([.object(["tool": .string(tool), "arguments": .object(arguments)])])
        }
        let script: JSONValue
        if readAfterAnswer {
            script = .array([
                call("ask_user", ["question": .string("Which country should I inspect?"), "options": .array([])]),
                call("switch_phase", ["phase": .string("document_data"), "reason": .string("read skill projection-selection")]),
            ] + Array(baseScript.dropLast()) + [
                call("ask_user", ["question": .string("The inspections are complete. May I summarize?"), "options": .array([])]),
            ] + Array(baseScript.suffix(1)))
        } else { script = SkillTestFixtures.scriptJSON }
        let configuration = try HeadlessConfiguration.decode(Data(JSONValue.object([
            "schema_version": .integer(1), "provider": .string("mock"), "capability_scope": .string("full"),
            "script": script]).jsonText.utf8))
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
            limits: .object(["wall_seconds": .integer(30), "tool_calls": .integer(12)])))
        _ = try await Self.message("ready", in: protocolFile)
        sender.yield(.turn(index: 0, value: .object(["turn": .string("prompt"),
            "text": .string(readAfterAnswer ? "Please help me choose." : "Which projection for Iceland?")])))
        _ = try await Self.message("turn_ready", index: 0, in: protocolFile)
        if readAfterAnswer {
            sender.yield(.turn(index: 1, value: .object(["turn": .string("prompt"), "text": .string("Iceland; inspect the actual projection candidates and current CRS.")])))
            _ = try await Self.message("turn_ready", index: 1, in: protocolFile)
            // Move the active prompt again before aggregation. The completed read
            // and its actual query/get keys must retain prompt1, not run-start0/now2.
            sender.yield(.turn(index: 2, value: .object(["turn": .string("prompt"), "text": .string("Yes, summarize those inspections without changing the map.")])))
            _ = try await Self.message("turn_ready", index: 2, in: protocolFile)
        }
        sender.yield(.finish)
        let done = try await Self.message("done", in: protocolFile); try await run.value
        completed.withLock { $0 = done["has_in_flight_effect"] == .bool(false) && done["unknown_effect"] == .bool(false) }
        #expect(done["outcome"] == .string("completed"))
        let metadata = try JSONValue.parse(String(contentsOf: out.appending(path: "metadata.json"), encoding: .utf8))
        #expect(metadata["initial_can_undo"] == .bool(false) && metadata["final_can_undo"] == .bool(false))
        let reads = try #require(metadata["skill_reads"]?.arrayValue); try #require(reads.count == 1)
        let read = reads[0]
        let identity = try #require(SkillCatalog.entries.first { $0.id == "projection-selection" }).identity
        #expect(read["identity"] == identity.jsonValue)
        let origin: Int64 = readAfterAnswer ? 1 : 0
        #expect(read["turn_index"] == .integer(origin) && read["observed_by_model"] == .bool(true))
        #expect(read["result_delivery"]?["status"] == .string("complete"))
        let key = try #require(read["key"]?.stringValue.flatMap(OperationKey.init(string:)))
        #expect(key.index == (readAfterAnswer ? 3 : 1))
        #expect(metadata["skill_identities"] == .array([identity.jsonValue]))
        #expect(!read.jsonText.contains("presented_json") && !read.jsonText.contains("Markdown"))
        let records = try String(contentsOf: out.appending(path: "verified-tools.jsonl"), encoding: .utf8)
            .split(separator: "\n").map { try JSONValue.parse(String($0)) }
        #expect(records.map { $0["operation_id"] } == [.string("projection.crs.query"), .string("projection.crs.get")])
        #expect(!records.contains { $0["operation_id"] == .string("read_skill") })
        #expect(records.allSatisfy { $0["turn_index"] == .integer(origin) })
        #expect(records.first?["arguments"] == .object(["query": .string("Iceland"), "limit": .integer(5)]))
        #expect(records.last?["arguments"] == .object([:]))
        #expect(records.allSatisfy {
            $0["operation_key"]?.stringValue.flatMap(OperationKey.init(string:))?.runID == key.runID
                && $0["outcome"]?["outcome"] == .string("success")
        })
        let protocolMessages = try String(contentsOf: protocolFile, encoding: .utf8).split(separator: "\n")
            .map { try JSONValue.parse(String($0)) }
        let runIDs = Set(protocolMessages.filter { $0["type"] == .string("event") }.compactMap { $0["run_id"]?.stringValue })
        #expect(runIDs == [key.runID.uuidString], "Both answers must continue the same actual run")
        let questions = protocolMessages.filter { $0["event"] == .string("question") }
        #expect(questions.count == (readAfterAnswer ? 2 : 0))
        let final = Engine(); try final.openPackage(path: out.appending(path: "final.bcarto").path)
        #expect(final.documentId() == engine.documentId() && final.revision() == engine.revision())
        #expect(try final.projectJson() == initialProject && !final.canUndo())
        #expect(done["has_in_flight_effect"] == .bool(false) && done["unknown_effect"] == .bool(false))
    }
    private static func message(_ type: String, index: Int? = nil, in file: URL) async throws -> JSONValue {
        let deadline = ContinuousClock.now + .seconds(25)
        while ContinuousClock.now < deadline {
            let text = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
            for line in text.split(separator: "\n") {
                if let value = try? JSONValue.parse(String(line)), value["type"] == .string(type),
                   index == nil || value["index"] == index.map({ .integer(Int64($0)) }) { return value }
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw HeadlessRuntimeError.deadlineExceeded
    }
}

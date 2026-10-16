// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import CartoEngine
import Testing
@testable import CartoAgent

@Suite struct HeadlessToolArchiveTests {
    @Test func actualStructuredOutcomesKeepProvenanceAndPrivatePermissions() throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
                                               attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: directory) }
        let archive = try HeadlessToolArchive(directory: directory)
        let key = OperationKey(runID: UUID(), index: 1)
        try archive.append(AgentToolCompletion(key: key, operationID: "data.sql.query",
            arguments: .object(["sql": .string("SELECT 42")]), expectedRevision: 7,
            outcome: .success(revision: 7, result: .object(["rows": .array([.integer(42)])]), summary: "actual query")), turnIndex: 2)
        try archive.append(AgentToolCompletion(key: key, operationID: "data.sql.query",
            arguments: .object(["sql": .string("SELECT 42")]), expectedRevision: 7,
            outcome: .denied(reasonCode: "policy.locked", scope: "data.sql.query")), turnIndex: 2)
        let hash = try archive.finish()
        let lines = try String(contentsOf: archive.url, encoding: .utf8).split(separator: "\n")
        let first = try JSONValue.parse(String(lines[0]))
        let second = try JSONValue.parse(String(lines[1]))
        #expect(first.objectValue?["operation_key"] == .string(key.description))
        #expect(first["schema_version"] == .integer(2) && first["turn_index"] == .integer(2))
        #expect(first.objectValue?["outcome"]?.objectValue?["result"]?.objectValue?["rows"] == .array([.integer(42)]))
        #expect(second.objectValue?["outcome"]?.objectValue?["outcome"] == .string("denied"))
        #expect(try archive.records == 2 && hash == HeadlessMetadata.sha256(archive.url))
        let mode = try FileManager.default.attributesOfItem(atPath: archive.url.path)[.posixPermissions] as? NSNumber
        #expect(mode?.intValue == 0o600)
        #expect(throws: (any Error).self) { try HeadlessToolArchive(directory: directory) }
        #expect(throws: HeadlessProtocolError.outputLimit) {
            try archive.append(AgentToolCompletion(key: key, operationID: "document.revision.get",
                arguments: .object([:]), expectedRevision: 7, outcome: .unchanged(revision: 7)), turnIndex: 2)
        }
    }

    @Test func jobResolutionRequiresActualJobIDAndOriginalKey() throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        let archive = try HeadlessToolArchive(directory: directory)
        let key = OperationKey(runID: UUID(), index: 3), jobID = UUID().uuidString
        let completion = AgentToolCompletion(key: key, operationID: "export.raster.run",
            arguments: .object(["width": .integer(100)]), expectedRevision: 4,
            outcome: .jobStarted(jobID: jobID, kind: "native-export"))
        var job = JobRecord(id: jobID, kind: .export, operationId: "native.actual-operation",
            idempotencyKey: key.description, label: "Actual", state: .completed, cancelRequested: false,
            progress: nil, outputs: [], resultJson: #"{"written":true}"#, diagnostic: nil, recoveryDirectory: nil)
        try archive.append(completion, turnIndex: 0, job: job)
        _ = try archive.finish()
        let record = try JSONValue.parse(String(contentsOf: archive.url, encoding: .utf8))
        #expect(record["outcome"]?["outcome"] == .string("job_started"))
        #expect(record["job"]?["job_id"] == .string(jobID))
        #expect(record["job"]?["result"]?["written"] == .bool(true))
        job.idempotencyKey = OperationKey(runID: UUID(), index: 3).description
        #expect(throws: HeadlessRuntimeError.artifactWriteFailed) { try archive.append(completion, turnIndex: 0, job: job) }
    }
}

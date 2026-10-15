// Better Cartography — proprietary, see app/LICENSE.
import Foundation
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
            outcome: .success(revision: 7, result: .object(["rows": .array([.integer(42)])]), summary: "actual query")))
        try archive.append(AgentToolCompletion(key: key, operationID: "data.sql.query",
            arguments: .object([:]), expectedRevision: 7,
            outcome: .denied(reasonCode: "policy.locked", scope: "data.sql.query")))
        let hash = try archive.finish()
        let lines = try String(contentsOf: archive.url, encoding: .utf8).split(separator: "\n")
        let first = try JSONValue.parse(String(lines[0]))
        let second = try JSONValue.parse(String(lines[1]))
        #expect(first.objectValue?["operation_key"] == .string(key.description))
        #expect(first.objectValue?["outcome"]?.objectValue?["result"]?.objectValue?["rows"] == .array([.integer(42)]))
        #expect(second.objectValue?["outcome"]?.objectValue?["outcome"] == .string("denied"))
        #expect(try archive.records == 2 && hash == HeadlessMetadata.sha256(archive.url))
        let mode = try FileManager.default.attributesOfItem(atPath: archive.url.path)[.posixPermissions] as? NSNumber
        #expect(mode?.intValue == 0o600)
        #expect(throws: (any Error).self) { try HeadlessToolArchive(directory: directory) }
        #expect(throws: HeadlessProtocolError.outputLimit) {
            try archive.append(AgentToolCompletion(key: key, operationID: "document.revision.get",
                arguments: .object([:]), expectedRevision: 7, outcome: .unchanged(revision: 7)))
        }
    }
}

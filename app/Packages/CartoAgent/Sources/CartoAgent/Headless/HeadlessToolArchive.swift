// Better Cartography — proprietary, see app/LICENSE.
import Darwin
import Foundation

/// Private, bounded actual engine-completion evidence for eval assertions. Raw
/// prompts/model prose are absent; arguments and results stay in the owned local
/// artifact directory and never enter public IPC or CLI diagnostics.
final class HeadlessToolArchive {
    static let maximumBytes = 32 << 20
    static let maximumLineBytes = 16 << 20
    static let maximumRecords = 20_000
    private var file: FileHandle?
    private(set) var bytes = 0
    private(set) var records = 0
    let url: URL

    init(directory: URL) throws {
        url = directory.appending(path: "verified-tools.jsonl")
        let descriptor = url.path.withCString { open($0, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, mode_t(0o600)) }
        guard descriptor >= 0 else { throw HeadlessRuntimeError.artifactWriteFailed }
        file = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
    }
    deinit { try? file?.close() }

    func append(_ completion: AgentToolCompletion) throws {
        let outcome = try JSONValue.parse(completion.outcome.jsonText)
        let fields: [String: JSONValue] = [
            "schema_version": .integer(1), "operation_key": .string(completion.key.description),
            "operation_id": .string(completion.operationID), "arguments": completion.arguments,
            "expected_revision": completion.expectedRevision.map { .integer(Int64(clamping: $0)) } ?? .null,
            "outcome": outcome,
        ]
        let data = Data((JSONValue.object(fields).jsonText + "\n").utf8)
        guard let file, data.count <= Self.maximumLineBytes,
              records < Self.maximumRecords, bytes + data.count <= Self.maximumBytes else {
            throw HeadlessProtocolError.outputLimit
        }
        try file.write(contentsOf: data)
        bytes += data.count; records += 1
    }

    func finish() throws -> String {
        if let file {
            try file.synchronize()
            try file.close()
            self.file = nil
        }
        return try HeadlessMetadata.sha256(url)
    }
}

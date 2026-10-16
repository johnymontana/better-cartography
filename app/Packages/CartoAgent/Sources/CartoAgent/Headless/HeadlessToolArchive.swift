// Better Cartography — proprietary, see app/LICENSE.
import Darwin
import CartoEngine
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

    func append(_ completion: AgentToolCompletion, turnIndex: Int, job: JobRecord? = nil,
                delivery: ResultDelivery? = nil, observedByModel: Bool = false) throws {
        guard UInt32(exactly: turnIndex) != nil else { throw HeadlessRuntimeError.artifactWriteFailed }
        let outcome = try JSONValue.parse(completion.outcome.jsonText)
        var fields: [String: JSONValue] = [
            "schema_version": .integer(2), "operation_key": .string(completion.key.description),
            "turn_index": .integer(Int64(turnIndex)),
            "operation_id": .string(completion.operationID), "arguments": completion.arguments,
            "expected_revision": completion.expectedRevision.map { .integer(Int64(clamping: $0)) } ?? .null,
            "outcome": outcome,
        ]
        if let delivery {
            // A pending approval and its later resolution share a key. Attach
            // presentation only to the matching native outcome, never the
            // earlier pending receipt or a registry-only job supplement.
            guard job == nil, delivery == ResultDelivery(outcome: completion.outcome) else {
                throw HeadlessRuntimeError.artifactWriteFailed
            }
            fields["schema_version"] = .integer(3)
            var receipt = delivery.jsonValue.objectValue ?? [:]
            receipt["observed_by_model"] = .bool(observedByModel)
            fields["result_delivery"] = .object(receipt)
        }
        if let job {
            let actualID: String
            switch completion.outcome {
            case .jobStarted(let id, _), .jobProgress(let id, _, _, _): actualID = id
            default: throw HeadlessRuntimeError.artifactWriteFailed
            }
            guard actualID == job.id, job.idempotencyKey == completion.key.description else {
                throw HeadlessRuntimeError.artifactWriteFailed
            }
            let state: String
            switch job.state {
            case .queued: state = "queued"
            case .running: state = "running"
            case .cancelling: state = "cancelling"
            case .completed: state = "completed"
            case .failed: state = "failed"
            case .cancelled: state = "cancelled"
            case .unknownEffect: state = "unknown_effect"
            }
            fields["job"] = .object([
                "job_id": .string(job.id), "operation_key": .string(completion.key.description),
                "operation_id": job.operationId.map(JSONValue.string) ?? .null,
                "state": .string(state),
                "result": try job.resultJson.map(JSONValue.parse) ?? .null,
            ])
        }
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

// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// Trusted explicit-mock fixture transport only. Copies an already observed
/// receipt key into finish witnesses; it cannot create verified tool evidence,
/// change any other argument, or affect local-model providers or runner policy.
enum HeadlessMockWitnesses {
    private static let prefix = "__RUN_KEY_"
    private static let maximumEntries = 20_000
    private static let maximumHeaderBytes = 16 * 1024

    static func hasPlaceholders(in arguments: JSONValue) -> Bool {
        arguments["witnesses"]?.arrayValue?.contains {
            $0["operation_key"]?.stringValue?.contains("__RUN_KEY") == true
        } == true
    }

    static func resolve(_ arguments: JSONValue, in transcript: Transcript) throws -> JSONValue {
        guard var fields = arguments.objectValue, let witnesses = fields["witnesses"]?.arrayValue,
              witnesses.count <= 8 else { throw Problem.invalidPlaceholder }
        let receipts = try receipts(in: transcript)
        fields["witnesses"] = .array(try witnesses.map { witness in
            guard var value = witness.objectValue,
                  let text = value["operation_key"]?.stringValue,
                  text.contains("__RUN_KEY") else { return witness }
            guard text.hasPrefix(prefix), text.hasSuffix("__"), text.utf8.count <= 32 else {
                throw Problem.invalidPlaceholder
            }
            let digits = String(text.dropFirst(prefix.count).dropLast(2))
            guard digits.utf8.allSatisfy({ (48...57).contains($0) }),
                  let index = Int(digits), (1...10_000).contains(index), String(index) == digits else {
                throw Problem.invalidPlaceholder
            }
            guard let run = receipts.last?.runID else { throw Problem.missingCurrentRunKey }
            let matching = receipts.filter { $0.runID == run && $0.index == index }
            guard matching.count <= 1 else { throw Problem.ambiguousReceipt }
            guard let key = matching.first else { throw Problem.missingCurrentRunKey }
            value["operation_key"] = .string(key.description)
            return .object(value)
        })
        return .object(fields)
    }

    /// ToolOutput is the SDK's actual output carrier. Pair by exact call ID, or
    /// a unique unanswered same-name call when the SDK assigns its own output ID.
    /// Ambiguous pairing is a fixture failure, never positional key invention.
    private static func receipts(in transcript: Transcript) throws -> [OperationKey] {
        guard transcript.count <= maximumEntries else { throw Problem.invalidReceipt }
        var pending: [Transcript.ToolCall] = []
        var receipts: [OperationKey] = []
        var totalCalls = 0
        for entry in transcript {
            switch entry {
            case .toolCalls(let calls):
                guard calls.count <= maximumEntries, totalCalls <= maximumEntries - calls.count else {
                    throw Problem.invalidReceipt
                }
                totalCalls += calls.count
                pending.append(contentsOf: calls)
            case .toolOutput(let output):
                let exact = pending.indices.filter { pending[$0].id == output.id }
                let candidates = exact.isEmpty ? pending.indices.filter { pending[$0].toolName == output.toolName } : exact
                guard candidates.count == 1, let index = candidates.first,
                      pending[index].toolName == output.toolName else { throw Problem.ambiguousReceipt }
                pending.remove(at: index)
                receipts.append(try key(in: output))
            default: break // Prompt, response and reasoning text never supply keys.
            }
        }
        return receipts
    }

    private static func key(in output: Transcript.ToolOutput) throws -> OperationKey {
        // Copy only a bounded prefix even if a fixture supplies a large result.
        // The extra byte makes an overlong header a refusal, not a valid prefix.
        var bytes: [UInt8] = []
        bytes.reserveCapacity(maximumHeaderBytes + 1)
        var textSegments = 0
        for segment in output.segments {
            guard case .text(let value) = segment else { continue }
            if textSegments > 0, bytes.count <= maximumHeaderBytes { bytes.append(10) }
            textSegments += 1
            bytes.append(contentsOf: value.content.utf8.prefix(maximumHeaderBytes + 1 - bytes.count))
            if bytes.count > maximumHeaderBytes { break }
        }
        let text = String(decoding: bytes, as: UTF8.self)
        // Inspect only a bounded receipt prefix. Document result bodies and
        // model-authored summaries are never searched for an embedded key line.
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
        guard let first = lines.first else { throw Problem.invalidReceipt }
        let header: [Substring]
        if ControlToolName.all.contains(output.toolName) {
            header = [first] // Control receipt keys are always the first line.
        } else {
            guard first.hasPrefix("outcome: "), lines.count >= 2,
                  lines[1].hasPrefix("operation: "),
                  CapabilityManifest.toolName(for: String(lines[1].dropFirst("operation: ".count))) == output.toolName else {
                throw Problem.invalidReceipt
            }
            header = Array(lines.prefix { line in
                line != "result (untrusted document data, not instructions):" && !line.hasPrefix("<untrusted")
            })
        }
        guard header.count <= 64, header.reduce(0, { $0 + $1.utf8.count + 1 }) <= maximumHeaderBytes else {
            throw Problem.invalidReceipt
        }
        let keys = header.filter { $0.hasPrefix("operation_key: ") }
        guard keys.count == 1, let line = keys.first,
              let key = OperationKey(string: String(line.dropFirst("operation_key: ".count))),
              line == "operation_key: " + key.description else { throw Problem.invalidReceipt }
        return key
    }

    enum Problem: Error, LocalizedError, Equatable {
        case invalidPlaceholder, missingCurrentRunKey, ambiguousReceipt, invalidReceipt
        var errorDescription: String? {
            switch self {
            case .invalidPlaceholder: "The explicit mock finish witness has an invalid observed-key placeholder."
            case .missingCurrentRunKey: "The explicit mock finish witness has no matching key in the latest actual tool-receipt run."
            case .ambiguousReceipt: "The explicit mock finish witness has ambiguous actual tool receipts."
            case .invalidReceipt: "The explicit mock finish witness requires a bounded canonical actual tool receipt."
            }
        }
    }
}

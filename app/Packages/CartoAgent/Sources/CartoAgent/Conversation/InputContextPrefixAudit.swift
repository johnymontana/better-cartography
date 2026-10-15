// Better Cartography — proprietary, see app/LICENSE.
import CryptoKit
import Foundation
import FoundationModels

/// A bounded artifact of live definitions/instructions only. Never encode a
/// retained transcript, image, tool result or prior schema history for the audit.
enum InputContextPrefixAudit {
    static let textByteLimit = 8 * 1_024
    static let schemaByteLimit = 16 * 1_024

    static func capture(_ prefix: Transcript) throws -> JSONValue {
        var value: [String: JSONValue] = ["history_payload_retained": .bool(false)]
        var schemasRemaining = schemaByteLimit
        var complete = true
        for entry in prefix {
            switch entry {
            case .instructions(let instructions):
                guard instructions.segments.count == 1, let segment = instructions.segments.first,
                      case .text(let content) = segment else { complete = false; continue }
                let text = bounded(content.content, limit: textByteLimit)
                complete = complete && text["truncated"] == .bool(false)
                value["instructions"] = text
                value["tools"] = .array(try instructions.toolDefinitions.prefix(10).map { tool in
                    // Only the live immutable SDK definition uses its Codable
                    // serializer, as actual provider preparation already does.
                    // No history/media/user result is passed to this encoder.
                    let schema = try JSONEncoder().encode(tool.parameters)
                    let retained = schema.count <= schemasRemaining
                    var item: [String: JSONValue] = ["name": .string(String(tool.name.prefix(128))),
                        "description": bounded(tool.description, limit: 1_024),
                        "schema_bytes": .integer(Int64(schema.count)),
                        "schema_sha256": .string(SHA256.hash(data: schema).map { String(format: "%02x", $0) }.joined()),
                        "schema_truncated": .bool(!retained)]
                    if retained {
                        item["parameters"] = try JSONDecoder().decode(JSONValue.self, from: schema)
                        schemasRemaining -= schema.count
                    }
                    complete = complete && retained && item["description"]?["truncated"] == .bool(false)
                    return .object(item)
                })
                if instructions.toolDefinitions.count > 10 { complete = false }
            case .prompt(let prompt):
                guard prompt.segments.count == 1, let segment = prompt.segments.first,
                      case .text(let content) = segment else { complete = false; continue }
                let text = bounded(content.content, limit: textByteLimit)
                complete = complete && text["truncated"] == .bool(false)
                value["prompt"] = text
            default: complete = false
            }
        }
        value["complete_prefix"] = .bool(complete)
        return .object(value)
    }

    /// Hash without making another complete copy of a potentially large string.
    private static func bounded(_ text: String, limit: Int) -> JSONValue {
        var hash = SHA256(), chunk = Data(), retained = Data()
        var bytes = 0
        for byte in text.utf8 {
            bytes += 1; chunk.append(byte)
            if retained.count < limit { retained.append(byte) }
            if chunk.count == 8_192 { hash.update(data: chunk); chunk.removeAll(keepingCapacity: true) }
        }
        hash.update(data: chunk)
        return .object(["text": .string(String(decoding: retained, as: UTF8.self)), "bytes": .integer(Int64(bytes)),
            "sha256": .string(hash.finalize().map { String(format: "%02x", $0) }.joined()), "truncated": .bool(bytes > limit)])
    }
}

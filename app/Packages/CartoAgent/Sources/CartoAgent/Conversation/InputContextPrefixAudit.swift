// Better Cartography — proprietary, see app/LICENSE.
import CryptoKit
import Foundation
import FoundationModels

/// A bounded artifact of live definitions/instructions only. Never encode a
/// retained transcript, image, tool result or prior schema history for the audit.
enum InputContextPrefixAudit {
    static let textByteLimit = 8 * 1_024
    static let schemaByteLimit = 16 * 1_024

    static func capture(_ prefix: Transcript, outputSchema: GenerationSchema? = nil) throws -> JSONValue {
        var value: [String: JSONValue] = ["history_payload_retained": .bool(false)]
        var schemasRemaining = schemaByteLimit
        var complete = true
        var sawInstructions = false, sawPrompt = false, unsupported = false
        for entry in prefix {
            switch entry {
            case .instructions(let instructions):
                guard !sawInstructions else { complete = false; unsupported = true; continue }
                sawInstructions = true
                guard instructions.segments.count == 1, let segment = instructions.segments.first,
                      case .text(let content) = segment else { complete = false; unsupported = true; continue }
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
                        "name_truncated": .bool(tool.name.count > 128),
                        "description": bounded(tool.description, limit: 1_024),
                        "schema_bytes": .integer(Int64(schema.count)),
                        "schema_sha256": .string(SHA256.hash(data: schema).map { String(format: "%02x", $0) }.joined()),
                        "schema_truncated": .bool(!retained)]
                    if retained {
                        item["parameters"] = try JSONDecoder().decode(JSONValue.self, from: schema)
                        schemasRemaining -= schema.count
                    }
                    complete = complete && tool.name.count <= 128 && retained && item["description"]?["truncated"] == .bool(false)
                    return .object(item)
                })
                if instructions.toolDefinitions.count > 10 { complete = false }
            case .prompt(let prompt):
                guard !sawPrompt else { complete = false; unsupported = true; continue }
                sawPrompt = true
                guard prompt.segments.count == 1, let segment = prompt.segments.first,
                      case .text(let content) = segment else { complete = false; unsupported = true; continue }
                let text = bounded(content.content, limit: textByteLimit)
                complete = complete && text["truncated"] == .bool(false)
                value["prompt"] = text
            default: complete = false; unsupported = true
            }
        }
        if let outputSchema {
            let schema = try JSONEncoder().encode(outputSchema)
            let retained = schema.count <= schemasRemaining
            var item: [String: JSONValue] = ["bytes": .integer(Int64(schema.count)),
                "sha256": .string(BoundedJSON.sha256(schema)), "truncated": .bool(!retained)]
            if retained { item["parameters"] = try JSONDecoder().decode(JSONValue.self, from: schema) }
            value["output_schema"] = .object(item); complete = complete && retained
        }
        value["complete_prefix"] = .bool(complete)
        value["unsupported_shape"] = .bool(unsupported)
        return .object(value)
    }

    /// Valid bounded events fit the store's unchanged 16 KiB result ceiling even
    /// for JSON-escaped control characters. Hash/order/count identify the whole
    /// already-bounded artifact; redaction or missing chunks prevents full proof.
    static func chunks(_ prefix: Transcript, id: UUID, outputSchema: GenerationSchema? = nil) throws -> [JSONValue] {
        let captured = try capture(prefix, outputSchema: outputSchema)
        let data = Data(captured.jsonText.utf8)
        var pieces: [String] = [], offset = 0
        while offset < data.count {
            var end = min(data.count, offset + 2_048)
            while end < data.count, data[end] & 0xC0 == 0x80 { end -= 1 }
            pieces.append(String(decoding: data[offset..<end], as: UTF8.self)); offset = end
        }
        let hash = BoundedJSON.sha256(data)
        return pieces.enumerated().map { index, text in .object(["input_context_prefix_chunk": .object([
            "id": .string(id.uuidString), "index": .integer(Int64(index)), "count": .integer(Int64(pieces.count)),
            "bytes": .integer(Int64(data.count)), "sha256": .string(hash), "complete_prefix": captured["complete_prefix"] ?? .bool(false),
            "text": .string(text),
        ])]) }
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

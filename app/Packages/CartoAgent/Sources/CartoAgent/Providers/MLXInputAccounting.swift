// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import MLXLMCommon

/// Text/tool projection matching pinned mlx-swift-lm 3.32.3's internal
/// TranscriptConverter and ToolCallingConversions. Uses its public message
/// generator and actual installed chat template. No generation or policy work.
/// Unsupported media/entry kinds return nil, never an exact-count claim.
enum MLXInputAccounting {
    struct Input {
        let chat: [Chat.Message]
        let messages: [[String: any Sendable]]
        let tools: [[String: any Sendable]]
    }
    static func input(_ transcript: Transcript) throws -> Input? {
        var messages: [Chat.Message] = []
        var definitions: [Transcript.ToolDefinition]?
        func text(_ segments: [Transcript.Segment], structures: Bool = false) -> String? {
            let value = segments.compactMap { segment -> String? in
                if case .text(let text) = segment { return text.content }
                if structures, case .structure(let value) = segment { return value.content.jsonString }
                return nil
            }.joined(separator: "\n")
            return value.isEmpty ? nil : value
        }
        for entry in transcript {
            if entry.hasAttachment { return nil }
            switch entry {
            case .instructions(let value):
                if definitions == nil { definitions = value.toolDefinitions }
                else if !value.toolDefinitions.isEmpty {
                    // Canonical actual-request counting carries enabled tools
                    // once on the first instruction. Ambiguous raw carriers do
                    // not qualify for a complete template count.
                    return nil
                }
                if let value = text(value.segments) { messages.append(.system(value)) }
            case .prompt(let value):
                if let value = text(value.segments) { messages.append(.user(value)) }
            case .response(let value):
                if let value = text(value.segments) { messages.append(.assistant(value)) }
            case .reasoning: break
            case .toolCalls(let value):
                let calls = try value.map { call in
                    let arguments = try JSONDecoder().decode([String: MLXLMCommon.JSONValue].self, from: Data(call.arguments.jsonString.utf8))
                    return MLXLMCommon.ToolCall(function: .init(name: call.toolName, arguments: arguments), id: call.id)
                }
                if !calls.isEmpty { messages.append(.assistant("", toolCalls: calls)) }
            case .toolOutput(let value):
                messages.append(.tool(text(value.segments, structures: true) ?? "", id: value.id))
            @unknown default: return nil
            }
        }
        let tools = try (definitions ?? []).map { definition -> [String: any Sendable] in
            let schema = try JSONValue.parse(String(decoding: JSONEncoder().encode(definition.parameters), as: UTF8.self))
            return ["type": "function", "function": ["name": definition.name, "description": definition.description,
                    "parameters": sendable(schema)] as [String: any Sendable]]
        }
        return Input(chat: messages, messages: DefaultMessageGenerator().generate(messages: messages), tools: tools)
    }

    private static func sendable(_ value: JSONValue) -> any Sendable {
        switch value {
        case .null: return NSNull()
        case .bool(let value): return value
        case .integer(let value): return value
        case .number(let value): return value
        case .string(let value): return value
        case .array(let value): return value.map(sendable)
        case .object(let value): return value.mapValues(sendable)
        }
    }
}

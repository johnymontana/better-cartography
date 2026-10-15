// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import MLXLMCommon

/// Text/tool projection matching pinned mlx-swift-lm 3.32.3's internal
/// TranscriptConverter and ToolCallingConversions. Uses its public message
/// generator and actual installed chat template. No generation or policy work.
/// Unsupported media/entry kinds return nil, never an exact-count claim.
enum MLXInputAccounting {
    /// Shared complete-input counter for the pinned supported text path. Tests
    /// can use this with the installed tokenizer and scripted SDK execution,
    /// without loading weights or replacing production admission/compaction.
    static func estimate(_ request: LanguageModelExecutorGenerationRequest, role: ModelRole, reference: ModelReference,
                         catalogEntry: ModelCatalog.Entry?, installed: InstalledModel?,
                         tokenizer: (any MLXLMCommon.Tokenizer)?) throws -> TokenEstimate? {
        guard supports(role: role, reference: reference, catalogEntry: catalogEntry, installed: installed),
              request.schema == nil, request.contextOptions.reasoningLevel == nil,
              let tokenizer, let input = try Self.input(GenerationInputContext.countingTranscript(request)) else { return nil }
        let tokens = try tokenizer.applyChatTemplate(messages: input.messages, tools: input.tools.isEmpty ? nil : input.tools, additionalContext: nil)
        return TokenEstimate(tokens: tokens.count, method: .modelTemplate)
    }

    /// This projection has been checked only for the catalog's non-thinking
    /// Qwen3 text path. The tokenizer must come from that exact loaded snapshot;
    /// a repo name, unpinned subject, or a different resolved commit is insufficient.
    static func supports(role: ModelRole, reference: ModelReference,
                         catalogEntry: ModelCatalog.Entry?, installed: InstalledModel?) -> Bool {
        guard role == .text, let catalogEntry, let installed,
              catalogEntry.id == "qwen3-4b-instruct-2507-4bit", catalogEntry.role == .text,
              catalogEntry.repo == "mlx-community/Qwen3-4B-Instruct-2507-4bit",
              catalogEntry.reference.kind == .mlx, ModelCatalog.isHex(catalogEntry.commit, count: 40),
              reference == catalogEntry.reference, installed.reference == reference,
              installed.commit == catalogEntry.commit else { return false }
        return true
    }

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

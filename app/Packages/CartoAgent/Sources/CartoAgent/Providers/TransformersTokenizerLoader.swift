// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import MLXLMCommon
import Tokenizers

// Tokenizers for MLX models. `MLXHuggingFace` generates this adapter with a
// package macro, which `xcodebuild` will not run without `-skipMacroValidation`;
// it is written out here instead (after mlx-swift-lm 3.32.3's
// `#huggingFaceTokenizerLoader`). Moved unchanged from the #4 spike. It reads a
// local model folder only (`AutoTokenizer.from(modelFolder:)`, never
// the pretrained-repository download), so it belongs to the inference path, not Install/.

/// Loads a model folder's tokenizer with swift-transformers.
struct TransformersTokenizerLoader: MLXLMCommon.TokenizerLoader {
    func load(from directory: URL) async throws -> any MLXLMCommon.Tokenizer {
        TokenizerBridge(upstream: try await AutoTokenizer.from(modelFolder: directory))
    }
}

private struct TokenizerBridge: MLXLMCommon.Tokenizer {
    let upstream: any Tokenizers.Tokenizer

    func encode(text: String, addSpecialTokens: Bool) -> [Int] {
        upstream.encode(text: text, addSpecialTokens: addSpecialTokens)
    }

    func decode(tokenIds: [Int], skipSpecialTokens: Bool) -> String {
        upstream.decode(tokens: tokenIds, skipSpecialTokens: skipSpecialTokens)
    }

    func convertTokenToId(_ token: String) -> Int? { upstream.convertTokenToId(token) }
    func convertIdToToken(_ id: Int) -> String? { upstream.convertIdToToken(id) }

    var bosToken: String? { upstream.bosToken }
    var eosToken: String? { upstream.eosToken }
    var unknownToken: String? { upstream.unknownToken }

    func applyChatTemplate(
        messages: [[String: any Sendable]],
        tools: [[String: any Sendable]]?,
        additionalContext: [String: any Sendable]?
    ) throws -> [Int] {
        do {
            return try upstream.applyChatTemplate(
                messages: messages.map(TokenizerLiteralNull.dictionary),
                tools: tools.map { $0.map(TokenizerLiteralNull.dictionary) },
                additionalContext: additionalContext.map(TokenizerLiteralNull.dictionary))
        } catch Tokenizers.TokenizerError.missingChatTemplate {
            throw MLXLMCommon.TokenizerError.missingChatTemplate
        }
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Jinja
import MLXLMCommon
import Tokenizers
import Testing
@testable import CartoAgent

/// Tokenizer/SDK contract checks only. No generated answer or task quality claim.
@Suite(.serialized)
struct TokenizerLiteralNullTests {
    static let installed = PinnedTextAccountingFixture.installed

    @Test func publicNullValuePreservesNullMissingFalseZeroStringAndArrayOrder() throws {
        let number = NSNumber(value: 0)
        let source: [String: any Sendable] = ["null": NSNull(), "false": false, "zero": number, "string": "null",
            "nested": [NSNull(), ["value": NSNull()]] as [any Sendable]]
        let actual = TokenizerLiteralNull.dictionary(source)
        #expect(Set(actual.keys) == Set(source.keys) && actual["missing"] == nil)
        #expect((actual["zero"] as? NSNumber) === number)
        let template = try Jinja.Template("{{ data | tojson }}")
        let rendered = try template.render(["data": Jinja.Value(any: actual)])
        let value = try CartoAgent.JSONValue.parse(rendered)
        #expect(value["null"] == .null && value["missing"] == nil && value["false"] == .bool(false))
        #expect(value["zero"] == .integer(0) && value["string"] == .string("null"))
        #expect(value["nested"] == .array([.null, .object(["value": .null])]))
    }

    @Test(.enabled(if: installed != nil, "The pinned local tokenizer is not installed"))
    func installedUpstreamFailureAndProductionBridgeLiteralContinuation() async throws {
        let snapshot = try #require(Self.installed)
        let raw = try await AutoTokenizer.from(modelFolder: snapshot.directory)
        let bridge = try await TransformersTokenizerLoader().load(from: snapshot.directory)
        let plain: [[String: any Sendable]] = [["role": "user", "content": "Read actual state"]]
        let rawPlain = try raw.applyChatTemplate(messages: plain, tools: nil, additionalContext: nil)
        let bridgedPlain = try bridge.applyChatTemplate(messages: plain, tools: nil, additionalContext: nil)
        #expect(rawPlain == bridgedPlain, "Non-null token IDs stay identical")
        let request = try await Self.actualSDKContinuation()
        let input = try #require(try MLXInputAccounting.input(GenerationInputContext.countingTranscript(request)))
        do {
            _ = try raw.applyChatTemplate(messages: input.messages, tools: input.tools, additionalContext: nil)
            Issue.record("Pinned swift-jinja 2.5.1's raw NSNull failure changed; review and retire the adaptation")
        } catch { #expect(String(describing: error).contains("NSNull")) }
        let tokens = try bridge.applyChatTemplate(messages: input.messages, tools: input.tools, additionalContext: nil)
        let rendered = bridge.decode(tokenIds: tokens, skipSpecialTokens: false)
        let open = try #require(rendered.range(of: "<tool_call>", options: .backwards)?.upperBound)
        let close = try #require(rendered[open...].range(of: "</tool_call>")?.lowerBound)
        let call = try CartoAgent.JSONValue.parse(String(rendered[open..<close]))
        #expect(call["arguments"]?["sample"] == .object(["null": .null, "false": .bool(false), "zero": .integer(0),
            "string": .string("null"), "nested": .array([.null])]))
        #expect(call["arguments"]?["sample"]?["missing"] == nil)
        print("TOKENIZER_LITERAL_NULL_PARITY model=\(snapshot.reference.repo) commit=\(snapshot.commit) tokens=\(tokens.count) actual-SDK-continuation; no inference")
    }

    /// Weight loading/processor preparation needs an explicitly scheduled window.
    /// The test performs no forward pass, download or generated-model call.
    @Test(.enabled(if: ProcessInfo.processInfo.environment["CARTO_AGENT_PROCESSOR_PARITY"] == "1" && installed != nil,
                   "Requires an exclusive scheduled local processor window"))
    func actualInstalledTextProcessorMatchesTheCountedSDKContinuationWithoutInference() async throws {
        let request = try await Self.actualSDKContinuation()
        let input = try #require(try MLXInputAccounting.input(GenerationInputContext.countingTranscript(request)))
        let entry = try #require(PinnedTextAccountingFixture.entry)
        let provider = MLXModelProvider(reference: entry.reference, role: .text, store: LocalModelStore(), catalogEntry: entry)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(provider, role: .text)
        // Measure unloads but leaves its provider registered. Chat's identical
        // reference must reuse that entry-bearing provider. This optional test
        // exercises the coordinator contract; app Measure wiring is source/native checked.
        let measuredLease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        await coordinator.release(measuredLease)
        await coordinator.unload(reference: entry.reference)
        let duplicateWithoutEntry = MLXModelProvider(reference: entry.reference, role: .text, store: LocalModelStore())
        try await coordinator.ensureProvider(duplicateWithoutEntry, role: .text)
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        do {
            let container = try await provider.model.loadContainer()
            let tools = input.tools
            let actual = try await container.perform(nonSendable: input.chat) { context, chat in
                let prepared = try await context.processor.prepare(input: UserInput(chat: chat, tools: tools, additionalContext: nil))
                return prepared.text.tokens.asArray(Int.self)
            }
            let tokenizer = await container.tokenizer
            let expected = try tokenizer.applyChatTemplate(messages: input.messages, tools: input.tools, additionalContext: nil)
            #expect(actual == expected)
            let estimate = try await provider.inputTokenEstimate(request)
            let measured = try #require(estimate)
            #expect(measured.tokens == actual.count && measured.method == .modelTemplate)
            let reused = try await coordinator.measureActualInput(request, lease: lease, contextTokens: 4096, reservedOutputTokens: 512)
            let reusedEstimate = try #require(reused.estimate)
            #expect(reusedEstimate.method == .modelTemplate && reusedEstimate.tokens == actual.count)
            print("ACTUAL_TEXT_PROCESSOR_PARITY tokens=\(actual.count) reference=\(entry.reference.repo) commit=\(entry.commit); no forward pass/inference")
            await coordinator.release(lease); await coordinator.unload(reference: entry.reference)
        } catch {
            await coordinator.release(lease); await coordinator.unload(reference: entry.reference)
            throw error
        }
    }

    static func actualSDKContinuation() async throws -> LanguageModelExecutorGenerationRequest {
        let requests = Locked<[LanguageModelExecutorGenerationRequest]>([])
        let capture: @Sendable (LanguageModelExecutorGenerationRequest) -> Void = { request in requests.withLock { $0.append(request) } }
        let provider = Fixtures.textProvider([
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "literal_read", argumentsJSON: #"{"sample":{"null":null,"false":false,"zero":0,"string":"null","nested":[null]}}"#)]),
            FakeTurn(steps: [.observeRequest(capture), .text("Actual literal result retained")]),
        ])
        let handle = provider.generate(GenerationRequest(prompt: FoundationModels.Prompt("Read literal JSON"), tools: [LiteralReadTool()], profile: GenerationProfile()))
        _ = try await handle.result()
        let actual = requests.withLock { $0 }
        #expect(actual.count == 2 && provider.model.turnsPlayed == 2)
        let last = try #require(actual.last)
        #expect(CommittedToolCall.committed(in: last.transcript).count == 1)
        return last
    }
}

private struct LiteralReadTool: FoundationModels.Tool {
    typealias Arguments = GeneratedContent
    let name = "literal_read"
    let description = "Return the literal probe without effects."
    @Generable struct Shape { var sample: GeneratedContent }
    var parameters: GenerationSchema { Shape.generationSchema }
    func call(arguments: GeneratedContent) async throws -> String { arguments.jsonString }
}

// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import MLX
import MLXLMCommon
import Testing
@testable import CartoAgent

/// Infrastructure controls: real local BPE + Jinja template, the actual SDK
/// continuation loop and real Command effects. The model output is scripted;
/// none of these controls establishes real-model task quality.
@Suite(.serialized) struct RequestBudgetTests {
    private func fixture() async throws -> (TemporaryDirectory, any MLXLMCommon.Tokenizer) {
        let directory = try TemporaryDirectory()
        var vocab = ["<unk>": 0]
        for value in 0..<256 { vocab[String(format: "<0x%02X>", value)] = vocab.count }
        for value in 9...126 {
            if let scalar = UnicodeScalar(value) { vocab[String(scalar)] = vocab.count }
        }
        vocab["ab"] = vocab.count
        vocab["abc"] = vocab.count
        let model: [String: Any] = ["type": "BPE", "vocab": vocab, "merges": ["a b", "ab c"],
                                     "fuse_unk": false, "byte_fallback": true, "unk_token": "<unk>"]
        let template = "{% for message in messages %}{{ message['role'] }}:{{ message['content'] }}\n{% endfor %}{% if tools %}TOOLS={{ tools | tojson }}\n{% endif %}assistant:"
        try JSONSerialization.data(withJSONObject: ["model": model]).write(to: directory.url.appending(path: "tokenizer.json"))
        try JSONSerialization.data(withJSONObject: ["tokenizer_class": "PreTrainedTokenizer", "unk_token": "<unk>", "chat_template": template])
            .write(to: directory.url.appending(path: "tokenizer_config.json"))
        return (directory, try await TransformersTokenizerLoader().load(from: directory.url))
    }

    private func run(_ model: BudgetControlModel, request: GenerationRequest,
                     outputCeiling: Int? = nil) async -> GenerationHandle {
        let declared = ProviderCapabilities(model.capabilities, contextTokens: 262_144, maxOutputTokens: outputCeiling)
        let handle = SessionRunner.generate(model: model, declared: declared, request: request,
                                            inputAccounting: .preparedMLXInput(ensureInstalled: {}))
        _ = await Fixtures.events(handle)
        return handle
    }

    @Test func realTemplateCountsTypedSchemasAndProtectedInstructionsBeforeInitialRefusal() async throws {
        let (directory, tokenizer) = try await fixture()
        _ = directory
        #expect(tokenizer.encode(text: "abc", addSpecialTokens: false).count == 1,
                "This calls BPE merges, not a character-count approximation")
        let tool = CountingTool()
        let model = BudgetControlModel(tokenizer: tokenizer, script: [FakeTurn(steps: [.toolCall(name: tool.name, argumentsJSON: "{}")])])
        let request = GenerationRequest(instructions: String(repeating: "protected constraint abc ", count: 512),
            prompt: Prompt("Count layers."), tools: [tool])
        let handle = await run(model, request: request)
        await #expect(throws: ProviderError.self) { try await handle.result() }
        #expect(model.trace.forwards == 0)
        #expect(tool.counter.count == 0)
        let actual = try #require(handle.measurement?.actualRequests.first)
        #expect(actual.configuredContextTokens == 4096)
        #expect(actual.reservedOutputTokens == 512)
        #expect(actual.maximumResponseTokens == 512)
        #expect(actual.argumentSchemaBytes > 0)
        #expect(actual.enabledToolCount == 1)
        #expect(actual.preparedInputs.contains { $0.kind == .baseline && !$0.selected })
        #expect(actual.preparedInputs.contains { $0.kind == .toolAware && $0.selected && $0.tokens > 3584 })
        #expect(actual.status == .refused)
    }

    @Test func exactRealTokenizerBoundaryAdmitsFitAndRefusesOneTokenLessHeadroom() async throws {
        let (directory, tokenizer) = try await fixture()
        _ = directory
        let request = GenerationRequest(instructions: "Keep manual edits. abc", prompt: Prompt("Read."), tools: [CountingTool()],
                                        contextBudget: ContextBudget(contextTokens: 32_768, reservedOutputTokens: 512))
        let measured = await run(BudgetControlModel(tokenizer: tokenizer), request: request)
        _ = try await measured.result()
        let count = try #require(measured.measurement?.actualRequests.first?.preparedInputs.first(where: \.selected)?.tokens)
        var fit = request
        fit.contextBudget.contextTokens = count + 512
        let model = BudgetControlModel(tokenizer: tokenizer)
        let fitting = await run(model, request: fit)
        _ = try await fitting.result()
        #expect(model.trace.forwards == 1)
        #expect(fitting.measurement?.actualRequests.first?.preparedInputs.first(where: \.selected)?.tokens == count)
        fit.contextBudget.contextTokens -= 1
        fit.options.maximumResponseTokens = 1
        let refusedModel = BudgetControlModel(tokenizer: tokenizer)
        let refused = await run(refusedModel, request: fit)
        await #expect(throws: ProviderError.self) { try await refused.result() }
        #expect(refusedModel.trace.forwards == 0)
        #expect(refused.measurement?.actualRequests.first?.status == .refused)
    }

    /// #731: short Tetons label requests measured 3615-3747 prepared input tokens and
    /// were refused at the 4096/512 fallback. The shipping profile's 32768/2048 limits
    /// admit a 3700-token tool-aware input, which the fallback still refuses.
    @Test func theShippingProfileLimitsAdmitAMeasuredShortLabelRequest() async throws {
        let (directory, tokenizer) = try await fixture()
        _ = directory
        let shipped = try #require(ModelCatalog.shipped().profile(id: ModelProfile.defaultID)?.runLimits)
        let budget = ContextBudget(contextTokens: shipped.contextTokens, reservedOutputTokens: shipped.reservedOutputTokens)
        // Grow the protected instructions until the selected prepared input is 3700 tokens.
        var request = GenerationRequest(instructions: "~", prompt: Prompt("Make the town labels larger."),
                                        tools: [CountingTool()], contextBudget: budget)
        let base = await run(BudgetControlModel(tokenizer: tokenizer), request: request)
        _ = try await base.result()
        let baseTokens = try #require(base.measurement?.actualRequests.first?.preparedInputs.first(where: \.selected)?.tokens)
        let padding = 3700 - baseTokens
        #expect(padding > 0)
        // Each "~" is one vocabulary token in the fixture tokenizer.
        request.instructions = String(repeating: "~", count: 1 + padding)
        let model = BudgetControlModel(tokenizer: tokenizer)
        let admitted = await run(model, request: request)
        _ = try await admitted.result()
        let actual = try #require(admitted.measurement?.actualRequests.first)
        #expect(actual.preparedInputs.first(where: \.selected)?.tokens == 3700)
        #expect(actual.status == .admitted)
        #expect(actual.configuredContextTokens == 32_768)
        #expect(actual.reservedOutputTokens == 2048)
        #expect(model.trace.forwards == 1)

        request.contextBudget = .agentDefault
        let fallbackModel = BudgetControlModel(tokenizer: tokenizer)
        let refused = await run(fallbackModel, request: request)
        await #expect(throws: ProviderError.self) { try await refused.result() }
        #expect(fallbackModel.trace.forwards == 0)
        #expect(refused.measurement?.actualRequests.first?.status == .refused)
    }

    @Test func internalSDKContinuationOverflowRetainsExactlyOneActualCommandAndItsReceipt() async throws {
        let (directory, tokenizer) = try await fixture()
        _ = directory
        let engine = Engine()
        let beforeCRS = engine.crs()
        #expect(beforeCRS != "EPSG:8857", "The fixture must execute a changing Command")
        let beforeRevision = engine.revision()
        let tool = BudgetEffectTool(engine: engine)
        let model = BudgetControlModel(tokenizer: tokenizer, script: [
            FakeTurn(steps: [.toolCall(name: tool.name, argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("Must not forward this continuation.")]),
        ])
        let handle = await run(model, request: GenerationRequest(instructions: "Apply one edit and report its actual result.",
            prompt: Prompt("Set the coordinate reference system."), tools: [tool]))
        await #expect(throws: ProviderError.self) { try await handle.result() }
        #expect(model.trace.forwards == 1)
        #expect(tool.calls.withLock { $0 } == 1)
        #expect(engine.crs() == "EPSG:8857")
        #expect(engine.revision() == beforeRevision + 1)
        let actual = try #require(handle.measurement?.actualRequests)
        #expect(actual.count == 2)
        #expect(actual[0].status == .admitted)
        #expect(actual[1].status == .refused)
        #expect(actual[1].preparedInputs.contains { $0.selected && $0.tokens > 3584 })
        #expect(actual.allSatisfy { $0.maximumResponseTokens == 512 && $0.reservedOutputTokens == 512 })
        let committed = handle.committedToolCalls
        #expect(committed.count == 1)
        #expect(committed.first?.toolName == tool.name)
        let retained = try #require(handle.partialTranscript)
        let output = try #require(retained.compactMap { entry -> Transcript.ToolOutput? in
            if case .toolOutput(let value) = entry { return value }
            return nil
        }.first)
        #expect(output.id == committed.first?.callID)
        let outputText = output.segments.compactMap { segment -> String? in
            if case .text(let value) = segment { return value.content }
            return nil
        }.joined(separator: "\n")
        let receiptText = try #require(outputText.components(separatedBy: "\nfixture-result").first)
        let receipt = try CartoAgent.JSONValue.parse(receiptText)
        #expect(receipt["crs"] == .object(["kind": .string("epsg"), "code": .integer(8857)]))
        #expect(receipt["revision"] == .integer(Int64(beforeRevision + 1)))
        #expect(receipt["document_id"] == .string(engine.documentId()))
        _ = try engine.undo()
        #expect(engine.crs() == beforeCRS)
        _ = try engine.redo()
        #expect(engine.crs() == "EPSG:8857")
        #expect(tool.calls.withLock { $0 } == 1, "Overflow never retries the committed effect")
    }

    @Test func detachedSDKEntryInstallsScopeAndOutputCeilingsNeverConsumeTheReserve() async throws {
        let (directory, tokenizer) = try await fixture()
        _ = directory
        for (requested, ceiling, expected) in [(nil as Int?, nil as Int?, 512), (900, nil, 512), (17, 9, 9), (7, 9, 7)] {
            let model = BudgetControlModel(tokenizer: tokenizer)
            let request = GenerationRequest(prompt: Prompt("abc"), options: GenerationOptions(maximumResponseTokens: requested))
            let handle = await Task.detached { await run(model, request: request, outputCeiling: ceiling) }.value
            _ = try await handle.result()
            let actual = try #require(handle.measurement?.actualRequests.first)
            #expect(model.trace.forwards == 1)
            #expect(model.trace.outputCaps == [expected])
            #expect(actual.maximumResponseTokens == expected)
            #expect(actual.reservedOutputTokens == 512)
            #expect(actual.effectiveContextTokens == 4096)
            #expect(actual.declaredMaxOutputTokens == ceiling)
            #expect(actual.preparedInputs.contains { $0.kind == .plain && $0.selected })
        }
        let unscoped = BudgetedInputProcessor(base: BudgetFixtureProcessor(tokenizer: tokenizer))
        await #expect(throws: ProviderError.generationFailed("request_budget.missing_scope")) {
            _ = try await unscoped.prepare(input: UserInput(messages: [["role": "user", "content": "abc"]]))
        }
    }

    @Test func missingInstalledProcessorRefusesBeforeTheUnderlyingExecutor() async throws {
        let (directory, tokenizer) = try await fixture()
        _ = directory
        let model = BudgetControlModel(tokenizer: tokenizer)
        let handle = SessionRunner.generate(model: model, declared: ProviderCapabilities(model.capabilities),
            request: GenerationRequest(prompt: Prompt("Read.")),
            inputAccounting: .preparedMLXInput(ensureInstalled: {
                throw ProviderError.generationFailed("request_budget.missing_processor")
            }))
        _ = await Fixtures.events(handle)
        await #expect(throws: ProviderError.self) { try await handle.result() }
        #expect(model.trace.forwards == 0 && model.trace.prepares == 0)
    }

    @Test func pinnedSDKAlternateInputsFailClosedBeforeAnyForward() async throws {
        let (directory, tokenizer) = try await fixture()
        _ = directory
        let schema = BudgetReply.generationSchema
        let tool = CountingTool()
        // mlx-swift-lm 3.32.3 MLXLanguageModel.swift 957–967 can use an
        // unselected baseline in schema fallback; 1028–1101 can append reasoning
        // outside prepare and floor phase-two output above the original cap.
        for reasoning in [false, true] {
            let model = BudgetControlModel(tokenizer: tokenizer, reasoning: reasoning)
            let request = GenerationRequest(prompt: Prompt("Read."), tools: [tool],
                options: GenerationOptions(toolCallingMode: reasoning ? .required : .allowed), schema: reasoning ? nil : schema)
            let handle = await run(model, request: request)
            await #expect(throws: ProviderError.self) { try await handle.result() }
            #expect(model.trace.forwards == 0)
            #expect(model.trace.prepares == 0)
            #expect(tool.counter.count == 0)
            #expect(handle.measurement?.actualRequests.first?.status == .refused)
        }
    }

    /// Explicit opt-in hardware check of the pinned production executor and its
    /// real ModelContainer/processor task-local handoff. Never downloads; the
    /// ordinary suite and CI do not unexpectedly load model weights.
    @Test(.enabled(if: ProcessInfo.processInfo.environment["CARTO_TEST_REAL_BUDGET"] == "1",
                   "Set CARTO_TEST_REAL_BUDGET=1 only in an exclusive local-model hardware window"))
    func installedProductionExecutorUsesExactPreparedInputAndConfiguredOutputCap() async throws {
        let store = LocalModelStore()
        _ = try store.installedSnapshot(for: TestSubjects.text)
        let provider = MLXModelProvider(reference: TestSubjects.text, role: .text, store: store)
        try await provider.load { _ in }
        do {
            let tool = CountingTool()
            let overflowing = provider.generate(GenerationRequest(
                instructions: String(repeating: "Protected constraint: preserve manual labels. ", count: 4096),
                prompt: Prompt("Count layers."), tools: [tool]))
            _ = await Fixtures.events(overflowing)
            await #expect(throws: ProviderError.self) { try await overflowing.result() }
            #expect(tool.counter.count == 0)
            let refused = try #require(overflowing.measurement?.actualRequests.first)
            #expect(refused.status == .refused)
            #expect(refused.configuredContextTokens == 4096 && refused.reservedOutputTokens == 512)
            #expect(refused.maximumResponseTokens == 512)
            #expect(refused.preparedInputs.contains { $0.kind == .toolAware && $0.selected && $0.tokens > 3584 })
            #expect(overflowing.measurement?.snapshotCount == 0)
            let small = provider.generate(GenerationRequest(prompt: Prompt("Reply with OK."),
                options: GenerationOptions(maximumResponseTokens: 1)))
            _ = try await small.result()
            let admitted = try #require(small.measurement?.actualRequests.first)
            #expect(admitted.status == .admitted)
            #expect(admitted.maximumResponseTokens == 1 && admitted.reservedOutputTokens == 512)
            #expect(admitted.preparedInputs.contains { $0.kind == .plain && $0.selected && $0.tokens <= 3584 })
            print("Real prepared-input budget check: \(provider.identity.resolvedCommit ?? "unknown"), "
                  + "refused=\(refused.preparedInputs.map(\.tokens)), admitted=\(admitted.preparedInputs.map(\.tokens)); "
                  + "configured=4096 reserve=512 output=1. No task-quality qualification.")
            await provider.unload()
        } catch {
            await provider.unload()
            throw error
        }
    }

    @Test func legacyMeasurementsDecodeWithoutInventingActualRequestEvidence() async throws {
        let handle = Fixtures.textProvider([FakeTurn(steps: [.text("Done.")])]).generate(GenerationRequest(prompt: Prompt("Read.")))
        _ = try await handle.result()
        let measured = try #require(handle.measurement)
        var json = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(measured)) as? [String: Any])
        json.removeValue(forKey: "actual_requests")
        let decoded = try JSONDecoder().decode(GenerationMeasurement.self, from: JSONSerialization.data(withJSONObject: json))
        #expect(decoded.actualRequests.isEmpty)
        #expect(decoded.generationID == measured.generationID)
    }
}

@Generable private struct BudgetReply { var result: String }

private struct BudgetEffectTool: FoundationModels.Tool {
    let engine: Engine
    let calls = Locked(0)
    let name = "budgetActualCommand"
    let description = "Apply one actual CRS command and return its receipt with a deliberately large fixture result."
    @Generable struct Arguments {}
    func call(arguments: Arguments) async throws -> String {
        calls.withLock { $0 += 1 }
        _ = try engine.setCrs(crs: "EPSG:8857")
        return try engine.projectJson() + "\n" + String(repeating: "fixture-result abc ", count: 512)
    }
}

private final class BudgetControlTrace: Sendable {
    struct Value: Sendable { var forwards = 0; var prepares = 0; var caps: [Int] = [] }
    let state = Locked(Value())
    var forwards: Int { state.withLock { $0.forwards } }
    var prepares: Int { state.withLock { $0.prepares } }
    var outputCaps: [Int] { state.withLock { $0.caps } }
}

private struct BudgetControlModel: FoundationModels.LanguageModel {
    let fake: FakeLanguageModel
    let processor: BudgetedInputProcessor
    let trace = BudgetControlTrace()
    var capabilities: LanguageModelCapabilities { fake.capabilities }
    var executorConfiguration: FakeExecutor.Configuration { fake.executorConfiguration }
    init(tokenizer: any MLXLMCommon.Tokenizer, script: [FakeTurn] = [FakeTurn(steps: [.text("Done.")])], reasoning: Bool = false) {
        fake = FakeLanguageModel(script: script, capabilities: reasoning ? [.toolCalling, .guidedGeneration, .reasoning] : [.toolCalling, .guidedGeneration])
        processor = BudgetedInputProcessor(base: BudgetFixtureProcessor(tokenizer: tokenizer))
    }
    struct Executor: LanguageModelExecutor {
        typealias Model = BudgetControlModel
        typealias Configuration = FakeExecutor.Configuration
        let fake: FakeExecutor
        init(configuration: Configuration) { fake = FakeExecutor(configuration: configuration) }
        private static func text(_ segments: [Transcript.Segment]) -> String {
            segments.compactMap { segment -> String? in
                switch segment {
                case .text(let value): value.content
                case .structure(let value): value.content.jsonString
                default: nil
                }
            }.joined(separator: "\n")
        }
        func respond(to request: LanguageModelExecutorGenerationRequest, model: Model,
                     streamingInto channel: LanguageModelExecutorGenerationChannel) async throws {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
            // Preserve all actual protected instructions, typed schemas and tool
            // results in this fixture's real template. It is not Qwen's template.
            let messages: [[String: any Sendable]] = request.transcript.compactMap { entry in
                switch entry {
                case .instructions(let value): ["role": "system", "content": Self.text(value.segments)]
                case .prompt(let value): ["role": "user", "content": Self.text(value.segments)]
                case .response(let value): ["role": "assistant", "content": Self.text(value.segments)]
                case .toolOutput(let value): ["role": "tool", "content": Self.text(value.segments)]
                case .toolCalls(let calls): ["role": "assistant", "content": calls.map {
                    $0.id + ":" + $0.toolName + ":" + $0.arguments.jsonString
                }.joined(separator: "\n")]
                default: nil
                }
            }
            model.trace.state.withLock { $0.prepares += 1 }
            _ = try await model.processor.prepare(input: UserInput(messages: messages))
            if !request.enabledToolDefinitions.isEmpty {
                let tools: [ToolSpec] = try request.enabledToolDefinitions.map { definition in
                    let parameters = try JSONDecoder().decode(CartoAgent.JSONValue.self, from: encoder.encode(definition.parameters))
                    return ["type": "function", "function": ["name": definition.name, "description": definition.description,
                                                            "parameters": parameters.fixtureSendable] as [String: any Sendable]]
                }
                model.trace.state.withLock { $0.prepares += 1 }
                _ = try await model.processor.prepare(input: UserInput(messages: messages, tools: tools))
            }
            model.trace.state.withLock { $0.forwards += 1; $0.caps.append(request.generationOptions.maximumResponseTokens ?? -1) }
            try await fake.respond(to: request, model: model.fake, streamingInto: channel)
        }
    }
}

private struct BudgetFixtureProcessor: UserInputProcessor {
    let tokenizer: any MLXLMCommon.Tokenizer
    func prepare(input: UserInput) async throws -> LMInput {
        guard case .messages(let messages) = input.prompt else { throw ProviderError.generationFailed("fixture.messages_required") }
        return LMInput(tokens: MLXArray(try tokenizer.applyChatTemplate(messages: messages, tools: input.tools,
                                                                      additionalContext: input.additionalContext)))
    }
}

private extension CartoAgent.JSONValue {
    var fixtureSendable: any Sendable {
        switch self {
        case .null: Optional<String>.none
        case .bool(let value): value
        case .integer(let value): value
        case .number(let value): value
        case .string(let value): value
        case .array(let value): value.map(\.fixtureSendable)
        case .object(let value): value.mapValues(\.fixtureSendable)
        }
    }
}

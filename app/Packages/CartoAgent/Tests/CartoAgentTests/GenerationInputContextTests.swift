// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import MLXLMCommon
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized)
struct GenerationInputContextTests {
    @Test func mlxTextAndToolAdapterMatchesPublicMessagesAndInstalledTemplateWithoutInference() async throws {
        let definition = Transcript.ToolDefinition(tool: CountingTool())
        let arguments = #"{"flag":false,"values":[2,"x"]}"#
        let output = try GeneratedContent(json: #"{"count":2}"#)
        let transcript = Transcript(entries: [
            .instructions(Transcript.Instructions(id: "instructions", segments: [Fixtures.text("i", "Use actual tools")], toolDefinitions: [definition])),
            .prompt(Transcript.Prompt(id: "prompt", segments: [Fixtures.text("p", "Read the map")])),
            .response(Transcript.Response(id: "response", segments: [Fixtures.text("r", "I will inspect it")])),
            .toolCalls(Transcript.ToolCalls(id: "calls", [Transcript.ToolCall(id: "actual-call", toolName: "countLayers", arguments: try GeneratedContent(json: arguments))])),
            .toolOutput(Transcript.ToolOutput(id: "actual-call", toolName: "countLayers", segments: [
                .structure(Transcript.StructuredSegment(id: "value", schemaName: "Count", content: output))
            ])),
        ])
        let actual = try #require(try MLXInputAccounting.input(transcript))
        let literal = try JSONDecoder().decode([String: MLXLMCommon.JSONValue].self, from: Data(arguments.utf8))
        let messages: [Chat.Message] = [.system("Use actual tools"), .user("Read the map"), .assistant("I will inspect it"),
            .assistant("", toolCalls: [MLXLMCommon.ToolCall(function: .init(name: "countLayers", arguments: literal), id: "actual-call")]),
            .tool(output.jsonString, id: "actual-call")]
        let expected = DefaultMessageGenerator().generate(messages: messages)
        #expect(NSDictionary(dictionary: actual.messages[3]).isEqual(to: expected[3]))
        #expect(NSDictionary(dictionary: actual.messages[4]).isEqual(to: expected[4]))
        #expect(actual.messages.count == expected.count)
        if let snapshot = try? LocalModelStore().installedSnapshot(for: TestSubjects.text) {
            let tokenizer = try await TransformersTokenizerLoader().load(from: snapshot.directory)
            let fromAdapter = try tokenizer.applyChatTemplate(messages: actual.messages, tools: actual.tools, additionalContext: nil)
            let fromPublicMessages = try tokenizer.applyChatTemplate(messages: expected, tools: actual.tools, additionalContext: nil)
            #expect(fromAdapter == fromPublicMessages)
            print("MLX_INPUT_TEMPLATE_PARITY tokens=\(fromAdapter.count) model=\(snapshot.reference.repo) commit=\(snapshot.commit) text-tool-only; no inference/quality qualification")
        }
    }

    @Test func freshAndContinuedInputsCountLiveDefinitionsOnceAndKeepWholeToolPairs() async throws {
        let provider = Fixtures.textProvider([])
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let tools = bridge.generationTools(phase: .documentData, request: RoutingRequest(text: "List layers"))
        let old = Transcript.Instructions(id: "old", segments: [Fixtures.text("old-text", "Old instructions")],
                                         toolDefinitions: [Transcript.ToolDefinition(tool: CountingTool())])
        let history = Transcript(entries: [.instructions(old),
            .prompt(Transcript.Prompt(id: "old-prompt", segments: [Fixtures.text("old-question", String(repeating: "Old context ", count: 500))])),
            .response(Transcript.Response(id: "old-response", segments: [Fixtures.text("old-answer", "Prior answer")])),
            .prompt(Transcript.Prompt(id: "latest", segments: [Fixtures.text("question", "Read the actual map")])),
            .toolCalls(Transcript.ToolCalls(id: "calls", [Transcript.ToolCall(id: "call", toolName: "layer_tree_list", arguments: try GeneratedContent(json: "{}"))])),
            .toolOutput(Transcript.ToolOutput(id: "call", toolName: "layer_tree_list", segments: [Fixtures.text("result", "[]")]))])
        let noTools = try await GenerationInputContext.prepare(history: Transcript(entries: []), instructions: "Read actual state", prompt: "List layers",
            tools: [], provider: provider, contextTokens: 100_000, reservedOutputTokens: 512)
        let fresh = try await GenerationInputContext.prepare(history: Transcript(entries: []), instructions: "Read actual state", prompt: "List layers",
            tools: tools, provider: provider, contextTokens: 100_000, reservedOutputTokens: 512)
        let freshMinimum = try #require(fresh.minimum)
        #expect(freshMinimum.tokens > (try #require(noTools.minimum)).tokens + 100)
        let continued = try await GenerationInputContext.prepare(history: history, instructions: "Read actual state", prompt: "Continue",
            tools: tools, provider: provider, contextTokens: freshMinimum.tokens + 900, reservedOutputTokens: 512)
        #expect(continued.fits)
        #expect(continued.handoff.droppedEntryIDs == ["old-prompt", "old-response"])
        #expect(continued.handoff.transcript.map(\.id) == ["latest", "calls", "call"])
        let definitions = continued.input.compactMap { entry -> [Transcript.ToolDefinition]? in
            if case .instructions(let value) = entry { value.toolDefinitions } else { nil }
        }
        #expect(definitions.count == 1 && definitions.first?.map(\.name) == tools.map(\.name))
        #expect(abs((try #require(continued.minimum)).tokens - freshMinimum.tokens) <= 5, "Prompt text can differ; live definitions are counted once")
    }

    @Test func freshOverbudgetInputIsRecordedBeforeInferenceAndActualSchemaCanBeMeasuredOffline() async throws {
        let installed = try? LocalModelStore().installedSnapshot(for: TestSubjects.text)
        let tokenizer: (any MLXLMCommon.Tokenizer)?
        if let installed { tokenizer = try await TransformersTokenizerLoader().load(from: installed.directory) }
        else { tokenizer = nil }
        for goal in ["List the layers and report their names without changing the map.", "Rename Waterways to Diagnostic Rivers."] {
            let fixture = try await AgentRunnerTests.harness([])
            let events = fixture.runner.subscribe()
            let run = try await fixture.runner.start(goal: goal, profile: AgentRunnerTests.profile, limits: AgentRunLimits(contextTokens: 64, reservedOutputTokens: 8))
            let (summary, _) = try await AgentRunnerTests.ended(events)
            #expect(summary.stage == .failed && fixture.provider.model.turnsPlayed == 0 && fixture.host.calls.isEmpty)
            let conversation = try #require(fixture.store.run(run)?.conversationID)
            let records = fixture.store.events(conversationID: conversation).compactMap { event -> CartoAgent.JSONValue? in
                guard let json = event.payload?.json else { return nil }
                return try? CartoAgent.JSONValue.parse(json)
            }
            let audit = try #require(records.compactMap { $0["input_context"] }.first)
            #expect(audit["history_payload_retained"] == .bool(false) && audit["input"] == nil)
            let prefixes = try Self.prefixes(in: records)
            let prefix = try #require(prefixes.first?.value)
            let transcript = try Self.transcript(from: prefix)
            let live = try ToolBridge(invoker: Engine(), runID: UUID()).generationTools(phase: .documentData, request: RoutingRequest(text: goal))
            let instruction = try #require(prefix["instructions"]?["text"]?.stringValue)
            let prompt = try #require(prefix["prompt"]?["text"]?.stringValue)
            let captured = Locked<LanguageModelExecutorGenerationRequest?>(nil)
            let probe = Fixtures.textProvider([])
            let handle = probe.generate(GenerationRequest(instructions: instruction, prompt: Prompt(prompt), tools: live, options: GenerationOptions(maximumResponseTokens: 512),
                profile: GenerationProfile(willGenerate: { request in
                    captured.withLock { $0 = request }; throw ProviderError.contextExceeded
                })))
            do { _ = try await handle.result(); Issue.record("The transport probe must stop before its base executor") }
            catch { }
            #expect(probe.model.turnsPlayed == 0)
            let actual = try #require(captured.withLock { $0 })
            #expect(actual.generationOptions.maximumResponseTokens == 512)
            let counting = GenerationInputContext.countingTranscript(actual)
            let converted = try #require(try MLXInputAccounting.input(counting))
            let definitions = transcript.compactMap { if case .instructions(let value) = $0 { value.toolDefinitions } else { nil } }.flatMap { $0 }
            #expect(definitions == actual.enabledToolDefinitions, "Actual SDK first request preserves the measured live schema")
            var result: [String: CartoAgent.JSONValue] = ["goal": .string(goal), "actual_sdk_prefix": prefix,
                "diagnostic_only": .bool(true), "default_context": .integer(4096), "default_reserved_output": .integer(512),
                "generation_started": .bool(false), "sdk_request_captured_before_base_executor": .bool(true),
                "request_maximum_response_tokens": .integer(Int64(actual.generationOptions.maximumResponseTokens ?? -1)),
                "prefix_sha256": .string(BoundedJSON.sha256(Data(prefix.jsonText.utf8))),
                "history_entry_count": .integer(0)]
            if let tokenizer, let installed {
                var files: [String: CartoAgent.JSONValue] = [:]
                for name in ["config.json", "tokenizer.json", "tokenizer_config.json", "special_tokens_map.json"] {
                    let url = installed.directory.appending(path: name)
                    guard FileManager.default.fileExists(atPath: url.path) else { continue }
                    let data = try Data(contentsOf: url)
                    files[name] = .object(["sha256": .string(BoundedJSON.sha256(data)), "bytes": .integer(Int64(data.count))])
                    if name == "tokenizer_config.json", let config = try? CartoAgent.JSONValue.parse(String(decoding: data, as: UTF8.self)),
                       let template = config["chat_template"] {
                        result["chat_template_value_sha256"] = .string(BoundedJSON.sha256(Data(template.jsonText.utf8)))
                    }
                }
                result["local_model_file_hashes"] = .object(files)
                let tokens = try tokenizer.applyChatTemplate(messages: converted.messages, tools: converted.tools, additionalContext: nil)
                let count = tokens.count
                result["template_token_ids_sha256"] = .string(BoundedJSON.sha256(try JSONEncoder().encode(tokens)))
                if ProcessInfo.processInfo.environment["CARTO_AGENT_PROCESSOR_PARITY"] == "1" {
                    let actualTokens = try await Self.actualProcessorTokens(actual)
                    #expect(actualTokens == tokens, "The actual loaded processor must preserve the entire full request, not only a short probe")
                    result["actual_processor_tokens"] = .integer(Int64(actualTokens.count))
                    result["actual_processor_token_ids_sha256"] = .string(BoundedJSON.sha256(try JSONEncoder().encode(actualTokens)))
                    result["actual_processor_token_identity"] = .bool(actualTokens == tokens)
                }
                result["installed_mlx_template_tokens"] = .integer(Int64(count)); result["fits_default_budget"] = .bool(count <= 3584)
                result["model"] = .string(installed.reference.repo); result["model_commit"] = .string(installed.commit)
                let withoutTools = try tokenizer.applyChatTemplate(messages: converted.messages, tools: nil, additionalContext: nil).count
                result["components_non_additive"] = .object([
                    "instructions_literal_tokens": .integer(Int64(tokenizer.encode(text: instruction).count)),
                    "prompt_literal_tokens": .integer(Int64(tokenizer.encode(text: prompt).count)),
                    "template_without_tools_tokens": .integer(Int64(withoutTools)),
                    "tools_template_delta_tokens": .integer(Int64(count - withoutTools)),
                    "tools": .array(try actual.enabledToolDefinitions.map { tool in .object([
                        "name": .string(tool.name), "description_literal_tokens": .integer(Int64(tokenizer.encode(text: tool.description).count)),
                        "schema_literal_tokens": .integer(Int64(tokenizer.encode(text: try SchemaBridgeTests.encoded(tool.parameters).jsonText).count)),
                    ]) }),
                ])
            }
            if SystemLanguageModel.default.availability == .available {
                do { result["system_provider_tokens"] = .integer(Int64(try await SystemLanguageModel.default.tokenCount(for: Array(counting)))) }
                catch { result["system_provider_count_error"] = .string(String(describing: error)) }
            }
            print("GENERATION_INPUT_CONTEXT_AUDIT " + CartoAgent.JSONValue.object(result).jsonText)
        }
    }

    /// Explicitly scheduled processor preparation only: local weights, no forward
    /// pass or generated model response, normal resource-coordinator retirement.
    static func actualProcessorTokens(_ request: LanguageModelExecutorGenerationRequest) async throws -> [Int] {
        let input = try #require(try MLXInputAccounting.input(GenerationInputContext.countingTranscript(request)))
        let provider = MLXModelProvider(reference: TestSubjects.text, role: .text, store: LocalModelStore())
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(provider, role: .text)
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        do {
            let container = try await provider.model.loadContainer()
            let tools = input.tools
            let tokens = try await container.perform(nonSendable: input.chat) { context, chat in
                let prepared = try await context.processor.prepare(input: UserInput(chat: chat, tools: tools, additionalContext: nil))
                return prepared.text.tokens.asArray(Int.self)
            }
            let estimate = try await provider.inputTokenEstimate(request)
            let measured = try #require(estimate)
            #expect(measured.tokens == tokens.count && measured.method == .modelTemplate)
            await coordinator.release(lease)
            await coordinator.unload(reference: TestSubjects.text)
            return tokens
        } catch {
            await coordinator.release(lease)
            await coordinator.unload(reference: TestSubjects.text)
            throw error
        }
    }

    static func transcript(from prefix: CartoAgent.JSONValue) throws -> Transcript {
        #expect(prefix["complete_prefix"] == .bool(true), "Truncated evidence cannot reconstruct the actual prefix")
        let instruction = try #require(prefix["instructions"]?["text"]?.stringValue)
        let prompt = try #require(prefix["prompt"]?["text"]?.stringValue)
        let tools = try #require(prefix["tools"]?.arrayValue).map { tool -> Transcript.ToolDefinition in
            let name = try #require(tool["name"]?.stringValue)
            let description = try #require(tool["description"]?["text"]?.stringValue)
            let parameters = try #require(tool["parameters"])
            let schema = try JSONDecoder().decode(GenerationSchema.self, from: Data(parameters.jsonText.utf8))
            return Transcript.ToolDefinition(name: name, description: description, parameters: schema)
        }
        return Transcript(entries: [
            .instructions(Transcript.Instructions(id: "audit-instructions", segments: [Fixtures.text("i", instruction)], toolDefinitions: tools)),
            .prompt(Transcript.Prompt(id: "audit-prompt", segments: [Fixtures.text("p", prompt)])),
        ])
    }

    static func prefixes(in records: [CartoAgent.JSONValue]) throws -> [String: CartoAgent.JSONValue] {
        let chunks = records.compactMap { $0["input_context_prefix_chunk"] }
        let grouped = Dictionary(grouping: chunks) { $0["id"]?.stringValue ?? "missing" }
        return try grouped.mapValues { parts in
            let first = try #require(parts.first)
            #expect(first["count"] == .integer(Int64(parts.count)) && !parts.isEmpty)
            var text = ""
            for (index, part) in parts.enumerated() {
                #expect(part["index"] == .integer(Int64(index)), "Missing/reordered chunks cannot establish a complete prefix")
                #expect(part["sha256"] == first["sha256"] && part["count"] == first["count"])
                text += try #require(part["text"]?.stringValue)
            }
            #expect(first["bytes"] == .integer(Int64(text.utf8.count)))
            #expect(first["sha256"] == .string(BoundedJSON.sha256(Data(text.utf8))))
            return try CartoAgent.JSONValue.parse(text)
        }
    }

    @Test func measurementFailureAndMediaFallbackRemainExplicit() async throws {
        let failed = try await GenerationInputContext.prepare(history: Transcript(entries: []), instructions: "Use actual tools", prompt: "Read",
            tools: [CountingTool()], provider: AccountingProvider(fail: true), contextTokens: 4096, reservedOutputTokens: 512)
        #expect(!failed.fits && failed.minimum == nil && failed.estimate == nil && failed.measurementFailure != nil)
        let diagnostic = try CartoAgent.JSONValue.parse(failed.auditJSON())
        #expect(diagnostic["method"] == .string("measurement_failed") && diagnostic["input_tokens"] == .null)
        let media = try await GenerationInputContext.prepare(history: Fixtures.conversation(), instructions: "Read the attached map", prompt: "Describe",
            tools: [], provider: AccountingProvider(fail: false), contextTokens: 100_000, reservedOutputTokens: 512)
        #expect(media.input.contains { $0.hasAttachment })
        #expect(try #require(media.estimate).method == .tokenizerEstimate)
        #expect(try CartoAgent.JSONValue.parse(media.auditJSON())["fit_basis"] == .string("estimate_only"))
        #expect(try MLXInputAccounting.input(media.input).map { _ in false } ?? true)
    }

    @Test func actualRequestCountsEnabledDefinitionsAndOutputSchemaOnceAndUsesActualOutputReserve() async throws {
        let old = Transcript.ToolDefinition(name: "old", description: "Stale definition", parameters: CountingTool.Arguments.generationSchema)
        let enabled = Transcript.ToolDefinition(name: "actual", description: "Enabled definition", parameters: CountingTool.Arguments.generationSchema)
        let transcript = Transcript(entries: [.instructions(Transcript.Instructions(id: "i", segments: [Fixtures.text("is", "Read")], toolDefinitions: [old])),
            .prompt(Transcript.Prompt(id: "p", segments: [Fixtures.text("ps", "Count")]))])
        let options = GenerationOptions(temperature: 0.4, maximumResponseTokens: 1024, toolCallingMode: .allowed)
        var request = LanguageModelExecutorGenerationRequest(id: UUID(), transcript: transcript, enabledTools: [enabled],
            generationOptions: options, contextOptions: ContextOptions(), metadata: [:])
        let baseline = try await GenerationInputContext.actual(request, provider: AccountingProvider(fail: false), contextTokens: 4096, reservedOutputTokens: 512)
        request.schema = Bool.generationSchema
        let withSchema = try await GenerationInputContext.actual(request, provider: AccountingProvider(fail: false), contextTokens: 4096, reservedOutputTokens: 512)
        let actualDefinitions = withSchema.input.compactMap { if case .instructions(let value) = $0 { value.toolDefinitions } else { nil } }.flatMap { $0 }
        #expect(actualDefinitions == [enabled] && request.enabledToolDefinitions == [enabled])
        #expect(request.generationOptions == options && withSchema.reservedOutputTokens == 1024)
        let schemaBytes = try JSONEncoder().encode(Bool.generationSchema).count
        #expect((try #require(withSchema.estimate)).tokens - (try #require(baseline.estimate)).tokens == schemaBytes)
        #expect(withSchema.estimate?.method == .tokenizerEstimate)
        request.generationOptions.toolCallingMode = .disallowed
        let disallowed = GenerationInputContext.countingTranscript(request)
        #expect(disallowed.compactMap { if case .instructions(let value) = $0 { value.toolDefinitions } else { nil } }.flatMap { $0 }.isEmpty)
        #expect(request.enabledToolDefinitions == [enabled], "Counting projection never rewrites the actual forwarded request")
    }

    @Test func multipleInstructionsKeepActualEnabledDefinitionsOnceAndAuditDoesNotClaimACompletePrefix() throws {
        let enabled = Transcript.ToolDefinition(tool: CountingTool())
        let first = Transcript.Entry.instructions(Transcript.Instructions(id: "first", segments: [Fixtures.text("a", "Primary instructions")], toolDefinitions: [enabled]))
        let second = Transcript.Entry.instructions(Transcript.Instructions(id: "second", segments: [Fixtures.text("b", "Additional instructions")], toolDefinitions: []))
        let prompt = Transcript.Entry.prompt(Transcript.Prompt(id: "p", segments: [Fixtures.text("ps", "Count")]))
        let request = LanguageModelExecutorGenerationRequest(id: UUID(), transcript: Transcript(entries: [first, second, prompt]),
            enabledTools: [enabled], generationOptions: GenerationOptions(maximumResponseTokens: 512), contextOptions: ContextOptions(), metadata: [:])
        let canonical = GenerationInputContext.countingTranscript(request)
        let input = try #require(try MLXInputAccounting.input(canonical))
        #expect(input.tools.count == 1 && input.messages.count == 3)
        let actualTools = try CartoAgent.JSONValue.parse(String(decoding: JSONSerialization.data(withJSONObject: input.tools), as: UTF8.self))
        #expect(actualTools.arrayValue?.first?["function"]?["name"] == .string(enabled.name))
        #expect(actualTools.arrayValue?.first?["function"]?["parameters"] == (try SchemaBridgeTests.encoded(enabled.parameters)))
        let audit = try InputContextPrefixAudit.capture(canonical)
        #expect(audit["complete_prefix"] == .bool(false) && audit["unsupported_shape"] == .bool(true))
        #expect(audit["instructions"]?["text"] == .string("Primary instructions"), "Never overwrite earlier instruction evidence and claim completeness")
        let conflicting = Transcript.Instructions(id: "conflicting", segments: [Fixtures.text("c", "Other instructions")], toolDefinitions: [
            Transcript.ToolDefinition(name: "other", description: "Conflicting raw carrier", parameters: CountingTool.Arguments.generationSchema)])
        let raw = Transcript(entries: [first, .instructions(conflicting), prompt])
        let ambiguous = try MLXInputAccounting.input(raw)
        #expect(ambiguous.map { _ in false } ?? true, "Uncanonical definition carriers remain unsupported rather than omitted")
    }

    @Test func auditBoundsLiveTextAndNeverSerializesRetainedPayloads() async throws {
        let large = String(repeating: "private-history-🗺", count: 100_000)
        let history = Transcript(entries: [.prompt(Transcript.Prompt(id: "old", segments: [Fixtures.text("large", large)]))])
        let prepared = try await GenerationInputContext.prepare(history: history, instructions: "Use current tools", prompt: "Read actual map",
            tools: [CountingTool()], provider: Fixtures.textProvider([]), contextTokens: 10_000_000, reservedOutputTokens: 512)
        let scalar = prepared.auditJSON()
        let artifact = try InputContextPrefixAudit.capture(prepared.prefix)
        #expect(scalar.utf8.count < 1024 && !scalar.contains("private-history"))
        #expect(artifact["complete_prefix"] == .bool(true) && !artifact.jsonText.contains("private-history"))
        let hugePrefix = Transcript(entries: [.instructions(Transcript.Instructions(id: "large", segments: [Fixtures.text("i", large)], toolDefinitions: [])),
            .prompt(Transcript.Prompt(id: "prompt", segments: [Fixtures.text("p", "Read")]))])
        let bounded = try InputContextPrefixAudit.capture(hugePrefix)
        #expect(bounded["complete_prefix"] == .bool(false) && bounded["instructions"]?["truncated"] == .bool(true))
        #expect(bounded["instructions"]?["bytes"] == .integer(Int64(large.utf8.count)))
        #expect(bounded.jsonText.utf8.count < 16 * 1024)
        #expect(bounded["instructions"]?["sha256"]?.stringValue?.count == 64)
        let chunks = try InputContextPrefixAudit.chunks(hugePrefix, id: UUID())
        #expect(chunks.allSatisfy { $0.jsonText.utf8.count < BoundedJSON.resultLimit })
        let roundtrip = try Self.prefixes(in: chunks)
        #expect(roundtrip.values.first == bounded, "Unicode survives valid, bounded, ordered chunk events")
    }
}

private struct AccountingProvider: AgentModelProvider, InputTokenCountingProvider, TokenCountingProvider {
    struct MeasurementFailure: Error {}
    let fail: Bool
    private let base = Fixtures.visionProvider([])
    var identity: ModelIdentity { base.identity }
    var role: ModelRole { .vision }
    func availability() async -> ProviderAvailability { await base.availability() }
    func capabilityReport() async -> CapabilityReport { await base.capabilityReport() }
    func load(progress: @Sendable @escaping (LoadProgress) -> Void) async throws { try await base.load(progress: progress) }
    func warmUp() async throws { try await base.warmUp() }
    func unload() async { await base.unload() }
    func generate(_ request: GenerationRequest) -> GenerationHandle { base.generate(request) }
    var lifecycleEvents: AsyncStream<ProviderLifecycleEvent> { base.lifecycleEvents }
    func tokenCounter() -> (@Sendable (String) -> Int)? { { $0.utf8.count } }
    func inputTokenEstimate(_ request: LanguageModelExecutorGenerationRequest) async throws -> TokenEstimate? {
        if fail { throw MeasurementFailure() }
        return nil
    }
}

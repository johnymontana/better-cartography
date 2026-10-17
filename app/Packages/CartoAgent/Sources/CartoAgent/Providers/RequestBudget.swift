// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import MLXLMCommon

/// One actual executor request, not a sum of SDK continuation usage. Counts carry
/// no prompt, argument, result or reasoning content.
public struct RequestBudgetMeasurement: Codable, Sendable, Equatable {
    public struct PreparedInput: Codable, Sendable, Equatable {
        public enum Kind: String, Codable, Sendable { case baseline, toolAware, plain, systemSDK }
        public let kind: Kind
        public let tokens: Int
        public let selected: Bool
    }

    public enum Status: String, Codable, Sendable { case unmeasured, admitted, refused, missingPreparedInput }
    public let requestID: UUID
    public let configuredContextTokens: Int
    public let declaredContextTokens: Int?
    public let declaredMaxOutputTokens: Int?
    public let effectiveContextTokens: Int
    public let reservedOutputTokens: Int
    public let maximumResponseTokens: Int
    public let enabledToolCount: Int
    public let argumentSchemaBytes: Int
    public let preparedInputs: [PreparedInput]
    public let status: Status
}

/// The SDK model wrapper receives the actual request even if the framework used a
/// detached task. It installs this scope immediately around that executor call.
/// Missing scope at the production input processor refuses before any forward pass.
enum RequestInputScope {
    @TaskLocal static var current: RequestBudgetAttempt?
}

final class RequestBudgetAttempt: Sendable {
    let requestID: UUID
    let configured: ContextBudget
    let declaredContextTokens: Int?
    let declaredMaxOutputTokens: Int?
    let effectiveContextTokens: Int
    let maximumResponseTokens: Int
    let enabledToolCount: Int
    let argumentSchemaBytes: Int
    let requiresToolAwareInput: Bool
    private struct State {
        var inputs: [RequestBudgetMeasurement.PreparedInput] = []
        var status: RequestBudgetMeasurement.Status = .unmeasured
    }
    private let state = Locked(State())

    init(request: LanguageModelExecutorGenerationRequest, configured: ContextBudget,
         declaredContextTokens: Int?, declaredMaxOutputTokens: Int?) throws {
        self.requestID = request.id
        self.configured = configured
        self.declaredContextTokens = declaredContextTokens
        self.declaredMaxOutputTokens = declaredMaxOutputTokens
        self.effectiveContextTokens = min(configured.contextTokens, declaredContextTokens ?? configured.contextTokens)
        self.maximumResponseTokens = request.generationOptions.maximumResponseTokens ?? configured.reservedOutputTokens
        switch request.generationOptions.toolCallingMode?.kind {
        case nil, .allowed?, .required?:
            self.enabledToolCount = request.enabledToolDefinitions.count
        case .disallowed?: self.enabledToolCount = 0
        @unknown default: throw ProviderError.generationFailed("request_budget.unsupported_tool_mode")
        }
        self.requiresToolAwareInput = enabledToolCount > 0
        self.argumentSchemaBytes = try request.enabledToolDefinitions.prefix(enabledToolCount).reduce(0) {
            try $0 + JSONEncoder().encode($1.parameters).count
        }
    }

    func observe(tokens: Int, kind: RequestBudgetMeasurement.PreparedInput.Kind, selected: Bool) throws {
        let failure: ProviderError? = state.withLock { value in
            guard value.inputs.count < 16, tokens >= 0 else {
                value.status = .refused
                return .contextExceeded
            }
            value.inputs.append(.init(kind: kind, tokens: tokens, selected: selected))
            guard selected else { return nil }
            guard effectiveContextTokens > 0, configured.reservedOutputTokens >= 0,
                  configured.reservedOutputTokens < effectiveContextTokens,
                  tokens <= effectiveContextTokens - configured.reservedOutputTokens else {
                value.status = .refused
                return .contextExceeded
            }
            value.status = .admitted
            return nil
        }
        if let failure { throw failure }
    }

    func requireValidatedInput() throws {
        let admitted = state.withLock { value in
            guard value.status == .admitted else {
                value.status = .missingPreparedInput
                return false
            }
            return true
        }
        guard admitted else { throw ProviderError.generationFailed("request_budget.missing_prepared_input") }
    }

    func refuse() { state.withLock { $0.status = .refused } }

    var measurement: RequestBudgetMeasurement {
        state.withLock { value in
            RequestBudgetMeasurement(requestID: requestID, configuredContextTokens: configured.contextTokens,
                declaredContextTokens: declaredContextTokens, declaredMaxOutputTokens: declaredMaxOutputTokens,
                effectiveContextTokens: effectiveContextTokens,
                reservedOutputTokens: configured.reservedOutputTokens, maximumResponseTokens: maximumResponseTokens,
                enabledToolCount: enabledToolCount, argumentSchemaBytes: argumentSchemaBytes,
                preparedInputs: value.inputs, status: value.status)
        }
    }
}

final class RequestBudgetLedger: Sendable {
    let configured: ContextBudget
    let declaredContextTokens: Int?
    let declaredMaxOutputTokens: Int?
    private let attempts = Locked<[RequestBudgetAttempt]>([])

    init(configured: ContextBudget, declaredContextTokens: Int?, declaredMaxOutputTokens: Int? = nil) {
        self.configured = configured
        self.declaredContextTokens = declaredContextTokens
        self.declaredMaxOutputTokens = declaredMaxOutputTokens
    }

    func begin(_ request: LanguageModelExecutorGenerationRequest) throws -> RequestBudgetAttempt {
        let attempt = try RequestBudgetAttempt(request: request, configured: configured,
            declaredContextTokens: declaredContextTokens, declaredMaxOutputTokens: declaredMaxOutputTokens)
        let inserted = attempts.withLock { values in
            guard values.count < 256 else { return false }
            values.append(attempt)
            return true
        }
        guard inserted else { throw ProviderError.contextExceeded }
        return attempt
    }

    var measurements: [RequestBudgetMeasurement] { attempts.withLock { $0.map(\.measurement) } }
}

/// Delegates the real tokenizer/template/media processing unchanged, then checks
/// the actual prepared input. Tool-free baseline preparations are measured but do
/// not masquerade as the tool-aware input selected by the MLX executor.
struct BudgetedInputProcessor: UserInputProcessor {
    let base: any UserInputProcessor

    func prepare(input: UserInput) async throws -> LMInput {
        guard let attempt = RequestInputScope.current else {
            throw ProviderError.generationFailed("request_budget.missing_scope")
        }
        let prepared = try await base.prepare(input: input)
        let toolAware = input.tools?.isEmpty == false
        let selected = !attempt.requiresToolAwareInput || toolAware
        let kind: RequestBudgetMeasurement.PreparedInput.Kind = toolAware ? .toolAware
            : (selected ? .plain : .baseline)
        try attempt.observe(tokens: prepared.text.tokens.size, kind: kind, selected: selected)
        return prepared
    }
}

enum RequestInputAccounting: Sendable {
    /// Explicit infrastructure models only; never a production fit witness.
    case unqualified
    case preparedMLXInput(ensureInstalled: @Sendable () async throws -> Void)
    case systemSDK(count: @Sendable (LanguageModelExecutorGenerationRequest) async throws -> Int)
}

/// Each internal SDK continuation crosses this executor before reaching the real
/// provider. Model cache identity remains the underlying configuration; budgets
/// belong to this actual model instance/request, never process-global settings.
struct BudgetedLanguageModel<Base: FoundationModels.LanguageModel>: FoundationModels.LanguageModel {
    let base: Base
    let ledger: RequestBudgetLedger
    let accounting: RequestInputAccounting
    /// The host's declaration is captured with this generation, not supplied
    /// by prompt content or inferred from its textual representation.
    let declared: ProviderCapabilities

    var capabilities: LanguageModelCapabilities { base.capabilities }
    var executorConfiguration: Base.Executor.Configuration { base.executorConfiguration }

    struct Executor: LanguageModelExecutor {
        typealias Model = BudgetedLanguageModel<Base>
        typealias Configuration = Base.Executor.Configuration
        private let base: Base.Executor

        init(configuration: Configuration) throws { base = try Base.Executor(configuration: configuration) }

        func respond(to request: LanguageModelExecutorGenerationRequest, model: Model,
                     streamingInto channel: LanguageModelExecutorGenerationChannel) async throws {
            // Prompt is opaque until the SDK expands it into this transcript.
            // Check before counting/preparing input or entering the base executor.
            if !model.declared.vision, request.transcript.contains(where: \.hasAttachment) {
                throw ProviderError.capabilityMismatch(required: "vision")
            }
            var request = request
            let reserve = model.ledger.configured.reservedOutputTokens
            guard model.ledger.configured.contextTokens > 0, reserve >= 0,
                  reserve < model.ledger.configured.contextTokens,
                  model.ledger.declaredMaxOutputTokens.map({ $0 >= 0 }) != false,
                  (request.generationOptions.maximumResponseTokens ?? reserve) >= 0 else {
                throw ProviderError.contextExceeded
            }
            request.generationOptions.maximumResponseTokens = min(request.generationOptions.maximumResponseTokens ?? reserve,
                reserve, model.ledger.declaredMaxOutputTokens ?? reserve)
            let attempt = try model.ledger.begin(request)
            switch model.accounting {
            case .unqualified:
                try await base.respond(to: request, model: model.base, streamingInto: channel)
            case .preparedMLXInput(let ensureInstalled):
                // mlx-swift-lm 3.32.3 can fall back from a tool-aware input to
                // a baseline schema input, or append reasoning to a second-phase
                // input without calling the processor again. Those combinations
                // need their own exact boundary proof; do not infer it from the
                // supported non-reasoning tool-aware path's count.
                if attempt.enabledToolCount > 0,
                   request.schema != nil || model.base.capabilities.contains(.reasoning) {
                    attempt.refuse()
                    throw ProviderError.generationFailed("request_budget.unsupported_mlx_combination")
                }
                try await ensureInstalled()
                try await RequestInputScope.$current.withValue(attempt) {
                    try await base.respond(to: request, model: model.base, streamingInto: channel)
                }
                try attempt.requireValidatedInput()
            case .systemSDK(let count):
                try attempt.observe(tokens: await count(request), kind: .systemSDK, selected: true)
                try await base.respond(to: request, model: model.base, streamingInto: channel)
            }
        }
    }
}

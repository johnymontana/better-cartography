// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// Apple's on-device model, `SystemLanguageModel.default`. Nothing to install: the
/// OS owns the model, so its unavailable reasons (`deviceNotEligible`,
/// `appleIntelligenceNotEnabled`, `modelNotReady`, an unsupported locale) are user
/// preconditions shown as such, never errors to retry.
public struct SystemModelProvider: MeasurableProvider {
    public let identity = ModelIdentity(reference: TestSubjects.system, runtime: ProviderRuntime.foundationModels)
    public let role = ModelRole.text

    private let broadcaster = LifecycleBroadcaster()
    private let measurements = MeasurementBox()

    public init() {}

    private var model: SystemLanguageModel { .default }

    public func availability() async -> ProviderAvailability {
        let availability = Self.map(model.availability)
        if availability == .available, !model.supportsLocale() { return .unavailable(.unsupportedLocale) }
        return availability
    }

    /// The system model's availability in provider terms, one to one.
    static func map(_ availability: SystemLanguageModel.Availability) -> ProviderAvailability {
        switch availability {
        case .available: return .available
        case .unavailable(let reason):
            switch reason {
            case .deviceNotEligible: return .unavailable(.deviceNotEligible)
            case .appleIntelligenceNotEnabled: return .unavailable(.appleIntelligenceNotEnabled)
            case .modelNotReady: return .unavailable(.modelNotReady)
            @unknown default: return .unavailable(.modelNotReady)
            }
        }
    }

    var declared: ProviderCapabilities {
        ProviderCapabilities(model.capabilities, contextTokens: model.contextSize)
    }

    public func capabilityReport() async -> CapabilityReport {
        CapabilityReport(declared: declared, measured: measurements.current)
    }

    public func recordMeasurement(_ measured: MeasuredCapabilities) {
        measurements.record(measured)
    }

    /// Prewarms a throwaway session; the OS loads the model. Fails when the model is
    /// unavailable, naming the precondition.
    public func load(progress: @Sendable @escaping (LoadProgress) -> Void) async throws {
        let start = ContinuousClock.now
        progress(LoadProgress(stage: .resolvingAssets))
        broadcaster.send(.loading(LoadProgress(stage: .resolvingAssets)))
        let availability = await availability()
        guard availability == .available else {
            let error = ProviderError.loadFailed("system model unavailable: \(availability)")
            broadcaster.send(.availabilityChanged(availability))
            broadcaster.send(.error(error))
            throw error
        }
        LanguageModelSession(model: model).prewarm()
        progress(LoadProgress(stage: .ready, fraction: 1))
        broadcaster.send(.loaded(identity, in: start.duration(to: .now)))
    }

    /// One response token, so the OS model is resident and its first-use cost is paid.
    public func warmUp() async throws {
        do {
            _ = try await generate(GenerationRequest(prompt: Prompt("Reply with OK."),
                options: GenerationOptions(maximumResponseTokens: 1),
                contextBudget: ContextBudget(contextTokens: AgentRunLimits().contextTokens, reservedOutputTokens: 1))).result()
        } catch {
            throw ProviderError(error)
        }
    }

    /// The OS manages the model's memory.
    public func unload() async {
        broadcaster.send(.unloaded)
    }

    public func generate(_ request: GenerationRequest) -> GenerationHandle {
        let model = self.model
        return SessionRunner.generate(model: model, declared: declared, request: request,
            inputAccounting: .systemSDK(count: { actual in
                // Count the exact current definitions, not stale tools retained
                // in older instruction entries. The SDK owns this tokenizer.
                let enabled = actual.generationOptions.toolCallingMode?.kind == .disallowed
                    ? [] : actual.enabledToolDefinitions
                let entries = actual.transcript.map { entry -> Transcript.Entry in
                    guard case .instructions(var instructions) = entry else { return entry }
                    instructions.toolDefinitions = enabled
                    return .instructions(instructions)
                }
                var tokens = try await model.tokenCount(for: entries)
                if let schema = actual.schema { tokens += try await model.tokenCount(for: schema) }
                return tokens
            }))
    }

    public var lifecycleEvents: AsyncStream<ProviderLifecycleEvent> { broadcaster.stream() }
}

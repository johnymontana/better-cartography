// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// Apple's on-device model, `SystemLanguageModel.default`. Nothing to install: the
/// OS owns the model, so its unavailable reasons (`deviceNotEligible`,
/// `appleIntelligenceNotEnabled`, `modelNotReady`, an unsupported locale) are user
/// preconditions shown as such, never errors to retry.
public struct SystemModelProvider: MeasurableProvider, InputTokenCountingProvider {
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

    public func inputTokenEstimate(_ request: LanguageModelExecutorGenerationRequest) async throws -> TokenEstimate? {
        var count = try await model.tokenCount(for: Array(GenerationInputContext.countingTranscript(request)))
        if let schema = request.schema {
            count += try await model.tokenCount(for: schema)
        }
        return TokenEstimate(tokens: count, method: request.schema == nil && request.contextOptions.reasoningLevel == nil ? .provider : .providerComponents)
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
            try await LanguageModelSession(model: model)
                .respond(to: "Reply with OK.", options: GenerationOptions(maximumResponseTokens: 1))
        } catch {
            throw ProviderError(error)
        }
    }

    /// The OS manages the model's memory.
    public func unload() async {
        broadcaster.send(.unloaded)
    }

    public func generate(_ request: GenerationRequest) -> GenerationHandle {
        SessionRunner.generate(model: model, declared: declared, request: request)
    }

    public var lifecycleEvents: AsyncStream<ProviderLifecycleEvent> { broadcaster.stream() }
}

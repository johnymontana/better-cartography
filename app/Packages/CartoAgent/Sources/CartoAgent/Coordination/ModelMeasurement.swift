// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Synchronization

/// Stage durations from one explicit measurement of the already registered
/// profile provider. This never installs or temporarily replaces a provider.
public struct ModelMeasurement: Sendable {
    public let coldLoadMs: Double
    public let shaderCompileMs: Double
    public let warmResponseMs: Double
}

public enum ModelMeasurementError: Error, Sendable, LocalizedError {
    case providerChanged
    case loadNotObserved

    public var errorDescription: String? {
        switch self {
        case .providerChanged: "The selected model changed before measurement. Nothing was recorded."
        case .loadNotObserved: "The model load was not observed from its start. Nothing was recorded."
        }
    }
}

public extension ResourceCoordinator {
    /// Warm-up and the reply are ordinary tracked generations. Deletion can
    /// cancel them and must wait for their actual settlement before unloading.
    /// Registration belongs to the selected profile and is never displaced here.
    func measureModel(role: ModelRole, reference: ModelReference) async throws -> ModelMeasurement {
        await unload(reference: reference)
        try Task.checkCancellation()
        let marks = Mutex<[LoadProgress.Stage: ContinuousClock.Instant]>([:])
        let lease = try await acquireModel(role: role, priority: .userRequest) { step in
            marks.withLock { if $0[step.stage] == nil { $0[step.stage] = .now } }
        }
        do {
            guard lease.identity.reference == reference else { throw ModelMeasurementError.providerChanged }
            let loaded = ContinuousClock.now
            let stages = marks.withLock { $0 }
            guard let weightsStart = stages[.loadingWeights] else { throw ModelMeasurementError.loadNotObserved }
            let cold = Self.measurementMilliseconds((stages[.ready] ?? loaded) - weightsStart)
            let shaderStart = ContinuousClock.now
            _ = try await measuredReply(tokens: 1, lease: lease)
            let shader = Self.measurementMilliseconds(ContinuousClock.now - shaderStart)
            let reply = try await measuredReply(tokens: 8, lease: lease)
            await release(lease)
            return ModelMeasurement(coldLoadMs: cold, shaderCompileMs: shader,
                                    warmResponseMs: Self.measurementMilliseconds(reply.total))
        } catch {
            await release(lease)
            throw error
        }
    }

    private func measuredReply(tokens: Int, lease: ModelLease) async throws -> GenerationResult {
        try Task.checkCancellation()
        let handle = try await generate(
            GenerationRequest(prompt: Prompt("Reply with OK."), options: GenerationOptions(maximumResponseTokens: tokens)), lease: lease)
        return try await withTaskCancellationHandler { try await handle.result() } onCancel: { handle.cancel() }
    }

    private static func measurementMilliseconds(_ duration: Duration) -> Double {
        let parts = duration.components
        return Double(parts.seconds) * 1000 + Double(parts.attoseconds) / 1e15
    }
}

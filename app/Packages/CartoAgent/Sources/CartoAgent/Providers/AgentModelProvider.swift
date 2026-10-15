// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Synchronization

/// One local model behind a typed lifecycle (#41): availability, load, warm-up,
/// unload and cancellable generation. Two implementations ship, `SystemModelProvider`
/// and `MLXModelProvider`; there is no cloud provider and no network fallback
/// (ADR 0004, amendment of 2026-10-13). Scheduling between providers is #325's.
public protocol AgentModelProvider: Sendable {
    var identity: ModelIdentity { get }
    var role: ModelRole { get }
    /// Cheap and local: inspects the OS model or the store, never the network.
    func availability() async -> ProviderAvailability
    /// Declared capabilities, plus measured ones only when measured in this process.
    func capabilityReport() async -> CapabilityReport
    /// Loads installed assets; never downloads. Missing or incomplete assets throw
    /// `ProviderError.assetsMissing` / `.assetsIncomplete` (installation is #42's).
    func load(progress: @Sendable @escaping (LoadProgress) -> Void) async throws
    /// Compiles shaders with a minimal generation, timed apart from `load`.
    func warmUp() async throws
    func unload() async
    func generate(_ request: GenerationRequest) -> GenerationHandle
    /// A new stream of lifecycle events on each access.
    var lifecycleEvents: AsyncStream<ProviderLifecycleEvent> { get }
}

/// Fans lifecycle events out to every open `lifecycleEvents` stream.
final class LifecycleBroadcaster: Sendable {
    private let continuations = Mutex([UUID: AsyncStream<ProviderLifecycleEvent>.Continuation]())

    func stream() -> AsyncStream<ProviderLifecycleEvent> {
        let (stream, continuation) = AsyncStream.makeStream(of: ProviderLifecycleEvent.self)
        let key = UUID()
        continuation.onTermination = { [weak self] _ in
            _ = self?.continuations.withLock { $0.removeValue(forKey: key) }
        }
        continuations.withLock { $0[key] = continuation }
        return stream
    }

    func send(_ event: ProviderLifecycleEvent) {
        for continuation in continuations.withLock({ Array($0.values) }) {
            continuation.yield(event)
        }
    }
}

/// Measurements recorded for a provider in this process (by the probe). A provider
/// reports `measured` only from here, so a fake or a constant never reaches it.
final class MeasurementBox: Sendable {
    private let value = Mutex<MeasuredCapabilities?>(nil)

    var current: MeasuredCapabilities? { value.withLock { $0 } }

    func record(_ measured: MeasuredCapabilities) {
        value.withLock { $0 = measured }
    }
}

/// Providers whose measured capabilities the probe can record.
public protocol MeasurableProvider: AgentModelProvider {
    /// Record what a real run in this process showed; `capabilityReport()` then
    /// returns it as `measured`.
    func recordMeasurement(_ measured: MeasuredCapabilities)
}

/// Providers that can count tokens with the model's own tokenizer once loaded.
public protocol TokenCountingProvider: AgentModelProvider {
    /// nil until the tokenizer is loaded.
    func tokenCounter() -> (@Sendable (String) -> Int)?
}

/// Counts a complete proposed input, including live tool schemas, without
/// generating text. nil explicitly requests the documented estimate fallback.
public protocol InputTokenCountingProvider: AgentModelProvider {
    func inputTokenEstimate(_ request: LanguageModelExecutorGenerationRequest) async throws -> TokenEstimate?
}

/// A `Mutex` in a class, so value-type providers stay copyable.
final class Locked<Value: Sendable>: Sendable {
    private let mutex: Mutex<Value>

    init(_ value: Value) { mutex = Mutex(value) }

    func withLock<Result: Sendable>(_ body: (inout Value) -> Result) -> Result {
        mutex.withLock { body(&$0) }
    }
}

/// Providers whose declared capabilities are known without awaiting.
protocol DeclaresCapabilities {
    var declared: ProviderCapabilities { get }
}

extension SystemModelProvider: DeclaresCapabilities {}
extension MLXModelProvider: DeclaresCapabilities {}

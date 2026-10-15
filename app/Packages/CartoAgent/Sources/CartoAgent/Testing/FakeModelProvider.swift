// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Synchronization

private final class FakeGenerationTrace: Sendable {
    let instructions = Mutex<String?>(nil)
}

/// A provider around `FakeLanguageModel` with scripted availability, for tests of
/// code that drives providers. It reports declared capabilities only; `measured`
/// stays nil because nothing real was measured.
public struct FakeModelProvider: AgentModelProvider, DeclaresCapabilities {
    public let model: FakeLanguageModel
    public let identity: ModelIdentity
    public let role: ModelRole
    private let scriptedAvailability: ProviderAvailability
    private let broadcaster = LifecycleBroadcaster()
    private let trace = FakeGenerationTrace()
    /// Test evidence of the exact shared runner request, never a model measurement.
    public var lastInstructions: String? { trace.instructions.withLock { $0 } }

    public init(model: FakeLanguageModel, identity: ModelIdentity, availability: ProviderAvailability = .available) {
        self.model = model
        self.identity = identity
        self.role = model.capabilities.contains(.vision) ? .vision : .text
        self.scriptedAvailability = availability
    }

    var declared: ProviderCapabilities { ProviderCapabilities(model.capabilities) }

    public func availability() async -> ProviderAvailability { scriptedAvailability }

    public func capabilityReport() async -> CapabilityReport { CapabilityReport(declared: declared) }

    public func load(progress: @Sendable @escaping (LoadProgress) -> Void) async throws {
        switch scriptedAvailability {
        case .unavailable(.assetsMissing(let repo, let path)): throw ProviderError.assetsMissing(repo: repo, expectedPath: path)
        case .unavailable(.assetsIncomplete(let repo, let missing)): throw ProviderError.assetsIncomplete(repo: repo, missing: missing)
        case .unavailable(let reason): throw ProviderError.loadFailed("unavailable: \(reason)")
        case .available, .busy: break
        }
        progress(LoadProgress(stage: .ready, fraction: 1))
        broadcaster.send(.loaded(identity, in: .zero))
    }

    public func warmUp() async throws {}

    public func unload() async { broadcaster.send(.unloaded) }

    public func generate(_ request: GenerationRequest) -> GenerationHandle {
        trace.instructions.withLock { $0 = request.instructions }
        return SessionRunner.generate(model: model, declared: declared, request: request)
    }

    public var lifecycleEvents: AsyncStream<ProviderLifecycleEvent> { broadcaster.stream() }
}

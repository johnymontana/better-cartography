// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import MLXFoundationModels
import MLXLLM
import MLXLMCommon
import MLXVLM

/// An installed open-weights model through `MLXLanguageModel` (mlx-swift-lm 3.32.3).
///
/// Loads only a complete snapshot already in the `ModelStore`; a missing or
/// incomplete snapshot fails with `ProviderError.assetsMissing` / `.assetsIncomplete`
/// before any MLX call, and the loader is handed a downloader that refuses every
/// request, so inference can never fetch weights (installation is #42's).
public struct MLXModelProvider: MeasurableProvider, TokenCountingProvider, InputTokenCountingProvider {
    /// `ModelFactoryRegistry` finds the LLM and VLM factories with
    /// `NSClassFromString`; referencing the classes keeps `DEAD_CODE_STRIPPING`
    /// from dropping them.
    public static let factoryAnchors: [AnyClass] = [MLXLLM.TrampolineModelFactory.self, MLXVLM.TrampolineModelFactory.self]

    public let reference: ModelReference
    public let role: ModelRole
    public let store: any ModelStore
    let model: MLXLanguageModel
    private let inputAccountingEntry: ModelCatalog.Entry?

    private let state: Locked<State>
    private let broadcaster = LifecycleBroadcaster()
    private let measurements = MeasurementBox()

    private struct State {
        /// The load in flight; a second `load()` joins it.
        var loadTask: Task<Void, any Error>?
        var loaded = false
        var tokenizer: (any MLXLMCommon.Tokenizer)?
        var tokenizerSnapshot: InstalledModel?
    }

    public init(reference: ModelReference, role: ModelRole, store: any ModelStore,
                catalogEntry: ModelCatalog.Entry? = nil) {
        _ = Self.factoryAnchors
        let state = Locked(State())
        self.state = state
        self.reference = reference
        self.role = role
        self.store = store
        self.inputAccountingEntry = catalogEntry
        // Built by hand: neither #499 subject is in the registries (LLMRegistry has
        // no Instruct-2507 entry; VLMRegistry's Qwen3-VL-4B points at a repo #499
        // rejects).
        let configuration = ModelConfiguration(id: reference.repo, revision: reference.revision ?? "main",
                                               extraEOSTokens: ["<|im_end|>"])
        model = MLXLanguageModel(
            configuration: configuration,
            capabilities: Self.capabilities(for: role),
            // The snapshot `load` uses: `reference.revision` (a pinned commit, #42)
            // rather than `refs/main`, so availability and load agree.
            weightsLocation: { _ in Self.snapshotDirectory(store: store, reference: reference) },
            load: { configuration, progressHandler in
                let installed = try store.installedSnapshot(for: reference)
                let local = ModelConfiguration(directory: installed.directory,
                                               extraEOSTokens: configuration.extraEOSTokens)
                let container = try await loadModelContainer(
                    from: RefusingDownloader(store: store),
                    using: TransformersTokenizerLoader(),
                    configuration: local,
                    progressHandler: progressHandler)
                // Capture the snapshot actually used by this load, rather than
                // resolving an unpinned reference again when counting later.
                state.withLock { $0.tokenizerSnapshot = installed }
                return container
            })
    }

    /// Instruct-2507 does not think, so `.reasoning` is not declared (declaring it
    /// would make the adapter route output into reasoning entries).
    static func capabilities(for role: ModelRole) -> [LanguageModelCapabilities.Capability] {
        switch role {
        case .text: [.guidedGeneration, .toolCalling]
        case .vision: [.guidedGeneration, .toolCalling, .vision]
        }
    }

    /// The installed snapshot `reference` resolves to, or the store's not-installed
    /// path for its repository.
    static func snapshotDirectory(store: any ModelStore, reference: ModelReference) -> URL {
        (try? store.installedSnapshot(for: reference))?.directory ?? store.weightsDirectory(repo: reference.repo)
    }

    public var identity: ModelIdentity {
        let installed = try? store.installedSnapshot(for: reference)
        return ModelIdentity(reference: reference, resolvedCommit: installed?.commit,
                             runtime: ProviderRuntime.mlxSwiftLM,
                             quantization: installed.flatMap { Self.quantization(in: $0.directory) },
                             weightsBytes: installed?.bytes)
    }

    public func availability() async -> ProviderAvailability {
        do {
            _ = try store.installedSnapshot(for: reference)
        } catch {
            switch error {
            case .assetsMissing(let repo, let path): return .unavailable(.assetsMissing(repo: repo, expectedPath: path))
            case .assetsIncomplete(let repo, let missing): return .unavailable(.assetsIncomplete(repo: repo, missing: missing))
            default: return .unavailable(.assetsMissing(repo: reference.repo, expectedPath: store.weightsDirectory(repo: reference.repo).path))
            }
        }
        if state.withLock({ $0.loadTask != nil }) { return .busy }
        return Self.map(await model.availability, repo: reference.repo,
                        expectedPath: Self.snapshotDirectory(store: store, reference: reference).path)
    }

    /// `MLXLanguageModel`'s availability in provider terms. `.downloading` cannot
    /// happen with the refusing downloader; it maps to `.busy`.
    static func map(_ availability: MLXLanguageModel.Availability, repo: String, expectedPath: String) -> ProviderAvailability {
        switch availability {
        case .available: .available
        case .downloading: .busy
        case .unavailable(.deviceNotCapable): .unavailable(.deviceNotEligible)
        case .unavailable(.modelNotDownloaded), .unavailable(.downloadFailed):
            .unavailable(.assetsMissing(repo: repo, expectedPath: expectedPath))
        }
    }

    var declared: ProviderCapabilities {
        let installed = try? store.installedSnapshot(for: reference)
        return ProviderCapabilities(LanguageModelCapabilities(Self.capabilities(for: role)),
                                    contextTokens: installed.flatMap { Self.contextTokens(in: $0.directory) })
    }

    public func capabilityReport() async -> CapabilityReport {
        CapabilityReport(declared: declared, measured: measurements.current)
    }

    public func recordMeasurement(_ measured: MeasuredCapabilities) {
        measurements.record(measured)
    }

    /// `preload()`: weights into memory, no forward pass.
    ///
    /// Concurrent calls share one load: a second `load()` while one is in flight
    /// waits for it and gets its outcome. On failure the last lifecycle events are
    /// `.error` and then `.availabilityChanged` with the availability after it, so a
    /// subscriber never keeps showing `.busy`.
    public func load(progress: @Sendable @escaping (LoadProgress) -> Void) async throws {
        let (task, joined) = state.withLock { state -> (Task<Void, any Error>, Bool) in
            if let running = state.loadTask { return (running, true) }
            let task = Task { try await performLoad(progress: progress) }
            state.loadTask = task
            return (task, false)
        }
        try await task.value
        if joined { progress(LoadProgress(stage: .ready, fraction: 1)) }
    }

    private func performLoad(progress: @Sendable @escaping (LoadProgress) -> Void) async throws {
        let start = ContinuousClock.now
        progress(LoadProgress(stage: .resolvingAssets))
        broadcaster.send(.loading(LoadProgress(stage: .resolvingAssets)))
        do {
            _ = try store.installedSnapshot(for: reference)
        } catch {
            await fail(error)
            throw error
        }
        broadcaster.send(.availabilityChanged(.busy))
        progress(LoadProgress(stage: .loadingWeights))
        broadcaster.send(.loading(LoadProgress(stage: .loadingWeights)))
        do {
            try await model.preload()
            let container = try await model.loadContainer()
            let tokenizer = await container.tokenizer
            state.withLock {
                $0.loaded = true
                $0.tokenizer = tokenizer
                $0.loadTask = nil
            }
        } catch {
            let failure = error as? ProviderError ?? .loadFailed(ProviderError.kind(of: error))
            await fail(failure)
            throw failure
        }
        progress(LoadProgress(stage: .ready, fraction: 1))
        broadcaster.send(.loaded(identity, in: start.duration(to: .now)))
        broadcaster.send(.availabilityChanged(.available))
    }

    /// End a failed load: clear it, then report the error and the availability now.
    private func fail(_ error: ProviderError) async {
        state.withLock { $0.loadTask = nil }
        broadcaster.send(.error(error))
        broadcaster.send(.availabilityChanged(await availability()))
    }

    /// The shader JIT that `MLXLanguageModel.warmUp()` does after `preload()`
    /// (internal there): one generated token through the same session path.
    public func warmUp() async throws {
        guard state.withLock({ $0.loaded }) else { throw ProviderError.notLoaded }
        broadcaster.send(.loading(LoadProgress(stage: .compilingShaders)))
        do {
            try await LanguageModelSession(model: model)
                .respond(to: "Reply with OK.", options: GenerationOptions(maximumResponseTokens: 1))
        } catch {
            throw ProviderError(error)
        }
        broadcaster.send(.loading(LoadProgress(stage: .ready, fraction: 1)))
    }

    /// `evict()`: drops the weights from the process-wide MLX cache.
    ///
    /// It does not wait for or cancel work in flight: callers (the coordinator, #325)
    /// cancel every running generation of this provider and let a load finish before
    /// unloading, or the weights are evicted under them.
    public func unload() async {
        await model.evict()
        state.withLock {
            $0.loaded = false
            $0.tokenizer = nil
            $0.tokenizerSnapshot = nil
        }
        broadcaster.send(.unloaded)
    }

    /// Fails with `.notLoaded` before `load()`, so loading stays an explicit,
    /// schedulable step (#325).
    public func generate(_ request: GenerationRequest) -> GenerationHandle {
        guard state.withLock({ $0.loaded }) else {
            return GenerationHandle.start { _ in throw ProviderError.notLoaded }
        }
        return SessionRunner.generate(model: model, declared: declared, request: request)
    }

    public var lifecycleEvents: AsyncStream<ProviderLifecycleEvent> { broadcaster.stream() }

    public func tokenCounter() -> (@Sendable (String) -> Int)? {
        guard let tokenizer = state.withLock({ $0.tokenizer }) else { return nil }
        return { text in tokenizer.encode(text: text, addSpecialTokens: false).count }
    }

    public func inputTokenEstimate(_ request: LanguageModelExecutorGenerationRequest) async throws -> TokenEstimate? {
        // Other model families/vision processors use different message layouts
        // or reasoning context. Their inputs remain explicitly estimated.
        let loaded = state.withLock { ($0.tokenizer, $0.tokenizerSnapshot) }
        return try MLXInputAccounting.estimate(request, role: role, reference: reference,
            catalogEntry: inputAccountingEntry, installed: loaded.1, tokenizer: loaded.0)
    }

    // MARK: - Snapshot metadata

    private static func config(in directory: URL) -> [String: Any]? {
        guard let data = FileManager.default.contents(atPath: directory.appending(path: "config.json").path) else { return nil }
        return try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    }

    /// "4-bit, group 64" from config.json's `quantization`.
    static func quantization(in directory: URL) -> String? {
        guard let quantization = config(in: directory)?["quantization"] as? [String: Any],
              let bits = quantization["bits"] as? Int else { return nil }
        if let group = quantization["group_size"] as? Int { return "\(bits)-bit, group \(group)" }
        return "\(bits)-bit"
    }

    /// The declared context length (`max_position_embeddings`, top level or in `text_config`).
    static func contextTokens(in directory: URL) -> Int? {
        guard let config = config(in: directory) else { return nil }
        if let value = config["max_position_embeddings"] as? Int { return value }
        return (config["text_config"] as? [String: Any])?["max_position_embeddings"] as? Int
    }
}

/// The only `Downloader` inference ever sees: it refuses, so a configuration that
/// still names a remote repository fails instead of fetching. The provider loads a
/// local directory configuration, which never calls it.
struct RefusingDownloader: MLXLMCommon.Downloader {
    let store: any ModelStore

    func download(id: String, revision: String?, matching patterns: [String], useLatest: Bool,
                  progressHandler: @Sendable @escaping (Progress) -> Void) async throws -> URL {
        throw ProviderError.assetsMissing(repo: id, expectedPath: store.weightsDirectory(repo: id).path)
    }
}

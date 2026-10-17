// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Metal
import Testing
@testable import CartoAgent

/// MLX provider behaviour that needs no real weights: which snapshot availability
/// inspects, and the lifecycle a failed load leaves behind.
struct MLXProviderLifecycleTests {
    static let repo = LocalModelStoreTests.repo
    static let pinned = LocalModelStoreTests.commit
    static let other = String(repeating: "b", count: 40)

    /// What a complete snapshot reports on this host: MLX needs a Metal device.
    static var installedAvailability: ProviderAvailability {
        MTLCreateSystemDefaultDevice() == nil ? .unavailable(.deviceNotEligible) : .available
    }

    @Test func aPinnedCommitWithoutRefsMainIsAvailable() async throws {
        let root = try TemporaryDirectory()
        _ = try LocalModelStoreTests.install(in: root.url, files: ["config.json", "tokenizer.json", "model.safetensors"], ref: nil)
        let store = LocalModelStore(rootDirectory: root.url)
        let reference = ModelReference(kind: .mlx, repo: Self.repo, revision: Self.pinned)
        _ = try store.installedSnapshot(for: reference)
        let provider = MLXModelProvider(reference: reference, role: .text, store: store)
        #expect(await provider.availability() == Self.installedAvailability)
        #expect(provider.identity.resolvedCommit == Self.pinned)
    }

    @Test func aPinnedCommitIgnoresARefsMainPointingElsewhere() async throws {
        let root = try TemporaryDirectory()
        _ = try LocalModelStoreTests.install(in: root.url, files: ["config.json", "tokenizer.json", "model.safetensors"], ref: nil)
        let store = LocalModelStore(rootDirectory: root.url)
        // refs/main names another snapshot, present but without config.json.
        let repoDir = store.repoDirectory(repo: Self.repo)
        try FileManager.default.createDirectory(at: repoDir.appending(path: "snapshots").appending(path: Self.other),
                                                withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: repoDir.appending(path: "refs"), withIntermediateDirectories: true)
        try Data(Self.other.utf8).write(to: repoDir.appending(path: "refs").appending(path: "main"))

        let pinned = MLXModelProvider(reference: ModelReference(kind: .mlx, repo: Self.repo, revision: Self.pinned),
                                      role: .text, store: store)
        #expect(await pinned.availability() == Self.installedAvailability)
        // The unpinned reference follows refs/main to the incomplete snapshot.
        let unpinned = MLXModelProvider(reference: ModelReference(kind: .mlx, repo: Self.repo), role: .text, store: store)
        guard case .unavailable(.assetsIncomplete) = await unpinned.availability() else {
            Issue.record("refs/main's incomplete snapshot reported as installed")
            return
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: LocalModelStoreTests.PartialSnapshot.allCases)
    func partialAssetsRefuseBeforeMLXLoading(kind: LocalModelStoreTests.PartialSnapshot) async throws {
        let root = try TemporaryDirectory()
        _ = try LocalModelStoreTests.installPartial(kind, in: root.url)
        let store = LocalModelStore(rootDirectory: root.url)
        let provider = MLXModelProvider(reference: ModelReference(kind: .mlx, repo: Self.repo), role: kind.role, store: store)
        let expected = ProviderError.assetsIncomplete(repo: Self.repo, missing: kind.missing)
        let availability = ProviderAvailability.unavailable(.assetsIncomplete(repo: Self.repo, missing: kind.missing))
        #expect(await provider.availability() == availability)
        let events = provider.lifecycleEvents
        #expect(await Self.loadError(provider) == expected)
        var failed = false
        for await event in events {
            switch event {
            case .loading(let progress): #expect(progress.stage == .resolvingAssets)
            case .loaded: Issue.record("A partial snapshot reached the MLX loader")
            case .error(let error): #expect(error == expected); failed = true
            case .availabilityChanged(let current):
                #expect(failed && current == availability)
                #expect(await provider.availability() == availability)
                return
            default: break
            }
        }
        Issue.record("Missing terminal availability after incomplete-asset refusal")
    }

    @Test(.timeLimit(.minutes(1)))
    func aFailedLoadReportsErrorThenCurrentAvailability() async throws {
        // Every file present, none of them valid: the load fails reading config.json.
        let root = try TemporaryDirectory()
        let snapshot = try LocalModelStoreTests.install(in: root.url, files: ["config.json", "tokenizer.json", "model.safetensors"])
        let secret = "PRIVATE-CONFIG-SENTINEL-522"
        let config = "{\"model_type\":\"unsupported-522\",\"private_marker\":\"\(secret)\"}"
        try Data(config.utf8).write(to: snapshot.appending(path: "config.json"))
        #expect(try String(contentsOf: snapshot.appending(path: "config.json"), encoding: .utf8).contains(secret))
        let store = LocalModelStore(rootDirectory: root.url)
        let provider = MLXModelProvider(reference: ModelReference(kind: .mlx, repo: Self.repo), role: .text, store: store)
        let events = provider.lifecycleEvents

        let failure = try #require(await Self.loadError(provider))
        guard case .loadFailed(let message) = failure else {
            Issue.record("expected loadFailed, got \(failure)")
            return
        }
        #expect(!message.contains(secret))

        var seen: [String] = []
        for await event in events {
            switch event {
            case .availabilityChanged(let availability): seen.append("availability:\(availability)")
            case .loading(let progress): seen.append("loading:\(progress.stage)")
            case .loaded: seen.append("loaded")
            case .unloaded: seen.append("unloaded")
            case .error: seen.append("error")
            }
            if seen.count >= 2, seen[seen.count - 2] == "error" { break }
        }
        // One failed load: error, then the actual availability after it.
        #expect(seen.filter { $0 == "availability:busy" }.count == 1)
        #expect(seen.filter { $0 == "error" }.count == 1)
        #expect(seen.last == "availability:\(Self.installedAvailability)")
        #expect(await provider.availability() != .busy)
    }

    static func loadError(_ provider: MLXModelProvider) async -> ProviderError? {
        do {
            try await provider.load { _ in }
            return nil
        } catch {
            return error as? ProviderError
        }
    }
}

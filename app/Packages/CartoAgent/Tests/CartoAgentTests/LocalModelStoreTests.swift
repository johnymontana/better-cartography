// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

struct LocalModelStoreTests {
    static let repo = "org/model-4bit"
    static let commit = String(repeating: "a", count: 40)

    enum PartialSnapshot: CaseIterable, Equatable, Sendable {
        case tokenizerMetadataOnly, emptyWeightMap, missingVisionProcessor

        var role: ModelRole { self == .missingVisionProcessor ? .vision : .text }
        var missing: [String] {
            switch self {
            case .tokenizerMetadataOnly: ["tokenizer.json"]
            case .emptyWeightMap: ["*.safetensors"]
            case .missingVisionProcessor: ["preprocessor_config.json"]
            }
        }
    }

    /// Real incomplete files, never a stubbed store error or inference weights.
    static func installPartial(_ kind: PartialSnapshot, in root: URL) throws -> URL {
        switch kind {
        case .tokenizerMetadataOnly:
            try install(in: root, files: ["config.json", "tokenizer_config.json", "model.safetensors"])
        case .emptyWeightMap:
            try install(in: root, files: ["config.json", "tokenizer.json"], index: [])
        case .missingVisionProcessor:
            try install(in: root, files: ["config.json", "tokenizer.json", "model.safetensors"])
        }
    }

    /// `models--org--model-4bit` with refs/main → commit and a snapshot whose files
    /// are symlinks into blobs/, as the Hugging Face cache writes them.
    static func install(in root: URL, files: [String], index shards: [String]? = nil, ref: String? = commit) throws -> URL {
        let repoDir = root.appending(path: "models--org--model-4bit")
        let blobs = repoDir.appending(path: "blobs")
        let snapshot = repoDir.appending(path: "snapshots").appending(path: commit)
        try FileManager.default.createDirectory(at: blobs, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: snapshot, withIntermediateDirectories: true)
        if let ref {
            try FileManager.default.createDirectory(at: repoDir.appending(path: "refs"), withIntermediateDirectories: true)
            try Data(ref.utf8).write(to: repoDir.appending(path: "refs").appending(path: "main"))
        }
        var all = files
        if let shards {
            let map = Dictionary(uniqueKeysWithValues: shards.enumerated().map { ("tensor.\($0.offset)", $0.element) })
            let index = try JSONSerialization.data(withJSONObject: ["metadata": ["total_size": 10], "weight_map": map])
            try index.write(to: blobs.appending(path: "index"))
            try FileManager.default.createSymbolicLink(atPath: snapshot.appending(path: "model.safetensors.index.json").path,
                                                       withDestinationPath: "../../blobs/index")
            all.removeAll { $0 == "model.safetensors.index.json" }
        }
        for (offset, name) in all.enumerated() {
            try Data(repeating: 1, count: 10).write(to: blobs.appending(path: "blob\(offset)"))
            try FileManager.default.createSymbolicLink(atPath: snapshot.appending(path: name).path,
                                                       withDestinationPath: "../../blobs/blob\(offset)")
        }
        return snapshot
    }

    @Test func noRepositoryIsMissingWithTheExpectedPath() throws {
        let root = try TemporaryDirectory()
        let store = LocalModelStore(rootDirectory: root.url)
        #expect(throws: ProviderError.assetsMissing(repo: Self.repo, expectedPath: store.repoDirectory(repo: Self.repo).path)) {
            try store.installedSnapshot(for: ModelReference(kind: .mlx, repo: Self.repo))
        }
        #expect(!FileManager.default.fileExists(atPath: store.weightsDirectory(repo: Self.repo).path))
    }

    @Test(arguments: PartialSnapshot.allCases)
    func partialFilesReportTheExactIncompleteRequirement(kind: PartialSnapshot) throws {
        let root = try TemporaryDirectory()
        _ = try Self.installPartial(kind, in: root.url)
        let store: any ModelStore = LocalModelStore(rootDirectory: root.url)
        #expect(throws: ProviderError.assetsIncomplete(repo: Self.repo, missing: kind.missing)) {
            try store.installedSnapshot(for: ModelReference(kind: .mlx, repo: Self.repo), role: kind.role)
        }
    }

    @Test func anEmptyIndexWithRealFallbackWeightsIsStructurallyComplete() throws {
        let root = try TemporaryDirectory()
        _ = try Self.install(in: root.url, files: ["config.json", "tokenizer.json", "model.safetensors"], index: [])
        let installed = try LocalModelStore(rootDirectory: root.url)
            .installedSnapshot(for: ModelReference(kind: .mlx, repo: Self.repo), role: .text)
        #expect(installed.files.contains("model.safetensors"))
    }

    @Test func aMalformedIndexIsIncompleteEvenWithFallbackWeights() throws {
        let root = try TemporaryDirectory()
        _ = try Self.install(in: root.url, files: ["config.json", "tokenizer.json", "model.safetensors", "model.safetensors.index.json"])
        let store = LocalModelStore(rootDirectory: root.url)
        #expect(throws: ProviderError.assetsIncomplete(repo: Self.repo, missing: ["model.safetensors.index.json"])) {
            try store.installedSnapshot(for: ModelReference(kind: .mlx, repo: Self.repo), role: .text)
        }
    }

    @Test func processorCompletenessIsRoleSpecificAndFollowsSymlinkTargets() throws {
        let root = try TemporaryDirectory()
        let snapshot = try Self.install(in: root.url, files: ["config.json", "tokenizer.json", "model.safetensors", "preprocessor_config.json"])
        let store: any ModelStore = LocalModelStore(rootDirectory: root.url)
        let reference = ModelReference(kind: .mlx, repo: Self.repo)
        #expect(try store.installedSnapshot(for: reference, role: .vision).files.contains("preprocessor_config.json"))
        let target = snapshot.appending(path: "preprocessor_config.json").resolvingSymlinksInPath()
        try FileManager.default.removeItem(at: target)
        #expect(throws: ProviderError.assetsIncomplete(repo: Self.repo, missing: ["preprocessor_config.json"])) {
            try store.installedSnapshot(for: reference, role: .vision)
        }
        #expect(try store.installedSnapshot(for: reference, role: .text).commit == Self.commit)
    }

    @Test func aShardNamedInTheIndexButAbsentIsIncomplete() throws {
        let root = try TemporaryDirectory()
        _ = try Self.install(in: root.url, files: ["config.json", "tokenizer.json", "model-00001.safetensors"],
                             index: ["model-00001.safetensors", "model-00002.safetensors"])
        let store = LocalModelStore(rootDirectory: root.url)
        #expect(throws: ProviderError.assetsIncomplete(repo: Self.repo, missing: ["model-00002.safetensors"])) {
            try store.installedSnapshot(for: ModelReference(kind: .mlx, repo: Self.repo))
        }
    }

    @Test func aStaleIndexWithAConsolidatedFileIsComplete() throws {
        // As mlx-community/Qwen3-VL-4B-Instruct-4bit ships: the index names two shards,
        // the repo holds one model.safetensors, and mlx-swift-lm loads that file.
        let root = try TemporaryDirectory()
        _ = try Self.install(in: root.url, files: ["config.json", "tokenizer.json", "model.safetensors"],
                             index: ["model-00001-of-00002.safetensors", "model-00002-of-00002.safetensors"])
        let store = LocalModelStore(rootDirectory: root.url)
        let installed = try store.installedSnapshot(for: ModelReference(kind: .mlx, repo: Self.repo))
        #expect(installed.files.contains("model.safetensors"))
    }

    @Test func aDanglingSymlinkCountsAsMissing() throws {
        let root = try TemporaryDirectory()
        let snapshot = try Self.install(in: root.url, files: ["config.json", "tokenizer.json", "model.safetensors"])
        let target = snapshot.appending(path: "model.safetensors").resolvingSymlinksInPath()
        try FileManager.default.removeItem(at: target)
        let store = LocalModelStore(rootDirectory: root.url)
        #expect(throws: ProviderError.assetsIncomplete(repo: Self.repo, missing: ["*.safetensors"])) {
            try store.installedSnapshot(for: ModelReference(kind: .mlx, repo: Self.repo))
        }
    }

    @Test func aCompleteSnapshotResolvesThroughRefsMain() throws {
        let root = try TemporaryDirectory()
        let snapshot = try Self.install(in: root.url, files: ["config.json", "tokenizer.json", "model.safetensors"],
                                        index: ["model.safetensors"])
        let store = LocalModelStore(rootDirectory: root.url)
        let installed = try store.installedSnapshot(for: ModelReference(kind: .mlx, repo: Self.repo))
        #expect(installed.commit == Self.commit)
        #expect(installed.directory.standardizedFileURL == snapshot.standardizedFileURL)
        #expect(installed.files == ["config.json", "model.safetensors", "model.safetensors.index.json", "tokenizer.json"])
        #expect(installed.bytes >= 30)
        #expect(store.weightsDirectory(repo: Self.repo).standardizedFileURL == snapshot.standardizedFileURL)
    }

    @Test func anExplicitCommitThatIsNotInstalledIsMissing() throws {
        let root = try TemporaryDirectory()
        _ = try Self.install(in: root.url, files: ["config.json", "tokenizer.json", "model.safetensors"])
        let store = LocalModelStore(rootDirectory: root.url)
        let other = String(repeating: "b", count: 40)
        let expected = store.repoDirectory(repo: Self.repo).appending(path: "snapshots").appending(path: other, directoryHint: .isDirectory).path
        #expect(throws: ProviderError.assetsMissing(repo: Self.repo, expectedPath: expected)) {
            try store.installedSnapshot(for: ModelReference(kind: .mlx, repo: Self.repo, revision: other))
        }
        // The pinned commit that is installed loads.
        let pinned = try store.installedSnapshot(for: ModelReference(kind: .mlx, repo: Self.repo, revision: Self.commit))
        #expect(pinned.commit == Self.commit)
    }

    @Test func aRepositoryWithoutItsRefIsMissing() throws {
        let root = try TemporaryDirectory()
        _ = try Self.install(in: root.url, files: ["config.json", "tokenizer.json", "model.safetensors"], ref: nil)
        let store = LocalModelStore(rootDirectory: root.url)
        let expected = store.repoDirectory(repo: Self.repo).appending(path: "refs").appending(path: "main").path
        #expect(throws: ProviderError.assetsMissing(repo: Self.repo, expectedPath: expected)) {
            try store.installedSnapshot(for: ModelReference(kind: .mlx, repo: Self.repo))
        }
    }
}

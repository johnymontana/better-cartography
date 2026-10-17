// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Reads installed snapshots from a Hugging Face cache layout on the local disk.
/// No network, no download, no hashing: completeness here means every file the
/// snapshot needs is present (#42 adds hash verification and installation).
public struct LocalModelStore: ModelStore {
    public let rootDirectory: URL

    public init(rootDirectory: URL = LocalModelStore.defaultRoot) {
        self.rootDirectory = rootDirectory
    }

    /// `~/Library/Application Support/Better Cartography/Models`, shared with the app and #42.
    public static var defaultRoot: URL {
        URL.applicationSupportDirectory
            .appending(path: "Better Cartography", directoryHint: .isDirectory)
            .appending(path: "Models", directoryHint: .isDirectory)
    }

    /// `models--<org>--<name>` under the root.
    public func repoDirectory(repo: String) -> URL {
        rootDirectory.appending(path: "models--" + repo.replacingOccurrences(of: "/", with: "--"),
                                directoryHint: .isDirectory)
    }

    /// The commit `ref` points at, from `refs/<ref>`; nil when absent.
    public func resolveRef(repo: String, ref: String = "main") -> String? {
        let file = repoDirectory(repo: repo).appending(path: "refs").appending(path: ref)
        guard let data = FileManager.default.contents(atPath: file.path),
              let text = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !text.isEmpty else { return nil }
        return text
    }

    public func weightsDirectory(repo: String) -> URL {
        let repoDir = repoDirectory(repo: repo)
        if let commit = resolveRef(repo: repo) {
            let snapshot = repoDir.appending(path: "snapshots").appending(path: commit, directoryHint: .isDirectory)
            if FileManager.default.fileExists(atPath: snapshot.path) { return snapshot }
        }
        return repoDir.appending(path: "snapshots").appending(path: "not-installed", directoryHint: .isDirectory)
    }

    public func installedSnapshot(for reference: ModelReference) throws(ProviderError) -> InstalledModel {
        let repo = reference.repo
        let repoDir = repoDirectory(repo: repo)
        let snapshots = repoDir.appending(path: "snapshots", directoryHint: .isDirectory)
        let fileManager = FileManager.default
        guard fileManager.fileExists(atPath: repoDir.path) else {
            throw .assetsMissing(repo: repo, expectedPath: repoDir.path)
        }
        let commit: String
        if let revision = reference.revision, Self.isCommitHash(revision) {
            commit = revision
        } else if let resolved = resolveRef(repo: repo, ref: reference.revision ?? "main") {
            commit = resolved
        } else {
            let ref = repoDir.appending(path: "refs").appending(path: reference.revision ?? "main")
            throw .assetsMissing(repo: repo, expectedPath: ref.path)
        }
        let directory = snapshots.appending(path: commit, directoryHint: .isDirectory)
        guard fileManager.fileExists(atPath: directory.path) else {
            throw .assetsMissing(repo: repo, expectedPath: directory.path)
        }
        let files = ((try? fileManager.contentsOfDirectory(atPath: directory.path)) ?? [])
            .filter { !$0.hasPrefix(".") }.sorted()
        let missing = Self.missingFiles(in: directory, listing: files)
        guard missing.isEmpty else { throw .assetsIncomplete(repo: repo, missing: missing) }
        let bytes = files.reduce(Int64(0)) { total, name in
            // Snapshot entries are symlinks into blobs/; count what they point at.
            let path = directory.appending(path: name).resolvingSymlinksInPath().path
            let size = (try? fileManager.attributesOfItem(atPath: path)[.size] as? NSNumber)?.int64Value ?? 0
            return total + size
        }
        return InstalledModel(reference: reference, commit: commit, directory: directory, files: files, bytes: bytes)
    }

    /// The files an MLX snapshot needs that are absent (a dangling symlink counts
    /// as absent): config.json, a tokenizer, and every weight shard the index
    /// names, or at least one `.safetensors` file when there is no usable index.
    /// Vision additionally needs its image processor. Tokenizer configuration
    /// alone carries no vocabulary for the actual local tokenizer loader.
    static func missingFiles(in directory: URL, listing: [String], role: ModelRole = .text) -> [String] {
        let fileManager = FileManager.default
        func present(_ name: String) -> Bool {
            fileManager.fileExists(atPath: directory.appending(path: name).path)
        }
        var missing: [String] = []
        if !present("config.json") { missing.append("config.json") }
        if !present("tokenizer.json") { missing.append("tokenizer.json") }
        let hasWeights = listing.contains { $0.hasSuffix(".safetensors") && present($0) }
        let index = "model.safetensors.index.json"
        if present(index) {
            if let data = fileManager.contents(atPath: directory.appending(path: index).path),
               let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
               let weightMap = object["weight_map"] as? [String: String] {
                let named = Set(weightMap.values).sorted()
                if named.isEmpty {
                    if !hasWeights { missing.append("*.safetensors") }
                } else {
                    let absent = named.filter { !present($0) }
                    // mlx-swift-lm uses the index only when every file it names exists, else the
                    // conventional model*.safetensors. Uploads often carry a stale index from the
                    // unquantized source (Qwen3-VL-4B-Instruct-4bit names two shards and ships one
                    // model.safetensors): with none of the named files present and a conventional
                    // file present, the snapshot is complete. Some named shards present and some
                    // absent is a partial download.
                    let conventional = listing.contains { $0.hasPrefix("model") && $0.hasSuffix(".safetensors") && !named.contains($0) && present($0) }
                    if !(absent.count == named.count && conventional) { missing += absent }
                }
            } else {
                missing.append(index)
            }
        } else if !hasWeights {
            missing.append("*.safetensors")
        }
        if role == .vision, !present("preprocessor_config.json") { missing.append("preprocessor_config.json") }
        return missing
    }

    /// A full 40-character hexadecimal commit hash.
    static func isCommitHash(_ revision: String) -> Bool {
        revision.count == 40 && revision.allSatisfy(\.isHexDigit)
    }
}

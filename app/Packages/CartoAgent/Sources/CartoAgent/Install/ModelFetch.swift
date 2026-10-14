// Better Cartography — proprietary, see app/LICENSE.
// Debug builds only: no download code ships in a release build (#41 review).
#if DEBUG
import Foundation
import HuggingFace

/// Explicit test preparation: download snapshots into a store, in the Hugging Face
/// cache layout the store reads. Only the probe's `-AgentProbePrepare YES` path calls
/// it; inference never does. #42 replaces it with a verified, consented install
/// (pinned commits and hashes, progress UI, disk checks).
public enum ModelFetch {
    /// The files an MLX model needs (mlx-swift-lm's own download patterns).
    static let patterns = ["*.safetensors", "*.json", "*.jinja"]

    public static func prepare(_ references: [ModelReference], into store: any ModelStore,
                               progress: @Sendable @escaping (String, Progress) -> Void) async throws -> [InstalledModel] {
        let hub = HubClient(cache: HubCache(cacheDirectory: store.rootDirectory))
        let downloader = HubDownloader(hub: hub)
        var installed: [InstalledModel] = []
        for reference in references where reference.kind == .mlx {
            let repo = reference.repo
            _ = try await downloader.download(id: repo, revision: reference.revision, matching: patterns,
                                              useLatest: false, progressHandler: { progress(repo, $0) })
            installed.append(try store.installedSnapshot(for: reference))
        }
        return installed
    }
}
#endif

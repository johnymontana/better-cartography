// Better Cartography — proprietary, see app/LICENSE.
// Debug builds only: no download code ships in a release build (#41 review).
#if DEBUG
import Foundation
import HuggingFace
import MLXLMCommon

// Hugging Face downloads for MLX models. `MLXHuggingFace` generates this adapter
// with a package macro, which `xcodebuild` will not run without
// `-skipMacroValidation`; it is written out here instead (after mlx-swift-lm
// 3.32.3's `#hubDownloader`). Moved unchanged from the #4 spike.
//
// Install/ is the only directory allowed to download (scripts/check-agent-local-only.sh):
// inference loads installed snapshots through `ModelStore` and never reaches this type.

/// Downloads model snapshots through a `HubClient`, into its cache.
struct HubDownloader: MLXLMCommon.Downloader {
    let hub: HubClient

    func download(
        id: String,
        revision: String?,
        matching patterns: [String],
        useLatest: Bool,
        progressHandler: @Sendable @escaping (Progress) -> Void
    ) async throws -> URL {
        guard let repo = Repo.ID(rawValue: id) else {
            throw CocoaError(.fileNoSuchFile, userInfo: [NSLocalizedDescriptionKey: "Not a Hugging Face repository id: \(id)"])
        }
        return try await hub.downloadSnapshot(
            of: repo, revision: revision ?? "main", matching: patterns,
            progressHandler: { @MainActor progress in progressHandler(progress) })
    }
}
#endif

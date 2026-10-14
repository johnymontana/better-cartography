// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import HuggingFace
import Synchronization

/// Downloads catalog files from Hugging Face at the entry's pinned commit, never a
/// branch (#42 source policy). Each file goes through `HubClient.downloadFile` with a
/// `HubCache` inside the entry's staging directory, so Hugging Face's own
/// `.incomplete` blob and HTTP Range request resume an interrupted transfer; the
/// finished file is cloned to `partial` (APFS) and the cache is dropped when the
/// install completes. Nothing here is ever read by inference.
///
/// Install/ is the only agent directory allowed to import HuggingFace and download
/// (scripts/check-agent-local-only.sh).
public struct HubTransport: ModelTransport {
    public let store: LocalModelStore

    public init(store: LocalModelStore) {
        self.store = store
    }

    public var source: InstallRecord.Source { .huggingFace }

    public func fetch(_ file: CatalogFile, of entry: ModelCatalog.Entry, to partial: URL,
                      progress: @Sendable (Int64) -> Void) async throws {
        guard let repo = Repo.ID(rawValue: entry.repo) else {
            throw CocoaError(.fileNoSuchFile, userInfo: [NSLocalizedDescriptionKey: "Not a Hugging Face repository id: \(entry.repo)"])
        }
        guard ModelCatalog.isHex(entry.commit, count: 40) else {
            throw CocoaError(.fileReadUnknown, userInfo: [NSLocalizedDescriptionKey: "\(entry.id) is not pinned to a commit"])
        }
        let cache = store.stagingDirectory(repo: entry.repo, commit: entry.commit)
            .appending(path: ".hub", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: cache, withIntermediateDirectories: true)
        let hub = HubClient(cache: HubCache(cacheDirectory: cache))
        // The resumable bytes live in the cache's .incomplete blob; a torn copy at
        // `partial` (the clone was interrupted) is redone from the cache.
        try? FileManager.default.removeItem(at: partial)

        let tracker = Progress(totalUnitCount: file.bytes)
        let latest = Locked<Int64>(0)
        let observation = tracker.observe(\.completedUnitCount, options: [.new]) { progress, _ in
            latest.withLock { $0 = progress.completedUnitCount }
        }
        defer { observation.invalidate() }
        // KVO callbacks arrive on the downloading thread; report from this task.
        let done = Locked(false)
        let download = Task {
            defer { done.withLock { $0 = true } }
            return try await hub.downloadFile(at: file.path, from: repo, to: partial, revision: entry.commit, progress: tracker)
        }
        try await withTaskCancellationHandler {
            while !done.withLock({ $0 }), !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                progress(latest.withLock { $0 })
            }
            _ = try await download.value
        } onCancel: {
            download.cancel()
        }
        try Task.checkCancellation()
    }
}

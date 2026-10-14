// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import HuggingFace
import Synchronization

/// Downloads catalog files from Hugging Face at the entry's pinned commit, never a
/// branch (#42 source policy). Each file goes through `HubClient.downloadFile` with a
/// `HubCache` inside the entry's staging directory. A file that finished downloading
/// stays in that cache, so an interrupted install does not fetch it again. A file
/// interrupted mid-transfer starts again from byte zero: swift-huggingface 0.9's
/// URLSession path keeps the partial bytes only in URLSession's own temporary file,
/// which a cancel discards, and never writes them to its `.incomplete` blob, so no
/// Range request follows (measured against Hugging Face, `HubResumeTests` and
/// docs/m3/42-model-store.md). The finished file is cloned to `partial` (APFS) and the
/// cache is dropped when the install completes. A
/// file that fails verification is also dropped from the cache (`discard`), so a retry
/// downloads it again rather than replaying the cached bytes. Nothing here is ever
/// read by inference.
///
/// The client is built with a fixed host and no token: never `HF_ENDPOINT`, `HF_TOKEN`
/// or the Hugging Face token file, so the recorded `.huggingFace` source is true and no
/// user credential is sent for these public repositories.
///
/// Install/ is the only agent directory allowed to import HuggingFace and download
/// (scripts/check-agent-local-only.sh).
public struct HubTransport: ModelTransport {
    public let store: LocalModelStore

    public init(store: LocalModelStore) {
        self.store = store
    }

    public var source: InstallRecord.Source { .huggingFace }

    /// The only host the installer downloads from.
    public static let host = "https://huggingface.co"

    /// `staging/<repo-dir>/<commit>/.hub`: the client's cache for this entry.
    func cacheDirectory(for entry: ModelCatalog.Entry) -> URL {
        store.stagingDirectory(repo: entry.repo, commit: entry.commit).appending(path: ".hub", directoryHint: .isDirectory)
    }

    /// Removes the cache's snapshot link for `file` at the pinned commit and the blob it
    /// points to (with any `.incomplete` sibling), so `downloadFile`'s cached fast path
    /// cannot serve those bytes again.
    public func discard(_ file: CatalogFile, of entry: ModelCatalog.Entry) {
        guard let repo = Repo.ID(rawValue: entry.repo) else { return }
        let cache = HubCache(cacheDirectory: cacheDirectory(for: entry))
        guard let snapshot = try? cache.snapshotPath(repo: repo, kind: .model, commitHash: entry.commit) else { return }
        let fileManager = FileManager.default
        let link = snapshot.appending(path: file.path)
        if let target = try? fileManager.destinationOfSymbolicLink(atPath: link.path) {
            let blob = URL(filePath: target, relativeTo: link.deletingLastPathComponent()).standardizedFileURL
            try? fileManager.removeItem(at: blob)
            try? fileManager.removeItem(at: blob.appendingPathExtension("incomplete"))
        }
        try? fileManager.removeItem(at: link)
    }

    public func fetch(_ file: CatalogFile, of entry: ModelCatalog.Entry, to partial: URL,
                      progress: @Sendable (Int64) -> Void) async throws {
        guard let repo = Repo.ID(rawValue: entry.repo) else {
            throw CocoaError(.fileNoSuchFile, userInfo: [NSLocalizedDescriptionKey: "Not a Hugging Face repository id: \(entry.repo)"])
        }
        guard ModelCatalog.isHex(entry.commit, count: 40) else {
            throw CocoaError(.fileReadUnknown, userInfo: [NSLocalizedDescriptionKey: "\(entry.id) is not pinned to a commit"])
        }
        guard let host = URL(string: Self.host) else {
            throw CocoaError(.fileReadUnknown, userInfo: [NSLocalizedDescriptionKey: "Invalid Hugging Face host"])
        }
        let cache = cacheDirectory(for: entry)
        try FileManager.default.createDirectory(at: cache, withIntermediateDirectories: true)
        // Explicit host and no bearer token: the environment-detecting initializer would
        // honour HF_ENDPOINT and send HF_TOKEN or the saved token.
        let hub = HubClient(host: host, bearerToken: nil, cache: HubCache(cacheDirectory: cache))
        // A completed file lives in the cache and is cloned again from there; a torn
        // copy at `partial` (the clone was interrupted) is redone from the cache. A file
        // interrupted mid-download restarts from zero (see the type's comment).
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

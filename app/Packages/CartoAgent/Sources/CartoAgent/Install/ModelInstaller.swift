// Better Cartography — proprietary, see app/LICENSE.
import CryptoKit
import Darwin
import Foundation
import Synchronization

/// Verified, atomic installation of catalog entries into a `LocalModelStore` (#42).
/// Release code: nothing runs without an `InstallConsent` equal to the entry the user
/// was shown, and inference never calls it (`MLXModelProvider` still loads through
/// `RefusingDownloader`).
///
/// One install:
///  1. refuse when the consent differs from the entry (`.consentMismatch`);
///  2. check free space for the bytes still to fetch plus a 5 % margin, before any byte;
///  3. fetch each file to `staging/<repo-dir>/<commit>/<path>.partial`, resuming what
///     an earlier attempt left there;
///  4. check every file's size and stream its SHA-256 (CryptoKit); a mismatch deletes
///     that partial and the transport's cached copy of it (`discard`) and fails;
///  5. when every file verified: rename the partials into `blobs/<sha256>`, build the
///     snapshot directory in staging with relative symlinks, move it live with one
///     `rename` (an atomic swap when the commit's directory exists), then write
///     `verified/<commit>.json`, then `refs/main`, then drop unreferenced blobs.
///
/// A previously installed commit stays live and untouched until the new one is live,
/// and stays installed afterwards (removal is explicit). Staging is never read by
/// `LocalModelStore`, so partial files cannot reach inference.
public final class ModelInstaller: Sendable {
    public let store: LocalModelStore
    public let transport: any ModelTransport
    public let availableBytes: @Sendable (URL) throws -> Int64

    /// Free space required beyond the bytes still to fetch.
    public static let diskMargin = 0.05
    /// Progress events are coalesced to this many bytes (and every file's end).
    static let progressStride: Int64 = 4 << 20

    private struct Running: Sendable {
        var entryID: String
        var task: Task<Void, Never>?
        var cancelRequested = false
        var progress = InstallProgress(bytesDone: 0, bytesTotal: 0)
    }

    private let running = Mutex<[InstallHandle.ID: Running]>([:])

    public init(store: LocalModelStore, transport: any ModelTransport,
                availableBytes: @escaping @Sendable (URL) throws -> Int64 = ModelInstaller.volumeAvailableCapacityForImportantUsage) {
        self.store = store
        self.transport = transport
        self.availableBytes = availableBytes
    }

    /// Start installing `entry` from this installer's transport (or `transport`, for an
    /// offline bundle). The handle's stream reports progress and ends with `.installed`,
    /// `.cancelled` or `.failed`. One `running` table covers every transport, so a Hub
    /// install and a bundle import of the same entry never share its staging directory.
    public func install(_ entry: ModelCatalog.Entry, consent: InstallConsent,
                        transport: (any ModelTransport)? = nil) -> InstallHandle {
        let transport = transport ?? self.transport
        let id = InstallHandle.ID()
        let (events, continuation) = AsyncStream.makeStream(of: InstallEvent.self)
        let handle = InstallHandle(id: id, entryID: entry.id, events: events, cancelAction: { [weak self] in self?.cancel(id) })
        let busy = running.withLock { table in
            if table.values.contains(where: { $0.entryID == entry.id }) { return true }
            table[id] = Running(entryID: entry.id, progress: InstallProgress(bytesDone: 0, bytesTotal: entry.totalBytes))
            return false
        }
        if busy {
            continuation.yield(.failed(.busy(entryID: entry.id)))
            continuation.finish()
            return handle
        }
        let task = Task { [self] in
            let terminal = await run(entry, consent: consent, transport: transport, id: id, continuation: continuation)
            running.withLock { _ = $0.removeValue(forKey: id) }
            continuation.yield(terminal)
            continuation.finish()
        }
        let cancelNow = running.withLock { table -> Bool in
            guard table[id] != nil else { return false }
            table[id]?.task = task
            return table[id]?.cancelRequested ?? false
        }
        if cancelNow { task.cancel() }
        return handle
    }

    public func cancel(_ id: InstallHandle.ID) {
        let task = running.withLock { table -> Task<Void, Never>? in
            table[id]?.cancelRequested = true
            return table[id]?.task
        }
        task?.cancel()
    }

    /// Live progress of a running install of `entryID`, if one is running.
    public func progress(entryID: String) -> InstallProgress? {
        running.withLock { table in table.values.first { $0.entryID == entryID }?.progress }
    }

    public func isRunning(_ id: InstallHandle.ID) -> Bool {
        running.withLock { $0[id] != nil }
    }

    // MARK: - One install

    private func run(_ entry: ModelCatalog.Entry, consent: InstallConsent, transport: any ModelTransport, id: InstallHandle.ID,
                     continuation: AsyncStream<InstallEvent>.Continuation) async -> InstallEvent {
        continuation.yield(.queued)
        guard consent.matches(entry) else { return .failed(.consentMismatch) }
        guard ModelCatalog.isHex(entry.commit, count: 40) else { return .failed(.notInCatalog(entry.id)) }
        let staging = store.stagingDirectory(repo: entry.repo, commit: entry.commit)
        do {
            try FileManager.default.createDirectory(at: staging, withIntermediateDirectories: true)
            let clock = ContinuousClock()
            let seedStart = clock.now
            let seeded = try seedFromLiveFiles(entry, staging: staging)
            let seedTime = clock.now - seedStart
            let initial = entry.files.map { min(Self.size(of: partialURL($0, in: staging)), $0.bytes) }
            let remaining = zip(entry.files, initial).reduce(Int64(0)) { $0 + ($1.0.bytes - $1.1) }
            if remaining > 0 {
                let needed = remaining + Int64((Double(remaining) * Self.diskMargin).rounded(.up))
                let available = try availableBytes(staging)
                if available < needed { return .failed(.insufficientDisk(needed: needed, available: available)) }
            }

            // Download.
            var downloadTime: Duration?
            for (index, file) in entry.files.enumerated() {
                try Task.checkCancellation()
                let partial = partialURL(file, in: staging)
                try FileManager.default.createDirectory(at: partial.deletingLastPathComponent(), withIntermediateDirectories: true)
                if Self.size(of: partial) > file.bytes { try FileManager.default.removeItem(at: partial) }
                if Self.size(of: partial) == file.bytes { continue }
                let before = entry.files[..<index].reduce(Int64(0)) { $0 + $1.bytes }
                    + initial[(index + 1)...].reduce(Int64(0), +)
                let lastReported = Locked<Int64>(-1)
                let report: @Sendable (Int64) -> Void = { [self] done in
                    let done = min(max(done, 0), file.bytes)
                    let emit = lastReported.withLock { last -> Bool in
                        // A drop is the transport restarting the file from zero (a server
                        // that ignores Range): report it at once, or progress would freeze
                        // until the restart passed the old offset.
                        guard done == file.bytes || last < 0 || done < last || done - last >= Self.progressStride else { return false }
                        last = done
                        return true
                    }
                    guard emit else { return }
                    running.withLock { $0[id]?.progress = InstallProgress(bytesDone: before + done, bytesTotal: entry.totalBytes) }
                    continuation.yield(.downloading(file: file.path, bytesDone: done, bytesTotal: file.bytes,
                                                    totalDone: before + done, total: entry.totalBytes))
                }
                report(Self.size(of: partial))
                let start = clock.now
                do {
                    try await transport.fetch(file, of: entry, to: partial, progress: report)
                } catch {
                    downloadTime = (downloadTime ?? .zero) + (clock.now - start)
                    if error is CancellationError || Task.isCancelled { throw CancellationError() }
                    throw InstallError.transport(Self.describe(error))
                }
                downloadTime = (downloadTime ?? .zero) + (clock.now - start)
                report(Self.size(of: partial))
            }

            // Verify every staged file before anything goes live.
            let verifyStart = clock.now
            for file in entry.files {
                try Task.checkCancellation()
                continuation.yield(.verifying(file: file.path))
                let partial = partialURL(file, in: staging)
                let actualSize = Self.size(of: partial)
                if actualSize != file.bytes {
                    try? FileManager.default.removeItem(at: partial)
                    transport.discard(file, of: entry)
                    throw InstallError.sizeMismatch(file: file.path, expected: file.bytes, actual: actualSize)
                }
                if seeded.contains(file.path) { continue }
                let actual = try Self.sha256(of: partial)
                if actual != file.sha256 {
                    try? FileManager.default.removeItem(at: partial)
                    // A transport's own cache (Hugging Face's `.hub`) would otherwise
                    // serve the same bad bytes to every retry.
                    transport.discard(file, of: entry)
                    throw InstallError.hashMismatch(file: file.path, expected: file.sha256, actual: actual)
                }
            }
            let verificationTime = clock.now - verifyStart + seedTime

            try Task.checkCancellation()
            continuation.yield(.installing)
            let record = InstallRecord(repo: entry.repo, commit: entry.commit, entryID: entry.id, files: entry.files,
                                       source: transport.source,
                                       timings: .init(downloadMs: downloadTime?.milliseconds, verificationMs: verificationTime.milliseconds))
            try goLive(entry, staging: staging, record: record)
            return .installed(record)
        } catch is CancellationError {
            return .cancelled(partialBytesKept: store.stagedBytes(repo: entry.repo, commit: entry.commit))
        } catch let error as InstallError {
            return .failed(error)
        } catch {
            return .failed(.io(Self.describe(error)))
        }
    }

    /// A file the store already holds with the catalog's size and SHA-256 (the live
    /// snapshot's copy, or a blob of that name) is cloned into staging instead of
    /// fetched, so a repair or an update fetches only what is missing or wrong. The
    /// clone is hashed here; a copy that does not match is not used. APFS clones take
    /// no extra space. Returns the paths seeded (already verified).
    private func seedFromLiveFiles(_ entry: ModelCatalog.Entry, staging: URL) throws -> Set<String> {
        let fileManager = FileManager.default
        let snapshot = store.snapshotDirectory(repo: entry.repo, commit: entry.commit)
        let blobs = store.repoDirectory(repo: entry.repo).appending(path: "blobs", directoryHint: .isDirectory)
        var seeded = Set<String>()
        for file in entry.files {
            let partial = partialURL(file, in: staging)
            guard !fileManager.fileExists(atPath: partial.path) else { continue }
            let candidates = [snapshot.appending(path: file.path).resolvingSymlinksInPath(), blobs.appending(path: file.sha256)]
            for source in candidates where Self.size(of: source) == file.bytes {
                try fileManager.createDirectory(at: partial.deletingLastPathComponent(), withIntermediateDirectories: true)
                guard (try? fileManager.copyItem(at: source, to: partial)) != nil else { continue }
                if try Self.sha256(of: partial) == file.sha256 {
                    seeded.insert(file.path)
                    break
                }
                try fileManager.removeItem(at: partial)
            }
        }
        return seeded
    }

    func partialURL(_ file: CatalogFile, in staging: URL) -> URL {
        staging.appending(path: file.path + ".partial")
    }

    /// Step 5: blobs, one snapshot rename, the record, refs/main, garbage.
    private func goLive(_ entry: ModelCatalog.Entry, staging: URL, record: InstallRecord) throws {
        let fileManager = FileManager.default
        let repoDir = store.repoDirectory(repo: entry.repo)
        let blobs = repoDir.appending(path: "blobs", directoryHint: .isDirectory)
        let snapshots = repoDir.appending(path: "snapshots", directoryHint: .isDirectory)
        try fileManager.createDirectory(at: blobs, withIntermediateDirectories: true)
        try fileManager.createDirectory(at: snapshots, withIntermediateDirectories: true)

        // The snapshot directory, built in staging (dangling until it moves next to blobs/).
        let building = staging.appending(path: ".snapshot-\(UUID().uuidString)", directoryHint: .isDirectory)
        try fileManager.createDirectory(at: building, withIntermediateDirectories: true)
        for file in entry.files {
            let link = building.appending(path: file.path)
            try fileManager.createDirectory(at: link.deletingLastPathComponent(), withIntermediateDirectories: true)
            let depth = file.path.split(separator: "/").count - 1
            try fileManager.createSymbolicLink(atPath: link.path,
                                               withDestinationPath: String(repeating: "../", count: depth + 2) + "blobs/" + file.sha256)
        }
        // Content-addressed blobs: an existing blob of the same name holds the same bytes.
        for file in entry.files {
            let partial = partialURL(file, in: staging)
            let blob = blobs.appending(path: file.sha256)
            if fileManager.fileExists(atPath: partial.path) {
                try Self.posix(rename(partial.path, blob.path), "rename \(file.path) into blobs")
            } else if !fileManager.fileExists(atPath: blob.path) {
                throw InstallError.io("\(file.path) vanished from staging")
            }
        }
        let live = store.snapshotDirectory(repo: entry.repo, commit: entry.commit)
        if fileManager.fileExists(atPath: live.path) {
            // Same commit already present (unverified, or a repair): swap atomically.
            try Self.posix(renamex_np(building.path, live.path, UInt32(RENAME_SWAP)), "swap snapshot")
            try? fileManager.removeItem(at: building)
        } else {
            try Self.posix(rename(building.path, live.path), "rename snapshot live")
        }
        try store.writeInstallRecord(record)
        let refs = repoDir.appending(path: "refs", directoryHint: .isDirectory)
        try fileManager.createDirectory(at: refs, withIntermediateDirectories: true)
        try AtomicFile.write(Data(entry.commit.utf8), to: refs.appending(path: "main"))
        Self.collectGarbage(repoDirectory: repoDir)
        try? fileManager.removeItem(at: staging)
        let repoStaging = staging.deletingLastPathComponent()
        if (try? fileManager.contentsOfDirectory(atPath: repoStaging.path))?.isEmpty ?? false {
            try? fileManager.removeItem(at: repoStaging)
        }
    }

    // MARK: - Helpers

    /// Removes blobs no snapshot links to (left by a replaced snapshot or an old download).
    static func collectGarbage(repoDirectory: URL) {
        let fileManager = FileManager.default
        let blobs = repoDirectory.appending(path: "blobs", directoryHint: .isDirectory)
        let snapshots = repoDirectory.appending(path: "snapshots", directoryHint: .isDirectory)
        var referenced = Set<String>()
        if let walker = fileManager.enumerator(atPath: snapshots.path) {
            for case let relative as String in walker {
                let path = snapshots.appending(path: relative).path
                if let target = try? fileManager.destinationOfSymbolicLink(atPath: path) {
                    referenced.insert((target as NSString).lastPathComponent)
                }
            }
        }
        for name in (try? fileManager.contentsOfDirectory(atPath: blobs.path)) ?? [] where !referenced.contains(name) {
            try? fileManager.removeItem(at: blobs.appending(path: name))
        }
    }

    /// Streams the file through SHA-256; checks cancellation between chunks.
    public static func sha256(of url: URL) throws -> String {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        var hasher = SHA256()
        while true {
            try Task.checkCancellation()
            guard let chunk = try handle.read(upToCount: 8 << 20), !chunk.isEmpty else { break }
            hasher.update(data: chunk)
        }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }

    static func size(of url: URL) -> Int64 {
        ((try? FileManager.default.attributesOfItem(atPath: url.path)[.size]) as? NSNumber)?.int64Value ?? 0
    }

    /// Free space for important usage on the volume holding `url` (or its nearest
    /// existing ancestor).
    public static func volumeAvailableCapacityForImportantUsage(_ url: URL) throws -> Int64 {
        var probe = url
        while !FileManager.default.fileExists(atPath: probe.path), probe.pathComponents.count > 1 {
            probe = probe.deletingLastPathComponent()
        }
        return try probe.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
            .volumeAvailableCapacityForImportantUsage ?? 0
    }

    static func posix(_ result: Int32, _ operation: String) throws {
        guard result == 0 else { throw InstallError.io("\(operation): \(String(cString: strerror(errno)))") }
    }

    static func describe(_ error: any Error) -> String {
        if let error = error as? LocalizedError, let description = error.errorDescription { return description }
        return String(describing: error)
    }
}

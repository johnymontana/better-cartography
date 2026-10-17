// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Proof that a snapshot was hashed against the catalog (#42), written after the
/// snapshot went live: `<repo-dir>/verified/<commit>.json`. Its `files` are the files
/// actually verified (path, SHA-256, size), not the weight index.
public struct InstallRecord: Codable, Sendable, Equatable {
    public var repo: String
    public var commit: String
    public var entryID: String
    public var files: [CatalogFile]
    public var source: Source
    public var verifiedAt: Date
    public var timings: StageTimings

    enum CodingKeys: String, CodingKey {
        case repo, commit, entryID = "entryId", files, source, verifiedAt, timings
    }

    public enum Source: Codable, Sendable, Equatable {
        /// Downloaded from Hugging Face at the pinned commit.
        case huggingFace
        /// Copied from an offline bundle directory (#503 produces them).
        case offlineBundle(path: String)
        /// Written by a re-verification (`model.weights.verify`) of a snapshot that had no record (the
        /// #41 preparation, a copy made by hand, or a record withdrawn earlier): the
        /// bytes match the catalog, but where they came from was never established.
        case unknown
    }

    /// Stage durations of the install that wrote the record. `downloadMs` is nil when
    /// nothing was fetched (a re-verification, or every file already staged).
    public struct StageTimings: Codable, Sendable, Equatable {
        public var downloadMs: Double?
        public var verificationMs: Double

        public init(downloadMs: Double?, verificationMs: Double) {
            self.downloadMs = downloadMs
            self.verificationMs = verificationMs
        }
    }

    public init(repo: String, commit: String, entryID: String, files: [CatalogFile], source: Source,
                verifiedAt: Date = InstallRecord.now(), timings: StageTimings) {
        self.repo = repo
        self.commit = commit
        self.entryID = entryID
        self.files = files
        self.source = source
        self.verifiedAt = verifiedAt
        self.timings = timings
    }

    /// Whole seconds, so a record equals itself after an ISO 8601 round trip.
    public static func now() -> Date {
        Date(timeIntervalSince1970: Date().timeIntervalSince1970.rounded(.down))
    }
}

/// Bytes staged for an install of one entry.
public struct InstallProgress: Sendable, Equatable {
    public var bytesDone: Int64
    public var bytesTotal: Int64

    public init(bytesDone: Int64, bytesTotal: Int64) {
        self.bytesDone = bytesDone
        self.bytesTotal = bytesTotal
    }
}

/// Where a catalog entry stands in the local store.
public enum InstallState: Sendable, Equatable {
    case missing
    /// Bytes are staged: an install is running, or an interrupted one can resume.
    /// Staged files are never read by inference.
    case installing(InstallProgress)
    /// A complete snapshot at the pinned commit with no install record (the #41 test
    /// preparation, or a record removed after a failed re-verification). Loadable;
    /// not verified.
    case installedUnverified(InstalledModel)
    case verified(InstallRecord)

    public var isVerified: Bool {
        if case .verified = self { true } else { false }
    }
}

/// The store paths and records #42 adds. Layout under `rootDirectory`:
///
///     models--<org>--<name>/blobs/<sha256>
///     models--<org>--<name>/refs/main                       the last installed commit
///     models--<org>--<name>/snapshots/<commit>/<path>       symlinks into ../../blobs
///     models--<org>--<name>/verified/<commit>.json          InstallRecord
///     staging/models--<org>--<name>/<commit>/<path>.partial never read by inference
///     profile.json                                          ModelProfile
///
/// `installedSnapshot(for:)` is unchanged: it reads snapshots/ only.
extension LocalModelStore {
    /// Downloads and copies land here first; `LocalModelStore` never reads it.
    public var stagingDirectory: URL {
        rootDirectory.appending(path: "staging", directoryHint: .isDirectory)
    }

    public var profileURL: URL {
        rootDirectory.appending(path: "profile.json")
    }

    /// `staging/models--<org>--<name>/<commit>/`.
    public func stagingDirectory(repo: String, commit: String) -> URL {
        stagingDirectory
            .appending(path: repoDirectory(repo: repo).lastPathComponent, directoryHint: .isDirectory)
            .appending(path: commit, directoryHint: .isDirectory)
    }

    public func snapshotDirectory(repo: String, commit: String) -> URL {
        repoDirectory(repo: repo).appending(path: "snapshots").appending(path: commit, directoryHint: .isDirectory)
    }

    public func installRecordURL(repo: String, commit: String) -> URL {
        repoDirectory(repo: repo).appending(path: "verified").appending(path: "\(commit).json")
    }

    public func installRecord(repo: String, commit: String) -> InstallRecord? {
        guard let data = FileManager.default.contents(atPath: installRecordURL(repo: repo, commit: commit).path) else { return nil }
        return try? Self.recordDecoder.decode(InstallRecord.self, from: data)
    }

    /// Atomic write of the record, after the snapshot is live.
    public func writeInstallRecord(_ record: InstallRecord) throws {
        let url = installRecordURL(repo: record.repo, commit: record.commit)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try AtomicFile.write(Self.recordEncoder.encode(record), to: url)
    }

    public func removeInstallRecord(repo: String, commit: String) throws {
        let url = installRecordURL(repo: repo, commit: commit)
        if FileManager.default.fileExists(atPath: url.path) { try FileManager.default.removeItem(at: url) }
    }

    public func installState(for entry: ModelCatalog.Entry) -> InstallState {
        let fileManager = FileManager.default
        let snapshot = snapshotDirectory(repo: entry.repo, commit: entry.commit)
        let installed = try? installedSnapshot(for: entry.reference, role: entry.role)
        if installed != nil, let record = installRecord(repo: entry.repo, commit: entry.commit), record.entryID == entry.id,
           Set(record.files) == Set(entry.files),
           entry.files.allSatisfy({ fileManager.fileExists(atPath: snapshot.appending(path: $0.path).path) }) {
            return .verified(record)
        }
        if let installed {
            return .installedUnverified(installed)
        }
        let staged = stagedBytes(repo: entry.repo, commit: entry.commit)
        if staged > 0 {
            return .installing(InstallProgress(bytesDone: min(staged, entry.totalBytes), bytesTotal: entry.totalBytes))
        }
        return .missing
    }

    /// Bytes of `*.partial` and `*.incomplete` files staged for `repo` at `commit`.
    public func stagedBytes(repo: String, commit: String) -> Int64 {
        let directory = stagingDirectory(repo: repo, commit: commit)
        guard let walker = FileManager.default.enumerator(at: directory, includingPropertiesForKeys: [.fileSizeKey]) else { return 0 }
        var total: Int64 = 0
        for case let url as URL in walker where url.pathExtension == "partial" || url.pathExtension == "incomplete" {
            total += Int64((try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0)
        }
        return total
    }

    static var recordEncoder: JSONEncoder { ModelCatalog.encoder() }

    static var recordDecoder: JSONDecoder {
        let decoder = ModelCatalog.decoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }
}

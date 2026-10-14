// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Where an install's bytes come from: Hugging Face at the pinned commit
/// (`HubTransport`), an offline bundle directory (`DirectoryTransport`), or a test's
/// local files (`FakeTransport`). A transport only moves bytes into `partial`; the
/// installer verifies size and SHA-256 and decides what goes live.
public protocol ModelTransport: Sendable {
    /// Recorded in the `InstallRecord`.
    var source: InstallRecord.Source { get }
    /// Write `file` of `entry` to `partial`. When `partial` exists, resume after its
    /// current byte count (or restart it when the source cannot resume). Report bytes
    /// written so far through `progress`. Throws `CancellationError` when the task is
    /// cancelled, leaving what was written in place for a later resume.
    func fetch(_ file: CatalogFile, of entry: ModelCatalog.Entry, to partial: URL,
               progress: @Sendable (Int64) -> Void) async throws
}

/// The user's agreement to download one entry, bound to what they were shown: the
/// entry, its pinned commit and its size. Any difference refuses the install.
public struct InstallConsent: Codable, Sendable, Equatable {
    public var entryID: String
    public var commit: String
    public var totalBytes: Int64
    public var grantedAt: Date

    enum CodingKeys: String, CodingKey {
        case entryID = "entryId", commit, totalBytes, grantedAt
    }

    public init(entryID: String, commit: String, totalBytes: Int64, grantedAt: Date = Date()) {
        self.entryID = entryID
        self.commit = commit
        self.totalBytes = totalBytes
        self.grantedAt = grantedAt
    }

    /// Consent for exactly `entry` as the catalog describes it.
    public init(for entry: ModelCatalog.Entry, grantedAt: Date = Date()) {
        self.init(entryID: entry.id, commit: entry.commit, totalBytes: entry.totalBytes, grantedAt: grantedAt)
    }

    public func matches(_ entry: ModelCatalog.Entry) -> Bool {
        entryID == entry.id && commit == entry.commit && totalBytes == entry.totalBytes
    }

    #if DEBUG
    /// The debug probe's explicit `-AgentProbePrepare YES` stands for the user's consent.
    public static func probe(_ entry: ModelCatalog.Entry) -> InstallConsent { InstallConsent(for: entry) }
    #endif
}

/// The user's agreement to delete one entry's snapshot, bound to the bytes reclaimed
/// and whether the active profile uses it.
public struct DeleteConsent: Codable, Sendable, Equatable {
    public var entryID: String
    public var commit: String
    public var bytesReclaimed: Int64
    public var affectsActiveProfile: Bool

    enum CodingKeys: String, CodingKey {
        case entryID = "entryId", commit, bytesReclaimed, affectsActiveProfile
    }

    public init(entryID: String, commit: String, bytesReclaimed: Int64, affectsActiveProfile: Bool) {
        self.entryID = entryID
        self.commit = commit
        self.bytesReclaimed = bytesReclaimed
        self.affectsActiveProfile = affectsActiveProfile
    }
}

public enum InstallError: Error, Sendable, Equatable {
    case consentMismatch
    case insufficientDisk(needed: Int64, available: Int64)
    case hashMismatch(file: String, expected: String, actual: String)
    case sizeMismatch(file: String, expected: Int64, actual: Int64)
    case transport(String)
    /// An offline bundle's manifest or files differ from the catalog.
    case bundleMismatch(file: String)
    case notInCatalog(String)
    case cancelled
    /// A local file operation failed (staging, renaming into the store, the record).
    case io(String)
}

public enum InstallEvent: Sendable, Equatable {
    case queued
    case downloading(file: String, bytesDone: Int64, bytesTotal: Int64, totalDone: Int64, total: Int64)
    case verifying(file: String)
    /// Every file verified; moving the snapshot live.
    case installing
    case installed(InstallRecord)
    /// Staged bytes are kept for a resume; nothing live changed.
    case cancelled(partialBytesKept: Int64)
    case failed(InstallError)

    public var isTerminal: Bool {
        switch self {
        case .installed, .cancelled, .failed: true
        default: false
        }
    }
}

/// One running install. `events` ends after the terminal event.
public struct InstallHandle: Sendable {
    public struct ID: Hashable, Codable, Sendable {
        public var rawValue: UUID
        public init(rawValue: UUID = UUID()) { self.rawValue = rawValue }
    }

    public let id: ID
    public let entryID: String
    public let events: AsyncStream<InstallEvent>
    let cancelAction: @Sendable () -> Void

    public func cancel() { cancelAction() }
}

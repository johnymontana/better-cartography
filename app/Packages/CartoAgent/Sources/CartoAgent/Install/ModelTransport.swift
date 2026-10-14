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
    /// Forget any copy of `file` the transport keeps outside `partial` (a download
    /// cache), so the next `fetch` gets fresh bytes. The installer calls it when the
    /// file fails its size or SHA-256 check. Best effort; never throws.
    func discard(_ file: CatalogFile, of entry: ModelCatalog.Entry)
}

extension ModelTransport {
    /// Transports that keep nothing but `partial` (an offline bundle) have nothing to discard.
    public func discard(_ file: CatalogFile, of entry: ModelCatalog.Entry) {}
}

/// The user's agreement to download one entry, bound to what they were shown: the
/// entry, its pinned commit and its size. Any difference refuses the install.
///
/// The source is not a field: it is fixed by the call the consent is passed to.
/// `ModelManagement.install` only ever downloads from Hugging Face at the pinned commit
/// (`HubTransport`, whose host is fixed), and `ModelManagement.importBundle` copies from
/// the bundle directory the user chose in the same step that granted the consent; every
/// file from either source is checked against the catalog's SHA-256 before it goes live.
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

/// The user's agreement to delete one entry's snapshot (and any superseded snapshots of
/// its repository), bound to the bytes reclaimed and whether the active profile uses it.
public struct DeleteConsent: Codable, Sendable, Equatable {
    public var entryID: String
    public var commit: String
    public var bytesReclaimed: Int64
    public var affectsActiveProfile: Bool
    /// Other snapshots of the entry's repository that the removal also deletes: commits
    /// an earlier catalog pinned and an update superseded (the installer keeps the old
    /// commit live until its replacement verifies, and nothing else reaches it later).
    /// Sorted; empty when there are none. Their bytes are in `bytesReclaimed`.
    public var supersededCommits: [String]

    enum CodingKeys: String, CodingKey {
        case entryID = "entryId", commit, bytesReclaimed, affectsActiveProfile, supersededCommits
    }

    public init(entryID: String, commit: String, bytesReclaimed: Int64, affectsActiveProfile: Bool,
                supersededCommits: [String] = []) {
        self.entryID = entryID
        self.commit = commit
        self.bytesReclaimed = bytesReclaimed
        self.affectsActiveProfile = affectsActiveProfile
        self.supersededCommits = supersededCommits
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
    /// Another install, import, verification or removal of this entry is running.
    case busy(entryID: String)
}

/// One wording for the native UI (#503) and the agent's Model-domain tool results (#502):
/// what went wrong and what the user can do about it.
extension InstallError: LocalizedError {
    public var errorDescription: String? {
        switch self {
        case .consentMismatch:
            "The model changed since you agreed to download it. Review its size and version, then try again."
        case .insufficientDisk(let needed, let available):
            "Not enough disk space: free \(Self.bytes(needed - available)) more (\(Self.bytes(needed)) needed, \(Self.bytes(available)) available), then try again."
        case .hashMismatch(let file, _, _):
            "\(file) is corrupt (its checksum does not match the catalog). It was discarded; install again to fetch it afresh."
        case .sizeMismatch(let file, let expected, let actual):
            "\(file) has the wrong size (\(Self.bytes(actual)) instead of \(Self.bytes(expected))). It was discarded; install again to fetch it afresh."
        case .transport(let message):
            "The download did not finish: \(message). Files already downloaded are kept; install again to continue."
        case .bundleMismatch(let file):
            "The offline bundle does not match this app's model catalog (\(file)). Use a bundle made for this version of Better Cartography."
        case .notInCatalog(let id):
            "\(id) is not in this app's model catalog."
        case .cancelled:
            "The install was cancelled. Files already downloaded are kept; install again to continue."
        case .io(let message):
            "The model could not be written to disk: \(message)."
        case .busy(let id):
            "\(id) is already being installed, verified or removed. Wait for that to finish, or cancel it, then try again."
        }
    }

    static func bytes(_ count: Int64) -> String {
        ByteCountFormatter.string(fromByteCount: max(count, 0), countStyle: .file)
    }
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

// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CartoAgent
import Darwin
import Foundation

/// Native filesystem provenance, separate from the engine's document identity.
/// A first observation claims a package. A later different physical package
/// with that document ID is a copy, and is durably forked before adoption.
final class DocumentFileIdentityRegistry: Sendable {
    static let app = DocumentFileIdentityRegistry(directory: ConversationService.app.rootDirectory
        .deletingLastPathComponent().appendingPathComponent("Document Identities", isDirectory: true))

    fileprivate struct PhysicalFile: Codable, Equatable, Sendable {
        let device: UInt64
        let inode: UInt64
        let birthSeconds: Int64
        let birthNanoseconds: Int64
        let volumeUUID: String?

        init(_ url: URL) throws {
            var info = stat()
            let result = url.withUnsafeFileSystemRepresentation { path in
                guard let path else { return Int32(-1) }
                return Darwin.lstat(path, &info)
            }
            guard result == 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
            guard info.st_mode & S_IFMT == S_IFDIR else { throw CocoaError(.fileReadCorruptFile) }
            device = UInt64(bitPattern: Int64(info.st_dev))
            inode = UInt64(info.st_ino)
            birthSeconds = Int64(info.st_birthtimespec.tv_sec)
            birthNanoseconds = Int64(info.st_birthtimespec.tv_nsec)
            volumeUUID = (try? url.resourceValues(forKeys: [.volumeUUIDStringKey]))?.volumeUUIDString
        }

        func sameResourceAfterRemount(as other: PhysicalFile) -> Bool {
            guard let volumeUUID, volumeUUID == other.volumeUUID else { return false }
            return inode == other.inode && birthSeconds == other.birthSeconds && birthNanoseconds == other.birthNanoseconds
        }

        static func == (left: PhysicalFile, right: PhysicalFile) -> Bool {
            left.device == right.device && left.inode == right.inode
                && left.birthSeconds == right.birthSeconds && left.birthNanoseconds == right.birthNanoseconds
                && (left.volumeUUID == nil || right.volumeUUID == nil || left.volumeUUID == right.volumeUUID)
        }
    }

    private struct Record: Codable {
        let physical: PhysicalFile
        let bookmark: Data?

        init(_ url: URL) throws {
            physical = try PhysicalFile(url)
            bookmark = try? url.bookmarkData(options: .minimalBookmark, includingResourceValuesForKeys: nil, relativeTo: nil)
        }

        func refers(to physical: PhysicalFile) -> Bool {
            if self.physical == physical { return true }
            guard let bookmark else { return false }
            var stale = false
            guard let resolved = try? URL(resolvingBookmarkData: bookmark,
                                          options: [.withoutUI, .withoutMounting],
                                          relativeTo: nil, bookmarkDataIsStale: &stale),
                  let resolvedPhysical = try? PhysicalFile(resolved),
                  // A stale bookmark may fall back to its old pathname. It
                  // must not make a new file at that path look like a move.
                  self.physical.sameResourceAfterRemount(as: resolvedPhysical) else { return false }
            return resolvedPhysical == physical
        }
    }

    private struct Registry: Codable {
        var version = 1
        var documents: [String: Record] = [:]
    }

    /// Exact native baseline for the identity publication performed during an
    /// open. It can acknowledge only that publication, never a later writer.
    struct Publication: Sendable {
        fileprivate let source: URL
        fileprivate let previousDate: Date?
        fileprivate let publishedDate: Date
        fileprivate let physical: PhysicalFile

        func correctedModificationDate(replacing date: Date?, at url: URL?) -> Date? {
            guard date == previousDate, let url,
                  url.standardizedFileURL.resolvingSymlinksInPath() == source,
                  let current = try? PhysicalFile(source), current == physical,
                  let currentDate = try? FileManager.default.attributesOfItem(atPath: source.path)[.modificationDate] as? Date,
                  currentDate == publishedDate else { return nil }
            return publishedDate
        }
    }

    private let directory: URL
    private let lock = NSLock()

    init(directory: URL) { self.directory = directory }

    /// The expensive initial read is private and outside the registry lock.
    /// The cross-process transaction then serializes copy forks with final saves.
    @discardableResult
    func read(engine: Engine, from url: URL) throws -> Publication? {
        let source = url.standardizedFileURL.resolvingSymlinksInPath()
        var physical = try PhysicalFile(source)
        var prepared = try engine.preparePackageOpen(path: source.path)
        return try withRegistry { registry in
            // Another opener may have just forked this same copy, or a Save
            // may have atomically replaced it while we prepared private data.
            if try PhysicalFile(source) != physical {
                physical = try PhysicalFile(source)
                prepared = try engine.preparePackageOpen(path: source.path)
                guard try PhysicalFile(source) == physical else { throw changedDuringOpen() }
            }
            let originalID = try prepared.documentId()
            var publication: Publication?
            if let known = registry.documents[originalID], !known.refers(to: physical) {
                let previousDate = try FileManager.default.attributesOfItem(atPath: source.path)[.modificationDate] as? Date
                try prepared.forkIdentityAndPublish()
                guard let publishedDate = try FileManager.default.attributesOfItem(atPath: source.path)[.modificationDate] as? Date else {
                    throw changedDuringOpen()
                }
                publication = Publication(source: source, previousDate: previousDate,
                                          publishedDate: publishedDate, physical: try PhysicalFile(source))
            }
            let documentID = try prepared.documentId()
            registry.documents[documentID] = try Record(source)
            try persist(registry)
            // No existing document model/Undo/history is replaced until every
            // required filesystem write and identity claim has succeeded.
            try engine.adoptPackageOpen(prepared: prepared)
            return publication
        }
    }

    /// Trusted after a caller has published the final package, not a candidate.
    /// Tests and non-NSDocument writers can explicitly register that publication.
    func recordPublished(documentID: String, at url: URL) throws {
        try withRegistry { registry in
            registry.documents[documentID] = try Record(url.standardizedFileURL.resolvingSymlinksInPath())
            try persist(registry)
        }
    }

    /// Hold the same claim lock through AppKit's final atomic replacement and
    /// registration. The caller captures immutable contents and unblocks UI
    /// before entering here; this never introduces a document activity.
    func withPublishedWrite<T>(documentID: String, at url: URL, write: () throws -> T) throws -> T {
        try withRegistry { registry in
            let result = try write()
            registry.documents[documentID] = try Record(url.standardizedFileURL.resolvingSymlinksInPath())
            try persist(registry)
            return result
        }
    }

    private func withRegistry<T>(_ body: (inout Registry) throws -> T) throws -> T {
        try lock.withLock {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true,
                                                    attributes: [.posixPermissions: 0o700])
            let descriptor = directory.appendingPathComponent("registry.lock").withUnsafeFileSystemRepresentation { path in
                guard let path else { return Int32(-1) }
                return Darwin.open(path, O_CREAT | O_RDWR | O_CLOEXEC, 0o600)
            }
            guard descriptor >= 0 else { throw registryError(POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)) }
            defer { Darwin.close(descriptor) }
            guard flock(descriptor, LOCK_EX) == 0 else {
                throw registryError(POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO))
            }
            defer { _ = flock(descriptor, LOCK_UN) }
            let file = directory.appendingPathComponent("registry.json")
            var registry = Registry()
            if FileManager.default.fileExists(atPath: file.path) {
                do { registry = try JSONDecoder().decode(Registry.self, from: Data(contentsOf: file)) }
                catch { throw registryError(error) }
                guard registry.version == 1 else { throw registryError(CocoaError(.fileReadUnknown)) }
            }
            return try body(&registry)
        }
    }

    private func persist(_ registry: Registry) throws {
        do {
            let data = try JSONEncoder().encode(registry)
            let file = directory.appendingPathComponent("registry.json")
            try data.write(to: file, options: [.atomic])
            try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
            let handle = try FileHandle(forWritingTo: file)
            defer { try? handle.close() }
            try handle.synchronize()
            let parent = directory.withUnsafeFileSystemRepresentation { path in
                guard let path else { return Int32(-1) }
                return Darwin.open(path, O_RDONLY | O_DIRECTORY | O_CLOEXEC)
            }
            guard parent >= 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
            defer { Darwin.close(parent) }
            guard fsync(parent) == 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
        } catch { throw registryError(error) }
    }

    private func registryError(_ error: Error) -> NSError {
        NSError(domain: "BetterCartography.DocumentIdentity", code: 1, userInfo: [
            NSLocalizedDescriptionKey: "The map's file identity could not be recorded safely.",
            NSLocalizedRecoverySuggestionErrorKey: "Check that Better Cartography's Application Support folder is writable, then try again. Keep the document open if this happened during Save.",
            NSUnderlyingErrorKey: error,
        ])
    }

    private func changedDuringOpen() -> NSError {
        NSError(domain: "BetterCartography.DocumentIdentity", code: 2, userInfo: [
            NSLocalizedDescriptionKey: "The map changed while it was opening.",
            NSLocalizedRecoverySuggestionErrorKey: "Wait for its save or copy to finish, then open it again.",
        ])
    }
}

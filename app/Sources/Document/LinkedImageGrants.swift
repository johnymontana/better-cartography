// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A project contains only a random identifier for a file grant. The bookmark,
/// the location chosen in the open panel, and its copy permission stay with
/// the Mac account and document that received the grant.
struct LinkedImageGrant: Codable, Sendable {
    let bookmark: Data
    let securityScoped: Bool
    let originalURL: URL
    let portability: String
    private(set) var documentID: String

    struct Stamp: Sendable, Equatable {
        let size: Int
        let modified: Date?
        let fileNumber: UInt64?
    }

    enum ReadResult: Sendable {
        case read(Data, Stamp)
        case unchanged
        case missing
        case unverified(String)
    }

    init(url: URL, portability: String, documentID: String) throws {
        originalURL = url.standardizedFileURL
        self.portability = portability
        self.documentID = documentID
        let scoped = url.startAccessingSecurityScopedResource()
        securityScoped = scoped
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        bookmark = try url.bookmarkData(options: scoped ? [.withSecurityScope, .securityScopeAllowOnlyReadAccess] : [.minimalBookmark],
                                        includingResourceValuesForKeys: nil, relativeTo: nil)
    }

    func forCopy(_ newID: String) -> Self {
        var copy = self
        copy.documentID = newID
        return copy
    }

    /// Observing a link never follows a moved file or opens a different path
    /// supplied by a package. Changes are presented for explicit relinking.
    func read(documentID: String, permission: String, unchanged: Stamp? = nil) -> ReadResult {
        guard self.documentID == documentID, permission == portability else {
            return .unverified("This document has no matching file and copy permission.")
        }
        do {
            var stale = false
            var options: URL.BookmarkResolutionOptions = [.withoutUI, .withoutMounting]
            if securityScoped { options.insert(.withSecurityScope) }
            let url = try URL(resolvingBookmarkData: bookmark, options: options,
                              relativeTo: nil, bookmarkDataIsStale: &stale)
            guard url.standardizedFileURL == originalURL else { return .missing }
            guard !stale else { return .unverified("Reauthorize the stale file bookmark.") }
            return try Self.readResolved(url, securityScoped: securityScoped, unchanged: unchanged)
        } catch let error as NSError {
            if error.domain == NSCocoaErrorDomain, [NSFileNoSuchFileError, NSFileReadNoSuchFileError].contains(error.code) { return .missing }
            return .unverified(error.localizedDescription)
        }
    }

    /// A revoked security-scoped grant cannot fall back to the process's ambient access.
    static func readResolved(_ url: URL, securityScoped: Bool, unchanged: Stamp? = nil,
                             startAccess: (URL) -> Bool = { $0.startAccessingSecurityScopedResource() }) throws -> ReadResult {
        let scoped = startAccess(url)
        guard !securityScoped || scoped else { return .unverified("Reauthorize this file’s security-scoped bookmark.") }
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let stamp = try Self.stamp(url)
        if stamp == unchanged { return .unchanged }
        let data = try Self.bytes(at: url)
        guard try Self.stamp(url) == stamp else { return .unverified("The source changed while checking it.") }
        return .read(data, stamp)
    }

    private static func stamp(_ url: URL) throws -> Stamp {
        let attrs = try FileManager.default.attributesOfItem(atPath: url.path)
        return Stamp(size: (attrs[.size] as? NSNumber)?.intValue ?? -1,
                     modified: attrs[.modificationDate] as? Date,
                     fileNumber: (attrs[.systemFileNumber] as? NSNumber)?.uint64Value)
    }

    /// The engine applies its decoder and size limits to these same bytes.
    /// Bound the read as well, including when a source grows after the stat.
    static func bytes(at url: URL) throws -> Data {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let resource = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
        let limit = 512 * 1024 * 1024
        guard resource.isRegularFile == true, let size = resource.fileSize, size <= limit else {
            throw CocoaError(.fileReadTooLarge)
        }
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        var data = Data()
        while let block = try handle.read(upToCount: min(1024 * 1024, limit + 1 - data.count)), !block.isEmpty {
            data.append(block)
            guard data.count <= limit else { throw CocoaError(.fileReadTooLarge) }
        }
        return data
    }
}

/// Account-local storage. Each grant is immutable after creation. Recorded
/// grants survive Undo so Redo can recover precisely its original source.
struct LinkedImageGrantStore: Sendable {
    let directory: URL
    static let standard = LinkedImageGrantStore(directory:
        URL.applicationSupportDirectory.appending(path: "Better Cartography/Linked Images", directoryHint: .isDirectory))

    func register(_ grant: LinkedImageGrant) throws -> String {
        let token = UUID().uuidString.lowercased()
        do { try save(grant, token: token) }
        catch {
            discardUncommitted(token, documentID: grant.documentID)
            throw error
        }
        return token
    }

    /// Only for the just-allocated token of a failed edit. Committed grants
    /// must survive removal so an Undo can recover the original access.
    func discardUncommitted(_ token: String, documentID: String) {
        guard let url = location(token: token, documentID: documentID) else { return }
        try? FileManager.default.removeItem(at: url)
    }

    /// Called only for a new identity generated by a native copy operation.
    /// Opening a package never derives authority from a parent named on disk.
    func copyGrants(_ tokens: [String], from source: String, to destination: String) throws {
        guard source != destination else { return }
        for token in tokens {
            if let granted = grant(token, documentID: source) {
                try save(granted.forCopy(destination), token: token)
            }
        }
    }

    private func location(token: String, documentID: String) -> URL? {
        guard let owner = UUID(uuidString: documentID), let id = UUID(uuidString: token) else { return nil }
        return directory.appendingPathComponent(owner.uuidString.lowercased(), isDirectory: true)
            .appendingPathComponent(id.uuidString.lowercased())
    }

    private func save(_ grant: LinkedImageGrant, token: String) throws {
        guard let url = location(token: token, documentID: grant.documentID) else { throw CocoaError(.fileWriteInvalidFileName) }
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        try PropertyListEncoder().encode(grant).write(to: url, options: [.atomic])
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    }

    func grant(_ token: String, documentID: String) -> LinkedImageGrant? {
        guard let url = location(token: token, documentID: documentID),
              let data = try? Data(contentsOf: url),
              let grant = try? PropertyListDecoder().decode(LinkedImageGrant.self, from: data),
              grant.documentID == documentID else { return nil }
        return grant
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

// Never mix the identity of a folder with a linked artwork image, even
// when an untrusted project presents the same opaque identifier for both.
extension LinkedImageGrantStore {
    static let catalogFolders = LinkedImageGrantStore(directory:
        URL.applicationSupportDirectory.appending(path: "Better Cartography/Catalog Folders", directoryHint: .isDirectory))
}

/// Keep the read-only folder scope alive through inspection and local import.
/// A moved, stale, missing or revoked bookmark always requires explicit repair.
final class CatalogFolderAccess: Sendable {
    struct Item: Identifiable, Equatable, Sendable {
        let name: String
        let size: Int
        let modified: Date?
        var id: String { name }
    }

    struct Scan: Sendable {
        let files: [Item]
        let truncated: Bool
    }

    private let root: URL
    private let scoped: Bool
    private static let formats: Set<String> = [
        "geojson", "gpkg", "shp", "zip", "csv", "tsv", "xlsx", "gpx", "kml", "kmz",
        "parquet", "geoparquet", "tif", "tiff"
    ]

    init(grant: LinkedImageGrant, documentID: String) throws {
        guard grant.documentID == documentID, grant.portability == "catalog-folder" else {
            throw CocoaError(.fileReadNoPermission)
        }
        var stale = false
        var options: URL.BookmarkResolutionOptions = [.withoutUI, .withoutMounting]
        if grant.securityScoped { options.insert(.withSecurityScope) }
        let url = try URL(resolvingBookmarkData: grant.bookmark, options: options,
                          relativeTo: nil, bookmarkDataIsStale: &stale)
        guard !stale, url.isFileURL, url.standardizedFileURL == grant.originalURL else {
            throw CocoaError(.fileReadNoSuchFile)
        }
        let active = url.startAccessingSecurityScopedResource()
        guard !grant.securityScoped || active else { throw CocoaError(.fileReadNoPermission) }
        do {
            let info = try url.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey, .volumeIsLocalKey])
            guard info.isDirectory == true, info.isSymbolicLink != true, info.volumeIsLocal == true else {
                throw CocoaError(.fileReadNoPermission)
            }
        } catch {
            if active { url.stopAccessingSecurityScopedResource() }
            throw error
        }
        root = url
        scoped = active
    }

    deinit { if scoped { root.stopAccessingSecurityScopedResource() } }

    private func item(_ url: URL) throws -> Item? {
        guard url.deletingLastPathComponent().standardizedFileURL == root.standardizedFileURL,
              Self.formats.contains(url.pathExtension.lowercased()) else { return nil }
        let values = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey,
                                                       .contentModificationDateKey, .isUbiquitousItemKey])
        guard values.isRegularFile == true, values.isSymbolicLink != true, values.isUbiquitousItem != true,
              let size = values.fileSize else { return nil }
        return Item(name: url.lastPathComponent, size: size, modified: values.contentModificationDate)
    }

    func scan() throws -> Scan {
        let failed = Mutex(false)
        guard let entries = FileManager.default.enumerator(
            at: root, includingPropertiesForKeys: nil,
            options: [.skipsSubdirectoryDescendants, .skipsHiddenFiles, .skipsPackageDescendants],
            errorHandler: { _, _ in failed.withLock { $0 = true }; return false }
        ) else { throw CocoaError(.fileReadNoPermission) }
        var files = [Item]()
        var truncated = false
        for (index, entry) in entries.enumerated() {
            try Task.checkCancellation()
            guard index < 2_000, files.count < 200 else { truncated = true; break }
            if let url = entry as? URL, let file = try item(url) { files.append(file) }
        }
        guard !failed.withLock({ $0 }) else { throw CocoaError(.fileReadNoPermission) }
        return Scan(files: files.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending },
                    truncated: truncated)
    }

    func resolve(_ file: Item) throws -> URL {
        let url = root.appendingPathComponent(file.name)
        guard try item(url) == file else { throw CocoaError(.fileReadNoSuchFile) }
        return url
    }
}

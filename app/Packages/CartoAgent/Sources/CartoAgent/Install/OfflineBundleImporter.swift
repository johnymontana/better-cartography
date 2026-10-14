// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Installs catalog entries from an offline bundle directory (#503 produces them):
///
///     <dir>/model-bundle.json      {"schema_version":1,"catalog_pinned_at":"…",
///                                   "entries":[{"id","repo","commit","files":[{"path","sha256","bytes"}]}]}
///     <dir>/models--<org>--<name>/<commit>/<path>
///     LICENSE / NOTICE per entry (the bundle recipe's; the catalog's licence files are
///     among the entry's files)
///
/// The bundle's manifest must list exactly the catalog's files for the entry (path,
/// SHA-256, size), or the entry is refused before any copy; the copied files are then
/// hashed again by the same `ModelInstaller` path as a download.
public struct OfflineBundleImporter: Sendable {
    public struct Manifest: Codable, Sendable, Equatable {
        public var schemaVersion: Int
        public var catalogPinnedAt: String?
        public var entries: [BundleEntry]

        public init(schemaVersion: Int = 1, catalogPinnedAt: String?, entries: [BundleEntry]) {
            self.schemaVersion = schemaVersion
            self.catalogPinnedAt = catalogPinnedAt
            self.entries = entries
        }
    }

    public struct BundleEntry: Codable, Sendable, Equatable {
        public var id: String
        public var repo: String
        public var commit: String
        public var files: [CatalogFile]

        public init(id: String, repo: String, commit: String, files: [CatalogFile]) {
            self.id = id
            self.repo = repo
            self.commit = commit
            self.files = files
        }
    }

    public static let manifestName = "model-bundle.json"

    public let directory: URL
    public let manifest: Manifest

    /// Reads `<directory>/model-bundle.json`.
    public init(directory: URL) throws(InstallError) {
        self.directory = directory
        let url = directory.appending(path: Self.manifestName)
        guard let data = FileManager.default.contents(atPath: url.path) else {
            throw .bundleMismatch(file: Self.manifestName)
        }
        do {
            manifest = try ModelCatalog.decoder().decode(Manifest.self, from: data)
        } catch {
            throw .bundleMismatch(file: Self.manifestName)
        }
        guard manifest.schemaVersion == 1 else { throw .bundleMismatch(file: Self.manifestName) }
    }

    /// The catalog entry the bundle provides for `entryID`, after checking the
    /// bundle's record of it against the catalog and that every file is present at
    /// its size.
    public func entry(_ entryID: String, in catalog: ModelCatalog) throws(InstallError) -> ModelCatalog.Entry {
        guard let entry = catalog.entry(id: entryID) else { throw .notInCatalog(entryID) }
        guard let bundled = manifest.entries.first(where: { $0.id == entryID }) else {
            throw .bundleMismatch(file: Self.manifestName)
        }
        guard bundled.repo == entry.repo, bundled.commit == entry.commit else {
            throw .bundleMismatch(file: Self.manifestName)
        }
        let expected = Dictionary(uniqueKeysWithValues: entry.files.map { ($0.path, $0) })
        let listed = Dictionary(bundled.files.map { ($0.path, $0) }, uniquingKeysWith: { first, _ in first })
        for path in Set(expected.keys).union(listed.keys).sorted() where expected[path] != listed[path] {
            throw .bundleMismatch(file: path)
        }
        let root = DirectoryTransport.entryDirectory(in: directory, repo: entry.repo, commit: entry.commit)
        for file in entry.files {
            let url = root.appending(path: file.path)
            let size = ((try? FileManager.default.attributesOfItem(atPath: url.path)[.size]) as? NSNumber)?.int64Value
            if size != file.bytes { throw .bundleMismatch(file: file.path) }
        }
        return entry
    }

    public var transport: DirectoryTransport { DirectoryTransport(bundleDirectory: directory) }

    /// The manifest a bundle recipe writes for `entries` (#503 reuses it).
    public static func manifest(for entries: [ModelCatalog.Entry], catalogPinnedAt: String) -> Manifest {
        Manifest(catalogPinnedAt: catalogPinnedAt,
                 entries: entries.map { BundleEntry(id: $0.id, repo: $0.repo, commit: $0.commit, files: $0.files) })
    }
}

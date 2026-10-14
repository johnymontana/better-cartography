// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Copies an entry's files from a local directory laid out as an offline bundle (#503):
/// `<bundle>/models--<org>--<name>/<commit>/<path>`. No network.
public struct DirectoryTransport: ModelTransport {
    public let bundleDirectory: URL

    public init(bundleDirectory: URL) {
        self.bundleDirectory = bundleDirectory
    }

    public var source: InstallRecord.Source { .offlineBundle(path: bundleDirectory.path) }

    /// `<bundle>/models--<org>--<name>/<commit>/`.
    public static func entryDirectory(in bundle: URL, repo: String, commit: String) -> URL {
        bundle.appending(path: "models--" + repo.replacingOccurrences(of: "/", with: "--"), directoryHint: .isDirectory)
            .appending(path: commit, directoryHint: .isDirectory)
    }

    public func fetch(_ file: CatalogFile, of entry: ModelCatalog.Entry, to partial: URL,
                      progress: @Sendable (Int64) -> Void) async throws {
        let source = Self.entryDirectory(in: bundleDirectory, repo: entry.repo, commit: entry.commit).appending(path: file.path)
        try LocalCopy.resume(from: source, to: partial, progress: progress)
    }
}

/// Chunked copy that appends to an existing partial file, for local transports.
enum LocalCopy {
    static let chunk = 1 << 20

    /// Appends `source[size(partial)...]` to `partial` (stopping with `.interrupted` once
    /// the partial holds `limit` bytes, when set), checking cancellation between chunks.
    static func resume(from source: URL, to partial: URL, limit: Int64? = nil,
                       transform: ((inout Data, Int64) -> Void)? = nil,
                       progress: (Int64) -> Void) throws {
        let fileManager = FileManager.default
        if !fileManager.fileExists(atPath: partial.path) {
            guard fileManager.createFile(atPath: partial.path, contents: nil) else {
                throw CocoaError(.fileWriteUnknown, userInfo: [NSFilePathErrorKey: partial.path])
            }
        }
        let input = try FileHandle(forReadingFrom: source)
        defer { try? input.close() }
        let output = try FileHandle(forWritingTo: partial)
        defer { try? output.close() }
        var offset = Int64(try output.seekToEnd())
        try input.seek(toOffset: UInt64(offset))
        progress(offset)
        while true {
            try Task.checkCancellation()
            var count = chunk
            if let limit {
                if offset >= limit { throw LocalCopyError.interrupted(at: offset) }
                count = Int(min(Int64(count), limit - offset))
            }
            guard var data = try input.read(upToCount: count), !data.isEmpty else { break }
            transform?(&data, offset)
            try output.write(contentsOf: data)
            offset += Int64(data.count)
            progress(offset)
        }
    }
}

enum LocalCopyError: Error, Equatable {
    /// A planted interruption (tests).
    case interrupted(at: Int64)
}

// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Shared by the native document and its hostless AppKit save/read probes.
/// AppKit owns the candidate URL and its atomic final replacement.
enum DocumentPackageIO {
    static func read(engine: Engine, from url: URL) throws {
        do { try engine.openPackage(path: url.path) }
        catch { throw DocumentReadError.adapt(error) }
    }

    static func write(contents: PreparedPackageContents, to url: URL, original: URL?) throws {
        try contents.writeContents(destination: url.path, original: original?.path)
    }
}

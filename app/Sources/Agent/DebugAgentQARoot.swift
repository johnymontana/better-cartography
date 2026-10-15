// Better Cartography — proprietary, see app/LICENSE.
#if DEBUG
import Darwin
import Foundation

/// An explicit owned temporary root for native qualification. It changes storage
/// location only: normal catalog selection, verification and provider rules run.
enum DebugAgentQARoot {
    enum FixtureError: LocalizedError {
        case invalid(String)
        var errorDescription: String? {
            switch self { case .invalid(let reason): "Invalid local agent QA storage fixture: \(reason)." }
        }
    }
    static let argument = "--agent-qa-root"
    static let bundleKey = "CartoAgentQARoot"

    static func load(arguments: [String], bundleValue: Any?) throws -> URL? {
        let matches = arguments.indices.filter { arguments[$0] == argument }
        guard matches.count <= 1 else { throw invalid("the launch argument is repeated") }
        let path: String
        if let index = matches.first {
            guard index + 1 < arguments.count, !arguments[index + 1].hasPrefix("--") else {
                throw invalid("the launch argument requires an absolute directory")
            }
            path = arguments[index + 1]
        } else if let bundleValue {
            guard let value = bundleValue as? String else { throw invalid("bundle metadata must name an absolute directory") }
            path = value
        } else { return nil }
        guard path.hasPrefix("/") else { throw invalid("the directory must be absolute") }
        let root = URL(fileURLWithPath: path, isDirectory: true).resolvingSymlinksInPath().standardizedFileURL
        let bases = [URL(fileURLWithPath: "/private/tmp", isDirectory: true), FileManager.default.temporaryDirectory]
            .map { $0.resolvingSymlinksInPath().standardizedFileURL.path }
        guard bases.contains(where: { root.path.hasPrefix($0 + "/") }) else {
            throw invalid("the directory must be inside temporary storage")
        }
        try validate(root)
        for name in ["Models", "Conversations"] {
            let child = root.appending(path: name, directoryHint: .isDirectory)
            if !FileManager.default.fileExists(atPath: child.path) {
                do {
                    try FileManager.default.createDirectory(at: child, withIntermediateDirectories: false,
                                                             attributes: [.posixPermissions: 0o700])
                } catch { throw invalid("the \(name) store directory cannot be created") }
            }
            guard child.resolvingSymlinksInPath().standardizedFileURL.path == child.path else {
                throw invalid("store directories cannot be symbolic links")
            }
            try validate(child)
        }
        return root
    }

    private static func validate(_ directory: URL) throws {
        let attributes: [FileAttributeKey: Any]
        do { attributes = try FileManager.default.attributesOfItem(atPath: directory.path) }
        catch { throw invalid("the temporary directory cannot be read") }
        guard attributes[.type] as? FileAttributeType == .typeDirectory,
              (attributes[.ownerAccountID] as? NSNumber)?.uint32Value == getuid(),
              let mode = attributes[.posixPermissions] as? NSNumber, mode.intValue & 0o077 == 0 else {
            throw invalid("the temporary directory must be private and owned by the current user")
        }
    }

    private static func invalid(_ reason: String) -> FixtureError { .invalid(reason) }
}
#endif

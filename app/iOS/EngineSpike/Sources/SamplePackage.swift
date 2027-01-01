// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The packages bundled under `Samples/` in the app (build inputs staged by
/// `scripts/stage-inputs.sh`, never committed).
enum SampleKind: String, Sendable, CaseIterable {
    /// The Mac app's Tetons sample: relief, vectors and labels.
    case tetons
    /// Natural Earth vectors only, no terrain: the fallback when relief cannot draw.
    case vector
    /// No package: the engine's own untitled document, which has no layers and
    /// no database. Diagnosis only: it shows whether the engine draws into an
    /// iOS drawable when a package cannot be opened, and nothing about data.
    case empty

    /// The package's name under `Samples/`, or what to call the document that has none.
    var packageName: String {
        switch self {
        case .tetons: "Tetons.bcarto"
        case .vector: "Vector.bcarto"
        case .empty: "(empty document)"
        }
    }

    var isPackage: Bool { self != .empty }
}

/// A bundled sample is an immutable template, as on the Mac
/// (`BundledSampleLoader`): the app bundle is read-only and opening a package
/// writes to its database. Each launch replaces the copy in
/// `Documents/Samples` with the template and opens the copy.
enum SamplePackage {
    struct Failure: Error, CustomStringConvertible {
        let description: String
    }

    private static var templates: URL? {
        Bundle.main.resourceURL?.appending(path: "Samples", directoryHint: .isDirectory)
    }

    private static func template(_ kind: SampleKind) -> URL? {
        guard kind.isPackage,
              let url = templates?.appending(path: kind.packageName, directoryHint: .isDirectory),
              FileManager.default.fileExists(atPath: url.appending(path: "manifest.json").path)
        else { return nil }
        return url
    }

    /// The samples this build carries.
    static func bundled() -> [SampleKind] {
        SampleKind.allCases.filter { template($0) != nil }
    }

    static func writableCopy(of kind: SampleKind) throws -> URL {
        guard let source = template(kind) else {
            let present = bundled().map(\.rawValue).joined(separator: ", ")
            throw Failure(description: "sample \(kind.rawValue) is not bundled (\(kind.packageName) missing under Samples/; "
                + "bundled: \(present.isEmpty ? "none" : present)). Run app/iOS/EngineSpike/scripts/stage-inputs.sh and rebuild")
        }
        let files = FileManager.default
        do {
            let documents = try files.url(for: .documentDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
            let directory = documents.appending(path: "Samples", directoryHint: .isDirectory)
            try files.createDirectory(at: directory, withIntermediateDirectories: true)
            let destination = directory.appending(path: kind.packageName, directoryHint: .isDirectory)
            if files.fileExists(atPath: destination.path) {
                try files.removeItem(at: destination)
            }
            try files.copyItem(at: source, to: destination)
            return destination
        } catch {
            throw Failure(description: "could not copy \(kind.packageName) into Documents: \(error.localizedDescription)")
        }
    }

    /// Bytes of every regular file under `url`, for the overlay.
    static func size(of url: URL) -> Int {
        guard let walk = FileManager.default.enumerator(at: url, includingPropertiesForKeys: [.fileSizeKey, .isRegularFileKey])
        else { return 0 }
        var total = 0
        for case let file as URL in walk {
            let values = try? file.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
            if values?.isRegularFile == true { total += values?.fileSize ?? 0 }
        }
        return total
    }
}

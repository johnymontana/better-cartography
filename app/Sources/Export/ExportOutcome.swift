// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Publication, not the Cancel button's timing, decides what the UI reports.
/// Recovery paths must remain visible and must never be presented as success.
enum ExportOutcome: Sendable {
    case committed(files: [URL], warnings: [String])
    case uncommitted(message: String)
    case recovery(message: String, files: [URL], directory: URL?)

    init(_ result: MapExportResult) {
        let files = result.files.map { URL(fileURLWithPath: $0) }
        switch result.state {
        case .committed:
            var warnings = result.warnings
            if let diagnostic = result.diagnostic { warnings.append(diagnostic) }
            self = .committed(files: files, warnings: warnings)
        case .uncommitted:
            var message = result.cancelled
                ? "The export was cancelled before publication. Existing output files were preserved."
                : "The export was not published. Existing output files were preserved."
            if let diagnostic = result.diagnostic { message += "\n\n" + diagnostic }
            self = .uncommitted(message: message)
        case .recoveryRequired:
            let message = "The export could not restore every output file. Keep the recovery folder and review the affected files before exporting again."
                + (result.diagnostic.map { "\n\n" + $0 } ?? "")
            self = .recovery(message: message, files: files,
                             directory: result.recoveryDirectory.map { URL(fileURLWithPath: $0) })
        }
    }
}

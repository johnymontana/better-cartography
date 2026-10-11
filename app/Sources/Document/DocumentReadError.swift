// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Preserve the engine's explanation when NSDocument presents a failed read.
/// NSDocument otherwise loses the engine explanation in its failed-read alert.
enum DocumentReadError {
    nonisolated static func adapt(_ error: Error) -> Error {
        guard case let EngineError.Failed(message) = error else { return error }
        return NSError(domain: NSCocoaErrorDomain, code: CocoaError.fileReadUnknown.rawValue, userInfo: [
            NSLocalizedDescriptionKey: "The map could not be opened.",
            // NSAlert(error:) uses recoverySuggestion for its informative text;
            // NSDocument also appends failureReason to its title, so supplying
            // both would show the same explanation twice when opening a file.
            NSLocalizedRecoverySuggestionErrorKey: message,
            NSUnderlyingErrorKey: error,
        ])
    }
}

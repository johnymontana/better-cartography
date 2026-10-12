// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

enum TerrainEditorError {
    static func message(_ error: Error) -> String {
        if case let EngineError.Failed(message) = error { return message }
        return error.localizedDescription
    }

    /// Keep the original failure for diagnostics while giving inherited
    /// document error panels the same explanation as the editor's inline text.
    static func presentable(_ error: Error) -> Error {
        guard case let EngineError.Failed(message) = error else { return error }
        return NSError(domain: "com.bettercartography.terrain-editor", code: 1, userInfo: [
            NSLocalizedDescriptionKey: message,
            NSUnderlyingErrorKey: error,
        ])
    }

    static func distinctMessages(_ messages: [String]) -> [String] {
        var seen = Set<String>()
        return messages.filter { seen.insert($0).inserted }
    }
}

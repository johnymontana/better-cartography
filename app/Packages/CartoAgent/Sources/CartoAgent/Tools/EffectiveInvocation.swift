// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Interpret only the engine's documented one-level registry.run envelope for
/// factual classification. Rust still validates and dispatches the actual call,
/// resolving policy/scope/revision dynamically. Unknown/nested wrappers cannot
/// establish read-only or completed-goal evidence in this runtime.
struct EffectiveInvocation: Sendable {
    let row: CapabilityRow
    let arguments: JSONValue

    static func resolve(operationID: String, arguments: JSONValue, manifest: CapabilityManifest) -> Self? {
        if operationID == "capability.registry.run" {
            guard let inner = arguments["id"]?.stringValue, inner != operationID,
                  let innerArguments = arguments["arguments"], innerArguments.objectValue != nil,
                  let row = manifest.row(id: inner) else { return nil }
            return Self(row: row, arguments: innerArguments)
        }
        guard let row = manifest.row(id: operationID) else { return nil }
        return Self(row: row, arguments: arguments)
    }
}

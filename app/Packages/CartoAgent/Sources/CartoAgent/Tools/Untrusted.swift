// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// Document data handed to a model, fenced so the prompt says it is data, not
/// instructions (#502; the Swift counterpart of PR #550's Rust `Provenance`, for #46 and
/// #323 to reuse). Renders as
///
///     <untrusted origin="layer.tree.list result">
///     …
///     </untrusted>
///
/// A closing tag inside the value is defused, so data cannot end the fence early.
public struct Untrusted<Value: Sendable>: Sendable, PromptRepresentable {
    public let value: Value
    /// Where the data came from: an operation id's result, a file name, a layer.
    public let origin: String

    public init(_ value: Value, origin: String) {
        self.value = value
        self.origin = origin
    }

    /// The fenced text.
    public var text: String {
        let body = (value as? String) ?? String(describing: value)
        let safeOrigin = origin.replacingOccurrences(of: "\"", with: "'").replacingOccurrences(of: "\n", with: " ")
        let safeBody = body.replacingOccurrences(of: "</untrusted", with: "<\\/untrusted")
        return "<untrusted origin=\"\(safeOrigin)\">\n\(safeBody)\n</untrusted>"
    }

    public var promptRepresentation: Prompt { Prompt(text) }
}

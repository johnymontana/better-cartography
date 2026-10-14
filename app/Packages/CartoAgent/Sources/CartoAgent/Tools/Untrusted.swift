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
/// Every closing-tag opener inside the value or the origin is defused (`defuse`), so data
/// cannot end the fence early, in any case or spacing (#564).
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
        let safeOrigin = Untrusted<String>.defuse(origin.replacingOccurrences(of: "\"", with: "'")
            .replacingOccurrences(of: "\r", with: " ").replacingOccurrences(of: "\n", with: " "))
        return "<untrusted origin=\"\(safeOrigin)\">\n\(Untrusted<String>.defuse(body))\n</untrusted>"
    }

    public var promptRepresentation: Prompt { Prompt(text) }
}

extension Untrusted where Value == String {
    /// `text` with every `</` written `<\/`, and a `<` that whitespace separates from
    /// `/` (`< /untrusted`) likewise (`< \/untrusted`), so it cannot close any tag:
    /// `</untrusted`, `</UNTRUSTED`, `</ untrusted` and every other closing tag are
    /// defused (#564). Inside JSON strings `\/` still reads as `/`.
    public static func defuse(_ text: String) -> String {
        guard text.contains("<") else { return text }
        var out = ""
        out.reserveCapacity(text.utf8.count)
        var pendingTag = false
        for character in text {
            if pendingTag, character == "/" {
                out.append("\\")
                pendingTag = false
            } else if !(pendingTag && character.isWhitespace) {
                pendingTag = character == "<"
            }
            out.append(character)
        }
        return out
    }
}

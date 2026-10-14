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
    /// `text` with every `</` written `<\/`, and a `<` that whitespace, a combining mark
    /// or an invisible format character separates from `/` (`< /untrusted`,
    /// `<\u{200D}/untrusted`) likewise (`< \/untrusted`), so it cannot close any tag:
    /// `</untrusted`, `</UNTRUSTED`, `</ untrusted` and every other closing tag are
    /// defused (#564). Works on Unicode scalars, not grapheme clusters: a `/` merged with a
    /// following combining mark (`/\u{301}`) or a `<` merged with a preceding prepend
    /// scalar (`\u{600}<`) is one Character that equals neither, but its UTF-8 still holds
    /// the bytes `<` `/`. The result never contains the byte pair 0x3C 0x2F. Inside JSON
    /// strings `\/` still reads as `/`.
    public static func defuse(_ text: String) -> String {
        guard text.utf8.contains(UInt8(ascii: "<")) else { return text }
        var out = String.UnicodeScalarView()
        out.reserveCapacity(text.unicodeScalars.count + 8)
        var pendingTag = false
        for scalar in text.unicodeScalars {
            if pendingTag, scalar == "/" {
                out.append("\\")
                pendingTag = false
            } else if !(pendingTag && isTransparent(scalar)) {
                pendingTag = scalar == "<"
            }
            out.append(scalar)
        }
        return String(out)
    }

    /// A scalar that may sit between `<` and `/` without stopping a reader from seeing a
    /// closing tag: whitespace, a combining mark, or a default-ignorable (invisible)
    /// format character such as U+200D ZERO WIDTH JOINER.
    static func isTransparent(_ scalar: Unicode.Scalar) -> Bool {
        let properties = scalar.properties
        if properties.isWhitespace || properties.isDefaultIgnorableCodePoint { return true }
        switch properties.generalCategory {
        case .nonspacingMark, .spacingMark, .enclosingMark: return true
        default: return false
        }
    }
}

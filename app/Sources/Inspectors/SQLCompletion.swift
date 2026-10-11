// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// What the style SQL field completes, and how: the word at the cursor, the
/// candidates for it (the layer's columns, then the engine's helpers) and the
/// text a pick inserts. Plain values only, no engine or UI, so the unit tests
/// (`app/Tests`) compile it on its own.
enum SQLCompletion {
    /// A name the field can insert.
    struct Candidate: Hashable, Sendable {
        enum Kind: Hashable, Sendable {
            /// A column of the layer's table; `detail` is its DuckDB type.
            case column
            /// One key in an MVT feature's properties object.
            case jsonProperty
            /// A macro or render parameter (`Engine.styleSqlHelpers`).
            case helper
        }

        let name: String
        let detail: String?
        let kind: Kind

        init(column name: String, type: String) {
            self.name = name
            detail = type
            kind = .column
        }

        init(jsonProperty name: String) {
            self.name = name
            detail = "JSON"
            kind = .jsonProperty
        }

        init(helper name: String) {
            self.name = name
            detail = nil
            kind = .helper
        }

        /// How VoiceOver reads it: "POP_EST, BIGINT column".
        var spokenDescription: String {
            switch kind {
            case .column: "\(name), \(detail ?? "") column"
            case .helper: "\(name), helper"
            case .jsonProperty: "\(name), JSON property"
            }
        }
    }

    /// The word being completed: `range` (UTF-16, as `NSTextView` counts) is
    /// what a pick replaces, the whole word around the cursor and, for a
    /// quoted identifier, its quotes; `prefix` is the part before the cursor
    /// that candidates must start with.
    struct Token: Equatable, Sendable {
        let range: NSRange
        let prefix: String
        /// Started with `"`: the pick is inserted quoted whatever its name.
        let quoted: Bool
    }

    /// The word at `caret` (a UTF-16 offset) in `text`, or `nil` where no
    /// name can go: inside a string literal, in a number, or (unless
    /// `allowEmpty`, for an explicit Complete) with nothing typed yet.
    static func token(in text: String, caret: Int, allowEmpty: Bool = false) -> Token? {
        let units = Array(text.utf16)
        guard caret >= 0, caret <= units.count else { return nil }
        // Quote state at the caret. A doubled quote ('it''s', "a""b") closes
        // and reopens, which leaves the state as it should be.
        var inString = false
        var quoteStart: Int?
        for (i, u) in units[..<caret].enumerated() {
            if u == singleQuote, quoteStart == nil {
                inString.toggle()
            } else if u == doubleQuote, !inString {
                quoteStart = quoteStart == nil ? i : nil
            }
        }
        if inString { return nil }
        if let start = quoteStart {
            // `"pop e|st"`: replace through the closing quote, if there is one.
            var end = caret
            while end < units.count, units[end] != doubleQuote { end += 1 }
            if end < units.count { end += 1 }
            let prefix = String(utf16CodeUnits: Array(units[(start + 1)..<caret]), count: caret - start - 1)
            return Token(range: NSRange(location: start, length: end - start), prefix: prefix, quoted: true)
        }
        var start = caret
        while start > 0, isWordUnit(units[start - 1]) { start -= 1 }
        var end = caret
        while end < units.count, isWordUnit(units[end]) { end += 1 }
        let prefix = String(utf16CodeUnits: Array(units[start..<caret]), count: caret - start)
        if let first = prefix.unicodeScalars.first, CharacterSet.decimalDigits.contains(first) { return nil }
        if prefix.isEmpty && !allowEmpty { return nil }
        return Token(range: NSRange(location: start, length: end - start), prefix: prefix, quoted: false)
    }

    /// The columns, in table order, then the helpers, whose names start with
    /// `prefix` ignoring case. A name typed out exactly is not offered again.
    static func candidates(for token: Token, columns: [Candidate], helpers: [Candidate]) -> [Candidate] {
        let wanted = token.prefix.lowercased()
        return (columns + helpers).filter { candidate in
            candidate.name.lowercased().hasPrefix(wanted)
                && !(candidate.name == token.prefix && !token.quoted && candidate.kind != .jsonProperty)
        }
    }

    /// The text that replaces `token` when `candidate` is picked: a column
    /// whose name is not a plain SQL identifier (`pop est`, `1 Seen`, a
    /// keyword) in double quotes, as is any name typed after a `"`.
    static func insertion(of candidate: Candidate, for token: Token) -> String {
        if candidate.kind == .jsonProperty {
            return "properties->>'" + candidate.name.replacingOccurrences(of: "'", with: "''") + "'"
        }
        if token.quoted || (candidate.kind == .column && needsQuoting(candidate.name)) {
            return quoted(candidate.name)
        }
        return candidate.name
    }

    /// Whether DuckDB would read `name` as something else unquoted.
    static func needsQuoting(_ name: String) -> Bool {
        guard let first = name.unicodeScalars.first,
              first == "_" || (first.isASCII && CharacterSet.letters.contains(first))
        else { return true }
        let plain = name.unicodeScalars.allSatisfy {
            $0 == "_" || ($0.isASCII && CharacterSet.alphanumerics.contains($0))
        }
        return !plain || reservedWords.contains(name.lowercased())
    }

    static func quoted(_ name: String) -> String {
        "\"" + name.replacingOccurrences(of: "\"", with: "\"\"") + "\""
    }

    private static let singleQuote = UInt16(UInt8(ascii: "'"))
    private static let doubleQuote = UInt16(UInt8(ascii: "\""))

    /// Letters, digits, `_`, and anything beyond ASCII (an accented column
    /// name is one word).
    private static func isWordUnit(_ u: UInt16) -> Bool {
        if u >= 0x80 { return true }
        let scalar = Unicode.Scalar(UInt8(u))
        return scalar == "_" || CharacterSet.alphanumerics.contains(scalar)
    }

    /// DuckDB's reserved keywords (`duckdb_keywords()` where
    /// `keyword_category = 'reserved'`): a column named like one must be
    /// quoted.
    static let reservedWords: Set<String> = [
        "all", "analyse", "analyze", "and", "any", "array", "as", "asc", "asymmetric", "both",
        "case", "cast", "check", "collate", "column", "constraint", "create", "default",
        "deferrable", "desc", "describe", "distinct", "do", "else", "end", "except", "false",
        "fetch", "for", "foreign", "from", "grant", "group", "having", "in", "initially",
        "intersect", "into", "lambda", "lateral", "leading", "limit", "not", "null", "offset",
        "on", "only", "or", "order", "pivot", "pivot_longer", "pivot_wider", "placing", "primary",
        "qualify", "references", "returning", "select", "show", "some", "summarize", "symmetric",
        "table", "then", "to", "trailing", "true", "union", "unique", "unpivot", "using",
        "variadic", "when", "where", "window", "with",
    ]
}

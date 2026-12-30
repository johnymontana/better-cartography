// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Pure redaction (#324), in two strengths:
///
/// - `redactCredentials` is what the conversation store applies before it writes
///   anything, and what the history export applies. It matches credential *syntax*
///   only: URL userinfo, an `Authorization:` header value, a `Bearer` token, a
///   `token=`/`api_key=`/`password=` pair, a JSON `"password": "…"` pair and
///   FIRMS Area/Country URL and MAP_KEY values, plus provider-prefixed keys (`hf_…`, `ghp_…`, `sk-…`, `xoxb-…`, AWS key ids,
///   JWTs). Every value must look like a credential, so prose that merely uses
///   words like "authorization", "basic" or "token" is stored exactly as the user
///   wrote it:
///   - after `Authorization:` and a scheme (`Bearer`, `Basic`, `Digest`, `Token`,
///     …), any token value: the header's syntax says it is one;
///   - `Authorization:` without a scheme, or a bare `Bearer`: 16+ token characters
///     with a digit (or `+/=`) among them, or 24+;
///   - a credential-named `name=value` or JSON pair: 6+ characters with a digit or
///     symbol among them, or 24+ (`secret=true`, `token=1` and
///     `{"secret": "garden"}` are kept);
///   - API-key headers: 8+ token characters with a digit or `+/=`, or 24+.
/// - `redact(text:)` is for diagnostics export output only. It adds file paths and
///   looser heuristics (any word after "bearer", "basic" or "token") that would
///   damage prose, which is acceptable in a metadata-only diagnostics file and
///   never applied to what is stored.
public enum DiagnosticsRedactor {
    /// Credentials replaced, everything else kept: the user's own text survives
    /// unchanged unless it contains credential syntax. Applied at rest and in the
    /// history export.
    public static func redactCredentials(_ text: String) -> String {
        replace(redactFirms(text), with: credentialPatterns)
    }

    /// Also recognize a masked or unfinished assignment. It is unsafe to
    /// resume that request even when nothing remains to redact.
    public static func containsFirmsCredential(_ text: String) -> Bool {
        guard let input = firmsInput(text) else { return false }
        return firmsPattern?.firstMatch(in: input.text, range: NSRange(input.text.startIndex..., in: input.text)) != nil
    }

    // A key is one path component, or the value of a named assignment.
    // Across line breaks accept a quoted value or a full 32-character
    // MAP_KEY, without consuming prose on the line after an empty assignment.
    // Bracketed whitespace sets use ICU's optimized repeat instruction.
    // Bare whitespace escapes can overflow its stack on large pasted text.
    private static let firmsPattern = try? NSRegularExpression(
        pattern: #"(?i)(?:api/(?:area|country)/(?:csv|json|geojson|kml|shp)/(?=[^/\s])|\bmap[_-]key(["'])?[\s]*[:=](?:[\s]*(["'])[\s]*|[\s]*(?=[a-z0-9]{32}(?![a-z0-9]))|[\h]*))([a-z0-9_+~-][a-z0-9_+~.-]*(?<!\.))?"#)

    // Skip allocating the offset map for ordinary escaped tool JSON.
    // Any encoded prefix can start with a percent or ASCII unicode escape.
    private static let firmsCandidate = try? NSRegularExpression(
        pattern: #"(?i)api[/\\]|map[_-]key|%[0-7][0-9a-f]|\\u00"#)

    /// Normalize only for matching. Keep a UTF-16 boundary map back to the
    /// original text so JSON escapes, encoded URLs and unrelated prose survive.
    /// Decode ASCII syntax and Unicode whitespace, including escapes inside tool JSON.
    private static func firmsInput(_ text: String) -> (text: String, offsets: [Int])? {
        let bytes = text.utf8
        guard bytes.contains(0x25) || bytes.contains(0x5C) else {
            return bytes.contains(0x2F) || bytes.contains(0x3A) || bytes.contains(0x3D) ? (text, []) : nil
        }
        if let firmsCandidate, firmsCandidate.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) == nil {
            return nil
        }
        var units = Array(text.utf16)
        var offsets = Array(0...units.count)
        var count = units.count
        func digit(_ code: UInt16) -> UInt16? {
            switch code {
            case 48...57: code - 48
            case 65...70: code - 55
            case 97...102: code - 87
            default: nil
            }
        }
        func hex(_ index: Int) -> UInt16? {
            guard index + 2 <= count, let high = digit(units[index]),
                  let low = digit(units[index + 1]) else { return nil }
            return high * 16 + low
        }
        // All non-ASCII whitespace fits in one UTF-16 unit and two or
        // three UTF-8 bytes. Leave unrelated and malformed escapes alone.
        func percentSpace(_ lead: UInt16, at index: Int) -> (unit: UInt16, end: Int)? {
            guard (0xC2...0xEF).contains(lead) else { return nil }
            let length = lead < 0xE0 ? 2 : 3
            var scalar = lead & (length == 2 ? 0x1F : 0x0F)
            var end = index + 2
            for _ in 1..<length {
                guard end < count, units[end] == 0x25, let byte = hex(end + 1),
                      (0x80...0xBF).contains(byte) else { return nil }
                scalar = (scalar << 6) | (byte & 0x3F)
                end += 3
            }
            guard length == 2 || scalar >= 0x800,
                  Unicode.Scalar(scalar)?.properties.isWhitespace == true else { return nil }
            return (scalar, end)
        }
        for _ in 0..<2 {
            var read = 0, write = 0
            while read < count {
                offsets[write] = offsets[read]
                var unit = units[read]
                read += 1
                if unit == 0x25, let byte = hex(read) {
                    if byte < 128 {
                        unit = byte
                        read += 2
                    } else if let space = percentSpace(byte, at: read) {
                        unit = space.unit
                        read = space.end
                    }
                } else if unit == 0x5C {
                    while read < count, units[read] == 0x5C { read += 1 }
                    if read < count, units[read] == 0x2F || units[read] == 0x22 {
                        unit = units[read]
                        read += 1
                    } else if read < count, units[read] == 110 || units[read] == 114 || units[read] == 116 {
                        unit = units[read] == 116 ? 9 : 10 // JSON tab, newline or carriage return
                        read += 1
                    } else if read < count, units[read] == 0x75,
                              let high = hex(read + 1), let low = hex(read + 3),
                              let scalar = Unicode.Scalar(high * 256 + low),
                              scalar.isASCII || scalar.properties.isWhitespace {
                        unit = high * 256 + low
                        read += 5
                    }
                }
                units[write] = unit
                write += 1
            }
            guard write < count else { break }
            offsets[write] = offsets[count]
            count = write
        }
        return (String(decoding: units.prefix(count), as: UTF16.self), offsets)
    }

    static func redactFirms(_ text: String) -> String {
        guard let input = firmsInput(text), let pattern = firmsPattern else { return text }
        let matches = pattern.matches(in: input.text, range: NSRange(input.text.startIndex..., in: input.text))
        guard !matches.isEmpty else { return text }
        func original(_ position: Int) -> Int { input.offsets.isEmpty ? position : input.offsets[position] }
        let source = text as NSString
        var result = "", start = 0
        for match in matches {
            let value = match.range(at: 3)
            guard value.length > 0 else { continue }
            let end = original(value.location)
            result += source.substring(with: NSRange(location: start, length: end - start))
            // A quoted JSON key with an unquoted scalar needs a valid JSON replacement.
            result += match.range(at: 1).length > 0 && match.range(at: 2).length == 0 ? "null" : "<redacted>"
            start = original(NSMaxRange(value))
        }
        return start == 0 ? text : result + source.substring(from: start)
    }

    /// Credentials and file paths replaced: a path under a home directory becomes
    /// `~/…`, a map package or any other absolute path becomes `<path:xxxxxxxx>`.
    /// Diagnostics export only: also applies heuristics that may rewrite prose.
    public static func redact(text: String) -> String {
        var result = replace(redactCredentials(text), with: diagnosticPatterns)
        let range = NSRange(result.startIndex..., in: result)
        var replacements: [(NSRange, String)] = []
        for match in absolutePath?.matches(in: result, range: range) ?? [] {
            guard let swiftRange = Range(match.range, in: result) else { continue }
            replacements.append((match.range, redact(path: String(result[swiftRange]))))
        }
        for (nsRange, replacement) in replacements.reversed() {
            guard let swiftRange = Range(nsRange, in: result) else { continue }
            result.replaceSubrange(swiftRange, with: replacement)
        }
        return result
    }

    /// One path: `~/…` under a home directory (this user's or another's, so no
    /// account name leaks), `<path:` + the first 8 hex digits of its SHA-256 + `>`
    /// otherwise. A map package (`.bcarto`) is always hashed, since its name may
    /// identify a client; equal paths give equal hashes, so an audit can still tell
    /// that two sessions opened the same file.
    public static func redact(path: String) -> String {
        let trimmed = path.hasSuffix("/") && path.count > 1 ? String(path.dropLast()) : path
        if trimmed.lowercased().hasSuffix(".bcarto") || trimmed.lowercased().contains(".bcarto/") {
            return hashed(trimmed)
        }
        let home = NSHomeDirectory()
        if trimmed == home { return "~" }
        if trimmed.hasPrefix(home + "/") { return "~/" + trimmed.dropFirst(home.count + 1) }
        if let match = otherHome?.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)),
           let rest = Range(match.range(at: 1), in: trimmed) {
            let tail = trimmed[rest]
            return tail.isEmpty ? "~" : "~/" + tail
        }
        return hashed(trimmed)
    }

    /// Whether every constant pattern compiled.
    static var patternsCompile: Bool {
        credentialPatterns.count == credentialSources.count && diagnosticPatterns.count == diagnosticSources.count
            && absolutePath != nil && otherHome != nil && firmsPattern != nil && firmsCandidate != nil
    }

    private static func replace(_ text: String, with patterns: [(NSRegularExpression, String)]) -> String {
        var result = text
        for (pattern, template) in patterns {
            result = pattern.stringByReplacingMatches(in: result, range: NSRange(result.startIndex..., in: result),
                                                      withTemplate: template)
        }
        return result
    }

    static func hashed(_ path: String) -> String {
        "<path:\(BoundedJSON.sha256(Data(path.utf8)).prefix(8))>"
    }

    /// A credential value: token characters, with a digit or `+`, `/` or `=` among
    /// them (base64, hex, JWTs and generated keys all have one), or 24+ characters.
    /// A plain word ("pending", "information") is not a credential.
    private static let credentialValue =
        #"(?:(?=[A-Za-z._~\-]*[0-9+/=])[A-Za-z0-9._~+/=\-]{8,}|[A-Za-z0-9._~+/=\-]{24,})"#
    /// HTTP authentication schemes an `Authorization` value may start with.
    private static let authSchemes = #"(?:bearer|basic|digest|token|negotiate|apikey)"#
    /// After an `Authorization` header name and a scheme, any token value is the
    /// credential (`Basic dXNlcjpwYXNz` has no digit and is 12 characters).
    private static let schemeValue = #"[A-Za-z0-9._~+/=\-]+"#
    /// An `Authorization` value without a scheme: 16+ token characters with a digit
    /// or `+/=` among them, or 24+. A date or a short number ("2024-10-13 meeting")
    /// is prose.
    private static let schemelessValue =
        #"(?:(?=[A-Za-z._~\-]*[0-9+/=])[A-Za-z0-9._~+/=\-]{16,}|[A-Za-z0-9._~+/=\-]{24,})"#
    /// The value of a `name=value` pair with a credential name: 6+ characters with a
    /// digit or symbol among them, or 24+. `secret=true` and `token=1` are kept.
    private static let pairValue =
        #"(?:(?=[A-Za-z._\-]*[^A-Za-z._\-&\s"'#])[^&\s"'#]{6,}|[^&\s"'#]{24,})"#
    /// The quoted value of a JSON pair with a credential name, by the same rule
    /// (spaces allowed): `{"secret": "garden"}` is kept.
    private static let quotedValue = #"(?:(?=[A-Za-z._\-\s]*[^A-Za-z._\-\s"])[^"]{6,}|[^"]{24,})"#

    /// Constant patterns; `RedactionTests` checks every one compiles (`patternsCompile`).
    private static let credentialSources: [(String, String)] = [
        // URL userinfo: scheme://user:password@host. The scheme starts where a scheme
        // character does not precede it, so a long run of letters is scanned once,
        // not once per position (100 KB of letters took minutes).
        (#"(?<![A-Za-z0-9+.\-])([A-Za-z][A-Za-z0-9+.\-]*://)[^/\s:@"']+(?::[^/\s@"']*)?@"#, "$1<redacted>@"),
        // An Authorization (or Proxy-Authorization) header or JSON key and its value,
        // with or without a scheme: `Authorization: Bearer <token>`,
        // `"authorization": "Basic <b64>"`, `authorization=<token>`. The word alone,
        // or followed by an ordinary word, is prose and is kept.
        (#"(?i)(\b(?:proxy-)?authorization["']?\s*[:=]\s*["']?"# + authSchemes + #"\s+)"# + schemeValue,
         "$1<redacted>"),
        (#"(?i)(\b(?:proxy-)?authorization["']?\s*[:=]\s*["']?)(?!"# + authSchemes + #"\s)"# + schemelessValue,
         "$1<redacted>"),
        // A bare Bearer token (a log line, a curl -H value): 16+ token characters
        // with a digit among them. "the bearer of" is prose.
        (#"(?i)(\bbearer\s+)(?=[A-Za-z._~+/=\-]*[0-9])[A-Za-z0-9._~+/=\-]{16,}"#, "$1<redacted>"),
        // API-key headers.
        (#"(?i)(\b(?:x-api-key|api-key|x-auth-token|private-token)["']?\s*:\s*["']?)"# + credentialValue,
         "$1<redacted>"),
        // JSON Web Tokens.
        (#"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]*"#, "<redacted:jwt>"),
        // Hugging Face, GitHub, OpenAI-style and Slack tokens.
        (#"\bhf_[A-Za-z0-9]{8,}"#, "<redacted:token>"),
        (#"\bgh[pousr]_[A-Za-z0-9]{16,}"#, "<redacted:token>"),
        (#"\bsk-[A-Za-z0-9_\-]{16,}"#, "<redacted:token>"),
        (#"\bxox[abprs]-[A-Za-z0-9\-]{8,}"#, "<redacted:token>"),
        // AWS access key ids.
        (#"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"#, "<redacted:aws-key>"),
        // key=value pairs with a credential name (`token=…`, `api_key=…`,
        // `password=…`), in a query string, a config line or prose; `max_token=`
        // is another name and is kept.
        (#"(?i)((?<![A-Za-z0-9_\-])(?:api[_\-]?key|apikey|access[_\-]?token|refresh[_\-]?token|auth[_\-]?token|id[_\-]?token|token|password|passwd|pwd|secret|client[_\-]?secret)=)"# + pairValue,
         "$1<redacted>"),
        // Names that are credentials only as query parameters.
        (#"(?i)([?&;](?:key|sig|signature|auth|x-amz-signature|x-amz-credential)=)[^&\s"'#]+"#, "$1<redacted>"),
        // "key": "value" JSON pairs with a credential name and a non-empty value.
        (#"(?i)("(?:api[_\-]?key|apikey|access[_\-]?token|refresh[_\-]?token|password|passwd|secret|client[_\-]?secret|x-api-key)"\s*:\s*")"# + quotedValue + #"(")"#,
         "$1<redacted>$2"),
    ]

    private static let credentialPatterns = compile(credentialSources)

    /// Diagnostics export only (`redact(text:)`): any 8+ token characters after
    /// "bearer", "basic" or "token", credential-shaped or not. Applied to what is
    /// stored, this rewrote prose ("basic information", "token budget"), so it is
    /// kept out of `redactCredentials`.
    private static let diagnosticSources: [(String, String)] = [
        (#"(?i)\b(bearer|basic|token)\s+[A-Za-z0-9._~+/=\-]{8,}"#, "$1 <redacted>"),
    ]

    private static let diagnosticPatterns = compile(diagnosticSources)

    private static func compile(_ sources: [(String, String)]) -> [(NSRegularExpression, String)] {
        sources.compactMap { source in (try? NSRegularExpression(pattern: source.0)).map { ($0, source.1) } }
    }

    /// An absolute path in free text: from a known root to the next whitespace or quote.
    private static let absolutePath = try? NSRegularExpression(
        pattern: #"(?<![A-Za-z0-9:/<~])/(?:Users|Volumes|private|tmp|var|Library|System|Applications|opt|home)(?:/[^\s"'<>]*)?"#)

    /// `/Users/<name>` or `/home/<name>`, capturing the rest.
    private static let otherHome = try? NSRegularExpression(pattern: #"^/(?:Users|home)/[^/]+/?(.*)$"#)
}

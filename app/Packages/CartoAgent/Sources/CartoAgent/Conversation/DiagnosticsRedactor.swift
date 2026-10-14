// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Pure redaction for anything that leaves the conversation store (#324): exports
/// and diagnostics. Credentials are always replaced; `redact(text:)` also replaces
/// file paths. Redaction is pattern-based and conservative: it replaces more than it
/// needs to rather than less.
public enum DiagnosticsRedactor {
    /// Credentials replaced, everything else kept (history export keeps the user's
    /// own text).
    public static func redactCredentials(_ text: String) -> String {
        var result = text
        for (pattern, template) in credentialPatterns {
            result = pattern.stringByReplacingMatches(in: result, range: NSRange(result.startIndex..., in: result),
                                                      withTemplate: template)
        }
        return result
    }

    /// Credentials and file paths replaced: a path under a home directory becomes
    /// `~/…`, a map package or any other absolute path becomes `<path:xxxxxxxx>`.
    public static func redact(text: String) -> String {
        var result = redactCredentials(text)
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
        credentialPatterns.count == credentialSources.count && absolutePath != nil && otherHome != nil
    }

    static func hashed(_ path: String) -> String {
        "<path:\(BoundedJSON.sha256(Data(path.utf8)).prefix(8))>"
    }

    /// Constant patterns; `RedactionTests` checks every one compiles (`patternsCompile`).
    private static let credentialSources: [(String, String)] = [
        // URL userinfo: scheme://user:password@host. The scheme starts where a scheme
        // character does not precede it, so a long run of letters is scanned once,
        // not once per position (100 KB of letters took minutes).
        (#"(?<![A-Za-z0-9+.\-])([A-Za-z][A-Za-z0-9+.\-]*://)[^/\s:@"']+(?::[^/\s@"']*)?@"#, "$1<redacted>@"),
        // Authorization headers.
        (#"(?i)\b(bearer|basic|token)\s+[A-Za-z0-9._~+/=\-]{8,}"#, "$1 <redacted>"),
        // Hugging Face, GitHub, OpenAI-style and Slack tokens.
        (#"\bhf_[A-Za-z0-9]{8,}"#, "<redacted:token>"),
        (#"\bgh[pousr]_[A-Za-z0-9]{16,}"#, "<redacted:token>"),
        (#"\bsk-[A-Za-z0-9_\-]{16,}"#, "<redacted:token>"),
        (#"\bxox[abprs]-[A-Za-z0-9\-]{8,}"#, "<redacted:token>"),
        // AWS access key ids.
        (#"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"#, "<redacted:aws-key>"),
        // Secrets in query strings and key=value / "key": "value" pairs.
        (#"(?i)([?&;](?:api[_\-]?key|apikey|access[_\-]?token|token|key|password|passwd|secret|sig|signature|auth|x-amz-signature|x-amz-credential)=)[^&\s"'#]+"#,
         "$1<redacted>"),
        (#"(?i)("(?:api[_\-]?key|apikey|access[_\-]?token|password|passwd|secret|client[_\-]?secret|authorization)"\s*:\s*")[^"]*(")"#,
         "$1<redacted>$2"),
    ]

    private static let credentialPatterns: [(NSRegularExpression, String)] = credentialSources.compactMap { source in
        (try? NSRegularExpression(pattern: source.0)).map { ($0, source.1) }
    }

    /// An absolute path in free text: from a known root to the next whitespace or quote.
    private static let absolutePath = try? NSRegularExpression(
        pattern: #"(?<![A-Za-z0-9:/<~])/(?:Users|Volumes|private|tmp|var|Library|System|Applications|opt|home)(?:/[^\s"'<>]*)?"#)

    /// `/Users/<name>` or `/home/<name>`, capturing the rest.
    private static let otherHome = try? NSRegularExpression(pattern: #"^/(?:Users|home)/[^/]+/?(.*)$"#)
}

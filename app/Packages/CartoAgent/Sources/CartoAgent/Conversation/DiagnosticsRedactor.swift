// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Pure redaction (#324), in two strengths:
///
/// - `redactCredentials` is what the conversation store applies before it writes
///   anything, and what the history export applies. It matches credential *syntax*
///   only: URL userinfo, an `Authorization:` header value, a `Bearer` token, a
///   `token=`/`api_key=`/`password=` pair, a JSON `"password": "…"` pair and
///   provider-prefixed keys (`hf_…`, `ghp_…`, `sk-…`, `xoxb-…`, AWS key ids,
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
        replace(text, with: credentialPatterns)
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
            && absolutePath != nil && otherHome != nil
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

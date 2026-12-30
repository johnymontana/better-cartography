// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Presentation-only disclosure for public address fields. Keep no raw URL
/// in the receipt, including refusal text. Rust still validates each request.
struct StudioEndpoint {
    enum Route { case service, tiles, archive, raster, terms }
    let provider: String
    let problem: String?
    let isLocal: Bool
    var allowed: Bool { problem == nil }

    static let privateAddress = "Use a public address without credentials, tokens or fragments. Use Connect for supported provider keys."
    static let rejected = "‹Private address removed›"

    private static let discoveryKeys = ["service", "request", "version", "acceptversions", "f", "typename", "typenames"]

    static func publicInput(_ input: String, route: Route) -> String {
        mayContainCredentials(input, route: route) ? rejected : input
    }

    /// Run before URL parsing. Malformed pasted addresses and escaped
    /// delimiters must not bypass filtering just because parsing fails.
    private static func mayContainCredentials(_ raw: String, route: Route) -> Bool {
        let value = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if route == .archive, value.hasPrefix("/"), !value.hasPrefix("//"),
           !value.lowercased().hasPrefix("/vsi"), !value.contains("://") { return false }
        // FIRMS puts an unlabeled MAP_KEY in the Area and Country API paths.
        if CatalogFirmsReport.containsKeyPath(value) { return true }
        let once = value.removingPercentEncoding ?? value
        let decoded = once.removingPercentEncoding ?? once
        if decoded.contains("@") || decoded.contains("#") || decoded.contains("\\") { return true }
        if decoded.range(of: #"(?i)(^|[/;&?\s])(token|access[-_]?token|auth|authorization|api[-_]?key|key|password|secret|signature|sig|bearer)([=/:\s]|$)"#,
                         options: .regularExpression) != nil { return true }
        guard let mark = decoded.firstIndex(of: "?") else { return false }
        guard route == .service, value.contains("?") else { return true }
        let items = decoded[decoded.index(after: mark)...].split(separator: "&", omittingEmptySubsequences: false)
        for (index, item) in items.enumerated() {
            let pair = item.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
            let key = pair.first?.lowercased() ?? ""
            if pair.count == 1, index == items.count - 1, discoveryKeys.contains(where: { $0.hasPrefix(key) }) {
                continue
            }
            if !discoveryKeys.contains(key) || item.contains("?") { return true }
        }
        return false
    }

    @MainActor static func area(_ state: DocumentState) -> String {
        let e = state.extent
        func point(_ x: Double, _ y: Double) -> String {
            let style = FloatingPointFormatStyle<Double>.number.precision(.fractionLength(0...4))
            return "\(x.formatted(style)), \(y.formatted(style))"
        }
        return "View in \(state.crs)\n\(point(e.minX, e.minY)) to \(point(e.maxX, e.maxY))\nAlso follows later views"
    }

    static let invalid = "Enter a valid public HTTP or HTTPS address."

    init(_ raw: String, route: Route, subdomains: [String] = []) {
        let input = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        isLocal = route == .archive && input.hasPrefix("/") && !input.hasPrefix("//")
            && !input.lowercased().hasPrefix("/vsi") && !input.contains("://")
        if input == Self.rejected || Self.mayContainCredentials(input, route: route) {
            provider = "Private address blocked"
            problem = Self.privateAddress
            return
        }
        if isLocal {
            provider = "Local archive"
            problem = nil
            return
        }
        if input.isEmpty {
            provider = "No address"
            problem = route == .terms ? nil : "Enter an address to review the request."
            return
        }
        if route == .tiles, input.contains("{s}"),
           subdomains.isEmpty || subdomains.contains(where: { name in
               name.isEmpty || name.contains { !($0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-")) }
           }) {
            provider = "No subdomain selected"
            problem = "Enter public subdomain names separated by commas."
            return
        }
        // The engine uses the first subdomain for every raster tile.
        let address = route == .tiles ? input.replacingOccurrences(of: "{s}", with: subdomains.first ?? "") : input
        guard !input.contains(where: { $0.isWhitespace }), !input.contains("\\"),
              let parts = URLComponents(string: address), let host = parts.host, !host.isEmpty,
              ["https", "http"].contains(parts.scheme?.lowercased() ?? ""),
              !host.contains("%"), !host.contains("@") else {
            provider = "Invalid address"
            problem = Self.invalid
            return
        }
        let query = parts.queryItems ?? []
        let standard = route == .service && query.allSatisfy { Self.discoveryKeys.contains($0.name.lowercased()) }
        guard parts.user == nil, parts.password == nil, parts.fragment == nil,
              !parts.path.contains("?"), !parts.path.contains("#"),
              parts.query == nil || standard else {
            provider = "Private address blocked"
            problem = Self.privateAddress
            return
        }
        provider = host + (parts.port.map { ":\($0)" } ?? "")
        if route == .service, parts.scheme?.lowercased() != "https",
           !["127.0.0.1", "localhost", "::1", "[::1]"].contains(host.lowercased()) {
            problem = "Use HTTPS for a service outside this Mac."
        } else if route == .tiles, !input.contains("{z}") || !input.contains("{x}") ||
                    !(input.contains("{y}") || input.contains("{-y}")) {
            problem = "Include {z}, {x} and either {y} or {-y} in the tile path."
        } else {
            problem = nil
        }
    }

    static func failure(_ detail: String) -> String {
        let text = detail.lowercased()
        func has(_ words: String...) -> Bool { words.contains { text.contains($0) } }
        if has("needs sign-in", "auth_required") {
            return "This service requires sign-in. Only public service access is supported here."
        }
        if has("http 401", "http 403", "status 401", "status 403", "unauthorized", "forbidden", "sign in", "credential", "permission denied") {
            return "Access denied. Check provider permissions or the connection profile."
        }
        if has("http 429", "status 429", "quota", "throttl") { return "Provider limit reached. Try again later." }
        if has("offline", "not connected to the internet", "network is unreachable", "networking is denied", "-1009") {
            return "You appear to be offline. Reconnect and try again."
        }
        if has("invalid", "format", "unsupported", "malformed", "http 404", "status 404") {
            return "Check the address and source format. This source could not be opened."
        }
        return "The request failed. Check the source, connection and provider availability."
    }
}

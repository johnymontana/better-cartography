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

    static func publicInput(_ input: String, route: Route) -> String {
        // While a GetCapabilities query key is being typed it is incomplete.
        // Once there is a value, accept only supported discovery keys.
        let last = input.split(whereSeparator: { $0 == "?" || $0 == "&" }).last
        if route == .service, input.contains("?"), last?.contains("=") == false,
           !input.contains("@"), !input.contains("#"), !input.contains("=") {
            return input
        }
        return StudioEndpoint(input, route: route).problem == privateAddress ? rejected : input
    }

    static let invalid = "Enter a valid public HTTP or HTTPS address."

    init(_ raw: String, route: Route) {
        let input = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        isLocal = route == .archive && input.hasPrefix("/") && !input.hasPrefix("//")
        if input == Self.rejected {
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
        let address = route == .tiles ? input.replacingOccurrences(of: "{s}", with: "a") : input
        guard !input.contains(where: { $0.isWhitespace }), !input.contains("\\"),
              let parts = URLComponents(string: address), let host = parts.host, !host.isEmpty,
              ["https", "http"].contains(parts.scheme?.lowercased() ?? ""),
              !host.contains("%"), !host.contains("@") else {
            provider = "Invalid address"
            problem = Self.invalid
            return
        }
        let known = ["service", "request", "version", "acceptversions", "f", "typename", "typenames"]
        let query = parts.queryItems ?? []
        let standard = route == .service && query.allSatisfy { known.contains($0.name.lowercased()) }
        guard parts.user == nil, parts.password == nil, parts.fragment == nil,
              !parts.path.contains("?"), !parts.path.contains("#"),
              parts.query == nil || standard else {
            provider = "Private address blocked"
            problem = Self.privateAddress
            return
        }
        provider = (input.contains("{s}") ? host.replacingOccurrences(of: "^a\\.", with: "{s}.", options: .regularExpression) : host)
            + (parts.port.map { ":\($0)" } ?? "")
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
        if has("401", "403", "unauthorized", "forbidden", "sign in", "credential", "permission denied") {
            return "Access denied. Check provider permissions or the connection profile."
        }
        if has("429", "quota", "throttl") { return "Provider limit reached. Try again later." }
        if has("offline", "not connected to the internet", "network is unreachable", "-1009") {
            return "You appear to be offline. Reconnect and try again."
        }
        if has("invalid", "format", "unsupported", "malformed", "404") {
            return "Check the address and source format. This source could not be opened."
        }
        return "The request failed. Check the source, connection and provider availability."
    }
}

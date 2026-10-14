// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// A Hugging Face `resolve` endpoint on local disk, for `HubTransport` tests (#541). It
/// answers requests for `https://huggingface.co/<org>/<name>/resolve/<commit>/<path>`
/// from `<root>/<path>`, behaving as registered for that commit, and records every
/// request. Install it through `configuration()` (or `protocolClasses`); no request
/// leaves the process. Give each test its own commit so parallel tests never share a
/// table entry.
final class FakeHubProtocol: URLProtocol, @unchecked Sendable {
    enum Behaviour: Sendable {
        /// 206 with `Content-Range` for a `Range` request, 200 otherwise (a CDN).
        case honoursRange
        /// Always 200 with the whole file (a server that ignores `Range`).
        case ignoresRange
        /// This status and an empty body.
        case status(Int)
        /// Like `honoursRange`, but the connection drops after this many body bytes
        /// (`URLError(.networkConnectionLost)`) when more would follow.
        case cutAfter(Int64)
        /// Like `honoursRange`, but after this many body bytes the response stalls until
        /// the client cancels it (a slow link, for cancellation tests).
        case stallAfter(Int64)
        /// `huggingface.co` answers 302 to `<scheme>://<cdnHost>/<same path>` (as LFS and
        /// Xet files go to the CDN), with an `Authorization` header on the new request
        /// that the client must drop; the CDN host then behaves as `honoursRange`.
        case redirectsToCDN(scheme: String)
    }

    /// The host `redirectsToCDN` sends the client to.
    static let cdnHost = "cdn.fake-hub.test"

    private struct Route {
        var root: URL
        var behaviour: Behaviour
        var requests: [URLRequest] = []
        var bytesServed: Int64 = 0
    }

    private static let routes = Mutex<[String: Route]>([:])

    /// Serve `commit` from `root` with `behaviour`. Registering again changes the
    /// behaviour (and root) and keeps the recorded requests.
    static func register(commit: String, root: URL, behaviour: Behaviour) {
        routes.withLock { table in
            var route = table[commit] ?? Route(root: root, behaviour: behaviour)
            route.root = root
            route.behaviour = behaviour
            table[commit] = route
        }
    }

    /// Every request made for `commit`, in order.
    static func requests(commit: String) -> [URLRequest] {
        routes.withLock { $0[commit]?.requests ?? [] }
    }

    /// Body bytes sent for `commit` so far, over every request.
    static func bytesServed(commit: String) -> Int64 {
        routes.withLock { $0[commit]?.bytesServed ?? 0 }
    }

    static func unregister(commit: String) {
        routes.withLock { _ = $0.removeValue(forKey: commit) }
    }

    /// An ephemeral configuration whose requests all reach this protocol.
    static func configuration() -> URLSessionConfiguration {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.urlCache = nil
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.protocolClasses = [FakeHubProtocol.self]
        return configuration
    }

    /// `(commit, path)` of a resolve URL.
    static func parse(_ url: URL) -> (commit: String, path: String)? {
        let parts = url.path(percentEncoded: false).split(separator: "/", omittingEmptySubsequences: true).map(String.init)
        guard parts.count >= 5, parts[2] == "resolve" else { return nil }
        return (parts[3], parts[4...].joined(separator: "/"))
    }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    private let stopped = Mutex(false)

    override func startLoading() {
        guard let client, let url = request.url, let (commit, path) = Self.parse(url),
              let route = Self.routes.withLock({ table -> Route? in
                  table[commit]?.requests.append(request)
                  return table[commit]
              }) else {
            client?.urlProtocol(self, didFailWithError: URLError(.unsupportedURL))
            return
        }
        guard let data = FileManager.default.contents(atPath: route.root.appending(path: path).path) else {
            respond(client, url: url, status: 404, headers: [:], body: Data())
            return
        }
        let total = Int64(data.count)
        let range = request.value(forHTTPHeaderField: "Range").flatMap(Self.rangeStart)
        if case .redirectsToCDN(let scheme) = route.behaviour, url.host() != Self.cdnHost {
            var components = URLComponents(url: url, resolvingAgainstBaseURL: false)
            components?.scheme = scheme
            components?.host = Self.cdnHost
            guard let location = components?.url,
                  let response = HTTPURLResponse(url: url, statusCode: 302, httpVersion: "HTTP/1.1",
                                                 headerFields: ["Location": location.absoluteString, "Content-Length": "0"]) else { return }
            var next = URLRequest(url: location)
            next.setValue("Bearer leaked", forHTTPHeaderField: "Authorization")
            client.urlProtocol(self, wasRedirectedTo: next, redirectResponse: response)
            client.urlProtocolDidFinishLoading(self)
            return
        }
        switch route.behaviour {
        case .status(let status):
            respond(client, url: url, status: status, headers: [:], body: Data())
        case .ignoresRange:
            respond(client, url: url, status: 200, headers: ["Content-Length": "\(total)"], body: data, commit: commit)
        case .honoursRange, .cutAfter, .stallAfter, .redirectsToCDN:
            var status = 200
            var headers = ["Content-Length": "\(total)"]
            var body = data
            if let start = range {
                guard start < total else {
                    respond(client, url: url, status: 416, headers: ["Content-Range": "bytes */\(total)"], body: Data())
                    return
                }
                status = 206
                body = data.subdata(in: Int(start) ..< data.count)
                headers = ["Content-Length": "\(body.count)", "Content-Range": "bytes \(start)-\(total - 1)/\(total)"]
            }
            switch route.behaviour {
            case .cutAfter(let limit) where Int64(body.count) > limit:
                respond(client, url: url, status: status, headers: headers, body: body.prefix(Int(limit)), commit: commit, finish: false)
                // Drop the connection once the client has had time to take the bytes: the
                // loading system discards body bytes still queued when an error follows
                // them at once, which a real connection would have delivered.
                DispatchQueue.global().asyncAfter(deadline: .now() + .milliseconds(300)) { [self] in
                    guard !stopped.withLock({ $0 }) else { return }
                    client.urlProtocol(self, didFailWithError: URLError(.networkConnectionLost))
                }
            case .stallAfter(let limit) where Int64(body.count) > limit:
                // Never finishes: the client's cancel calls stopLoading.
                respond(client, url: url, status: status, headers: headers, body: body.prefix(Int(limit)), commit: commit, finish: false)
            default:
                respond(client, url: url, status: status, headers: headers, body: body, commit: commit)
            }
        }
    }

    override func stopLoading() {
        stopped.withLock { $0 = true }
    }

    private func respond(_ client: any URLProtocolClient, url: URL, status: Int, headers: [String: String], body: Data,
                         commit: String? = nil, finish: Bool = true) {
        guard let response = HTTPURLResponse(url: url, statusCode: status, httpVersion: "HTTP/1.1", headerFields: headers) else { return }
        client.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        if !body.isEmpty {
            // Several chunks, as a network delivers them.
            let chunk = 256 << 10
            var start = body.startIndex
            while start < body.endIndex, !stopped.withLock({ $0 }) {
                let end = min(start + chunk, body.endIndex)
                client.urlProtocol(self, didLoad: body.subdata(in: start ..< end))
                if let commit { Self.routes.withLock { $0[commit]?.bytesServed += Int64(end - start) } }
                start = end
            }
        }
        if finish { client.urlProtocolDidFinishLoading(self) }
    }

    /// `N` of `bytes=N-`.
    static func rangeStart(_ header: String) -> Int64? {
        guard header.hasPrefix("bytes="), header.hasSuffix("-") else { return nil }
        return Int64(header.dropFirst("bytes=".count).dropLast())
    }
}

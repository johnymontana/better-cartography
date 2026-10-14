// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import HuggingFace
import Synchronization

/// Downloads catalog files from Hugging Face at the entry's pinned commit, never a
/// branch (#42 source policy), appending to the installer's staging file as bytes
/// arrive so an interrupted file resumes from where it stopped (#541).
///
/// Why this transport makes its own request: swift-huggingface 0.9's `downloadFile` uses
/// a `URLSessionDownloadTask`. Its bytes sit in URLSession's `CFNetworkDownload_*.tmp`
/// and are appended to the `.hub` cache's `<etag>.incomplete` blob only in
/// `didFinishDownloadingTo` (HubClient+Files.swift, the download and its delegate). A
/// cancel or a process kill discards that temporary file, so the `Range` request it
/// would send from an `.incomplete` blob never has an offset: a 2.26 GB file cut at
/// 20.7 % restarted from byte zero (docs/m3/42-model-store.md, review round 3).
///
/// So `fetch` issues `GET <host>/<org>/<name>/resolve/<commit>/<path>` itself, with
/// `Range: bytes=<size(partial)>-` when `partial` already holds bytes, and writes every
/// chunk to `partial` as it arrives (`URLSessionDataDelegate`). The installer treats the
/// partial's size as the resume offset and checks its size and SHA-256 against the
/// catalog before anything goes live, so a cancel and a process kill both resume from
/// the bytes on disk, and a wrong resume can only fail verification, never install.
/// Nothing else persists between attempts (no resume data, no cache of our own).
///
/// No bearer token, `HF_ENDPOINT`, `HF_TOKEN` or Hugging Face token file: the host is
/// fixed, so the recorded `.huggingFace` source is true and no user credential is sent
/// for these public repositories. Nothing here is ever read by inference.
///
/// Install/ is the only agent directory allowed to import HuggingFace and download
/// (scripts/check-agent-local-only.sh). The import is kept for `Repo.ID` parsing.
public struct HubTransport: ModelTransport {
    public let store: LocalModelStore
    let session: URLSession
    private let observeResponse: (@Sendable (HubResponseObservation) -> Void)?

    /// `configuration` is for tests (`protocolClasses`); the app uses the default.
    public init(store: LocalModelStore, configuration: URLSessionConfiguration = HubTransport.defaultConfiguration()) {
        self.store = store
        session = URLSession(configuration: configuration)
        observeResponse = nil
    }

    /// Qualification-only observer: no credentials, URL paths or signed query strings.
    /// The shipping initializer performs no logging.
    init(store: LocalModelStore, configuration: URLSessionConfiguration = HubTransport.defaultConfiguration(),
         observeResponse: @escaping @Sendable (HubResponseObservation) -> Void) {
        self.store = store
        session = URLSession(configuration: configuration)
        self.observeResponse = observeResponse
    }

    /// Ephemeral, no URL cache (a multi-GB body must not be cached), no waiting for
    /// connectivity: a dropped network fails the fetch, and the next install resumes.
    public static func defaultConfiguration() -> URLSessionConfiguration {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.urlCache = nil
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.timeoutIntervalForRequest = 60
        configuration.waitsForConnectivity = false
        return configuration
    }

    public var source: InstallRecord.Source { .huggingFace }

    /// The only host the installer downloads from.
    public static let host = "https://huggingface.co"

    /// `<host>/<org>/<name>/resolve/<commit>/<path>`, as swift-huggingface builds it.
    static func resolveURL(host: URL, repo: String, commit: String, path: String) -> URL {
        host.appending(path: repo).appending(path: "resolve").appending(path: commit).appending(path: path)
    }

    /// `staging/<repo-dir>/<commit>/.hub`: where builds before #541 kept swift-huggingface's
    /// cache. Nothing writes it any more; `discard` removes it.
    func cacheDirectory(for entry: ModelCatalog.Entry) -> URL {
        store.stagingDirectory(repo: entry.repo, commit: entry.commit).appending(path: ".hub", directoryHint: .isDirectory)
    }

    /// The only copy of a file is its partial, which the installer deletes itself. This
    /// removes an older build's `.hub` cache, so it stops counting toward `stagedBytes`.
    public func discard(_ file: CatalogFile, of entry: ModelCatalog.Entry) {
        try? FileManager.default.removeItem(at: cacheDirectory(for: entry))
    }

    public func fetch(_ file: CatalogFile, of entry: ModelCatalog.Entry, to partial: URL,
                      progress: @Sendable (Int64) -> Void) async throws {
        guard Repo.ID(rawValue: entry.repo) != nil else {
            throw CocoaError(.fileNoSuchFile, userInfo: [NSLocalizedDescriptionKey: "Not a Hugging Face repository id: \(entry.repo)"])
        }
        guard ModelCatalog.isHex(entry.commit, count: 40) else {
            throw CocoaError(.fileReadUnknown, userInfo: [NSLocalizedDescriptionKey: "\(entry.id) is not pinned to a commit"])
        }
        guard let host = URL(string: Self.host) else {
            throw CocoaError(.fileReadUnknown, userInfo: [NSLocalizedDescriptionKey: "Invalid Hugging Face host"])
        }
        try Task.checkCancellation()
        let fileManager = FileManager.default
        if !fileManager.fileExists(atPath: partial.path) {
            guard fileManager.createFile(atPath: partial.path, contents: nil) else {
                throw CocoaError(.fileWriteUnknown, userInfo: [NSFilePathErrorKey: partial.path])
            }
        }
        let output = try FileHandle(forWritingTo: partial)
        defer { try? output.close() }
        let offset = Int64(try output.seekToEnd())

        let url = Self.resolveURL(host: host, repo: entry.repo, commit: entry.commit, path: file.path)
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.cachePolicy = .reloadIgnoringLocalCacheData
        // Byte offsets are of the stored file, never of a compressed encoding.
        request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
        if offset > 0 { request.setValue("bytes=\(offset)-", forHTTPHeaderField: "Range") }

        try await withoutActuallyEscaping(progress) { progress in
            let download = HubDownload(output: output, offset: offset, expected: file.bytes, request: request,
                                       progress: progress, observeResponse: observeResponse)
            let task = session.dataTask(with: request)
            task.delegate = download
            try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                    download.start(task, continuation: continuation)
                }
            } onCancel: {
                task.cancel()
            }
        }
        try Task.checkCancellation()
    }
}

/// Only the byte-transfer fields needed to prove real CDN resume behavior (#576).
struct HubResponseObservation: Sendable {
    let host: String
    let status: Int
    let requestRange: String?
    let contentRange: String?
}

/// Why a Hugging Face fetch failed, worded for `InstallError.transport`.
struct HubTransportFailure: LocalizedError, Sendable {
    let message: String
    var errorDescription: String? { message }
}

/// One file's transfer: checks the response against the staged offset and the catalog
/// size, appends each chunk to the partial and resumes the fetch when the task ends.
/// URLSession calls it on its delegate queue; `state` guards what `start` shares.
final class HubDownload: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    private struct State {
        var continuation: CheckedContinuation<Void, any Error>?
        var progress: (@Sendable (Int64) -> Void)?
        var offset: Int64
        /// Set when the transport ends the task itself: a failure, or `nil` for a 416
        /// that leaves the partial for the installer's size check.
        var outcome: Result<Void, HubTransportFailure>?
        var url: URL?
        /// The task's result when it ended before `start` stored the continuation: a
        /// cancel that lands between task creation and `start` can complete the task
        /// (`URLError.cancelled`) on the delegate queue first. `start` resumes with it.
        var completed: Result<Void, any Error>?
    }

    private let output: FileHandle
    private let expected: Int64
    private let original: URLRequest
    private let state: Mutex<State>
    private let observeResponse: (@Sendable (HubResponseObservation) -> Void)?

    init(output: FileHandle, offset: Int64, expected: Int64, request: URLRequest, progress: @escaping @Sendable (Int64) -> Void,
         observeResponse: (@Sendable (HubResponseObservation) -> Void)? = nil) {
        self.output = output
        self.expected = expected
        original = request
        self.observeResponse = observeResponse
        state = Mutex(State(progress: progress, offset: offset, url: request.url))
    }

    func start(_ task: URLSessionDataTask, continuation: CheckedContinuation<Void, any Error>) {
        let completed = state.withLock { state -> Result<Void, any Error>? in
            if let completed = state.completed { return completed }
            state.continuation = continuation
            return nil
        }
        if let completed {
            continuation.resume(with: completed)
        } else {
            task.resume()
        }
    }

    private func report(_ bytes: Int64) {
        let progress = state.withLock { $0.progress }
        progress?(bytes)
    }

    private func fail(_ message: String) -> URLSession.ResponseDisposition {
        // The first reason wins: a refused redirect may still deliver its 302.
        state.withLock { if $0.outcome == nil { $0.outcome = .failure(HubTransportFailure(message: message)) } }
        return .cancel
    }

    // The CDN redirect (huggingface.co → the Xet bridge) keeps the range and the
    // encoding; it never leaves HTTPS.
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        guard request.url?.scheme == "https" else {
            // Fail the fetch here rather than rely on the 302 reaching `didReceive`: a
            // refused redirect must never end as an empty success.
            let from = response.url?.absoluteString ?? state.withLock { $0.url?.absoluteString } ?? "the Hugging Face file"
            let to = request.url?.absoluteString ?? "an unknown URL"
            _ = fail("HTTP \(response.statusCode) for \(from): refused the redirect to \(to), which is not HTTPS")
            completionHandler(nil)
            task.cancel()
            return
        }
        var redirected = request
        for field in ["Range", "Accept-Encoding"] {
            redirected.setValue(original.value(forHTTPHeaderField: field), forHTTPHeaderField: field)
        }
        redirected.setValue(nil, forHTTPHeaderField: "Authorization")
        state.withLock { $0.url = request.url }
        completionHandler(redirected)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping @Sendable (URLSession.ResponseDisposition) -> Void) {
        if let http = response as? HTTPURLResponse {
            observeResponse?(HubResponseObservation(host: http.url?.host ?? "unknown", status: http.statusCode,
                requestRange: dataTask.currentRequest?.value(forHTTPHeaderField: "Range"),
                contentRange: http.value(forHTTPHeaderField: "Content-Range")))
        }
        completionHandler(decide(response))
    }

    private func decide(_ response: URLResponse) -> URLSession.ResponseDisposition {
        let url = response.url ?? state.withLock { $0.url }
        state.withLock { $0.url = url }
        let target = url?.absoluteString ?? "the Hugging Face file"
        guard let http = response as? HTTPURLResponse else { return fail("no HTTP response for \(target)") }
        let offset = state.withLock { $0.offset }
        switch http.statusCode {
        case 206:
            guard let range = http.value(forHTTPHeaderField: "Content-Range").flatMap(Self.contentRange) else {
                return fail("HTTP 206 without a usable Content-Range for \(target)")
            }
            guard range.start == offset else {
                return fail("Content-Range starts at \(range.start), not at the \(offset) bytes already downloaded, for \(target)")
            }
            if let total = range.total, total != expected {
                return fail("Content-Range total \(total) differs from the catalog's \(expected) bytes for \(target)")
            }
            return .allow
        case 200:
            // Check the length before touching the staged bytes: a wrong-sized body must
            // not wipe a partial that may hold gigabytes.
            if http.expectedContentLength >= 0, http.expectedContentLength != expected {
                return fail("the server sends \(http.expectedContentLength) bytes, not the catalog's \(expected), for \(target)")
            }
            if offset > 0 {
                // The server ignored Range: start the partial again from byte zero.
                do {
                    try output.truncate(atOffset: 0)
                } catch {
                    return fail("could not restart the partial file: \(error.localizedDescription)")
                }
                state.withLock { $0.offset = 0 }
                report(0)
            }
            return .allow
        case 416:
            // More bytes are staged than the server has. Write nothing and return: the
            // installer's size check then reports `sizeMismatch` and deletes the partial,
            // so the next install starts the file afresh.
            state.withLock { $0.outcome = .success(()) }
            return .cancel
        default:
            return fail("HTTP \(http.statusCode) for \(target)")
        }
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        do {
            try output.write(contentsOf: data)
        } catch {
            _ = fail("could not write the partial file: \(error.localizedDescription)")
            dataTask.cancel()
            return
        }
        let bytes = state.withLock { state -> Int64 in
            state.offset += Int64(data.count)
            return state.offset
        }
        report(bytes)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        try? output.synchronize()
        let (continuation, result) = state.withLock { state -> (CheckedContinuation<Void, any Error>?, Result<Void, any Error>) in
            // Drop the caller's progress closure before the fetch returns
            // (`withoutActuallyEscaping`).
            state.progress = nil
            let result = Self.result(outcome: state.outcome, error: error, url: state.url)
            guard let continuation = state.continuation else {
                // `start` has yet to run: it resumes with this.
                state.completed = result
                return (nil, result)
            }
            state.continuation = nil
            return (continuation, result)
        }
        continuation?.resume(with: result)
    }

    private static func result(outcome: Result<Void, HubTransportFailure>?, error: (any Error)?, url: URL?) -> Result<Void, any Error> {
        switch (outcome, error) {
        case (.success?, _), (nil, nil):
            return .success(())
        case (.failure(let failure)?, _):
            return .failure(failure)
        case (nil, let error as URLError) where error.code == .cancelled:
            return .failure(CancellationError())
        case (nil, let error?):
            let target = url?.absoluteString ?? "the Hugging Face file"
            return .failure(HubTransportFailure(message: "\(error.localizedDescription) (\(target))"))
        }
    }

    /// `bytes <start>-<end>/<total>`, with `*` for an unknown total.
    static func contentRange(_ header: String) -> (start: Int64, end: Int64, total: Int64?)? {
        let trimmed = header.trimmingCharacters(in: .whitespaces)
        guard trimmed.hasPrefix("bytes ") else { return nil }
        let parts = trimmed.dropFirst("bytes ".count).split(separator: "/", maxSplits: 1)
        guard parts.count == 2 else { return nil }
        let bounds = parts[0].split(separator: "-", maxSplits: 1)
        guard bounds.count == 2, let start = Int64(bounds[0]), let end = Int64(bounds[1]), start <= end else { return nil }
        if parts[1] == "*" { return (start, end, nil) }
        guard let total = Int64(parts[1]) else { return nil }
        return (start, end, total)
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

/// Opt-in network check (#42 review): interrupts a real Hugging Face download through
/// `HubTransport` part-way, fetches the file again and records what the second fetch
/// reused. It never runs by default: set `CARTO_HUB_RESUME=<entry-id>/<file path>`
/// (through xcodebuild, `TEST_RUNNER_CARTO_HUB_RESUME=…`). It downloads into a temporary
/// store (`CARTO_HUB_RESUME_DIR`, default a fresh temporary directory), never the
/// user's. `CARTO_HUB_RESUME_CUT` is the fraction of the file after which the first
/// fetch is cancelled (default 0.25). Lines prefixed `HUB-RESUME:` are the evidence
/// recorded in docs/m3/42-model-store.md.
@Suite struct HubResumeTests {
    static let target = ProcessInfo.processInfo.environment["CARTO_HUB_RESUME"]

    @Test(.enabled(if: target != nil), .timeLimit(.minutes(60)))
    func anInterruptedHubDownloadIsFetchedAgainAndVerifies() async throws {
        let target = try #require(Self.target)
        let environment = ProcessInfo.processInfo.environment
        let cut = Double(environment["CARTO_HUB_RESUME_CUT"] ?? "") ?? 0.25
        let (entryID, path) = try #require(target.split(separator: "/", maxSplits: 1).map(String.init).pairs())
        let catalog = try ModelCatalog.shipped()
        let entry = try #require(catalog.entries.first { $0.id == entryID })
        let file = try #require(entry.files.first { $0.path == path })

        let temporary = try TemporaryDirectory()
        let root = environment["CARTO_HUB_RESUME_DIR"].map { URL(filePath: $0, directoryHint: .isDirectory) } ?? temporary.url
        let store = LocalModelStore(rootDirectory: root)
        let transport = HubTransport(store: store)
        let partial = root.appending(path: "partial-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: partial) }
        log("file \(entry.id)/\(file.path) at \(entry.commit), \(file.bytes) bytes, cut at \(Int(cut * 100)) %")

        // First fetch: cancel once the reported bytes pass the cut.
        let threshold = Int64(Double(file.bytes) * cut)
        let firstMax = Mutex<Int64>(0)
        let started = ContinuousClock.now
        let finished = Mutex(false)
        let first = Task {
            defer { finished.withLock { $0 = true } }
            try await transport.fetch(file, of: entry, to: partial) { bytes in
                firstMax.withLock { $0 = max($0, bytes) }
            }
        }
        while !first.isCancelled, !finished.withLock({ $0 }) {
            try await Task.sleep(for: .milliseconds(100))
            if firstMax.withLock({ $0 }) >= threshold { first.cancel() }
        }
        let firstResult = await first.result
        log("first fetch cancelled after \(ContinuousClock.now - started) at \(firstMax.withLock { $0 }) reported bytes; result: \(firstResult)")

        let cache = transport.cacheDirectory(for: entry)
        let leftBehind = Self.files(under: cache) + Self.files(under: FileManager.default.temporaryDirectory, prefix: "CFNetworkDownload")
        log("on disk after the interruption: \(leftBehind.isEmpty ? "nothing" : leftBehind.map { "\($0.0) \($0.1) bytes" }.joined(separator: ", "))")

        // Second fetch: the first progress value it reports is where it started from.
        let firstReport = Mutex<Int64?>(nil)
        let restarted = ContinuousClock.now
        try await transport.fetch(file, of: entry, to: partial) { bytes in
            firstReport.withLock { if $0 == nil, bytes > 0 { $0 = bytes } }
        }
        log("second fetch finished in \(ContinuousClock.now - restarted); first reported bytes \(firstReport.withLock { $0 } ?? 0)")

        let size = try #require(try FileManager.default.attributesOfItem(atPath: partial.path)[.size] as? NSNumber).int64Value
        let digest = try ModelInstaller.sha256(of: partial)
        log("result \(size) bytes, sha256 \(digest), catalog \(file.sha256): \(digest == file.sha256 ? "match" : "MISMATCH")")
        #expect(size == file.bytes)
        #expect(digest == file.sha256)
    }

    private func log(_ line: String) {
        print("HUB-RESUME: \(line)")
    }

    private static func files(under directory: URL, prefix: String? = nil) -> [(String, Int64)] {
        guard let enumerator = FileManager.default.enumerator(at: directory, includingPropertiesForKeys: [.fileSizeKey, .isRegularFileKey]) else { return [] }
        var found: [(String, Int64)] = []
        for case let url as URL in enumerator {
            if let prefix, !url.lastPathComponent.hasPrefix(prefix) { continue }
            guard let values = try? url.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey]), values.isRegularFile == true else { continue }
            found.append((url.path.replacingOccurrences(of: directory.path, with: ""), Int64(values.fileSize ?? 0)))
        }
        return found
    }
}

private extension Array where Element == String {
    func pairs() -> (String, String)? {
        count == 2 ? (self[0], self[1]) : nil
    }
}

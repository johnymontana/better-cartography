// Better Cartography — proprietary, see app/LICENSE.
import Darwin
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

/// Opt-in network check (#42 review, #541): interrupts a real Hugging Face download
/// through `HubTransport` part-way, fetches the file again and records where the second
/// fetch started. It never runs by default: set `CARTO_HUB_RESUME=<entry-id>/<file path>`
/// (through xcodebuild, `TEST_RUNNER_CARTO_HUB_RESUME=…`). It downloads into a temporary
/// store (`CARTO_HUB_RESUME_DIR`, default a fresh temporary directory), never the
/// user's. `CARTO_HUB_RESUME_CUT` is the fraction of the file after which the first
/// fetch is interrupted (default 0.25).
///
/// `CARTO_HUB_RESUME_PHASE` splits the run across processes (`CARTO_HUB_RESUME_DIR` is
/// then required):
///  - unset: both fetches in this process (a task cancel);
///  - `cut`: the first fetch only, leaving `<dir>/partial-<entry-id>-<path>` behind and
///    printing `kept <bytes>`. With `CARTO_HUB_RESUME_KILL=1` the test process kills
///    itself with SIGKILL at the cut instead of cancelling (xcodebuild then reports the
///    runner crashed; that is the point);
///  - `resume`: the second fetch only, from that file, in a new process.
/// Two xcodebuild invocations are a genuine process termination between the fetches.
/// Lines prefixed `HUB-RESUME:` are the evidence recorded in docs/m3/541-hub-resume.md.
@Suite struct HubResumeTests {
    static let target = ProcessInfo.processInfo.environment["CARTO_HUB_RESUME"]

    enum Phase: String { case both, cut, resume }

    @Test(.enabled(if: target != nil), .timeLimit(.minutes(60)))
    func anInterruptedHubDownloadResumesFromTheInterruptedOffsetAndVerifies() async throws {
        let target = try #require(Self.target)
        let environment = ProcessInfo.processInfo.environment
        let cut = Double(environment["CARTO_HUB_RESUME_CUT"] ?? "") ?? 0.25
        let phase = try #require(Phase(rawValue: environment["CARTO_HUB_RESUME_PHASE"] ?? "both"),
                                 "CARTO_HUB_RESUME_PHASE must be cut, resume or unset")
        let kill = environment["CARTO_HUB_RESUME_KILL"] == "1"
        let (entryID, path) = try #require(target.split(separator: "/", maxSplits: 1).map(String.init).pairs())
        let catalog = try ModelCatalog.shipped()
        let entry = try #require(catalog.entries.first { $0.id == entryID })
        let file = try #require(entry.files.first { $0.path == path })

        let temporary = try TemporaryDirectory()
        let given = environment["CARTO_HUB_RESUME_DIR"].map { URL(filePath: $0, directoryHint: .isDirectory) }
        if phase != .both { _ = try #require(given, "CARTO_HUB_RESUME_DIR is required with CARTO_HUB_RESUME_PHASE") }
        let root = given ?? temporary.url
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let store = LocalModelStore(rootDirectory: root)
        let responses = Mutex<[HubResponseObservation]>([])
        let transport = HubTransport(store: store) { response in
            responses.withLock { $0.append(response) }
            print("HUB-RESUME: response host \(response.host), HTTP \(response.status), request Range \(response.requestRange ?? "none"), Content-Range \(response.contentRange ?? "none")")
            fflush(stdout)
        }
        let partial = root.appending(path: "partial-\(entry.id)-\(file.path.replacingOccurrences(of: "/", with: "_"))")
        log("file \(entry.id)/\(file.path) at \(entry.commit), \(file.bytes) bytes, phase \(phase.rawValue), cut at \(Int(cut * 100)) %")

        if phase != .resume {
            try? FileManager.default.removeItem(at: partial)
            // First fetch: interrupt once the reported bytes pass the cut.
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
                guard firstMax.withLock({ $0 }) >= threshold else { continue }
                if kill {
                    log("killing the test process after \(ContinuousClock.now - started); kept \(Self.size(partial)) (at the kill; the resume phase logs what survived)")
                    Darwin.kill(getpid(), SIGKILL)
                }
                first.cancel()
            }
            let firstResult = await first.result
            let resultKind: String
            switch firstResult {
            case .success:
                resultKind = "completed"
                Issue.record("the first fetch completed instead of being cancelled")
            case .failure(let error):
                // Transport errors can contain signed CDN URLs. Keep the error type,
                // not its message, in the committed qualification evidence.
                resultKind = error is CancellationError ? "cancelled" : String(reflecting: type(of: error))
                #expect(error is CancellationError, "the first fetch must end from the deliberate cancellation")
            }
            log("first fetch ended after \(ContinuousClock.now - started) at \(firstMax.withLock { $0 }) reported bytes; result: \(resultKind)")
            log("kept \(Self.size(partial))")
            let leftBehind = Self.files(under: FileManager.default.temporaryDirectory, prefix: "CFNetworkDownload")
            log("URLSession temporary files: \(leftBehind.isEmpty ? "none" : leftBehind.map { "\($0.0) \($0.1) bytes" }.joined(separator: ", "))")
            if phase == .cut { return }
        }

        // Second fetch: the first progress value it reports is where it started from.
        let kept = Self.size(partial)
        if phase == .resume { log("kept \(kept) (found at the start of this process)") }
        #expect(kept > 0, "the interruption kept no bytes")
        let firstReport = Mutex<Int64?>(nil)
        let responsesBeforeResume = responses.withLock { $0.count }
        let restarted = ContinuousClock.now
        try await transport.fetch(file, of: entry, to: partial) { bytes in
            firstReport.withLock { if $0 == nil { $0 = bytes } }
        }
        let elapsed = ContinuousClock.now - restarted
        let size = Self.size(partial)
        let reported = firstReport.withLock { $0 } ?? -1
        let seconds = Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18
        let rate = seconds > 0 ? Double(size - kept) / seconds / 1e6 : 0
        log("second fetch finished in \(elapsed); second fetch first report \(reported); wrote \(size - kept) bytes (\(String(format: "%.1f", rate)) MB/s)")
        #expect(reported >= kept, "the second fetch restarted below the kept offset")
        #expect(size - kept == file.bytes - kept)
        let resumedResponse = try #require(responses.withLock { $0.dropFirst(responsesBeforeResume).last })
        #expect(resumedResponse.status == 206, "the CDN must serve only the remainder")
        #expect(resumedResponse.requestRange == "bytes=\(kept)-", "Range must survive every redirect")
        let range = try #require(resumedResponse.contentRange.flatMap(HubDownload.contentRange))
        #expect(range.start == kept)
        #expect(range.total == file.bytes)

        let digest = try ModelInstaller.sha256(of: partial)
        log("result \(size) bytes, sha256 \(digest), catalog \(file.sha256): \(digest == file.sha256 ? "match" : "MISMATCH")")
        #expect(size == file.bytes)
        #expect(digest == file.sha256)
        try? FileManager.default.removeItem(at: partial)
    }

    private func log(_ line: String) {
        print("HUB-RESUME: \(line)")
        fflush(stdout)
    }

    private static func size(_ url: URL) -> Int64 {
        ((try? FileManager.default.attributesOfItem(atPath: url.path)[.size]) as? NSNumber)?.int64Value ?? 0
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

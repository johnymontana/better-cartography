// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

/// `HubTransport` against `FakeHubProtocol` (#541): byte-level resume of a Hugging Face
/// file through the shipping transport and installer, with no network. Every test uses
/// its own commit, so the protocol's table entries never collide.
@Suite struct HubTransportTests {
    static let weights = "model.safetensors"

    /// A fixture at a commit no other test uses, served by `FakeHubProtocol`.
    private func fixture(_ behaviour: FakeHubProtocol.Behaviour) throws -> InstallFixture {
        let fixture = try InstallFixture(commit: Self.uniqueCommit())
        FakeHubProtocol.register(commit: fixture.entry.commit, root: fixture.source, behaviour: behaviour)
        return fixture
    }

    private func transport(_ store: LocalModelStore) -> HubTransport {
        HubTransport(store: store, configuration: FakeHubProtocol.configuration())
    }

    private static func uniqueCommit() -> String {
        let hex = (UUID().uuidString + UUID().uuidString).replacingOccurrences(of: "-", with: "").lowercased()
        return String(hex.prefix(40))
    }

    private func weightsFile(_ fixture: InstallFixture) throws -> CatalogFile {
        try #require(fixture.entry.files.first { $0.path == Self.weights })
    }

    private func requests(_ fixture: InstallFixture, path: String) -> [URLRequest] {
        FakeHubProtocol.requests(commit: fixture.entry.commit).filter { FakeHubProtocol.parse($0.url!)?.path == path }
    }

    @Test func requestsResolveThePinnedCommitWithoutCredentials() async throws {
        let fixture = try fixture(.honoursRange)
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        let events = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        #expect(events.last?.installedRecord?.source == .huggingFace, "\(events)")

        let sent = FakeHubProtocol.requests(commit: fixture.entry.commit)
        #expect(sent.map { $0.url?.absoluteString } == InstallFixture.paths.map {
            "https://huggingface.co/\(fixture.entry.repo)/resolve/\(fixture.entry.commit)/\($0)"
        })
        for request in sent {
            #expect(request.httpMethod == "GET")
            #expect(request.value(forHTTPHeaderField: "Authorization") == nil)
            #expect(request.value(forHTTPHeaderField: "Accept-Encoding") == "identity")
            #expect(request.value(forHTTPHeaderField: "Range") == nil, "nothing staged, so no Range")
        }
        #expect(HubTransport.resolveURL(host: URL(string: HubTransport.host)!, repo: "org/name", commit: fixture.entry.commit,
                                        path: "templates/chat.jinja").absoluteString
            == "https://huggingface.co/org/name/resolve/\(fixture.entry.commit)/templates/chat.jinja")
    }

    /// The second install runs through a brand-new store, transport and installer over
    /// the same directory, with nothing carried in memory: the in-process stand-in for a
    /// process killed mid-download. The genuine two-process run is `HubResumeTests` with
    /// `CARTO_HUB_RESUME_PHASE=cut`, then `resume`.
    @Test func aCutDownloadResumesFromTheStagedOffsetInAFreshInstallerAsIfTheProcessHadBeenKilled() async throws {
        let cut: Int64 = 1 << 20
        let fixture = try fixture(.cutAfter(cut))
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        let weights = try weightsFile(fixture)

        let first = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        guard case .transport(let message) = try #require(first.last?.failure, "\(first)") else {
            Issue.record("expected a transport failure, got \(String(describing: first.last))")
            return
        }
        #expect(message.contains("huggingface.co"), "the message names the URL: \(message)")
        let partial = fixture.staging.appending(path: Self.weights + ".partial")
        #expect(InstallFixture.size(partial) == cut, "\(InstallFixture.size(partial)) \(first)")
        #expect(!fixture.exists(fixture.repoDirectory), "nothing live before every file verifies")

        // Process "restart": nothing but the directory survives.
        FakeHubProtocol.register(commit: fixture.entry.commit, root: fixture.source, behaviour: .honoursRange)
        let requestsBefore = FakeHubProtocol.requests(commit: fixture.entry.commit).count
        let servedBefore = FakeHubProtocol.bytesServed(commit: fixture.entry.commit)
        let store = LocalModelStore(rootDirectory: fixture.store.rootDirectory)
        let installer = ModelInstaller(store: store, transport: transport(store), availableBytes: { _ in .max })
        let second = await InstallFixture.events(installer.install(fixture.entry, consent: fixture.consent))
        #expect(second.last?.installedRecord != nil, "\(second)")

        let sent = Array(FakeHubProtocol.requests(commit: fixture.entry.commit).dropFirst(requestsBefore))
        #expect(sent.compactMap { $0.url.flatMap(FakeHubProtocol.parse)?.path } == [Self.weights, "README.md"])
        #expect(sent.first?.value(forHTTPHeaderField: "Range") == "bytes=\(cut)-")
        #expect(sent.last?.value(forHTTPHeaderField: "Range") == nil)
        let readme = try #require(fixture.entry.files.first { $0.path == "README.md" })
        #expect(FakeHubProtocol.bytesServed(commit: fixture.entry.commit) - servedBefore == weights.bytes - cut + readme.bytes,
                "only the remainder is transferred")
        // The first progress report of the resumed file starts at the cut.
        let resumed = second.compactMap { event -> Int64? in
            if case .downloading(let file, let done, _, _, _) = event, file == Self.weights { done } else { nil }
        }
        #expect(resumed.first == cut)
        guard case .verified(let record) = store.installState(for: fixture.entry) else {
            Issue.record("expected verified, got \(store.installState(for: fixture.entry))")
            return
        }
        #expect(record.source == .huggingFace)
    }

    @Test func aServerThatIgnoresRangeRestartsThePartialFromZero() async throws {
        let cut: Int64 = 1 << 20
        let fixture = try fixture(.cutAfter(cut))
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        let weights = try weightsFile(fixture)
        _ = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        let partial = fixture.staging.appending(path: Self.weights + ".partial")
        #expect(InstallFixture.size(partial) == cut)

        FakeHubProtocol.register(commit: fixture.entry.commit, root: fixture.source, behaviour: .ignoresRange)
        let servedBefore = FakeHubProtocol.bytesServed(commit: fixture.entry.commit)
        let reports = Locked<[Int64]>([])
        try await transport(fixture.store).fetch(weights, of: fixture.entry, to: partial) { bytes in
            reports.withLock { $0.append(bytes) }
        }
        #expect(FakeHubProtocol.bytesServed(commit: fixture.entry.commit) - servedBefore == weights.bytes)
        #expect(requests(fixture, path: Self.weights).last?.value(forHTTPHeaderField: "Range") == "bytes=\(cut)-", "it asked to resume")
        // The 200 reset the file's progress to zero, then counted up to the whole file.
        let reported = reports.withLock { $0 }
        #expect(reported.first == 0, "\(reported)")
        #expect(reported == reported.sorted(), "\(reported)")
        #expect(reported.last == weights.bytes)
        #expect(InstallFixture.size(partial) == weights.bytes)
        #expect(try ModelInstaller.sha256(of: partial) == weights.sha256)

        let second = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        #expect(second.last?.installedRecord != nil, "\(second)")
        #expect(fixture.store.installState(for: fixture.entry).isVerified)
    }

    /// The installer's progress coalescing passes the transport's reset to 0 through, so
    /// the UI does not freeze until the restart passes the old offset (#570 review).
    @Test func theInstallerReportsARestartFromZeroAtOnce() async throws {
        let cut: Int64 = 1 << 20
        let fixture = try fixture(.cutAfter(cut))
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        let weights = try weightsFile(fixture)
        _ = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))

        FakeHubProtocol.register(commit: fixture.entry.commit, root: fixture.source, behaviour: .ignoresRange)
        let events = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        #expect(events.last?.installedRecord != nil, "\(events)")
        let reported = events.compactMap { event -> Int64? in
            if case .downloading(let file, let done, _, _, _) = event, file == Self.weights { done } else { nil }
        }
        // The resume offset, then the restart (well inside one 4 MiB stride), then the end.
        // (The installer reports the finished size once more after the fetch returns.)
        #expect(Array(reported.prefix(3)) == [cut, 0, weights.bytes], "\(reported)")
        #expect(reported.dropFirst(2).allSatisfy { $0 == weights.bytes }, "\(reported)")
    }

    /// 416 (the server has fewer bytes than are staged): the transport writes nothing
    /// and the installer's size check reports the mismatch and deletes the partial.
    @Test func rangeNotSatisfiableEndsInASizeMismatchThatDeletesThePartial() async throws {
        let cut: Int64 = 1 << 20
        let fixture = try fixture(.cutAfter(cut))
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        let weights = try weightsFile(fixture)
        _ = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))

        FakeHubProtocol.register(commit: fixture.entry.commit, root: fixture.source, behaviour: .status(416))
        let events = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        #expect(events.last?.failure == .sizeMismatch(file: Self.weights, expected: weights.bytes, actual: cut), "\(events)")
        #expect(!fixture.exists(fixture.staging.appending(path: Self.weights + ".partial")))
        #expect(!fixture.exists(fixture.repoDirectory))
    }

    @Test func otherStatusesFailWithTheStatusAndURL() async throws {
        let fixture = try fixture(.status(404))
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        let events = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        let url = "https://huggingface.co/\(fixture.entry.repo)/resolve/\(fixture.entry.commit)/config.json"
        #expect(events.last?.failure == .transport("HTTP 404 for \(url)"), "\(events)")
    }

    /// A 206 whose total differs from the catalog's size: the file changed upstream, so
    /// nothing is appended to the staged bytes.
    @Test func aContentRangeTotalOtherThanTheCatalogSizeFailsBeforeAnyByteIsAppended() async throws {
        let cut: Int64 = 1 << 20
        let fixture = try fixture(.cutAfter(cut))
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        _ = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        let partial = fixture.staging.appending(path: Self.weights + ".partial")
        #expect(InstallFixture.size(partial) == cut)

        // Upstream now has a longer file at the same path.
        let source = fixture.source.appending(path: Self.weights)
        let handle = try FileHandle(forWritingTo: source)
        try handle.seekToEnd()
        try handle.write(contentsOf: Data(repeating: 7, count: 10))
        try handle.close()
        FakeHubProtocol.register(commit: fixture.entry.commit, root: fixture.source, behaviour: .honoursRange)

        let events = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        guard case .transport(let message) = try #require(events.last?.failure, "\(events)") else {
            Issue.record("expected a transport failure, got \(String(describing: events.last))")
            return
        }
        #expect(message.contains("Content-Range"), "\(message)")
        #expect(InstallFixture.size(partial) == cut, "nothing appended")
    }

    /// A 200 whose length differs from the catalog's size fails before the body is written
    /// and before a staged partial is truncated.
    @Test func aFullResponseOfTheWrongLengthFailsBeforeWriting() async throws {
        let fixture = try fixture(.honoursRange)
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        let config = fixture.source.appending(path: "config.json")
        let original = try Data(contentsOf: config)
        try Data(repeating: 1, count: 12).write(to: config)
        let events = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        guard case .transport(let message) = try #require(events.last?.failure, "\(events)") else {
            Issue.record("expected a transport failure, got \(String(describing: events.last))")
            return
        }
        #expect(message.contains("12"), "\(message)")
        #expect(InstallFixture.size(fixture.staging.appending(path: "config.json.partial")) == 0)

        // At a non-zero offset too: a server that ignores Range and sends a body of the
        // wrong size must not truncate the staged bytes before failing.
        let cut: Int64 = 1 << 20
        try original.write(to: config)
        FakeHubProtocol.register(commit: fixture.entry.commit, root: fixture.source, behaviour: .cutAfter(cut))
        _ = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        let partial = fixture.staging.appending(path: Self.weights + ".partial")
        #expect(InstallFixture.size(partial) == cut)
        let handle = try FileHandle(forWritingTo: fixture.source.appending(path: Self.weights))
        try handle.seekToEnd()
        try handle.write(contentsOf: Data(repeating: 7, count: 10))
        try handle.close()
        FakeHubProtocol.register(commit: fixture.entry.commit, root: fixture.source, behaviour: .ignoresRange)
        let resized = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        guard case .transport(let resizedMessage) = try #require(resized.last?.failure, "\(resized)") else {
            Issue.record("expected a transport failure, got \(String(describing: resized.last))")
            return
        }
        #expect(resizedMessage.contains("not the catalog's"), "\(resizedMessage)")
        #expect(InstallFixture.size(partial) == cut, "the staged bytes survive")
        #expect(requests(fixture, path: Self.weights).last?.value(forHTTPHeaderField: "Range") == "bytes=\(cut)-")
    }

    /// Hugging Face sends LFS and Xet files through a 302 to its CDN: the redirected
    /// request keeps the Range and the identity encoding and carries no Authorization.
    @Test func aRedirectToTheCDNKeepsTheRangeAndDropsAuthorization() async throws {
        let cut: Int64 = 1 << 20
        let fixture = try fixture(.cutAfter(cut))
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        let weights = try weightsFile(fixture)
        _ = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        let partial = fixture.staging.appending(path: Self.weights + ".partial")
        #expect(InstallFixture.size(partial) == cut)

        FakeHubProtocol.register(commit: fixture.entry.commit, root: fixture.source, behaviour: .redirectsToCDN(scheme: "https"))
        let before = FakeHubProtocol.requests(commit: fixture.entry.commit).count
        let servedBefore = FakeHubProtocol.bytesServed(commit: fixture.entry.commit)
        let observations = Mutex<[HubResponseObservation]>([])
        let observed = HubTransport(store: fixture.store, configuration: FakeHubProtocol.configuration()) { response in
            observations.withLock { $0.append(response) }
        }
        let events = await InstallFixture.events(fixture.installer(observed).install(fixture.entry, consent: fixture.consent))
        #expect(events.last?.installedRecord != nil, "\(events)")

        let sent = Array(FakeHubProtocol.requests(commit: fixture.entry.commit).dropFirst(before))
            .filter { FakeHubProtocol.parse($0.url!)?.path == Self.weights }
        #expect(sent.map { $0.url?.host() } == ["huggingface.co", FakeHubProtocol.cdnHost], "\(sent)")
        for request in sent {
            #expect(request.value(forHTTPHeaderField: "Range") == "bytes=\(cut)-")
            #expect(request.value(forHTTPHeaderField: "Accept-Encoding") == "identity")
            #expect(request.value(forHTTPHeaderField: "Authorization") == nil)
        }
        let readme = try #require(fixture.entry.files.first { $0.path == "README.md" })
        #expect(FakeHubProtocol.bytesServed(commit: fixture.entry.commit) - servedBefore == weights.bytes - cut + readme.bytes)
        let resumed = try #require(observations.withLock { $0.first { $0.requestRange != nil } })
        #expect(resumed.host == FakeHubProtocol.cdnHost)
        #expect(resumed.status == 206)
        #expect(resumed.requestRange == "bytes=\(cut)-")
        #expect(resumed.contentRange.flatMap(HubDownload.contentRange)?.start == cut)
    }

    /// A redirect off HTTPS is refused, and the 302 fails the fetch with its URL.
    @Test func aRedirectToPlainHTTPIsRefused() async throws {
        let fixture = try fixture(.redirectsToCDN(scheme: "http"))
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        let events = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        let url = "https://huggingface.co/\(fixture.entry.repo)/resolve/\(fixture.entry.commit)/config.json"
        guard case .transport(let message) = try #require(events.last?.failure, "\(events)") else {
            Issue.record("expected a transport failure, got \(String(describing: events.last))")
            return
        }
        #expect(message.hasPrefix("HTTP 302 for \(url)"), "\(message)")
        #expect(message.contains("http://\(FakeHubProtocol.cdnHost)/"), "\(message)")
        #expect(InstallFixture.size(fixture.staging.appending(path: "config.json.partial")) == 0)
        #expect(FakeHubProtocol.requests(commit: fixture.entry.commit).allSatisfy { $0.url?.host() == "huggingface.co" })
    }

    /// The task can complete (cancelled) on the delegate queue before `start` stores the
    /// continuation: `start` must resume with that result, not wait forever (#570 review).
    @Test(.timeLimit(.minutes(1))) func aCompletionBeforeStartResumesTheFetch() async throws {
        let partial = FileManager.default.temporaryDirectory.appending(path: "hub-early-\(UUID().uuidString).partial")
        FileManager.default.createFile(atPath: partial.path, contents: nil)
        defer { try? FileManager.default.removeItem(at: partial) }
        let output = try FileHandle(forWritingTo: partial)
        defer { try? output.close() }
        let session = URLSession(configuration: FakeHubProtocol.configuration())
        let request = URLRequest(url: URL(string: "https://huggingface.co/org/name/resolve/\(Self.uniqueCommit())/x")!)
        let download = HubDownload(output: output, offset: 0, expected: 1, request: request, progress: { _ in })
        let task = session.dataTask(with: request)
        task.delegate = download
        task.cancel()
        download.urlSession(session, task: task, didCompleteWithError: URLError(.cancelled))
        await #expect(throws: CancellationError.self) {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                download.start(task, continuation: continuation)
            }
        }
    }

    /// Cancelling right after the fetch starts, before the first request is served, ends
    /// it with CancellationError every time (the race the test above pins down).
    @Test(.timeLimit(.minutes(1))) func cancellingBeforeTheFirstRequestIsServedNeverHangs() async throws {
        let fixture = try fixture(.stallAfter(0))
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        let weights = try weightsFile(fixture)
        let partial = fixture.staging.appending(path: Self.weights + ".partial")
        try FileManager.default.createDirectory(at: fixture.staging, withIntermediateDirectories: true)
        let transport = transport(fixture.store)
        let entry = fixture.entry
        for attempt in 0 ..< 50 {
            let fetch = Task { try await transport.fetch(weights, of: entry, to: partial) { _ in } }
            // Vary where the cancel lands: before the fetch runs, during its setup, or
            // once the request is in flight.
            for _ in 0 ..< attempt % 6 { await Task.yield() }
            fetch.cancel()
            await #expect(throws: CancellationError.self) { try await fetch.value }
        }
        let handle = fixture.installer(transport).install(fixture.entry, consent: fixture.consent)
        handle.cancel()
        let events = await InstallFixture.events(handle)
        #expect(events.last.map { if case .cancelled = $0 { true } else { false } } == true, "\(events)")
    }

    @Test func cancellingMidFileKeepsThePartialForAResume() async throws {
        let stall: Int64 = 1 << 20
        let fixture = try fixture(.stallAfter(stall))
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        let weights = try weightsFile(fixture)
        let handle = fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent)
        let partial = fixture.staging.appending(path: Self.weights + ".partial")
        let collected = Task { await InstallFixture.events(handle) }
        let deadline = ContinuousClock.now + .seconds(30)
        while InstallFixture.size(partial) < stall, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        handle.cancel()
        let events = await collected.value

        let small = fixture.entry.files.prefix(3).reduce(Int64(0)) { $0 + $1.bytes }
        #expect(events.last == .cancelled(partialBytesKept: small + stall), "\(events)")
        #expect(InstallFixture.size(partial) == stall)

        // And it resumes from there.
        FakeHubProtocol.register(commit: fixture.entry.commit, root: fixture.source, behaviour: .honoursRange)
        let second = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        #expect(second.last?.installedRecord != nil, "\(second)")
        #expect(requests(fixture, path: Self.weights).last?.value(forHTTPHeaderField: "Range") == "bytes=\(stall)-")
        #expect(weights.bytes > stall)
    }

    @Test func discardRemovesTheLegacyHubCache() throws {
        let fixture = try InstallFixture(commit: Self.uniqueCommit())
        let transport = transport(fixture.store)
        let legacy = transport.cacheDirectory(for: fixture.entry)
        let blob = legacy.appending(path: "models--test-org--fake-model-4bit/blobs/abc.incomplete")
        try FileManager.default.createDirectory(at: blob.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 1, count: 100).write(to: blob)
        #expect(fixture.store.stagedBytes(repo: fixture.entry.repo, commit: fixture.entry.commit) == 100)
        transport.discard(try weightsFile(fixture), of: fixture.entry)
        #expect(!fixture.exists(legacy))
        #expect(fixture.store.stagedBytes(repo: fixture.entry.repo, commit: fixture.entry.commit) == 0)
    }
}

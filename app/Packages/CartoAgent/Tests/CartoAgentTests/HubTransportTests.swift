// Better Cartography — proprietary, see app/LICENSE.
import Foundation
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

    /// A 200 whose length differs from the catalog's size fails before the body is written.
    @Test func aFullResponseOfTheWrongLengthFailsBeforeWriting() async throws {
        let fixture = try fixture(.honoursRange)
        defer { FakeHubProtocol.unregister(commit: fixture.entry.commit) }
        try Data(repeating: 1, count: 12).write(to: fixture.source.appending(path: "config.json"))
        let events = await InstallFixture.events(fixture.installer(transport(fixture.store)).install(fixture.entry, consent: fixture.consent))
        guard case .transport(let message) = try #require(events.last?.failure, "\(events)") else {
            Issue.record("expected a transport failure, got \(String(describing: events.last))")
            return
        }
        #expect(message.contains("12"), "\(message)")
        #expect(InstallFixture.size(fixture.staging.appending(path: "config.json.partial")) == 0)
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

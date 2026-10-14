// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

/// Infrastructure tests of the verified installer (#42) with `FakeTransport`: no
/// network, no Metal, no real model. They prove the store's guarantees, not a model.
struct ModelInstallerTests {
    @Test func aCompleteInstallGoesLiveWithItsRecordAndRef() async throws {
        let fixture = try InstallFixture()
        let transport = fixture.transport()
        let events = await InstallFixture.events(fixture.installer(transport).install(fixture.entry, consent: fixture.consent))

        let record = try #require(events.last?.installedRecord, "\(events)")
        #expect(events.first == .queued)
        #expect(events.contains(.installing))
        #expect(record.commit == InstallFixture.commitA)
        #expect(record.files == fixture.entry.files)
        #expect(record.source == .huggingFace)
        #expect(record.timings.downloadMs != nil)
        #expect(transport.calls == InstallFixture.paths)
        #expect(fixture.store.installRecord(repo: InstallFixture.repo, commit: InstallFixture.commitA) == record)
        #expect(fixture.store.resolveRef(repo: InstallFixture.repo) == InstallFixture.commitA)
        #expect(fixture.store.installState(for: fixture.entry) == .verified(record))
        // Relative symlinks into blobs/, nested paths included, with the source bytes.
        for file in fixture.entry.files {
            let link = fixture.snapshot.appending(path: file.path)
            let target = try FileManager.default.destinationOfSymbolicLink(atPath: link.path)
            #expect(target.hasSuffix("blobs/" + file.sha256))
            #expect(!target.hasPrefix("/"))
            #expect(try Data(contentsOf: link) == Data(contentsOf: fixture.source.appending(path: file.path)))
        }
        // Staging is gone; inference reads the snapshot.
        #expect(!fixture.exists(fixture.staging))
        let installed = try fixture.store.installedSnapshot(for: fixture.entry.reference)
        #expect(installed.commit == InstallFixture.commitA)
    }

    @Test func anInterruptedDownloadLeavesTheStoreUnchangedAndResumes() async throws {
        let fixture = try InstallFixture()
        let cut: Int64 = 1 << 20
        let transport = fixture.transport(.init(failAfterBytes: ["model.safetensors": cut]))
        let installer = fixture.installer(transport)
        let first = await InstallFixture.events(installer.install(fixture.entry, consent: fixture.consent))

        guard case .transport = try #require(first.last?.failure, "\(first)") else {
            Issue.record("expected a transport failure, got \(String(describing: first.last))")
            return
        }
        #expect(!fixture.exists(fixture.repoDirectory), "nothing live before every file verifies")
        #expect(throws: ProviderError.self) { try fixture.store.installedSnapshot(for: fixture.entry.reference) }
        let partial = fixture.staging.appending(path: "model.safetensors.partial")
        #expect(InstallFixture.size(partial) == cut)
        let staged = fixture.entry.files.prefix(3).reduce(Int64(0)) { $0 + $1.bytes } + cut
        #expect(fixture.store.installState(for: fixture.entry) == .installing(InstallProgress(bytesDone: staged, bytesTotal: fixture.entry.totalBytes)))

        // The second attempt fetches only the weights (from the kept partial) and README.md.
        transport.setPlan(.init())
        let callsBefore = transport.calls.count
        let writtenBefore = transport.bytesWritten
        let second = await InstallFixture.events(installer.install(fixture.entry, consent: fixture.consent))
        #expect(second.last?.installedRecord != nil, "\(second)")
        #expect(Array(transport.calls.dropFirst(callsBefore)) == ["model.safetensors", "README.md"])
        let weights = try #require(fixture.entry.files.first { $0.path == "model.safetensors" })
        let readme = try #require(fixture.entry.files.first { $0.path == "README.md" })
        #expect(transport.bytesWritten - writtenBefore == weights.bytes - cut + readme.bytes)
        #expect(fixture.store.installState(for: fixture.entry).isVerified)
    }

    @Test func corruptBytesFailVerificationAndNothingGoesLive() async throws {
        let fixture = try InstallFixture()
        let transport = fixture.transport(.init(corrupt: ["model.safetensors"]))
        let events = await InstallFixture.events(fixture.installer(transport).install(fixture.entry, consent: fixture.consent))

        let weights = try #require(fixture.entry.files.first { $0.path == "model.safetensors" })
        guard case .hashMismatch(let file, let expected, let actual) = try #require(events.last?.failure, "\(events)") else {
            Issue.record("expected a hash mismatch, got \(String(describing: events.last))")
            return
        }
        #expect(file == "model.safetensors")
        #expect(expected == weights.sha256)
        #expect(actual != weights.sha256)
        #expect(!events.contains(.installing))
        #expect(!fixture.exists(fixture.repoDirectory.appending(path: "snapshots")))
        // Only the bad partial is deleted; the verified ones stay staged.
        #expect(!fixture.exists(fixture.staging.appending(path: "model.safetensors.partial")))
        #expect(fixture.exists(fixture.staging.appending(path: "config.json.partial")))
    }

    @Test func aCorruptFileInTheTransportsCacheIsDiscardedSoTheRetrySucceeds() async throws {
        let fixture = try InstallFixture()
        // Like HubTransport's `.hub`: the first fetch caches what it wrote (corrupt), and
        // a later fetch of a cached file replays it without the network.
        let transport = fixture.transport(.init(corrupt: ["model.safetensors"], caches: true))
        let installer = fixture.installer(transport)
        let first = await InstallFixture.events(installer.install(fixture.entry, consent: fixture.consent))
        guard case .hashMismatch(let file, _, _) = try #require(first.last?.failure, "\(first)") else {
            Issue.record("expected a hash mismatch, got \(String(describing: first.last))")
            return
        }
        #expect(file == "model.safetensors")
        #expect(transport.discarded == ["model.safetensors"])
        #expect(!fixture.exists(transport.cacheDirectory.appending(path: "model.safetensors")))
        #expect(fixture.exists(transport.cacheDirectory.appending(path: "config.json")), "good files stay cached")

        // The source is good now; without the discard the cache would replay the bad bytes.
        transport.setPlan(.init(caches: true))
        let second = await InstallFixture.events(installer.install(fixture.entry, consent: fixture.consent))
        #expect(second.last?.installedRecord != nil, "\(second)")
        #expect(fixture.store.installState(for: fixture.entry).isVerified)
    }

    @Test func installErrorsReadAsActionableMessages() {
        let disk = InstallError.insufficientDisk(needed: 3_000_000_000, available: 1_800_000_000)
        #expect(disk.localizedDescription.hasPrefix("Not enough disk space: free 1.2 GB more"), "\(disk.localizedDescription)")
        let corrupt = InstallError.hashMismatch(file: "model.safetensors", expected: "a", actual: "b")
        #expect(corrupt.localizedDescription.contains("model.safetensors is corrupt"))
        #expect(corrupt.localizedDescription.contains("install again"))
        #expect(InstallError.busy(entryID: "x").localizedDescription.contains("x is already being installed, verified or removed"))
    }

    @Test func insufficientDiskFailsBeforeAnyFetch() async throws {
        let fixture = try InstallFixture()
        let transport = fixture.transport()
        let events = await InstallFixture.events(fixture.installer(transport, available: 1024).install(fixture.entry, consent: fixture.consent))

        let needed = fixture.entry.totalBytes + Int64((Double(fixture.entry.totalBytes) * ModelInstaller.diskMargin).rounded(.up))
        #expect(events.last?.failure == .insufficientDisk(needed: needed, available: 1024))
        #expect(transport.calls.isEmpty)
        #expect(!fixture.exists(fixture.repoDirectory))
    }

    @Test func cancellingKeepsStagingAndLeavesTheStoreUnchanged() async throws {
        let fixture = try InstallFixture()
        let transport = fixture.transport(.init(delay: .milliseconds(300)))
        let handle = fixture.installer(transport).install(fixture.entry, consent: fixture.consent)
        var events: [InstallEvent] = []
        for await event in handle.events {
            events.append(event)
            if case .downloading(let file, _, _, _, _) = event, file == "tokenizer.json" { handle.cancel() }
        }
        guard case .cancelled(let kept) = try #require(events.last) else {
            Issue.record("expected cancelled, got \(String(describing: events.last))")
            return
        }
        #expect(kept > 0)
        #expect(fixture.exists(fixture.staging.appending(path: "config.json.partial")))
        #expect(!fixture.exists(fixture.repoDirectory))
        #expect(transport.calls.count < InstallFixture.paths.count)
    }

    @Test func anUpdateKeepsTheOldVerifiedSnapshotLiveUntilTheNewOneVerifies() async throws {
        let old = try InstallFixture()
        let oldRecord = try #require(await InstallFixture.events(old.installer(old.transport()).install(old.entry, consent: old.consent)).last?.installedRecord)
        let new = try InstallFixture(commit: InstallFixture.commitB, seed: 9, sharing: old)

        // A failed update changes nothing live.
        let failing = new.transport(.init(corrupt: ["model.safetensors"]))
        let failed = await InstallFixture.events(new.installer(failing).install(new.entry, consent: new.consent))
        #expect(failed.last?.failure != nil)
        #expect(old.store.resolveRef(repo: InstallFixture.repo) == InstallFixture.commitA)
        #expect(old.store.installState(for: old.entry) == .verified(oldRecord))
        #expect(!new.exists(new.snapshot))

        // A verified update goes live; the old commit stays installed and verified.
        let transport = new.transport()
        let newRecord = try #require(await InstallFixture.events(new.installer(transport).install(new.entry, consent: new.consent)).last?.installedRecord)
        #expect(old.store.resolveRef(repo: InstallFixture.repo) == InstallFixture.commitB)
        #expect(new.store.installState(for: new.entry) == .verified(newRecord))
        #expect(old.store.installState(for: old.entry) == .verified(oldRecord))
        #expect(try old.store.installedSnapshot(for: old.entry.reference).commit == InstallFixture.commitA)
        // The small files share blobs with the old commit: cloned from the store, not fetched.
        #expect(transport.calls == ["model.safetensors"])
    }

    @Test func aMismatchedConsentIsRefused() async throws {
        let fixture = try InstallFixture()
        let transport = fixture.transport()
        var consent = fixture.consent
        consent.totalBytes += 1
        let events = await InstallFixture.events(fixture.installer(transport).install(fixture.entry, consent: consent))
        #expect(events.last?.failure == .consentMismatch)
        #expect(transport.calls.isEmpty)

        var other = fixture.consent
        other.commit = InstallFixture.commitB
        let again = await InstallFixture.events(fixture.installer(transport).install(fixture.entry, consent: other))
        #expect(again.last?.failure == .consentMismatch)
        #expect(!fixture.exists(fixture.staging))
    }

    @Test func reinstallingAnUnverifiedSnapshotVerifiesItWithoutFetching() async throws {
        let fixture = try InstallFixture()
        _ = await InstallFixture.events(fixture.installer(fixture.transport()).install(fixture.entry, consent: fixture.consent))
        try fixture.store.removeInstallRecord(repo: InstallFixture.repo, commit: InstallFixture.commitA)
        guard case .installedUnverified = fixture.store.installState(for: fixture.entry) else {
            Issue.record("expected installedUnverified")
            return
        }
        let transport = fixture.transport()
        let events = await InstallFixture.events(fixture.installer(transport).install(fixture.entry, consent: fixture.consent))
        #expect(events.last?.installedRecord?.timings.downloadMs == nil)
        #expect(transport.calls.isEmpty)
        #expect(fixture.store.installState(for: fixture.entry).isVerified)
    }

    @Test func aSecondInstallOfTheSameEntryIsRefusedWhileOneRuns() async throws {
        let fixture = try InstallFixture()
        let installer = fixture.installer(fixture.transport(.init(delay: .milliseconds(200))))
        let first = installer.install(fixture.entry, consent: fixture.consent)
        let second = await InstallFixture.events(installer.install(fixture.entry, consent: fixture.consent))
        #expect(second.last?.failure == .busy(entryID: fixture.entry.id))
        #expect(installer.progress(entryID: fixture.entry.id) != nil)
        #expect(await InstallFixture.events(first).last?.installedRecord != nil)
        #expect(installer.progress(entryID: fixture.entry.id) == nil)
    }
}

extension InstallFixture {
    static func size(_ url: URL) -> Int64 {
        ((try? FileManager.default.attributesOfItem(atPath: url.path)[.size]) as? NSNumber)?.int64Value ?? 0
    }
}

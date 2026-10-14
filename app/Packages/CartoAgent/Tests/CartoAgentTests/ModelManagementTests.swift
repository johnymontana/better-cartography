// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

/// `ModelManagement` (#42) over fake models: profile rules, removal of the active
/// model, verification and offline-bundle import. No network, no Metal.
struct ModelManagementTests {
    struct Setup {
        let text: InstallFixture
        let vision: InstallFixture
        let catalog: ModelCatalog
        let management: ModelManagement
        let unloaded: Locked<[ModelReference]>

        init(available: Int64 = .max) throws {
            text = try InstallFixture()
            vision = try InstallFixture(repo: "test-org/fake-vision-4bit", id: "fake-vision-4bit", role: .vision, seed: 5, sharing: text)
            let pair = ModelProfile(id: "fake-pair", name: "Fake pair", text: text.entry.reference, vision: vision.entry.reference)
            let systemOnly = ModelProfile(id: "system-only", name: "System", text: ModelProfile.system, vision: nil)
            catalog = ModelCatalog(pinnedAt: "2026-10-13", entries: [text.entry, vision.entry], profiles: [pair, systemOnly])
            let unloaded = Locked<[ModelReference]>([])
            self.unloaded = unloaded
            // One transport serving both fixtures' files by path is not possible (same
            // names), so the installer's transport routes by repo.
            let transport = RoutingTransport(routes: [text.entry.repo: text.transport(), vision.entry.repo: vision.transport()])
            management = ModelManagement(store: text.store, catalog: catalog,
                                         installer: ModelInstaller(store: text.store, transport: transport, availableBytes: { _ in available }),
                                         unload: { reference in unloaded.withLock { $0.append(reference) } })
        }

        func installAll() async throws {
            for fixture in [text, vision] {
                let handle = try await management.install(entryID: fixture.entry.id, consent: fixture.consent)
                let events = await InstallFixture.events(handle)
                #expect(events.last?.installedRecord != nil, "\(events)")
            }
        }
    }

    @Test func theCatalogIsValidAndListedAsMissing() async throws {
        let setup = try Setup()
        #expect(setup.catalog.validate().isEmpty)
        let list = await setup.management.list()
        #expect(list.map(\.entry.id) == ["fake-model-4bit", "fake-vision-4bit"])
        #expect(list.allSatisfy { $0.state == .missing })
    }

    @Test func selectingAProfileRefusesUnverifiedModels() async throws {
        let setup = try Setup()
        await #expect(throws: ModelManagement.ProfileError.notVerified(repo: setup.text.entry.repo)) {
            try await setup.management.setProfile(id: "fake-pair")
        }
        await #expect(throws: ModelManagement.ProfileError.unknownProfile("nope")) {
            try await setup.management.setProfile(id: "nope")
        }
        // Apple's system model needs no install.
        #expect(try await setup.management.setProfile(id: "system-only").text == ModelProfile.system)

        try await setup.installAll()
        // An unverified snapshot (record withdrawn) is still refused.
        try setup.text.store.removeInstallRecord(repo: setup.text.entry.repo, commit: setup.text.entry.commit)
        await #expect(throws: ModelManagement.ProfileError.notVerified(repo: setup.text.entry.repo)) {
            try await setup.management.setProfile(id: "fake-pair")
        }
        _ = try await setup.management.verify(entryID: setup.text.entry.id)
        let profile = try await setup.management.setProfile(id: "fake-pair")
        #expect(await setup.management.profile() == profile)
        #expect(try ProfileStore(url: setup.text.store.profileURL).load() == profile)
    }

    @Test func removingTheActiveModelUnloadsItAndKeepsTheProfile() async throws {
        let setup = try Setup()
        try await setup.installAll()
        try await setup.management.setProfile(id: "fake-pair")
        let profileBytes = try Data(contentsOf: setup.text.store.profileURL)

        let impact = try await setup.management.deletionImpact(entryID: setup.text.entry.id)
        #expect(impact.affectsActiveProfile)
        #expect(impact.bytesReclaimed > 0)
        var wrong = impact
        wrong.affectsActiveProfile = false
        await #expect(throws: InstallError.consentMismatch) {
            try await setup.management.remove(entryID: setup.text.entry.id, consent: wrong)
        }
        #expect(setup.unloaded.withLock { $0 }.isEmpty)

        try await setup.management.remove(entryID: setup.text.entry.id, consent: impact)
        #expect(setup.unloaded.withLock { $0 } == [setup.text.entry.reference])
        #expect(try Data(contentsOf: setup.text.store.profileURL) == profileBytes, "the profile is left as it was")
        let states = await setup.management.list().map(\.state)
        #expect(states.first == .missing)
        #expect(states.last?.isVerified == true, "the other model is untouched")
        #expect(!setup.text.exists(setup.text.repoDirectory))
        // The vision model's blobs are intact.
        #expect(try setup.vision.store.installedSnapshot(for: setup.vision.entry.reference).commit == setup.vision.entry.commit)
    }

    @Test func verificationReportsACorruptFileAndWithdrawsTheRecordWithoutDeleting() async throws {
        let setup = try Setup()
        try await setup.installAll()
        let weights = setup.text.snapshot.appending(path: "model.safetensors").resolvingSymlinksInPath()
        let handle = try FileHandle(forWritingTo: weights)
        try handle.write(contentsOf: Data([0xFF, 0xFF]))
        try handle.close()

        let report = try await setup.management.verify(entryID: setup.text.entry.id)
        #expect(!report.allOK)
        #expect(report.files.filter { !$0.ok }.map(\.path) == ["model.safetensors"])
        #expect(setup.text.exists(weights), "verification never deletes model files")
        guard case .installedUnverified = setup.text.store.installState(for: setup.text.entry) else {
            Issue.record("expected installedUnverified after a failed verification")
            return
        }
        // Reinstalling repairs it: only the bad file is fetched.
        let events = await InstallFixture.events(try await setup.management.install(entryID: setup.text.entry.id, consent: setup.text.consent))
        #expect(events.last?.installedRecord != nil, "\(events)")
        #expect(try await setup.management.verify(entryID: setup.text.entry.id).allOK)
    }

    @Test func anInstallWithAnotherEntrysConsentIsRefused() async throws {
        let setup = try Setup()
        await #expect(throws: InstallError.consentMismatch) {
            try await setup.management.install(entryID: setup.text.entry.id, consent: setup.vision.consent)
        }
        await #expect(throws: InstallError.notInCatalog("nope")) {
            try await setup.management.install(entryID: "nope", consent: setup.text.consent)
        }
    }

    // MARK: - Offline bundles

    /// `<dir>/model-bundle.json` + `<dir>/models--<org>--<name>/<commit>/<files>`.
    static func makeBundle(for fixture: InstallFixture, manifestFiles: [CatalogFile]? = nil) throws -> URL {
        let bundle = fixture.directory.url.appending(path: "bundle-\(UUID().uuidString)", directoryHint: .isDirectory)
        let root = DirectoryTransport.entryDirectory(in: bundle, repo: fixture.entry.repo, commit: fixture.entry.commit)
        for file in fixture.entry.files {
            let url = root.appending(path: file.path)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: fixture.source.appending(path: file.path), to: url)
        }
        var manifest = OfflineBundleImporter.manifest(for: [fixture.entry], catalogPinnedAt: "2026-10-13")
        if let manifestFiles { manifest.entries[0].files = manifestFiles }
        try ModelCatalog.encoder().encode(manifest).write(to: bundle.appending(path: OfflineBundleImporter.manifestName))
        return bundle
    }

    @Test func aGoodOfflineBundleInstallsVerified() async throws {
        let setup = try Setup()
        let bundle = try Self.makeBundle(for: setup.text)
        let handle = try await setup.management.importBundle(at: bundle, consent: setup.text.consent)
        let events = await InstallFixture.events(handle)
        let record = try #require(events.last?.installedRecord, "\(events)")
        #expect(record.source == .offlineBundle(path: bundle.path))
        #expect(setup.text.store.installState(for: setup.text.entry) == .verified(record))
    }

    @Test func aTamperedOfflineBundleFileIsRefused() async throws {
        let setup = try Setup()
        let bundle = try Self.makeBundle(for: setup.text)
        let weights = DirectoryTransport.entryDirectory(in: bundle, repo: setup.text.entry.repo, commit: setup.text.entry.commit)
            .appending(path: "model.safetensors")
        var data = try Data(contentsOf: weights)
        data[100] ^= 0x01
        try data.write(to: weights)

        let events = await InstallFixture.events(try await setup.management.importBundle(at: bundle, consent: setup.text.consent))
        guard case .hashMismatch(let file, _, _) = try #require(events.last?.failure, "\(events)") else {
            Issue.record("expected a hash mismatch, got \(String(describing: events.last))")
            return
        }
        #expect(file == "model.safetensors")
        #expect(!setup.text.exists(setup.text.snapshot))
    }

    @Test func aBundleWhoseManifestDiffersFromTheCatalogIsRefusedBeforeCopying() async throws {
        let setup = try Setup()
        var files = setup.text.entry.files
        files[0].sha256 = String(repeating: "0", count: 64)
        let bundle = try Self.makeBundle(for: setup.text, manifestFiles: files)
        await #expect(throws: InstallError.bundleMismatch(file: files[0].path)) {
            try await setup.management.importBundle(at: bundle, consent: setup.text.consent)
        }
        let missing = setup.text.directory.url.appending(path: "no-bundle")
        await #expect(throws: InstallError.bundleMismatch(file: OfflineBundleImporter.manifestName)) {
            try await setup.management.importBundle(at: missing, consent: setup.text.consent)
        }
        #expect(!setup.text.exists(setup.text.staging))
    }
}

/// Serves each repo from its own fake transport.
struct RoutingTransport: ModelTransport {
    let routes: [String: FakeTransport]
    var source: InstallRecord.Source { .huggingFace }

    func fetch(_ file: CatalogFile, of entry: ModelCatalog.Entry, to partial: URL, progress: @Sendable (Int64) -> Void) async throws {
        guard let transport = routes[entry.repo] else { throw CocoaError(.fileNoSuchFile) }
        try await transport.fetch(file, of: entry, to: partial, progress: progress)
    }
}

struct ProfileStoreTests {
    @Test func aMissingFileLoadsNil() throws {
        let directory = try TemporaryDirectory()
        #expect(try ProfileStore(url: directory.url.appending(path: "profile.json")).load() == nil)
    }

    @Test func saveIsAtomicAndRoundTrips() throws {
        let directory = try TemporaryDirectory()
        let url = directory.url.appending(path: "Models/profile.json")
        let store = ProfileStore(url: url)
        let first = ModelProfile(id: "a", name: "A", text: ModelProfile.system, vision: nil)
        let second = ModelProfile(id: "b", name: "B", text: ModelReference(kind: .mlx, repo: "o/m", revision: String(repeating: "c", count: 40)),
                                  vision: ModelReference(kind: .mlx, repo: "o/v", revision: String(repeating: "d", count: 40)))
        try store.save(first)
        #expect(try store.load() == first)
        try store.save(second)
        #expect(try store.load() == second)
        // No temporary file is left next to it.
        #expect(try FileManager.default.contentsOfDirectory(atPath: url.deletingLastPathComponent().path) == ["profile.json"])
        let text = try String(contentsOf: url, encoding: .utf8)
        #expect(text.contains("\"recommended\""))
    }
}

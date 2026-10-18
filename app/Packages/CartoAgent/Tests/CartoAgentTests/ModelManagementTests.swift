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
        let transport: RoutingTransport

        /// - Parameter onUnload: runs inside `unload`, with the management actor, so a
        ///   test can reach the actor while `remove` is suspended.
        /// - Parameter gate: when set, every install waits in its free-space check until
        ///   the gate reads true, so a test can hold installs running deterministically.
        /// - Parameter hashGate: when set, `verify`'s hashing of a file under the text
        ///   model's repository counts itself in `hashEntered` and waits until the gate
        ///   reads true, so a test can hold a verification running.
        init(available: Int64 = .max, gate: Locked<Bool>? = nil,
             hashGate: Locked<Bool>? = nil, hashEntered: Locked<Int>? = nil,
             onUnload: (@Sendable (ModelManagement, ModelReference) async -> Void)? = nil) throws {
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
            self.transport = transport
            let availableBytes: @Sendable (URL) throws -> Int64 = { _ in
                while let gate, !gate.withLock({ $0 }) { Thread.sleep(forTimeInterval: 0.005) }
                return available
            }
            let heldRepo = text.repoDirectory.lastPathComponent
            let hashFile: @Sendable (URL) throws -> String = { url in
                if let hashGate, url.path.contains(heldRepo) {
                    hashEntered?.withLock { $0 += 1 }
                    while !hashGate.withLock({ $0 }) { Thread.sleep(forTimeInterval: 0.005) }
                }
                return try ModelInstaller.sha256(of: url)
            }
            let me = Locked<ModelManagement?>(nil)
            management = ModelManagement(store: text.store, catalog: catalog,
                                         installer: ModelInstaller(store: text.store, transport: transport, availableBytes: availableBytes),
                                         unload: { reference in
                                             unloaded.withLock { $0.append(reference) }
                                             if let onUnload, let management = me.withLock({ $0 }) { await onUnload(management, reference) }
                                         },
                                         hashFile: hashFile)
            me.withLock { $0 = management }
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
        // Re-verifying writes a record, but nobody established where the bytes came from.
        let reverified = try await setup.management.verify(entryID: setup.text.entry.id)
        #expect(reverified.record?.source == .unknown)
        // A record that exists keeps its source.
        #expect(try await setup.management.verify(entryID: setup.vision.entry.id).record?.source == .huggingFace)
        let profile = try await setup.management.setProfile(id: "fake-pair")
        #expect(await setup.management.profile() == profile)
        #expect(try ProfileStore(url: setup.text.store.profileURL).load() == profile)
    }

    /// #731: `profile.json` is a snapshot taken at selection. For the same pinned
    /// pairing the catalog's run limits win, whether the saved copy has none or older
    /// ones; a stored pairing the catalog no longer pins keeps its own.
    @Test func aStoredSelectionReadsTheCatalogRunLimitsForTheSamePairing() async throws {
        let text = try InstallFixture()
        let limits = AgentRunLimits(kvCacheBytes: 3_758_096_384, contextTokens: 32_768, reservedOutputTokens: 2048)
        let shipped = ModelProfile(id: "pair", name: "Pair", text: text.entry.reference, vision: nil, runLimits: limits)
        let catalog = ModelCatalog(pinnedAt: "2026-10-17", entries: [text.entry], profiles: [shipped])
        let management = ModelManagement(store: text.store, catalog: catalog,
            installer: ModelInstaller(store: text.store, transport: text.transport()), unload: { _ in })
        var legacy = shipped
        legacy.runLimits = nil
        try ProfileStore(url: text.store.profileURL).save(legacy)
        #expect(await management.profile().runLimits == limits)
        #expect(try ProfileStore(url: text.store.profileURL).load()?.runLimits == nil, "reading never rewrites the choice")
        var older = shipped
        older.runLimits = AgentRunLimits(toolCalls: 7, activeSeconds: 60, contextTokens: 8192, reservedOutputTokens: 1024)
        try ProfileStore(url: text.store.profileURL).save(older)
        #expect(await management.profile().runLimits == limits, "the catalog's limits replace a saved copy's")
        #expect(try ProfileStore(url: text.store.profileURL).load()?.runLimits == older.runLimits)
        var other = older
        other.text.revision = String(repeating: "e", count: 40)
        try ProfileStore(url: text.store.profileURL).save(other)
        #expect(await management.profile().runLimits == older.runLimits)
    }

    @Test func aSelectedVisionProfileWithMissingProcessorRefusesBeforePreparation() async throws {
        let setup = try Setup()
        try await setup.installAll()
        _ = try await setup.management.setProfile(id: "fake-pair")
        let profileBytes = try Data(contentsOf: setup.text.store.profileURL)
        let recordURL = setup.vision.store.installRecordURL(repo: setup.vision.entry.repo, commit: setup.vision.entry.commit)
        let recordBytes = try Data(contentsOf: recordURL)
        try FileManager.default.removeItem(at: setup.vision.snapshot.appending(path: "preprocessor_config.json"))
        let statuses = await setup.management.providers()
        let vision = try #require(statuses.first { $0.role == .vision })
        #expect(vision.availability == .unavailable(.assetsIncomplete(repo: setup.vision.entry.repo, missing: ["preprocessor_config.json"])))
        #expect(!setup.vision.store.installState(for: setup.vision.entry).isVerified)

        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        do {
            _ = try await setup.management.prepareSelectedProviders(on: coordinator)
            Issue.record("An incomplete selected vision profile was prepared")
        } catch let refusal as ResourceRefusal {
            #expect(refusal.reason == .providerUnavailable(.assetsIncomplete(repo: setup.vision.entry.repo, missing: ["preprocessor_config.json"])))
        }
        let snapshot = await coordinator.snapshot()
        #expect(snapshot.residentModels.isEmpty && snapshot.leases.isEmpty && snapshot.reservations.isEmpty)
        #expect(try Data(contentsOf: setup.text.store.profileURL) == profileBytes)
        #expect(try Data(contentsOf: recordURL) == recordBytes, "inspection never withdraws verification authority")
        #expect(!setup.vision.exists(setup.vision.snapshot.appending(path: "preprocessor_config.json")))
        #expect(setup.unloaded.withLock { $0 }.isEmpty)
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

    @Test func anInstallStartedWhileARemovalUnloadsIsRefused() async throws {
        let attempts = Locked<[Result<InstallHandle.ID, InstallError>]>([])
        let consentBox = Locked<InstallConsent?>(nil)
        let bundleBox = Locked<URL?>(nil)
        let setup = try Setup(onUnload: { management, reference in
            guard let consent = consentBox.withLock({ $0 }) else { return }
            // Both ways in: a Hub install (#503 / #502 `model.weights.add`) and an
            // offline import (`model.weights.import`), arriving during `await unload`.
            for start in [0, 1] {
                do {
                    let handle = start == 0
                        ? try await management.install(entryID: consent.entryID, consent: consent)
                        : try await management.importBundle(at: try #require(bundleBox.withLock { $0 }), consent: consent)
                    attempts.withLock { $0.append(.success(handle.id)) }
                    _ = await InstallFixture.events(handle)
                } catch let error as InstallError {
                    attempts.withLock { $0.append(.failure(error)) }
                } catch {
                    Issue.record("unexpected \(error)")
                }
            }
        })
        try await setup.installAll()
        try await setup.management.setProfile(id: "fake-pair")
        bundleBox.withLock { $0 = try? Self.makeBundle(for: setup.text) }
        consentBox.withLock { $0 = setup.text.consent }

        let impact = try await setup.management.deletionImpact(entryID: setup.text.entry.id)
        try await setup.management.remove(entryID: setup.text.entry.id, consent: impact)

        let refused = InstallError.busy(entryID: setup.text.entry.id)
        #expect(attempts.withLock { $0 } == [.failure(refused), .failure(refused)])
        #expect(setup.unloaded.withLock { $0 } == [setup.text.entry.reference])
        // The removal completed cleanly: nothing of the entry is left behind.
        #expect(await setup.management.list().first?.state == .missing)
        #expect(!setup.text.exists(setup.text.repoDirectory))
        #expect(!setup.text.exists(setup.text.staging))
        // Once removed, installing again is allowed.
        let events = await InstallFixture.events(try await setup.management.install(entryID: setup.text.entry.id, consent: setup.text.consent))
        #expect(events.last?.installedRecord != nil, "\(events)")
    }

    @Test func aHubInstallAndABundleImportOfOneEntryNeverRunTogether() async throws {
        let gate = Locked(false)
        let setup = try Setup(gate: gate)
        let bundle = try Self.makeBundle(for: setup.text)
        let refused = InstallError.busy(entryID: setup.text.entry.id)

        let hub = try await setup.management.install(entryID: setup.text.entry.id, consent: setup.text.consent)
        await #expect(throws: refused) {
            try await setup.management.importBundle(at: bundle, consent: setup.text.consent)
        }
        await #expect(throws: refused) {
            try await setup.management.install(entryID: setup.text.entry.id, consent: setup.text.consent)
        }
        // Another entry is independent.
        let vision = try await setup.management.install(entryID: setup.vision.entry.id, consent: setup.vision.consent)
        let impact = try await setup.management.deletionImpact(entryID: setup.text.entry.id)
        await #expect(throws: refused) {
            try await setup.management.remove(entryID: setup.text.entry.id, consent: impact)
        }
        gate.withLock { $0 = true }
        #expect(await InstallFixture.events(hub).last?.installedRecord != nil)
        #expect(await InstallFixture.events(vision).last?.installedRecord != nil)

        // An import holds the entry the same way, on the same installer.
        let removal = try await setup.management.deletionImpact(entryID: setup.text.entry.id)
        try await setup.management.remove(entryID: setup.text.entry.id, consent: removal)
        let slowBundle = try Self.makeBundle(for: setup.text)
        gate.withLock { $0 = false }
        let imported = try await setup.management.importBundle(at: slowBundle, consent: setup.text.consent)
        #expect(await setup.management.installer.progress(entryID: setup.text.entry.id) != nil)
        await #expect(throws: refused) {
            try await setup.management.importBundle(at: slowBundle, consent: setup.text.consent)
        }
        await #expect(throws: refused) {
            try await setup.management.install(entryID: setup.text.entry.id, consent: setup.text.consent)
        }
        gate.withLock { $0 = true }
        let record = try #require(await InstallFixture.events(imported).last?.installedRecord)
        #expect(record.source == .offlineBundle(path: slowBundle.path))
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

    /// Flips one byte of the blob a snapshot file links to, in place (same size).
    static func flipByte(of url: URL, at offset: UInt64 = 100) throws {
        let handle = try FileHandle(forUpdating: url.resolvingSymlinksInPath())
        try handle.seek(toOffset: offset)
        let byte = try #require(try handle.read(upToCount: 1)?.first)
        try handle.seek(toOffset: offset)
        try handle.write(contentsOf: Data([byte ^ 0x01]))
        try handle.close()
    }

    static func fileNumber(_ url: URL) throws -> Int {
        try #require((try FileManager.default.attributesOfItem(atPath: url.path)[.systemFileNumber] as? NSNumber)?.intValue)
    }

    @Test func repairingACorruptInstalledFileFetchesOnlyThatFileAndSwapsTheSnapshot() async throws {
        let setup = try Setup()
        try await setup.installAll()
        let text = setup.text
        let transport = try #require(setup.transport.routes[text.entry.repo])
        let weights = text.snapshot.appending(path: "model.safetensors")
        let before = try Self.fileNumber(text.snapshot)
        let firstRecord = try #require(text.store.installRecord(repo: text.entry.repo, commit: text.entry.commit))
        try Self.flipByte(of: weights)

        let report = try await setup.management.verify(entryID: text.entry.id)
        #expect(report.files.filter { !$0.ok }.map(\.path) == ["model.safetensors"])
        #expect(text.store.installRecord(repo: text.entry.repo, commit: text.entry.commit) == nil, "the record is withdrawn")

        // The live copy has the right size and the wrong hash, so it is not reused.
        let calls = transport.calls.count
        let events = await InstallFixture.events(try await setup.management.install(entryID: text.entry.id, consent: text.consent))
        let record = try #require(events.last?.installedRecord, "\(events)")
        #expect(Array(transport.calls.dropFirst(calls)) == ["model.safetensors"], "only the corrupt file is fetched")
        #expect(try Self.fileNumber(text.snapshot) != before, "a new snapshot directory was swapped live")
        #expect(text.store.installRecord(repo: text.entry.repo, commit: text.entry.commit) == record, "the record is rewritten")
        #expect(record.source == .huggingFace)
        #expect(record.files == firstRecord.files)
        #expect(try Data(contentsOf: weights) == Data(contentsOf: text.source.appending(path: "model.safetensors")))
        #expect(text.store.installState(for: text.entry) == .verified(record))
        #expect(!text.exists(text.staging))
        #expect(try await setup.management.verify(entryID: text.entry.id).allOK)
    }

    @Test func aCorruptActiveModelIsReportedUnverifiedByProviders() async throws {
        let setup = try Setup()
        try await setup.installAll()
        try await setup.management.setProfile(id: "fake-pair")
        let unverified = ProviderAvailability.unavailable(.unverified(repo: setup.text.entry.repo))
        #expect(await setup.management.providers().allSatisfy { $0.availability != unverified })

        try Self.flipByte(of: setup.text.snapshot.appending(path: "model.safetensors"))
        #expect(try await !setup.management.verify(entryID: setup.text.entry.id).allOK)
        let statuses = await setup.management.providers()
        #expect(statuses.first { $0.role == .text }?.availability == unverified)
        #expect(statuses.first { $0.role == .vision }?.availability != .unavailable(.unverified(repo: setup.vision.entry.repo)))
    }

    @Test func verificationHoldsTheEntryWithoutBlockingTheActor() async throws {
        let hashGate = Locked(true)
        let entered = Locked(0)
        let setup = try Setup(hashGate: hashGate, hashEntered: entered)
        try await setup.installAll()
        let bundle = try Self.makeBundle(for: setup.text)
        hashGate.withLock { $0 = false }
        defer { hashGate.withLock { $0 = true } }  // never leave a hash spinning

        let management = setup.management
        let entryID = setup.text.entry.id
        let verification = Task { try await management.verify(entryID: entryID) }
        let deadline = ContinuousClock.now + .seconds(5)
        while entered.withLock({ $0 }) == 0, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        try #require(entered.withLock { $0 } > 0, "verify never started hashing")

        // The actor answers while the hash runs.
        #expect(await setup.management.list().count == 2)
        let refused = InstallError.busy(entryID: entryID)
        await #expect(throws: refused) { try await setup.management.install(entryID: entryID, consent: setup.text.consent) }
        await #expect(throws: refused) { try await setup.management.importBundle(at: bundle, consent: setup.text.consent) }
        let impact = try await setup.management.deletionImpact(entryID: entryID)
        await #expect(throws: refused) { try await setup.management.remove(entryID: entryID, consent: impact) }
        await #expect(throws: refused) { try await setup.management.verify(entryID: entryID) }
        // Another entry is independent.
        #expect(try await setup.management.verify(entryID: setup.vision.entry.id).allOK)

        hashGate.withLock { $0 = true }
        #expect(try await verification.value.allOK)
        #expect(setup.text.store.installState(for: setup.text.entry).isVerified)
        // Released: the entry can be worked on again.
        let events = await InstallFixture.events(try await setup.management.install(entryID: entryID, consent: setup.text.consent))
        #expect(events.last?.installedRecord != nil, "\(events)")
    }

    @Test func removingAnUpdatedEntryAlsoRemovesTheSupersededSnapshot() async throws {
        let setup = try Setup()
        try await setup.installAll()
        let old = setup.text
        // An app update re-pins the text model at commit B.
        let new = try InstallFixture(commit: InstallFixture.commitB, seed: 9, sharing: old)
        let updated = ModelCatalog(pinnedAt: "2026-11-01", entries: [new.entry, setup.vision.entry],
                                   profiles: [ModelProfile(id: "fake-pair", name: "Fake pair", text: new.entry.reference,
                                                           vision: setup.vision.entry.reference)])
        let newTransport = new.transport()
        let management = ModelManagement(store: old.store, catalog: updated,
                                         installer: new.installer(newTransport), unload: { _ in })
        #expect(await InstallFixture.events(try await management.install(entryID: new.entry.id, consent: new.consent)).last?.installedRecord != nil)
        // The installer kept the old commit; nothing pins it any more.
        #expect(old.exists(old.snapshot))
        #expect(newTransport.calls == ["model.safetensors"])

        let impact = try await management.deletionImpact(entryID: new.entry.id)
        #expect(impact.commit == InstallFixture.commitB)
        #expect(impact.supersededCommits == [InstallFixture.commitA])
        let oldWeights = try #require(old.entry.files.first { $0.path == "model.safetensors" })
        // The new files plus the old weights (the small files are shared blobs).
        #expect(impact.bytesReclaimed == new.entry.totalBytes + oldWeights.bytes)
        var stale = impact
        stale.supersededCommits = []
        await #expect(throws: InstallError.consentMismatch) { try await management.remove(entryID: new.entry.id, consent: stale) }

        try await management.remove(entryID: new.entry.id, consent: impact)
        #expect(!old.exists(old.snapshot))
        #expect(!new.exists(new.snapshot))
        #expect(old.store.installRecord(repo: old.entry.repo, commit: InstallFixture.commitA) == nil)
        #expect(!old.exists(old.repoDirectory), "nothing of the repository is left")
        #expect(await management.list().first?.state == .missing)
        #expect(await management.list().last?.state.isVerified == true, "the other model is untouched")
    }

    @Test func sharedDeletionRemovesCurrentAndSupersededTimingsAndRejectsLatePublication() async throws {
        let setup = try Setup()
        try await setup.installAll()
        let old = setup.text
        let new = try InstallFixture(commit: InstallFixture.commitB, seed: 9, sharing: old)
        let updated = ModelCatalog(pinnedAt: "2026-11-01", entries: [new.entry, setup.vision.entry],
            profiles: [ModelProfile(id: "fake-pair", name: "Fake pair", text: new.entry.reference,
                                    vision: setup.vision.entry.reference)])
        // A filesystem arrival after consent is outside this deletion. Keeping
        // its repository proves timing cleanup does not rely on deleting the parent.
        let retained = old.repoDirectory.appending(path: "snapshots/arrived-after-consent", directoryHint: .isDirectory)
        let management = ModelManagement(store: old.store, catalog: updated,
            installer: new.installer(new.transport()), unload: { _ in
                try? FileManager.default.createDirectory(at: retained, withIntermediateDirectories: true)
            })
        let installed = try await management.install(entryID: new.entry.id, consent: new.consent)
        #expect(await InstallFixture.events(installed).last?.installedRecord != nil)
        let timings = [old, new].map { fixture in
            MeasuredStageTimings(repo: fixture.entry.repo, commit: fixture.entry.commit,
                coldLoadMs: 1, shaderCompileMs: 2, warmResponseMs: 3,
                host: ["fixture": "owned temporary fake model"], appBuild: "unit-test")
        }
        for timing in timings { try old.store.writeMeasuredTimings(timing) }
        let impact = try await management.deletionImpact(entryID: new.entry.id)
        #expect(impact.supersededCommits == [InstallFixture.commitA])
        try await management.remove(entryID: new.entry.id, consent: impact)
        #expect(old.exists(retained))
        for timing in timings {
            #expect(old.store.measuredTimings(repo: timing.repo, commit: timing.commit) == nil)
        }
        await #expect(throws: ModelManagement.ProfileError.notVerified(repo: new.entry.repo)) {
            try await management.recordMeasuredTimings(timings[1])
        }
        #expect(old.store.measuredTimings(repo: new.entry.repo, commit: new.entry.commit) == nil)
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

    func discard(_ file: CatalogFile, of entry: ModelCatalog.Entry) {
        routes[entry.repo]?.discard(file, of: entry)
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

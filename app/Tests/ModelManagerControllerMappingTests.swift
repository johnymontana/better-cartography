// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CryptoKit
import Foundation
import Synchronization
import Testing

/// Synthetic local bytes exercise the actual controller/management/installer
/// boundary. These are not inference weights or model qualification evidence.
private struct MappingNoNetwork: ModelTransport {
    var source: InstallRecord.Source { .unknown }
    func fetch(_ file: CatalogFile, of entry: ModelCatalog.Entry, to partial: URL,
               progress: @Sendable (Int64) -> Void) async throws {
        throw InstallError.transport("Network is forbidden in the adapter fixture")
    }
}

private final class MappingInstallGate: Sendable {
    private let state = Mutex((entered: false, open: false))
    var entered: Bool { state.withLock { $0.entered } }
    func release() { state.withLock { $0.open = true } }
    func availableBytes() -> Int64 {
        state.withLock { $0.entered = true }
        while !state.withLock({ $0.open }) { Thread.sleep(forTimeInterval: 0.005) }
        return .max
    }
}

@MainActor
private final class MappingModelFixture {
    let root: URL
    let store: LocalModelStore
    let entry: ModelCatalog.Entry
    let management: ModelManagement
    let controller: ModelManagerController
    let source: URL
    init(gate: MappingInstallGate? = nil, role: ModelRole = .text) throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("Models608-\(UUID())")
        source = root.appendingPathComponent("source")
        store = LocalModelStore(rootDirectory: root.appendingPathComponent("Models"))
        var files: [CatalogFile] = []
        var contents = [("config.json", Data("{}".utf8)), ("tokenizer.json", Data("{}".utf8)),
                        ("model.safetensors", Data(repeating: 0x60, count: 16_384)),
                        ("README.md", Data("Synthetic adapter fixture, no inference".utf8))]
        if role == .vision { contents.append(("preprocessor_config.json", Data("{}".utf8))) }
        for (name, data) in contents {
            try FileManager.default.createDirectory(at: source, withIntermediateDirectories: true)
            try data.write(to: source.appendingPathComponent(name))
            files.append(CatalogFile(path: name,
                sha256: SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined(), bytes: Int64(data.count)))
        }
        entry = ModelCatalog.Entry(id: "synthetic-text", reference: .init(kind: .mlx,
            repo: "adapter608/text", revision: String(repeating: "a", count: 40)), role: role,
            files: files, totalBytes: files.reduce(0) { $0 + $1.bytes }, licence: .init(spdx: "Apache-2.0", files: ["README.md"]))
        let profile = ModelProfile(id: "synthetic-profile", name: "Synthetic fixture",
            text: role == .vision ? ModelProfile.system : entry.reference,
            vision: role == .vision ? entry.reference : nil)
        let installer = ModelInstaller(store: store, transport: MappingNoNetwork(),
            availableBytes: { _ in gate?.availableBytes() ?? .max })
        management = ModelManagement(store: store,
            catalog: ModelCatalog(pinnedAt: "2026-10-16", entries: [entry], profiles: [profile]),
            installer: installer, unload: { _ in })
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        controller = ModelManagerController(management: management, store: store, coordinator: coordinator)
    }
    func clean() { try? FileManager.default.removeItem(at: root) }
    func bundle() throws -> URL {
        let bundle = root.appendingPathComponent("Bundle-\(UUID())")
        let destination = DirectoryTransport.entryDirectory(in: bundle, repo: entry.repo, commit: entry.commit)
        try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
        for file in entry.files {
            try FileManager.default.copyItem(at: source.appendingPathComponent(file.path),
                to: destination.appendingPathComponent(file.path))
        }
        let manifest = OfflineBundleImporter.manifest(for: [entry], catalogPinnedAt: "2026-10-16")
        try ModelCatalog.encoder().encode(manifest).write(to: bundle.appendingPathComponent(OfflineBundleImporter.manifestName))
        return bundle
    }
    func installUnverified(commit: String? = nil) throws {
        let destination = store.snapshotDirectory(repo: entry.repo, commit: commit ?? entry.commit)
        try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
        for file in entry.files {
            try FileManager.default.copyItem(at: source.appendingPathComponent(file.path),
                to: destination.appendingPathComponent(file.path))
        }
    }
    func events(_ stream: AsyncStream<InstallProgressEvent>) async -> [InstallProgressEvent] {
        var events: [InstallProgressEvent] = []
        for await event in stream { events.append(event) }
        return events
    }
    func ownedInstallState() async throws -> ModelRowState? {
        for _ in 0..<500 {
            let state = try await controller.load().rows.first?.state
            if case .installing = state { return state }
            try await Task.sleep(for: .milliseconds(10))
        }
        return try await controller.load().rows.first?.state
    }
}

@Suite @MainActor
struct ModelManagerControllerMappingTests {
    enum PartialSnapshot: CaseIterable, Equatable, Sendable {
        case tokenizerMetadataOnly, emptyWeightMap, missingVisionProcessor
        var role: ModelRole { self == .missingVisionProcessor ? .vision : .text }
        var missing: [String] {
            switch self {
            case .tokenizerMetadataOnly: ["tokenizer.json"]
            case .emptyWeightMap: ["*.safetensors"]
            case .missingVisionProcessor: ["preprocessor_config.json"]
            }
        }
    }

    @Test(arguments: PartialSnapshot.allCases)
    func actualPartialSnapshotShowsAssetsIncompleteAndCannotBeUsed(kind: PartialSnapshot) async throws {
        let fixture = try MappingModelFixture(role: kind.role); defer { fixture.clean() }
        try fixture.installUnverified()
        _ = try await fixture.controller.verify(entryID: fixture.entry.id)
        let recordURL = fixture.store.installRecordURL(repo: fixture.entry.repo, commit: fixture.entry.commit)
        let record = try Data(contentsOf: recordURL)
        let snapshot = fixture.store.snapshotDirectory(repo: fixture.entry.repo, commit: fixture.entry.commit)
        switch kind {
        case .tokenizerMetadataOnly:
            try FileManager.default.removeItem(at: snapshot.appending(path: "tokenizer.json"))
            try Data("{}".utf8).write(to: snapshot.appending(path: "tokenizer_config.json"))
        case .emptyWeightMap:
            try FileManager.default.removeItem(at: snapshot.appending(path: "model.safetensors"))
            try Data(#"{"weight_map":{}}"#.utf8).write(to: snapshot.appending(path: "model.safetensors.index.json"))
        case .missingVisionProcessor:
            try FileManager.default.removeItem(at: snapshot.appending(path: "preprocessor_config.json"))
        }
        // The same public runtime query and real controller must agree, even
        // though the old install record still exists on disk.
        #expect(throws: ProviderError.assetsIncomplete(repo: fixture.entry.repo, missing: kind.missing)) {
            try fixture.store.installedSnapshot(for: fixture.entry.reference, role: kind.role)
        }
        let model = ModelManagerModel(backend: fixture.controller)
        await model.refresh()
        let row = try #require(model.rows.first)
        #expect(row.state == .assetsIncomplete(missing: kind.missing))
        #expect(ModelManagerModel.stateText(row.state) == "Assets incomplete")
        #expect(model.canInstall(row) && !model.canMeasure(row) && !model.canVerify(row))
        #expect(model.selectedProfile?.selectable == false)
        #expect(model.selectedProfile?.blockingEntryIDs == [fixture.entry.id])
        #expect(model.snapshot?.profileChosen == false)
        #expect(try Data(contentsOf: recordURL) == record, "classification is read-only")
    }

    @Test(arguments: [ModelRole.text, .vision])
    func actualAbsentAndCompleteUnverifiedSnapshotsKeepTheirDistinctStates(role: ModelRole) async throws {
        let fixture = try MappingModelFixture(role: role); defer { fixture.clean() }
        let model = ModelManagerModel(backend: fixture.controller)
        await model.refresh()
        #expect(model.rows.first?.state == .missing)
        #expect(ModelManagerModel.stateText(try #require(model.rows.first).state) == "Not installed")
        try fixture.installUnverified()
        await model.refresh()
        #expect(model.rows.first?.state == .installedUnverified)
        #expect(ModelManagerModel.stateText(try #require(model.rows.first).state) == "Not verified")
        #expect(fixture.store.installRecord(repo: fixture.entry.repo, commit: fixture.entry.commit) == nil)
    }

    @Test func actualCatalogProfilesPreserveRolesBlockingAndRecommendations() throws {
        let catalog = try ModelCatalog.shipped()
        let rows = ModelManagerController.profileRows(catalog: catalog, verified: [], system: .available)
        for profile in catalog.profiles {
            let row = try #require(rows.first { $0.id == profile.id })
            #expect(row.name == profile.name && row.recommended == profile.recommended)
            let text = catalog.entries.first { $0.reference == profile.text }
            let vision = catalog.entries.first { $0.reference == profile.vision }
            #expect(row.textEntryID == text?.id && row.visionEntryID == vision?.id)
            #expect(row.blockingEntryIDs == [text?.id, vision?.id].compactMap { $0 })
            #expect(row.selectable == row.blockingEntryIDs.isEmpty)
            if let text { #expect(text.role == .text) }
            if let vision { #expect(vision.role == .vision) }
        }
        let unavailable = ModelManagerController.profileRows(catalog: catalog,
            verified: Set(catalog.entries.map(\.id)), system: .modelNotReady)
        #expect(unavailable.first { $0.id == ModelProfile.systemID }?.selectable == false)
    }

    @Test func everySystemAvailabilityAndSetupChoiceMapsWithoutInventingReadiness() {
        let cases: [(ProviderAvailability, SystemModelStatus)] = [
            (.available, .available), (.busy, .modelNotReady),
            (.unavailable(.deviceNotEligible), .deviceNotEligible),
            (.unavailable(.appleIntelligenceNotEnabled), .appleIntelligenceNotEnabled),
            (.unavailable(.unsupportedLocale), .unsupportedLocale),
            (.unavailable(.modelNotReady), .modelNotReady),
            (.unavailable(.assetsMissing(repo: "owned", expectedPath: "/tmp/owned")), .modelNotReady),
            (.unavailable(.assetsIncomplete(repo: "owned", missing: ["config.json"])), .modelNotReady),
            (.unavailable(.unverified(repo: "owned")), .modelNotReady),
        ]
        for (availability, expected) in cases { #expect(ModelManagerController.system(availability) == expected) }
        #expect(ModelManagerController.choice(.system) == .system)
        #expect(ModelManagerController.choice(.none) == .none)
        #expect(ModelManagerController.choice(.profile(id: "explicit-profile")) == .profile(id: "explicit-profile"))
    }

    @Test func loadMapsRealStoreStatesMetadataTimingAndPersistedChoices() async throws {
        let fixture = try MappingModelFixture(); defer { fixture.clean() }
        var snapshot = try await fixture.controller.load()
        #expect(snapshot.rows.count == 1 && snapshot.rows[0].state == .missing)
        let row = try #require(snapshot.rows.first)
        #expect(row.id == fixture.entry.id && row.name == "text" && row.repo == "adapter608/text")
        #expect(row.commit == String(repeating: "a", count: 40) && row.role == "text")
        #expect(row.totalBytes == fixture.entry.totalBytes && row.licenceSPDX == "Apache-2.0" && row.licenceFiles == ["README.md"])
        #expect(!snapshot.profileChosen && snapshot.setupChoice == nil)
        let staged = fixture.store.stagingDirectory(repo: fixture.entry.repo, commit: fixture.entry.commit)
        try FileManager.default.createDirectory(at: staged, withIntermediateDirectories: true)
        try Data(repeating: 1, count: 17).write(to: staged.appendingPathComponent("model.safetensors.partial"))
        snapshot = try await fixture.controller.load()
        #expect(snapshot.rows[0].state == .staged(bytesDone: 17, bytesTotal: fixture.entry.totalBytes))
        try fixture.installUnverified()
        snapshot = try await fixture.controller.load()
        #expect(snapshot.rows[0].state == .installedUnverified)
        let verified = try await fixture.controller.verify(entryID: fixture.entry.id)
        #expect(verified.verificationMs >= 0 && verified.coldLoadMs == nil && verified.measuredOn == nil)
        try fixture.store.writeMeasuredTimings(.init(repo: fixture.entry.repo, commit: fixture.entry.commit,
            coldLoadMs: 11, shaderCompileMs: 22, warmResponseMs: 33,
            host: ["cpu": "Synthetic test", "memoryBytes": "17179869184", "os": "fixture", "app": "fixture"], appBuild: "fixture"))
        snapshot = try await fixture.controller.load()
        guard case .verified(let timings) = snapshot.rows[0].state else { Issue.record("Expected verified row"); return }
        #expect(snapshot.profiles.first?.selectable == true && snapshot.profiles.first?.blockingEntryIDs.isEmpty == true)
        #expect(timings.coldLoadMs == 11 && timings.shaderCompileMs == 22 && timings.warmResponseMs == 33)
        #expect(timings.measuredOn?.contains("Synthetic test") == true)
        try await fixture.management.setProfile(id: "synthetic-profile")
        for (choice, expected) in [(SetupChoice.system, ModelSetupChoice.Kind.system), (.profile(id: "synthetic-profile"), .profile(id: "synthetic-profile")), (.none, .none)] {
            try fixture.controller.recordSetupChoice(choice)
            #expect(try ModelSetupStore(url: fixture.store.setupURL).load()?.kind == expected)
            #expect(try await fixture.controller.load().setupChoice == choice)
        }
        snapshot = try await fixture.controller.load()
        #expect(snapshot.profileChosen && snapshot.selectedProfileID == "synthetic-profile")
        #expect(snapshot.readiness.available && snapshot.readiness.name == snapshot.profiles.first?.name)
        let path = fixture.store.profileURL
        let saved = try Data(contentsOf: path)
        try Data("corrupt local choice".utf8).write(to: path, options: .atomic)
        let failed = try await fixture.controller.load()
        #expect(!failed.readiness.available && failed.readiness.detail.contains("cannot be read"))
        #expect(failed.profiles.first?.selectable == true)
        try saved.write(to: path, options: .atomic)
        #expect(try await fixture.controller.load().readiness.available)
    }

    @Test func cancelBeforeHandleArrivesIsConsumedAndNextOfflineInstallMapsRealEvents() async throws {
        let gate = MappingInstallGate()
        let fixture = try MappingModelFixture(gate: gate)
        defer { gate.release(); fixture.clean() }
        _ = try await fixture.controller.load()
        let bundle = try fixture.bundle()
        // No suspension between starting the MainActor task and cancelling: the
        // real InstallHandle cannot have been returned to the controller yet.
        let first = try fixture.controller.importBundle(at: bundle, entryID: fixture.entry.id)
        fixture.controller.cancel(entryID: fixture.entry.id)
        for _ in 0..<500 {
            if gate.entered { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(gate.entered)
        #expect(try await fixture.ownedInstallState() == .installing(bytesDone: 0, bytesTotal: fixture.entry.totalBytes, elapsedMs: nil))
        gate.release()
        let cancelled = await fixture.events(first)
        #expect(cancelled.contains { if case .cancelled = $0 { true } else { false } })
        #expect(fixture.store.installRecord(repo: fixture.entry.repo, commit: fixture.entry.commit) == nil)
        let completed = await fixture.events(try fixture.controller.importBundle(at: bundle, entryID: fixture.entry.id))
        #expect(completed.first == .queued)
        #expect(completed.contains { if case .downloading(_, let done, let total, let totalDone, let all) = $0 {
            done > 0 && total >= done && totalDone > 0 && all == fixture.entry.totalBytes
        } else { false } })
        #expect(completed.contains { if case .verifying = $0 { true } else { false } })
        #expect(completed.contains(.installing))
        guard case .installed(let timing) = completed.last else { Issue.record("Expected actual verified offline import"); return }
        #expect(timing.verificationMs >= 0 && timing.coldLoadMs == nil)
        #expect(try await fixture.controller.load().rows.first?.state == .verified(timing))
        let bad = fixture.root.appendingPathComponent("invalid-bundle")
        try FileManager.default.createDirectory(at: bad, withIntermediateDirectories: true)
        let failed = await fixture.events(try fixture.controller.importBundle(at: bad, entryID: fixture.entry.id))
        #expect(failed.count == 1)
        guard case .failed(let message) = failed[0] else { Issue.record("Expected actual bundle refusal message"); return }
        #expect(!message.isEmpty)
    }

    @Test func actualInstallerFailedEventPreservesCorruptFileReasonAndWithdrawsVerification() async throws {
        let fixture = try MappingModelFixture(); defer { fixture.clean() }
        _ = try await fixture.controller.load()
        let bundle = try fixture.bundle()
        let weights = DirectoryTransport.entryDirectory(in: bundle, repo: fixture.entry.repo,
            commit: fixture.entry.commit).appendingPathComponent("model.safetensors")
        try Data(repeating: 0x61, count: 16_384).write(to: weights)
        let events = await fixture.events(try fixture.controller.importBundle(at: bundle, entryID: fixture.entry.id))
        #expect(events.first == .queued, "The real InstallHandle must have been created")
        #expect(events.contains(.verifying(file: "model.safetensors")))
        guard case .failed(let message) = events.last else { Issue.record("Expected actual install hash failure"); return }
        #expect(message.contains("model.safetensors") && message.contains("checksum"))
        #expect(fixture.store.installRecord(repo: fixture.entry.repo, commit: fixture.entry.commit) == nil)
    }

    @Test func activeControllerHandleMapsInstallingAndCancelSettlesWithoutPublishing() async throws {
        let gate = MappingInstallGate()
        let fixture = try MappingModelFixture(gate: gate)
        defer { gate.release(); fixture.clean() }
        _ = try await fixture.controller.load()
        let stream = try fixture.controller.importBundle(at: fixture.bundle(), entryID: fixture.entry.id)
        for _ in 0..<500 {
            if gate.entered { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(gate.entered)
        #expect(try await fixture.ownedInstallState() == .installing(bytesDone: 0, bytesTotal: fixture.entry.totalBytes, elapsedMs: nil))
        fixture.controller.cancel(entryID: fixture.entry.id)
        gate.release()
        #expect(await fixture.events(stream).contains { if case .cancelled = $0 { true } else { false } })
        #expect(fixture.store.installRecord(repo: fixture.entry.repo, commit: fixture.entry.commit) == nil)
    }

}

// Removal intentionally stops actual native Chats across the app. Reuse the
// existing serialized native suite so another test's live Chat is not interrupted.
extension NativeAgentChatTests {
    @Test func verificationFailureUsesActualCorruptFileAndConsentRoundTripDeletesOnlyAgreedSnapshots() async throws {
        let fixture = try MappingModelFixture(); defer { fixture.clean() }
        _ = try await fixture.controller.load()
        try fixture.installUnverified()
        _ = try await fixture.controller.verify(entryID: fixture.entry.id)
        let weights = fixture.store.snapshotDirectory(repo: fixture.entry.repo, commit: fixture.entry.commit).appendingPathComponent("model.safetensors")
        try Data("corrupt fixture".utf8).write(to: weights)
        do { _ = try await fixture.controller.verify(entryID: fixture.entry.id); Issue.record("Corruption must refuse") }
        catch let message as ModelManagerMessage {
            #expect(message.text.contains("1 file does not match") && message.text.contains("model.safetensors") && message.text.contains("withdrawn"))
        }
        #expect(fixture.store.installRecord(repo: fixture.entry.repo, commit: fixture.entry.commit) == nil)
        try Data(contentsOf: fixture.source.appendingPathComponent("model.safetensors")).write(to: weights)
        _ = try await fixture.controller.verify(entryID: fixture.entry.id)
        try await fixture.management.setProfile(id: "synthetic-profile")
        let old = String(repeating: "b", count: 40)
        try fixture.installUnverified(commit: old)
        for commit in [old, fixture.entry.commit] {
            try fixture.store.writeMeasuredTimings(.init(repo: fixture.entry.repo, commit: commit, coldLoadMs: 1,
                shaderCompileMs: nil, warmResponseMs: nil, host: ["cpu": "synthetic"], appBuild: "fixture"))
        }
        let impact = try await fixture.controller.deletionImpact(entryID: fixture.entry.id)
        #expect(impact.entryID == fixture.entry.id && impact.commit == fixture.entry.commit)
        #expect(impact.affectsActiveProfile && impact.supersededCommits == [old])
        var wrong = impact; wrong.affectsActiveProfile = false
        await #expect(throws: InstallError.consentMismatch) { try await fixture.controller.remove(entryID: fixture.entry.id, impact: wrong) }
        #expect(FileManager.default.fileExists(atPath: weights.path))
        try await fixture.controller.remove(entryID: fixture.entry.id, impact: impact)
        for commit in [old, fixture.entry.commit] {
            #expect(!FileManager.default.fileExists(atPath: fixture.store.snapshotDirectory(repo: fixture.entry.repo, commit: commit).path))
            #expect(fixture.store.measuredTimings(repo: fixture.entry.repo, commit: commit) == nil)
        }
        #expect(try ProfileStore(url: fixture.store.profileURL).load()?.id == "synthetic-profile")
    }
}

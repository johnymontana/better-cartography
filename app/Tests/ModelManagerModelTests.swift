// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

/// The model manager window's state machine (#503) over a fake backend: installs and
/// their progress, cancel, verbatim errors, delete-while-active, timings that read "not
/// measured" until measured, profiles and the first-run choice. No CartoAgent, no disk.
@MainActor
struct ModelManagerModelTests {
    @Test func availabilityUsesOnlyTheExplicitVerifiedProfileAndNeverInstalls() async throws {
        let entry = ProfileRow(id: "system-local", name: "On this Mac", textEntryID: nil, visionEntryID: nil,
                               recommended: true, selectable: true, blockingEntryIDs: [])
        let pair = ProfileRow(id: "pair", name: "Atlas", textEntryID: "reader", visionEntryID: nil,
                              recommended: false, selectable: false, blockingEntryIDs: ["reader"])
        let source = FakeBackend(rows: [], profiles: [entry, pair])
        var snapshot = try await source.load()
        #expect(!snapshot.readiness.available && snapshot.readiness.name == nil)
        snapshot.profileChosen = true
        #expect(!snapshot.readiness.available && snapshot.readiness.name == "Atlas")
        #expect(snapshot.readiness.detail.contains("reader"))
        snapshot.selectedProfileID = "system-local"
        #expect(snapshot.readiness.available && snapshot.readiness.name == "On this Mac")
        snapshot.providerProblem = "Verification in progress"
        #expect(!snapshot.readiness.available && snapshot.readiness.detail == "Verification in progress")
        snapshot.providerProblem = nil
        snapshot.systemModel = .modelNotReady
        #expect(!snapshot.readiness.available && snapshot.readiness.detail.contains("ready"))
        snapshot.selectedProfileID = "removed"
        #expect(!snapshot.readiness.available && snapshot.readiness.name == nil)
        #expect(source.calls.isEmpty)
    }

    static let commit = String(repeating: "a", count: 40)

    @MainActor
    final class FakeBackend: ModelManagerBackend {
        var rows: [ModelRow]
        var profiles: [ProfileRow]
        var selectedProfileID: String? = "pair"
        var profileChosen = false
        var systemModel = SystemModelStatus.available
        var setupChoice: SetupChoice?
        var calls: [String] = []
        /// Events each install yields, keyed by entry; the stream finishes after them.
        var script: [String: [InstallProgressEvent]] = [:]
        var installError: Error?
        var verifyError: Error?
        var profileError: Error?
        var heldProfileID: String?
        var profileGate: CheckedContinuation<Void, Never>?
        var measured: [String: VerifiedTimings] = [:]
        /// The continuation of a held install (no script): the test drives it.
        var held: [String: AsyncStream<InstallProgressEvent>.Continuation] = [:]

        init(rows: [ModelRow], profiles: [ProfileRow]) {
            self.rows = rows
            self.profiles = profiles
        }

        func load() async throws -> ModelManagerSnapshot {
            let verified = Set(rows.filter { if case .verified = $0.state { true } else { false } }.map(\.id))
            let profiles = profiles.map { profile -> ProfileRow in
                var profile = profile
                profile.blockingEntryIDs = profile.entryIDs.filter { !verified.contains($0) }
                profile.selectable = profile.blockingEntryIDs.isEmpty
                return profile
            }
            return ModelManagerSnapshot(rows: rows, profiles: profiles, selectedProfileID: selectedProfileID,
                                        profileChosen: profileChosen, systemModel: systemModel, setupChoice: setupChoice)
        }

        func install(entryID: String) throws -> AsyncStream<InstallProgressEvent> {
            calls.append("install:\(entryID)")
            if let installError { throw installError }
            return stream(for: entryID)
        }

        func importBundle(at url: URL, entryID: String) throws -> AsyncStream<InstallProgressEvent> {
            calls.append("import:\(entryID):\(url.lastPathComponent)")
            return stream(for: entryID)
        }

        private func stream(for id: String) -> AsyncStream<InstallProgressEvent> {
            let (stream, continuation) = AsyncStream.makeStream(of: InstallProgressEvent.self)
            guard let events = script[id] else {
                held[id] = continuation
                return stream
            }
            for event in events {
                continuation.yield(event)
                if case .installed(let timings) = event { set(id, .verified(timings)) }
                if case .cancelled(let kept) = event { set(id, .staged(bytesDone: kept, bytesTotal: total(id))) }
            }
            continuation.finish()
            return stream
        }

        func cancel(entryID: String) {
            calls.append("cancel:\(entryID)")
            if let continuation = held.removeValue(forKey: entryID) {
                set(entryID, .staged(bytesDone: 1000, bytesTotal: total(entryID)))
                continuation.yield(.cancelled(partialBytesKept: 1000))
                continuation.finish()
            }
        }

        func verify(entryID: String) async throws -> VerifiedTimings {
            calls.append("verify:\(entryID)")
            if let verifyError {
                set(entryID, .installedUnverified)
                throw verifyError
            }
            let timings = VerifiedTimings(downloadMs: nil, verificationMs: 42)
            set(entryID, .verified(timings))
            return timings
        }

        func deletionImpact(entryID: String) async throws -> DeletionImpact {
            let active = profiles.first { $0.id == selectedProfileID }?.entryIDs.contains(entryID) ?? false
            return DeletionImpact(entryID: entryID, commit: ModelManagerModelTests.commit, bytesReclaimed: total(entryID),
                                  affectsActiveProfile: active, supersededCommits: [])
        }

        func remove(entryID: String, impact: DeletionImpact) async throws {
            calls.append("remove:\(entryID)")
            guard try await deletionImpact(entryID: entryID) == impact else {
                throw ModelManagerMessage(text: "The model changed since you agreed to download it. Review its size and version, then try again.")
            }
            set(entryID, .missing)
        }

        func setProfile(id: String) async throws {
            calls.append("profile:\(id)")
            if heldProfileID == id {
                await withCheckedContinuation { profileGate = $0 }
            }
            if let profileError { throw profileError }
            selectedProfileID = id
            profileChosen = true
        }

        func measure(entryID: String) async throws -> VerifiedTimings {
            calls.append("measure:\(entryID)")
            guard case .verified(var timings) = rows.first(where: { $0.id == entryID })?.state else {
                throw ModelManagerMessage(text: "not verified")
            }
            timings.coldLoadMs = 2100
            timings.shaderCompileMs = 640
            timings.warmResponseMs = 180
            timings.measuredOn = "Apple M3 Max · 64 GB · Version 27.0.1 · app 0.2.0 (2)"
            set(entryID, .verified(timings))
            return timings
        }

        func recordSetupChoice(_ choice: SetupChoice) throws {
            calls.append("setup:\(choice)")
            setupChoice = choice
        }

        func set(_ id: String, _ state: ModelRowState) {
            if let index = rows.firstIndex(where: { $0.id == id }) { rows[index].state = state }
        }

        func total(_ id: String) -> Int64 { rows.first { $0.id == id }?.totalBytes ?? 0 }
    }

    static func row(_ id: String, role: String = "text", state: ModelRowState = .missing) -> ModelRow {
        ModelRow(id: id, name: id, repo: "org/\(id)", commit: commit, role: role, totalBytes: 10_000,
                 licenceSPDX: "Apache-2.0", licenceFiles: ["README.md"], state: state)
    }

    static func backend(text: ModelRowState = .missing, vision: ModelRowState = .missing) -> FakeBackend {
        FakeBackend(rows: [row("text", state: text), row("vision", role: "vision", state: vision)],
                    profiles: [ProfileRow(id: "pair", name: "Pair", textEntryID: "text", visionEntryID: "vision",
                                          recommended: false, selectable: false, blockingEntryIDs: [])])
    }

    static let verified = VerifiedTimings(downloadMs: 1500, verificationMs: 300)

    static func download(_ done: Int64) -> InstallProgressEvent {
        .downloading(file: "model.safetensors", bytesDone: done, bytesTotal: 10_000, totalDone: done, total: 10_000)
    }

    // MARK: - Install, progress, cancel

    @Test func anInstallReportsProgressThenVerified() async throws {
        let backend = Self.backend()
        backend.script["text"] = [.queued, Self.download(0), Self.download(5000), .verifying(file: "model.safetensors"),
                                  .installing, .installed(Self.verified)]
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        let row = try #require(model.rows.first)
        #expect(model.canInstall(row))
        let follow = try #require(model.install("text"))
        await follow.value
        #expect(model.rows.first?.state == .verified(Self.verified))
        #expect(model.live.isEmpty)
        #expect(model.status == "Installed text; every file matches the catalog.")
        #expect(!model.canInstall(try #require(model.rows.first)))
    }

    @Test func progressShowsMeasuredElapsedFromTheFirstDownloadEvent() async {
        let backend = Self.backend()
        var clock = ContinuousClock.now
        let model = ModelManagerModel(backend: backend, now: { clock })
        await model.refresh()
        model.install("text")
        #expect(model.rows.first?.state == .installing(bytesDone: 0, bytesTotal: 10_000, elapsedMs: nil))
        model.apply(.queued, to: "text")
        #expect(model.live["text"]?.elapsedMs == nil)  // nothing measured before the first download
        model.apply(Self.download(0), to: "text")
        clock = clock.advanced(by: .milliseconds(2500))
        model.apply(Self.download(4000), to: "text")
        #expect(model.rows.first?.state == .installing(bytesDone: 4000, bytesTotal: 10_000, elapsedMs: 2500))
        #expect(ModelManagerModel.progress(model.rows[0].state) == 0.4)
        #expect(ModelManagerModel.elapsedText(2500) == "0:02 elapsed")
        #expect(model.canCancel(model.rows[0]))
        #expect(!model.canDelete(model.rows[0]))
    }

    @Test func cancellingKeepsTheStagedBytesForAResume() async throws {
        let backend = Self.backend()
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        let follow = try #require(model.install("text"))
        model.cancel("text")
        await follow.value
        #expect(backend.calls == ["install:text", "cancel:text"])
        #expect(model.status == "Cancelled. 1 KB already downloaded are kept; install again to continue.")
        let row = try #require(model.rows.first)
        #expect(row.state == .staged(bytesDone: 1000, bytesTotal: 10_000))
        #expect(model.canInstall(row))  // Install resumes
        #expect(ModelManagerModel.stateText(row.state) == "Paused: 1 KB of 10 KB kept")
        #expect(ModelManagerModel.cancelledText(0) == "Cancelled. Nothing was downloaded.")
    }

    @Test func busyConsentAndDiskErrorsSurfaceVerbatim() async {
        let backend = Self.backend()
        let busy = "text is already being installed, verified or removed. Wait for that to finish, or cancel it, then try again."
        backend.script["text"] = [.queued, .failed(message: busy)]
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        await model.install("text")?.value
        #expect(model.status == busy)
        #expect(model.notes["text"] == busy)
        #expect(model.rows.first?.state == .missing)

        let consent = "The model changed since you agreed to download it. Review its size and version, then try again."
        backend.installError = ModelManagerMessage(text: consent)
        #expect(model.install("text") == nil)
        #expect(model.status == consent)

        backend.installError = nil
        let disk = "Not enough disk space: free 1 GB more (6 GB needed, 5 GB available), then try again."
        backend.script["vision"] = [.queued, .failed(message: disk)]
        await model.install("vision")?.value
        #expect(model.status == disk)
    }

    @Test func importingABundleGoesThroughTheSameInstallPath() async {
        let backend = Self.backend()
        backend.script["vision"] = [.queued, Self.download(10_000), .verifying(file: "model.safetensors"), .installing,
                                    .installed(VerifiedTimings(downloadMs: 900, verificationMs: 200))]
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        await model.importBundle(at: URL(filePath: "/Volumes/Stick/Better-Cartography-0.3.0-m3-models"), entryID: "vision")?.value
        #expect(backend.calls == ["import:vision:Better-Cartography-0.3.0-m3-models"])
        #expect(model.rows[1].state == .verified(VerifiedTimings(downloadMs: 900, verificationMs: 200)))
        let consent = ModelManagerModel.importConsent(model.rows[1], bundle: URL(filePath: "/Volumes/Stick/b"))
        #expect(consent.contains("/Volumes/Stick/b"))
        #expect(consent.contains("Nothing is downloaded."))
        #expect(ModelManagerModel.installConsent(model.rows[0]).contains("Hugging Face at the pinned commit aaaaaaaaaaaa"))
    }

    // MARK: - Verify and delete

    @Test func aCorruptFileVerifiesUnverifiedWithTheReasonVerbatim() async {
        let backend = Self.backend(text: .verified(Self.verified))
        let reason = "1 file does not match the catalog (model.safetensors). Its install record was withdrawn; install again to repair it."
        backend.verifyError = ModelManagerMessage(text: reason)
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        await model.verify("text")
        #expect(model.status == reason)
        #expect(model.rows[0].state == .installedUnverified)
        #expect(model.canInstall(model.rows[0]))  // reinstall repairs
        #expect(model.busy.isEmpty)
    }

    @Test func deletingTheActiveModelSaysWhatIsCancelledAndKept() async throws {
        let backend = Self.backend(text: .verified(Self.verified), vision: .verified(Self.verified))
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        #expect(model.selectedProfileMissing.isEmpty)
        let impact = try #require(await model.deletionImpact("text"))
        #expect(impact.affectsActiveProfile)
        let text = ModelManagerModel.deleteConsequence(impact)
        #expect(ModelManagerModel.deleteWhileActiveConsequence
            == "Any reply being generated with this model is cancelled; the map, its file, its undo history and the conversation are kept")
        #expect(text.contains(ModelManagerModel.deleteWhileActiveConsequence))
        #expect(text.contains("reclaims 10 KB"))
        #expect(text.contains(ModelManagerModel.profileKeptAfterDelete))

        await model.delete("text", impact: impact)
        #expect(backend.calls == ["remove:text"])
        // The profile stays selected and reports the model missing; nothing switched.
        #expect(model.snapshot?.selectedProfileID == "pair")
        #expect(model.selectedProfileMissing == ["text"])
        #expect(model.rows[0].state == .missing)
        #expect(model.status?.hasSuffix(ModelManagerModel.profileKeptAfterDelete) == true)
    }

    @Test func aStaleDeletionConsentIsRefusedVerbatim() async {
        let backend = Self.backend(text: .verified(Self.verified))
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        let stale = DeletionImpact(entryID: "text", commit: Self.commit, bytesReclaimed: 1, affectsActiveProfile: true,
                                   supersededCommits: [])
        await model.delete("text", impact: stale)
        #expect(model.status == "The model changed since you agreed to download it. Review its size and version, then try again.")
        #expect(model.rows[0].state == .verified(Self.verified))
    }

    @Test func aModelOutsideTheActiveProfileSaysSo() {
        let impact = DeletionImpact(entryID: "other", commit: Self.commit, bytesReclaimed: 2048, affectsActiveProfile: false,
                                    supersededCommits: [String(repeating: "b", count: 40)])
        let text = ModelManagerModel.deleteConsequence(impact)
        #expect(!text.contains(ModelManagerModel.deleteWhileActiveConsequence))
        #expect(text.contains("older version bbbbbbbbbbbb"))
        #expect(text.contains("Maps and conversation history are kept."))
        #expect(text.contains("Active replies stop before model files are changed."))
    }

    // MARK: - Timings

    @Test func timingsReadNotMeasuredUntilMeasured() async {
        let backend = Self.backend(text: .verified(Self.verified), vision: .verified(Self.verified))
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        let before = ModelManagerModel.timings(model.rows[0].state)
        #expect(ModelManagerModel.timingText(before?.downloadMs) == "1.5 s")
        #expect(ModelManagerModel.timingText(before?.verificationMs) == "300 ms")
        #expect(ModelManagerModel.timingText(before?.coldLoadMs) == "not measured")
        #expect(ModelManagerModel.timingText(before?.shaderCompileMs) == "not measured")
        #expect(ModelManagerModel.timingText(before?.warmResponseMs) == "not measured")
        #expect(before?.measuredOn == nil)
        #expect(ModelManagerModel.timingText(nil) == ModelManagerModel.notMeasured)

        #expect(model.canMeasure(model.rows[0]))
        await model.measure("text")
        let after = ModelManagerModel.timings(model.rows[0].state)
        #expect(ModelManagerModel.timingText(after?.coldLoadMs) == "2.1 s")
        #expect(ModelManagerModel.timingText(after?.shaderCompileMs) == "640 ms")
        #expect(ModelManagerModel.timingText(after?.warmResponseMs) == "180 ms")
        #expect(after?.measuredOn?.contains("Apple M3 Max") == true)
        #expect(model.status == "Measured text: cold load 2.1 s, shader warm-up 640 ms, warm reply 180 ms.")
        #expect(ModelManagerModel.shaderHelp.contains("not GPU compile time alone"))
    }

    @Test func onlyAVerifiedModelOfTheActiveProfileCanBeMeasured() async {
        let backend = Self.backend(text: .installedUnverified, vision: .verified(Self.verified))
        backend.rows.append(Self.row("spare", state: .verified(Self.verified)))
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        #expect(!model.canMeasure(model.rows[0]))  // never load an unverified model
        #expect(model.canMeasure(model.rows[1]))
        #expect(!model.canMeasure(model.rows[2]))  // not in the active profile
    }

    @Test func licenceNoticesComeFromTheCatalogEntry() {
        #expect(ModelManagerModel.licenceNotice(spdx: "Apache-2.0", files: ["README.md"])
            == "Licence: Apache-2.0, as stated in README.md. May be included in an offline bundle. Offline bundles carry Apache-2.0 models only.")
        #expect(ModelManagerModel.licenceNotice(spdx: "Qwen-Research", files: []).contains("Not included in offline bundles."))
    }

    // MARK: - Profiles and first run

    @Test func selectingAProfileWithAMissingModelSurfacesTheReason() async {
        let backend = Self.backend()
        backend.profileError = ModelManagerMessage(text: "org/text is not installed and verified at its pinned commit. Install it first.")
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        await model.select(profile: "pair")
        #expect(model.status == "org/text is not installed and verified at its pinned commit. Install it first.")
        #expect(model.selectedProfile?.blockingEntryIDs == ["text", "vision"])
    }

    @Test func firstRunCanContinueWithoutAModel() async {
        let backend = Self.backend()
        let model = ModelManagerModel(backend: backend)
        #expect(!model.isFirstRun)  // nothing loaded yet
        await model.refresh()
        #expect(model.isFirstRun)
        #expect(ModelManagerModel.firstRunNotice == "You can use the app without a model; the agent features need one.")
        model.continueWithoutModel()
        #expect(backend.calls == ["setup:none"])
        #expect(!model.isFirstRun)
        #expect(model.status == ModelManagerModel.withoutModelText)
        await model.refresh()
        #expect(!model.isFirstRun)
    }

    @Test func choosingTheSystemModelNeedsItAvailableAndNeverRetries() async {
        let preconditions: [SystemModelStatus: String] = [
            .deviceNotEligible: "can’t run Apple’s on-device model",
            .appleIntelligenceNotEnabled: "turn it on in System Settings",
            .modelNotReady: "not ready yet",
            .unsupportedLocale: "language or region",
        ]
        for (status, fragment) in preconditions {
            let backend = Self.backend()
            backend.systemModel = status
            let model = ModelManagerModel(backend: backend)
            await model.refresh()
            model.chooseSystemModel()
            #expect(model.status == ModelManagerModel.systemText(status))
            #expect(model.status?.contains(fragment) == true, "\(status)")
            #expect(backend.calls.isEmpty, "\(status) recorded a choice")
            #expect(model.isFirstRun)
        }
        let backend = Self.backend()
        backend.profiles.append(ProfileRow(id: "system-local", name: "System", textEntryID: nil, visionEntryID: nil,
                                          recommended: false, selectable: true, blockingEntryIDs: []))
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        await model.chooseSystemModel()?.value
        #expect(backend.calls == ["profile:system-local", "setup:system"])
        #expect(backend.selectedProfileID == "system-local" && backend.profileChosen)
        #expect(!model.isFirstRun)
    }

    @Test func systemChoiceDoesNotClaimSuccessWithoutASelectedProfile() async {
        let missing = Self.backend()
        let missingModel = ModelManagerModel(backend: missing)
        await missingModel.refresh()
        #expect(missingModel.chooseSystemModel() == nil)
        #expect(missing.calls.isEmpty && missingModel.isFirstRun)
        #expect(missingModel.status?.contains("catalog") == true)
        let failed = Self.backend()
        failed.profiles.append(ProfileRow(id: "system-local", name: "System", textEntryID: nil, visionEntryID: nil,
                                         recommended: false, selectable: true, blockingEntryIDs: []))
        failed.profileError = ModelManagerMessage(text: "Selection could not be saved")
        let failedModel = ModelManagerModel(backend: failed)
        await failedModel.refresh()
        await failedModel.chooseSystemModel()?.value
        #expect(failed.calls == ["profile:system-local"])
        #expect(failed.setupChoice == nil && failedModel.isFirstRun)
        #expect(failed.selectedProfileID == "pair" && !failed.profileChosen)
        #expect(failedModel.status?.contains("could not be saved") == true)
    }

    @Test func anOlderWaitingInstallCannotOverrideTheNewerSystemOrNoneChoice() async throws {
        for useSystem in [true, false] {
            let backend = Self.backend(vision: .verified(Self.verified))
            backend.profiles.append(ProfileRow(id: "system-local", name: "System", textEntryID: nil, visionEntryID: nil,
                                              recommended: false, selectable: true, blockingEntryIDs: []))
            let model = ModelManagerModel(backend: backend)
            await model.refresh()
            let older = model.chooseProfile("pair")
            for _ in 0..<1000 {
                if backend.held["text"] != nil { break }
                await Task.yield()
            }
            let held = try #require(backend.held["text"])
            if useSystem { await model.chooseSystemModel()?.value }
            else { await model.continueWithoutModel()?.value }
            backend.set("text", .verified(Self.verified))
            held.yield(.installed(Self.verified)); held.finish()
            await older.value
            #expect(!backend.calls.contains("profile:pair"))
            let expectedChoice: SetupChoice = useSystem ? .system : .none
            #expect(backend.setupChoice == expectedChoice)
            #expect(backend.selectedProfileID == (useSystem ? "system-local" : "pair"))
        }
    }

    @Test func aNewerSystemChoiceWaitsForAnAlreadyIssuedProfileWrite() async throws {
        let backend = Self.backend(text: .verified(Self.verified), vision: .verified(Self.verified))
        backend.profiles.append(ProfileRow(id: "system-local", name: "System", textEntryID: nil, visionEntryID: nil,
                                          recommended: false, selectable: true, blockingEntryIDs: []))
        backend.heldProfileID = "pair"
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        let older = model.chooseProfile("pair")
        for _ in 0..<1000 {
            if backend.profileGate != nil { break }
            await Task.yield()
        }
        let gate = try #require(backend.profileGate)
        let newer = try #require(model.chooseSystemModel())
        #expect(!backend.calls.contains("profile:system-local"))
        gate.resume(); backend.profileGate = nil
        await newer.value; await older.value
        #expect(backend.calls.filter { $0.hasPrefix("profile:") } == ["profile:pair", "profile:system-local"])
        #expect(!backend.calls.contains("setup:profile(id: \"pair\")"))
        #expect(backend.selectedProfileID == "system-local" && backend.setupChoice == .system)
    }

    @Test func choosingAProfileInstallsItsModelsThenSelectsIt() async {
        let backend = Self.backend(vision: .verified(Self.verified))
        backend.script["text"] = [.queued, Self.download(10_000), .installing, .installed(Self.verified)]
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        await model.chooseProfile("pair").value
        #expect(backend.calls == ["install:text", "profile:pair", "setup:profile(id: \"pair\")"])
        #expect(model.snapshot?.profileChosen == true)
        #expect(!model.isFirstRun)
    }

    @Test func aProfileWhoseInstallFailsIsNotSelected() async {
        let backend = Self.backend()
        let disk = "Not enough disk space: free 1 GB more (6 GB needed, 5 GB available), then try again."
        backend.script["text"] = [.queued, .failed(message: disk)]
        let model = ModelManagerModel(backend: backend)
        await model.refresh()
        await model.chooseProfile("pair").value
        #expect(backend.calls == ["install:text"])
        #expect(model.status == disk)
        #expect(model.isFirstRun)
    }

    @Test func anUnreadableStoreLeavesTheAppUsable() async {
        @MainActor final class Broken: ModelManagerBackend {
            func load() async throws -> ModelManagerSnapshot { throw ModelManagerMessage(text: "catalog missing") }
            func install(entryID: String) throws -> AsyncStream<InstallProgressEvent> { AsyncStream { $0.finish() } }
            func importBundle(at: URL, entryID: String) throws -> AsyncStream<InstallProgressEvent> { AsyncStream { $0.finish() } }
            func cancel(entryID: String) {}
            func verify(entryID: String) async throws -> VerifiedTimings { throw ModelManagerMessage(text: "x") }
            func deletionImpact(entryID: String) async throws -> DeletionImpact { throw ModelManagerMessage(text: "x") }
            func remove(entryID: String, impact: DeletionImpact) async throws {}
            func setProfile(id: String) async throws {}
            func measure(entryID: String) async throws -> VerifiedTimings { throw ModelManagerMessage(text: "x") }
            func recordSetupChoice(_ choice: SetupChoice) throws {}
        }
        let model = ModelManagerModel(backend: Broken())
        await model.refresh()
        #expect(model.unavailable?.contains("catalog missing") == true)
        #expect(model.unavailable?.contains("Maps are not affected") == true)
        #expect(!model.isFirstRun)
        #expect(model.rows.isEmpty)
    }
}

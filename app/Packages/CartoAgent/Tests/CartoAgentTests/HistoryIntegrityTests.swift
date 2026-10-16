// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import CartoEngine
import Synchronization
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
struct HistoryIntegrityTests {
    @Test func anotherServiceNeverReconcilesOrExpiresAnActuallyOwnedConversation() throws {
        let directory = try TemporaryDirectory()
        let first = ConversationFixtures.service(directory), second = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(first, id)
        let conversation = try store.createConversation(title: "Actual live owner")
        let owned = try store.beginOwnedRun(conversationID: conversation, model: ConversationFixtures.model, goal: "Held", baseRevision: 0)
        let approval = ApprovalRecord(runID: owned.0, key: .init(runID: owned.0, index: 1),
            capabilityID: "agent.history.remove", effect: "file_overwrite", bindingSHA256: "actual-pending")
        try store.requestApproval(approval)
        let (peer, report) = try ConversationFixtures.open(second, id)
        #expect(report.isEmpty && peer.run(owned.0)?.state == .running)
        #expect(peer.pendingApprovals().map(\.id) == [approval.id])
        withExtendedLifetime(owned.1) {}
    }

    @Test func retentionIsOneSavedMacSettingAcrossServiceInstancesAndAliases() throws {
        let directory = try TemporaryDirectory()
        let first = ConversationFixtures.service(directory), second = ConversationFixtures.service(directory)
        _ = try first.setRetention(.init(days: 90))
        #expect(second.retention.days == 90)
        _ = try second.setRetention(.init(days: nil))
        #expect(first.retention.days == nil)
    }

    private final class HeldExport: ExportListener, Sendable {
        let entered = DispatchSemaphore(value: 0)
        let release = DispatchSemaphore(value: 0)
        private let first = Mutex(true)
        func progress(done: UInt32, total: UInt32) -> Bool {
            if first.withLock({ value in let first = value; value = false; return first }) {
                entered.signal()
                release.wait()
            }
            return false
        }
        func cancelRequested() -> Bool { false }
    }

    private func runOwnedExport(store: ConversationStore, conversation: UUID, job: RasterExportJob,
                                path: String, listener: HeldExport) throws -> Task<Bool, Never> {
        let activity = try store.retainActivity(conversationID: conversation)
        return Task.detached {
            withExtendedLifetime(activity) {
                do { _ = try job.run(path: path, listener: listener); return false }
                catch { return true }
            }
        }
    }

    @Test func actualHeldExportProtectsTerminalHistoryUntilItsPhysicalCallbackSettles() async throws {
        let (engine, _, directory) = try BridgeFixtures.engineWithSquare()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, engine.documentId())
        let fixture = try ConversationFixtures.seed(store)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let bridge = coordinator.attach(to: engine)
        defer { bridge.detach() }
        let job = try engine.prepareRasterExport(options: RasterExportOptions(format: .png,
            size: .pixels(width: 64, height: 64, dpi: 72), bits: 8, background: nil, worldFile: false, extent: nil))
        let listener = HeldExport()
        defer { listener.release.signal() }
        let output = directory.url.appendingPathComponent("actual-held.png")
        let worker = try runOwnedExport(store: store, conversation: fixture.conversation, job: job, path: output.path, listener: listener)
        let entered = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                continuation.resume(returning: listener.entered.wait(timeout: .now() + 10) == .success)
            }
        }
        try #require(entered, "The actual engine export must enter its physical callback")
        let record = try #require(engine.jobList().first { $0.kind == .export && $0.state == .running })
        #expect(try engine.cancelJob(jobId: record.id))
        try store.endRun(fixture.run, state: .cancelled, finalRevision: engine.revision(), transcript: nil)
        let physical = await bridge.physicalSettlementSnapshot()
        #expect(!physical.isQuiescent && physical.registries.contains { $0.physicalLiveJobIDs.contains(record.id) })
        #expect(store.pendingApprovals().isEmpty && store.effects(runID: fixture.run).isEmpty)
        #expect(throws: ConversationStoreError.protectedHistory) { try store.removeConversation(fixture.conversation) }
        #expect(throws: ConversationStoreError.protectedHistory) { try service.remove(documentID: engine.documentId()) }
        listener.release.signal()
        #expect(await worker.value)
        #expect(await Coordination.eventually { @Sendable in
            let settled = await bridge.physicalSettlementSnapshot()
            return !store.hasActivityOwner(conversationID: fixture.conversation) && settled.isQuiescent
        })
        try service.remove(documentID: engine.documentId())
        #expect(!service.hasStore(documentID: engine.documentId()))
        #expect(!FileManager.default.fileExists(atPath: output.path))
    }

    @Test func failedFileRemovalRestoresRecordsAndTheSameHandlesAcrossCanonicalAliases() throws {
        let directory = try TemporaryDirectory()
        let root = directory.url.appendingPathComponent("Conversations", isDirectory: true)
        let service = ConversationService(rootDirectory: root, removeFile: { file in
            try FileManager.default.removeItem(at: file)
            throw CocoaError(.fileWriteNoPermission)
        })
        let id = ConversationFixtures.documentID()
        let (first, _) = try ConversationFixtures.open(service, id)
        let fixture = try ConversationFixtures.seed(first)
        try first.endRun(fixture.run, state: .completed, finalRevision: 3, transcript: nil)
        let alias = directory.url.appendingPathComponent("Alias")
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: root)
        let otherService = ConversationService(rootDirectory: alias)
        let (second, _) = try ConversationFixtures.open(otherService, id)
        let before = first.allEvents(), firstSession = first.sessionID, secondSession = second.sessionID
        #expect(throws: ConversationStoreError.self) { try service.remove(documentID: id) }
        #expect(first.isCurrent && second.isCurrent && service.hasStore(documentID: id))
        #expect(first.sessionID == firstSession && second.sessionID == secondSession)
        #expect(first.allEvents() == before && second.allEvents() == before)
        _ = try first.createConversation(title: "Still the same live file")
        #expect(second.conversations().contains { $0.title == "Still the same live file" })
    }

    @Test func ownedRunLeaseProtectsTerminalHistoryEvenWithoutAPendingSQLRow() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(service, id)
        let conversation = try store.createConversation(title: "Physical callback owner")
        var owned: (UUID, HistoryActivityLease)? = try store.beginOwnedRun(conversationID: conversation,
            model: ConversationFixtures.model, goal: "Owned fixture", baseRevision: 0)
        let run = try #require(owned?.0)
        try store.endRun(run, state: .cancelled, finalRevision: 0, transcript: nil)
        #expect(throws: ConversationStoreError.protectedHistory) { try store.removeConversation(conversation) }
        #expect(throws: ConversationStoreError.protectedHistory) { try service.remove(documentID: id) }
        #expect(owned != nil && service.hasStore(documentID: id))
        owned = nil
        try service.remove(documentID: id)
        #expect(!service.hasStore(documentID: id))
    }

    @Test func unreadableHistoryRefusesClearWithoutDiscardingUnknownBoundFacts() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(service, id)
        store.close()
        try Data("Owned damaged SQLite fixture".utf8).write(to: store.fileURL)
        let before = try Data(contentsOf: store.fileURL)
        #expect(throws: ConversationStoreError.protectedStateUnknown) { try service.remove(documentID: id) }
        #expect(service.hasStore(documentID: id))
        #expect(try Data(contentsOf: store.fileURL) == before)
    }

    @Test func inaccessibleHistoryCannotBeReportedAbsentOrAdmittedForRemoval() throws {
        let directory = try TemporaryDirectory(), service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, ConversationFixtures.documentID())
        let conversation = try store.createConversation(title: "Known private history")
        let before = store.allEvents(), admitted = Mutex(false)
        try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: service.rootDirectory.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: service.rootDirectory.path) }
        #expect(!FileManager.default.fileExists(atPath: store.fileURL.path), "The owned fixture must actually deny path search")
        #expect(throws: ConversationStoreError.protectedStateUnknown) {
            try service.remove(documentID: store.documentID, admitPublication: { admitted.withLock { $0 = true }; return true })
        }
        #expect(throws: ConversationStoreError.protectedStateUnknown) { try service.knownStoreExists(documentID: store.documentID) }
        #expect(throws: ConversationStoreError.protectedStateUnknown) { try service.removeAll() }
        #expect(throws: ConversationStoreError.protectedStateUnknown) { try service.prune() }
        let session = DocumentConversationSession(service: service, jobs: NoJobOutcomes())
        #expect(throws: ConversationStoreError.protectedStateUnknown) {
            try session.store(documentID: store.documentID, parentDocumentID: nil, currentRevision: 0, packagePath: nil)
        }
        let diagnostics = String(decoding: DiagnosticsExport.lines(service: service, documentID: nil, host: [:]), as: UTF8.self)
        #expect(diagnostics.contains("store.unavailable") && diagnostics.contains("protected_state_unknown"))
        #expect(!admitted.withLock { $0 })
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: service.rootDirectory.path)
        #expect(service.hasStore(documentID: store.documentID) && store.isCurrent)
        #expect(store.allEvents() == before && store.conversations().contains { $0.id == conversation })
    }

    @Test func confirmedMissingHistoryRemainsAnEmptyReadAndIdempotentRemoval() throws {
        let directory = try TemporaryDirectory(), service = ConversationFixtures.service(directory)
        let document = ConversationFixtures.documentID()
        #expect(try !service.knownStoreExists(documentID: document))
        #expect(try service.knownDocuments().isEmpty)
        let session = DocumentConversationSession(service: service, jobs: NoJobOutcomes())
        #expect(try session.store(documentID: document, parentDocumentID: nil, currentRevision: 0, packagePath: nil) == nil)
        let admitted = Mutex(false)
        try service.remove(documentID: document, admitPublication: { admitted.withLock { $0 = true }; return true })
        #expect(admitted.withLock { $0 })
        #expect(!FileManager.default.fileExists(atPath: service.rootDirectory.path))
    }

    @Test func retentionAndDeletionPreserveActiveRunsAcrossDocuments() throws {
        let directory = try TemporaryDirectory()
        let clock = TestClock()
        let service = ConversationFixtures.service(directory, clock: clock)
        let firstID = ConversationFixtures.documentID(), secondID = ConversationFixtures.documentID()
        let (first, _) = try ConversationFixtures.open(service, firstID)
        let (second, _) = try ConversationFixtures.open(service, secondID)
        let live = try ConversationFixtures.seed(first, title: "Live")
        let finished = try ConversationFixtures.seed(second, title: "Finished")
        let image = try first.addAttachment(eventID: live.prompt, kind: "thumbnail", mime: "image/png",
                                            data: Data(repeating: 0x54, count: 128), revision: 3)
        try second.endRun(finished.run, state: .completed, finalRevision: 3, transcript: nil)
        clock.advance(days: 40)
        let result = try service.setRetention(.init(days: 30, maxThumbnailBytesPerDocument: 0, maxThumbnailBytesTotal: 0))
        #expect(result.conversationsRemoved == 1 && result.pruningDiagnostic == nil)
        #expect(first.run(live.run)?.state == .running)
        #expect(first.events(conversationID: live.conversation).contains { $0.id == live.prompt })
        #expect(first.attachmentData(image) != nil)
        #expect(second.conversations().isEmpty)
        #expect(throws: ConversationStoreError.protectedHistory) { try first.removeConversation(live.conversation) }
        #expect(throws: ConversationStoreError.protectedHistory) { try service.remove(documentID: firstID) }
        #expect(service.hasStore(documentID: firstID))
    }

    @Test func terminalUnknownEffectsRemainProtectedUntilActualSettlement() throws {
        let directory = try TemporaryDirectory()
        let clock = TestClock()
        let service = ConversationFixtures.service(directory, clock: clock)
        let (store, _) = try ConversationFixtures.open(service, ConversationFixtures.documentID())
        let fixture = try ConversationFixtures.seed(store)
        let key = OperationKey(runID: fixture.run, index: 1)
        try store.setEffect(key, status: .unknown, jobID: "owned-callback", revisionBefore: 3, revisionAfter: nil,
                            flags: [EffectFlag.requiresInspection])
        try store.endRun(fixture.run, state: .cancelled, finalRevision: 3, transcript: nil)
        clock.advance(days: 40)
        try service.setRetention(.init(days: 30))
        #expect(store.run(fixture.run)?.state == .cancelled)
        #expect(throws: ConversationStoreError.protectedHistory) { try store.removeConversation(fixture.conversation) }
        try store.setEffect(key, status: .committed, jobID: "owned-callback", revisionBefore: 3, revisionAfter: 3, flags: [])
        clock.advance(days: 40)
        #expect(try service.prune(now: clock.now) == 1)
        #expect(store.run(fixture.run) == nil)
    }

    @Test func pendingApprovalProtectsATerminalConversation() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), ConversationFixtures.documentID())
        let fixture = try ConversationFixtures.seed(store)
        let approval = ApprovalRecord(runID: fixture.run, key: .init(runID: fixture.run, index: 1),
                                      capabilityID: "agent.history.remove", effect: "file_overwrite", bindingSHA256: "owned")
        try store.requestApproval(approval)
        try store.endRun(fixture.run, state: .cancelled, finalRevision: 3, transcript: nil)
        #expect(throws: ConversationStoreError.protectedHistory) { try store.removeConversation(fixture.conversation) }
        try store.resolveApproval(approval.id, state: .expired, reason: "Actual owner retired the request")
        try store.removeConversation(fixture.conversation)
        #expect(store.conversations().isEmpty)
    }

    @Test func removalInvalidatesOtherServiceHandlesAndCannotWriteIntoRecreatedHistory() throws {
        let directory = try TemporaryDirectory()
        let first = ConversationFixtures.service(directory), second = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let (old, _) = try ConversationFixtures.open(first, id)
        _ = try old.createConversation(title: "Historical")
        let (otherHandle, _) = try ConversationFixtures.open(second, id)
        try first.remove(documentID: id)
        let (fresh, _) = try ConversationFixtures.open(first, id)
        _ = try fresh.createConversation(title: "New incarnation")
        #expect(!old.isCurrent && !otherHandle.isCurrent && fresh.isCurrent)
        for stale in [old, otherHandle] {
            #expect(throws: ConversationStoreError.notFound("removed history handle")) {
                _ = try stale.createConversation(title: "Must never appear")
            }
        }
        #expect(fresh.conversations().map(\.title) == ["New incarnation"])
    }

    @Test func finalPublicationRefusalPreservesHistoryAndTheSavedRetentionPolicy() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(service, id)
        let conversation = try store.createConversation(title: "Kept")
        try service.setRetention(.init(days: 30))
        let path = service.rootDirectory.appendingPathComponent("retention.json")
        let before = try Data(contentsOf: path)
        #expect(throws: ConversationStoreError.publicationRefused) {
            try service.remove(documentID: id, admitPublication: { false })
        }
        #expect(throws: ConversationStoreError.publicationRefused) {
            try store.removeConversation(conversation, admitPublication: { false })
        }
        #expect(throws: ConversationStoreError.publicationRefused) {
            try service.setRetention(.init(days: 1), admitPublication: { false })
        }
        #expect(store.isCurrent && service.hasStore(documentID: id))
        #expect(store.conversations().map(\.id) == [conversation])
        #expect(service.retention.days == 30)
        #expect(try Data(contentsOf: path) == before)
    }
    @Test func productionRelayKeepsACompletedRunsOwnerAfterCloseUntilPhysicalRegistrationSettles() async throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let host = RunnerHost()
        let (store, _) = try ConversationFixtures.open(service, host.documentID())
        let conversation = try store.createConversation(title: "A completed callback still owns its history")
        var owned: (UUID, HistoryActivityLease)? = try store.beginOwnedRun(conversationID: conversation,
            model: ConversationFixtures.model, goal: "Actual relay ownership", baseRevision: 0)
        let run = try #require(owned?.0)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let control = FakeJobControl()
        let bridge = coordinator.attach(to: control)
        defer { bridge.detach() }
        let registration = try #require(control.registrations.first)
        var completed = Coordination.job("completed-but-physically-owned", state: .completed)
        completed.idempotencyKey = OperationKey(runID: run, index: 1).description
        registration.setSnapshots([JobRetirementSnapshot(registryId: "test-registry",
            jobs: [.init(job: completed, held: false)], sequence: 2, physicalLiveJobIds: [completed.id], settled: true)])
        let binding = try host.beginRun(documentID: host.documentID(), capabilityScope: .full)
        var monitor: AgentRunMonitor? = AgentRunMonitor(host: binding, scope: .full, documentID: host.documentID(),
            runID: run, limits: .init(), store: store, conversationID: conversation, initialRevision: 0,
            historyActivity: owned?.1, emit: { _, _ in })
        owned = nil
        let relay = AgentJobRelay(bridge: bridge)
        relay.register(try #require(monitor))
        #expect(monitor?.observeJob(JobEvent(sequence: 2, job: completed)) == true)
        try store.endRun(run, state: .completed, finalRevision: 0, transcript: nil)
        relay.close()
        monitor = nil
        #expect(store.hasActivityOwner(conversationID: conversation))
        #expect(throws: ConversationStoreError.protectedHistory) { try service.remove(documentID: host.documentID()) }
        // This is a real production relay and registration contract; the controlled
        // registration's physical proof, rather than a logical terminal row,
        // determines when that relay releases the store owner.
        registration.setSnapshots([JobRetirementSnapshot(registryId: "test-registry",
            jobs: [.init(job: completed, held: false)], sequence: 2, physicalLiveJobIds: [], settled: true)])
        #expect(await Coordination.eventually { @Sendable in !store.hasActivityOwner(conversationID: conversation) })
        try service.remove(documentID: host.documentID())
        #expect(!service.hasStore(documentID: host.documentID()))
        withExtendedLifetime(relay) {}
    }

    @Test func confirmedLegacyConversationFactsAlsoRequireExplicitRetirementBeforeHistoryRemoval() throws {
        let directory = try TemporaryDirectory(), clock = TestClock()
        let service = ConversationFixtures.service(directory, clock: clock)
        let (store, _) = try ConversationFixtures.open(service, ConversationFixtures.documentID())
        let conversation = try store.createConversation(title: "Existing confirmed facts")
        let event = try store.record(.init(conversationID: conversation, kind: .userPrompt, text: "Keep my manual choices"))
        let fact = try store.setConstraint(conversationID: conversation, text: "Keep my manual choices", sourceEventID: event)
        clock.advance(days: 40)
        #expect(try service.setRetention(.init(days: 30)).conversationsRemoved == 0)
        #expect(throws: ConversationStoreError.protectedHistory) { try store.removeConversation(conversation) }
        #expect(throws: ConversationStoreError.protectedHistory) { try service.remove(documentID: store.documentID) }
        let revocation = try store.record(.init(conversationID: conversation, kind: .userPrompt, text: "Retire that confirmed preference"))
        try store.retireConstraint(fact, eventID: revocation)
        try store.removeConversation(conversation)
        #expect(store.conversations().isEmpty)
    }

    /// Only ARC mutates this weak reference; concurrent reads use Swift's weak
    /// runtime. It grants no product ownership and cannot keep the relay alive.
    private final class WeakRelay: @unchecked Sendable {
        weak var value: AgentJobRelay?
        init(_ value: AgentJobRelay?) { self.value = value }
    }

    @Test func closingAnEmptyRelayReleasesItsOwnedConsumer() async {
        var relay: AgentJobRelay? = AgentJobRelay(bridge: nil)
        let weakRelay = WeakRelay(relay)
        relay?.close()
        relay = nil
        #expect(await Coordination.eventually { @Sendable in weakRelay.value == nil })
    }

    @Test func lastRelayOwnerDropCannotLoseQueuedTerminalEvidenceAfterPhysicalSettlement() async throws {
        let directory = try TemporaryDirectory(), host = RunnerHost()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, host.documentID())
        let conversation = try store.createConversation(title: "Last external runner owner")
        var owned: (UUID, HistoryActivityLease)? = try store.beginOwnedRun(conversationID: conversation,
            model: ConversationFixtures.model, goal: "Retain terminal callback evidence", baseRevision: 0)
        let run = try #require(owned?.0), key = OperationKey(runID: run, index: 1)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let control = FakeJobControl(), release = Latch(), callbackEntered = Mutex(false)
        let bridge = coordinator.attach(to: control)
        defer { release.open(); bridge.detach() }
        let registration = try #require(control.registrations.first)
        var queued = Coordination.job("owned-terminal-queue", state: .queued)
        queued.idempotencyKey = key.description
        var completed = queued
        completed.state = .completed
        registration.setSnapshots([JobRetirementSnapshot(registryId: "test-registry",
            jobs: [.init(job: queued, held: false)], sequence: 1, physicalLiveJobIds: [queued.id], settled: true)])
        let binding = try host.beginRun(documentID: host.documentID(), capabilityScope: .full)
        var monitor: AgentRunMonitor? = AgentRunMonitor(host: binding, scope: .full, documentID: host.documentID(),
            runID: run, limits: .init(), store: store, conversationID: conversation, initialRevision: 0,
            historyActivity: owned?.1, emit: { _, _ in })
        owned = nil
        try monitor?.prepareMetadata()
        #expect(monitor?.beforeInvocation(operationID: "export.raster.run", argumentsJSON: "{}", expectedRevision: 0, key: key.description) == nil)
        monitor?.resolved(operationID: "export.raster.run", argumentsJSON: "{}", expectedRevision: 0,
            key: key.description, outcome: .jobStarted(jobID: queued.id, kind: "export"))
        var relay: AgentJobRelay? = AgentJobRelay(bridge: bridge)
        let weakRelay = WeakRelay(relay)
        relay?.setUpdated { _ in
            let first = callbackEntered.withLock { value in let first = !value; value = true; return first }
            if first { await release.wait() }
        }
        relay?.register(try #require(monitor))
        #expect(bridge.admit(request: Coordination.admissionRequest(for: queued), live: []) == .admit)
        bridge.jobChanged(event: .init(sequence: 1, job: queued))
        try #require(await Coordination.eventually { @Sendable in callbackEntered.withLock { $0 } })
        try store.endRun(run, state: .cancelled, finalRevision: 0, transcript: nil)
        relay?.close()
        // The real relay inbox is blocked in its first callback. Its actual
        // terminal message is enqueued before the registration releases owners.
        bridge.jobChanged(event: .init(sequence: 2, job: completed))
        registration.setSnapshots([JobRetirementSnapshot(registryId: "test-registry",
            jobs: [.init(job: completed, held: false)], sequence: 2, physicalLiveJobIds: [], settled: true)])
        bridge.detach()
        try #require(await Coordination.eventually { @Sendable in registration.cleared })
        relay = nil
        monitor = nil
        release.open()
        #expect(await Coordination.eventually { @Sendable in
            store.effect(key)?.status == .committed && !store.hasActivityOwner(conversationID: conversation) && weakRelay.value == nil
        })
        #expect(store.run(run)?.state == .cancelled, "The stopped run and completed issued effect are separate facts")
        #expect(store.events(conversationID: conversation).contains {
            $0.kind == .toolResult && $0.payload?.json.contains("completed") == true
        })
        try service.remove(documentID: host.documentID())
        #expect(!service.hasStore(documentID: host.documentID()))
    }

}

// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Synchronization
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(1)), .serialized)
struct ConversationFixtureLifetimeTests {
    enum BodyFailure: Error, Equatable { case expected }

    struct Witness: Sendable {
        let runner: AgentRunner
        let coordinator: ResourceCoordinator
        let store: ConversationStore
        let directory: URL
        let run: UUID
    }

    @Test func everyReopenedHandleClosesBeforeTheOwnedFilesAreRemoved() async throws {
        let stores = Mutex<[ConversationStore]>([])
        let path = Mutex<URL?>(nil)
        try await ConversationFixtureScope.withScope {
            let directory = try TemporaryDirectory()
            path.withLock { $0 = directory.url }
            let id = ConversationFixtures.documentID()
            let (first, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id)
            let seeded = try ConversationFixtures.seed(first)
            try first.endRun(seeded.run, state: .completed, finalRevision: 4, transcript: nil)
            let (reopened, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 4)
            #expect(first !== reopened && reopened.run(seeded.run)?.state == .completed)
            stores.withLock { $0 = [first, reopened] }
        }
        #expect(!FileManager.default.fileExists(atPath: try #require(path.withLock { $0 }).path))
        for store in stores.withLock({ $0 }) {
            #expect(throws: ConversationStoreError.self) { _ = try store.createConversation(title: "Already closed") }
        }
    }

    @Test func throwingFromAPausedRunStillSettlesCancellationBeforeClosingItsStore() async throws {
        let captured = Mutex<Witness?>(nil)
        await #expect(throws: BodyFailure.expected) {
            try await ConversationFixtureScope.withScope {
                let witness = try await Self.paused()
                captured.withLock { $0 = witness }
                throw BodyFailure.expected
            }
        }
        let witness = try #require(captured.withLock { $0 })
        #expect(await witness.runner.stage == .cancelled)
        #expect((await witness.coordinator.snapshot()).leases.isEmpty)
        #expect(!FileManager.default.fileExists(atPath: witness.directory.path))
        #expect(throws: ConversationStoreError.self) { _ = try witness.store.createConversation(title: "Closed after failure") }
    }

    @Test func cleanupWaitsForTheActualEnteredNativeCallbackBeforeRemovingSQLite() async throws {
        let entered = Latch(), release = Latch(), cleanupStarted = Latch()
        defer { release.open() }
        let captured = Mutex<Witness?>(nil)
        let callbackWasRetained = Mutex(false)
        let cleaning = Task {
            defer { cleanupStarted.open() }
            try await ConversationFixtureScope.withScope {
                let fixture = try await AgentRunnerTests.harness([
                    FakeTurn(steps: [.toolCall(name: "document_package_save", argumentsJSON: #"{"path":"/tmp/fixture-owned-native.bcarto"}"#)]),
                ], outcomes: ["document.package.save": [.needsInput(field: "host_request_id", question: "Choose target")]])
                let events = fixture.runner.subscribe()
                let run = try await fixture.runner.start(goal: "Save", profile: AgentRunnerTests.profile)
                _ = try await AgentRunnerTests.wait(events) { if case .question = $0.value { true } else { false } }
                let witness = Witness(runner: fixture.runner, coordinator: fixture.coordinator, store: fixture.store,
                                      directory: fixture.directory.url, run: run)
                captured.withLock { $0 = witness }
                let resuming = Task {
                    try await fixture.runner.resumeHostInputAsync { _ in
                        entered.open()
                        await release.wait()
                        return .success(revision: 0, result: .null, summary: "Actual entered callback completed")
                    }
                    callbackWasRetained.withLock { $0 = fixture.store.effects(runID: run).first?.status == .committed }
                }
                ConversationFixtureScope.current?.settle(resuming)
                await entered.wait()
                ConversationFixtureScope.current?.beforeStop { cleanupStarted.open() }
            }
        }
        ConversationFixtureScope.current?.settle(cleaning)
        await cleanupStarted.wait()
        let witness = try #require(captured.withLock { $0 })
        // The issued callback is deliberately still held. Cleanup may revoke new
        // work, but it must leave this connection and its files usable until return.
        #expect(FileManager.default.fileExists(atPath: witness.store.fileURL.path))
        #expect(witness.store.run(witness.run)?.state == .running)
        #expect(witness.store.effects(runID: witness.run).first?.status == .prepared)
        release.open()
        try await cleaning.value
        #expect(callbackWasRetained.withLock { $0 })
        #expect(await witness.runner.stage == .cancelled)
        #expect(!FileManager.default.fileExists(atPath: witness.directory.path))
    }

    @Test func cleanupRetiresVisionAndTheActualReplacementTextResident() async throws {
        let captured = Mutex<Witness?>(nil)
        try await ConversationFixtureScope.withScope {
            let fixture = try await AgentRunnerTests.harness([
                FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Choose a view.","options":[]}"#)]),
            ])
            await fixture.coordinator.register(Fixtures.visionProvider([
                FakeTurn(steps: [.text("The preview has a visible line.")]),
            ]), role: .vision)
            var profile = AgentRunnerTests.profile
            profile.vision = Fixtures.visionIdentity.reference
            let waiting = fixture.runner.subscribe()
            let original = try await fixture.runner.start(goal: "Inspect the map", profile: profile)
            _ = try await AgentRunnerTests.wait(waiting) { if case .question = $0.value { true } else { false } }
            #expect(try await fixture.runner.critique(Prompt("Describe this preview")).text == "The preview has a visible line.")

            let reference = ModelReference(kind: .mlx, repo: "test/fixture-replacement")
            let provider = FakeModelProvider(model: FakeLanguageModel(script: [FakeTurn(steps: [.text("Replacement response.")])],
                capabilities: [.toolCalling, .guidedGeneration]), identity: ModelIdentity(reference: reference, runtime: "fake"))
            await fixture.coordinator.register(provider, role: .text)
            let events = fixture.runner.subscribe()
            try await fixture.runner.switchModel(profile: ModelProfile(id: "fixture-replacement", name: "Replacement fake",
                                                                       text: reference, vision: Fixtures.visionIdentity.reference))
            var replacement: UUID?
            for await event in events {
                if event.runID != original, case .ended(let summary) = event.value {
                    #expect(summary.stage == .completed)
                    replacement = event.runID
                    break
                }
            }
            let run = try #require(replacement)
            #expect(fixture.store.run(original)?.state == .cancelled && fixture.store.run(run)?.state == .completed)
            let resources = await fixture.coordinator.snapshot()
            #expect(resources.residentModels[.text]?.reference == reference)
            #expect(resources.residentModels[.vision]?.reference == Fixtures.visionIdentity.reference)
            #expect(resources.leases.isEmpty)
            captured.withLock { $0 = Witness(runner: fixture.runner, coordinator: fixture.coordinator, store: fixture.store,
                                            directory: fixture.directory.url, run: run) }
        }
        let witness = try #require(captured.withLock { $0 })
        let resources = await witness.coordinator.snapshot()
        #expect(resources.residentModels.isEmpty && resources.reservations.isEmpty && resources.leases.isEmpty)
        #expect(!FileManager.default.fileExists(atPath: witness.directory.path))
        #expect(throws: ConversationStoreError.self) { _ = try witness.store.createConversation(title: "Closed after both providers retired") }
    }

    @Test func cancelledCleanupRetainsTheOwnedFilesAndOpenHandleForDiagnosis() async throws {
        let scope = ConversationFixtureScope()
        let retained = Mutex<ConversationStore?>(nil)
        let path = Mutex<URL?>(nil)
        let cancelled = Task {
            try await ConversationFixtureScope.$current.withValue(scope) {
                let directory = try TemporaryDirectory()
                let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), ConversationFixtures.documentID())
                retained.withLock { $0 = store }; path.withLock { $0 = directory.url }
            }
            withUnsafeCurrentTask { $0?.cancel() }
            await #expect(throws: CancellationError.self) { try await scope.cleanUp() }
        }
        ConversationFixtureScope.current?.settle(cancelled)
        try await cancelled.value
        let store = try #require(retained.withLock { $0 })
        let directory = try #require(path.withLock { $0 })
        #expect(FileManager.default.fileExists(atPath: store.fileURL.path))
        let conversation = try store.createConversation(title: "Cleanup was not proof of settlement")
        #expect(store.conversations().map(\.id) == [conversation])
        // A later uncancelled, explicit cleanup owns the eventual close/removal.
        try await scope.cleanUp()
        #expect(!FileManager.default.fileExists(atPath: directory.path))
        #expect(throws: ConversationStoreError.self) { _ = try store.createConversation(title: "Now closed") }
    }

    @Test func independentConcurrentScopesNeverCancelOrDeleteAnotherDocumentsFixture() async throws {
        let readyA = Latch(), readyB = Latch(), releaseA = Latch(), releaseB = Latch()
        defer { releaseA.open(); releaseB.open() }
        let capturedA = Mutex<Witness?>(nil), capturedB = Mutex<Witness?>(nil)
        let first = Task {
            defer { readyA.open() }
            try await ConversationFixtureScope.withScope {
                let witness = try await Self.paused()
                capturedA.withLock { $0 = witness }; readyA.open()
                await releaseA.wait()
            }
        }
        let second = Task {
            defer { readyB.open() }
            try await ConversationFixtureScope.withScope {
                let witness = try await Self.paused()
                capturedB.withLock { $0 = witness }; readyB.open()
                await releaseB.wait()
            }
        }
        ConversationFixtureScope.current?.settle(first)
        ConversationFixtureScope.current?.settle(second)
        await readyA.wait(); await readyB.wait()
        let a = try #require(capturedA.withLock { $0 }), b = try #require(capturedB.withLock { $0 })
        #expect(a.store.documentID != b.store.documentID && a.directory != b.directory)
        // The second private coordinator may own additional model roles. The
        // first scope must leave those residents alone; the second scope must
        // retire them too when its own actual work is finished.
        await b.coordinator.register(Fixtures.visionProvider([]), role: .vision)
        let vision = try await b.coordinator.acquireModel(role: .vision, priority: .userRequest)
        await b.coordinator.release(vision)
        #expect((await b.coordinator.snapshot()).residentModels[.vision]?.reference == Fixtures.visionIdentity.reference)
        releaseA.open(); try await first.value
        #expect(await a.runner.stage == .cancelled)
        #expect(!FileManager.default.fileExists(atPath: a.directory.path))
        #expect(await b.runner.stage == .waitingForInput)
        #expect((await b.coordinator.snapshot()).residentModels[.vision]?.reference == Fixtures.visionIdentity.reference)
        #expect(b.store.run(b.run)?.state == .running)
        #expect(FileManager.default.fileExists(atPath: b.store.fileURL.path))
        releaseB.open(); try await second.value
        #expect(await b.runner.stage == .cancelled)
        let resources = await b.coordinator.snapshot()
        #expect(resources.residentModels.isEmpty && resources.reservations.isEmpty && resources.leases.isEmpty)
        #expect(!FileManager.default.fileExists(atPath: b.directory.path))
    }

    static func paused() async throws -> Witness {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which layer?","options":[]}"#)]),
        ])
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Inspect", profile: AgentRunnerTests.profile)
        _ = try await AgentRunnerTests.wait(events) { if case .question = $0.value { true } else { false } }
        return Witness(runner: fixture.runner, coordinator: fixture.coordinator, store: fixture.store,
                       directory: fixture.directory.url, run: run)
    }
}

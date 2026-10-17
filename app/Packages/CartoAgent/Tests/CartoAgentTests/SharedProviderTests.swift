// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
struct SharedProviderTests {
    @Test func verifiedDefaultCandidateNeedsAnExplicitChoiceBeforeProviderPreparation() async throws {
        let setup = try ModelManagementTests.Setup()
        try await setup.installAll()
        #expect(try ProfileStore(url: setup.text.store.profileURL).load() == nil)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let active = ScriptedProvider(role: .text, repo: "other-document/active")
        try await coordinator.ensureProvider(active, role: .text)
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        let generation = try await coordinator.generate(Coordination.request(), lease: lease)

        let refusal = await #expect(throws: ModelManagement.ProviderPreparationError.self) {
            try await setup.management.prepareSelectedProviders(on: coordinator)
        }
        #expect(refusal == .noSelectedProfile)
        #expect(refusal?.localizedDescription.contains("Choose a local model profile") == true)
        #expect(active.loads == 1 && active.unloads == 0 && !generation.isFinished)
        #expect(await coordinator.snapshot().leases.count == 1)
        #expect(try ProfileStore(url: setup.text.store.profileURL).load() == nil)
        #expect(await setup.management.list().allSatisfy { $0.state.isVerified })
        await coordinator.release(lease)
        active.finish(generation); _ = try await generation.result()
    }

    @Test func unreadableSelectedProfileCannotFallBackOrRetireAnotherDocumentsProvider() async throws {
        let setup = try ModelManagementTests.Setup()
        try await setup.installAll()
        let invalid = Data("{not a saved profile}".utf8)
        try FileManager.default.createDirectory(at: setup.text.store.profileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try invalid.write(to: setup.text.store.profileURL)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let active = ScriptedProvider(role: .text, repo: "other-document/active")
        try await coordinator.ensureProvider(active, role: .text)
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        let generation = try await coordinator.generate(Coordination.request(), lease: lease)

        await #expect(throws: DecodingError.self) { try await setup.management.prepareSelectedProviders(on: coordinator) }
        #expect(active.loads == 1 && active.unloads == 0 && !generation.isFinished)
        #expect(await coordinator.snapshot().leases.count == 1)
        #expect(try Data(contentsOf: setup.text.store.profileURL) == invalid)
        #expect(await setup.management.list().allSatisfy { $0.state.isVerified })
        await coordinator.release(lease)
        active.finish(generation); _ = try await generation.result()
    }

    @Test func concurrentDocumentsReuseOneExactProviderWithoutRetiringLiveWork() async throws {
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let first = ScriptedProvider(role: .text, repo: "selected/exact")
        try await coordinator.ensureProvider(first, role: .text)
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        let generation = try await coordinator.generate(Coordination.request(), lease: lease)
        let duplicate = ScriptedProvider(role: .text, repo: "selected/exact")
        async let a: Void = coordinator.ensureProvider(duplicate, role: .text)
        async let b: Void = coordinator.ensureProvider(duplicate, role: .text)
        _ = try await (a, b)
        let secondLease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        #expect(first.loads == 1 && first.unloads == 0 && duplicate.loads == 0)
        #expect(!generation.isFinished)
        #expect(await coordinator.snapshot().leases.count == 2)
        await coordinator.release(lease); await coordinator.release(secondLease)
        first.finish(generation); _ = try await generation.result()
    }

    @Test func differentReferenceCannotReplaceAnotherDocumentsLeaseOrGeneration() async throws {
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let first = ScriptedProvider(role: .text, repo: "selected/first")
        let replacement = ScriptedProvider(role: .text, repo: "selected/second")
        try await coordinator.ensureProvider(first, role: .text)
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        let generation = try await coordinator.generate(Coordination.request(), lease: lease)
        let refusal = await #expect(throws: ResourceRefusal.self) { try await coordinator.ensureProvider(replacement, role: .text) }
        #expect(refusal?.reason == .busy(holder: .userRequest, role: .text))
        await coordinator.release(lease)
        await #expect(throws: ResourceRefusal.self) { try await coordinator.ensureProvider(replacement, role: .text) }
        #expect(!generation.isFinished && first.unloads == 0 && replacement.loads == 0)
        first.finish(generation); _ = try await generation.result()
        #expect(await Coordination.eventually {
            do { try await coordinator.ensureProvider(replacement, role: .text); return true }
            catch { return false }
        })
        let next = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        #expect(next.identity.reference == replacement.identity.reference)
        #expect(first.unloads == 1 && replacement.loads == 1)
        await coordinator.release(next)
    }

    @Test func selectedMissingProfileCannotReplaceAnotherDocumentsProviderOrInstallAnything() async throws {
        let setup = try ModelManagementTests.Setup()
        let selected = try #require(setup.catalog.profile(id: "fake-pair"))
        // Simulate a retained selected profile whose assets were removed/corrupted.
        try ProfileStore(url: setup.text.store.profileURL).save(selected)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let active = ScriptedProvider(role: .text, repo: "other-document/active")
        try await coordinator.ensureProvider(active, role: .text)
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        let missingRepository = setup.text.store.repoDirectory(repo: selected.text.repo)
        #expect(!FileManager.default.fileExists(atPath: missingRepository.path))
        let refusal = await #expect(throws: ResourceRefusal.self) { try await setup.management.prepareSelectedProviders(on: coordinator) }
        #expect(refusal?.reason == .providerUnavailable(.assetsMissing(repo: selected.text.repo, expectedPath: missingRepository.path)))
        #expect(active.unloads == 0)
        #expect(await coordinator.snapshot().leases.count == 1)
        #expect(await setup.management.profile() == selected)
        #expect(await setup.management.list().allSatisfy { $0.state == .missing })
        await coordinator.release(lease)
    }

    @Test func selectedCompleteButUnverifiedSnapshotIsRefusedBeforeProviderSetup() async throws {
        let setup = try ModelManagementTests.Setup()
        try await setup.installAll()
        let selected = try await setup.management.setProfile(id: "fake-pair")
        try setup.text.store.removeInstallRecord(repo: setup.text.entry.repo, commit: setup.text.entry.commit)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let refusal = await #expect(throws: ResourceRefusal.self) { try await setup.management.prepareSelectedProviders(on: coordinator) }
        #expect(refusal?.reason == .providerUnavailable(.unverified(repo: selected.text.repo)))
        #expect(await coordinator.snapshot().residentModels.isEmpty)
        #expect(await setup.management.profile() == selected)
    }

    @Test func recentConversationEventsAreBoundedChronologicalAndDoNotChangeRunState() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), ConversationFixtures.documentID())
        let conversation = try store.createConversation(title: "Long history")
        let run = try store.beginRun(conversationID: conversation, model: Fixtures.textIdentity, goal: "Inspect", baseRevision: 0)
        for index in 0..<220 { try store.record(ConversationEvent(conversationID: conversation, runID: run, kind: .agentResponse, text: "Response \(index)")) }
        let recent = store.recentEvents(conversationID: conversation, limit: 3)
        #expect(recent.map(\.text) == ["Response 217", "Response 218", "Response 219"])
        #expect(store.run(run)?.state == .running)
        #expect(store.recentEvents(conversationID: conversation, limit: -1).isEmpty)
    }
}

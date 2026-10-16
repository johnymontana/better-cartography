// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

/// Scripted lifecycle checks only; these durations are never hardware evidence.
struct ModelMeasurementTests {
    @Test func measurementKeepsTheRegisteredProfileProvider() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher,
            pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let selected = ScriptedProvider(role: .text)
        await coordinator.register(selected, role: .text)
        let measuring = Task { try await coordinator.measureModel(role: .text, reference: selected.identity.reference) }
        #expect(await Coordination.eventually { selected.active == 1 && selected.generationsStarted == 1 })
        selected.finishAllGenerations()
        #expect(await Coordination.eventually { selected.active == 1 && selected.generationsStarted == 2 })
        selected.finishAllGenerations()
        let measured = try await measuring.value
        #expect(measured.coldLoadMs >= 0 && measured.shaderCompileMs >= 0 && measured.warmResponseMs >= 0)
        #expect(await coordinator.snapshot().leases.isEmpty)
        let next = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        #expect(next.identity == selected.identity)
        #expect(selected.loads == 1, "measurement must not leave a temporary replacement registered")
        await coordinator.release(next)
        await coordinator.unload(reference: selected.identity.reference)
    }

    @Test func aNewProfileRegistrationDuringMeasurementIsNeverOverwritten() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher,
            pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let original = ScriptedProvider(role: .text, repo: "test/original")
        let replacement = ScriptedProvider(role: .text, repo: "test/new-profile")
        await coordinator.register(original, role: .text)
        let measuring = Task { try await coordinator.measureModel(role: .text, reference: original.identity.reference) }
        #expect(await Coordination.eventually { original.active == 1 })
        await coordinator.register(replacement, role: .text)
        await #expect(throws: CancellationError.self) { try await measuring.value }
        let next = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        #expect(next.identity == replacement.identity)
        #expect(original.unloadsWhileGenerating == 0)
        await coordinator.release(next)
        await coordinator.unload(reference: replacement.identity.reference)
    }

    @Test func deletionAfterASavedProfileChangeCancelsWarmupAndWaitsForPhysicalSettlement() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher,
            pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let setup = try ModelManagementTests.Setup(onUnload: { _, reference in await coordinator.unload(reference: reference) })
        try await setup.installAll()
        try await setup.management.setProfile(id: "fake-pair")
        let provider = ScriptedProvider(role: .text, reference: setup.text.entry.reference)
        provider.ignoreCancellation()
        await coordinator.register(provider, role: .text)
        let measuring = Task { try await coordinator.measureModel(role: .text, reference: setup.text.entry.reference) }
        #expect(await Coordination.eventually { provider.active == 1 })
        // This is the real management path: saving another valid profile does
        // not replace the coordinator registration or settle A's warm-up.
        try await setup.management.setProfile(id: "system-only")
        let impact = try await setup.management.deletionImpact(entryID: setup.text.entry.id)
        #expect(!impact.affectsActiveProfile)
        let deleted = Locked(false)
        let deleting = Task {
            try await setup.management.remove(entryID: setup.text.entry.id, consent: impact)
            deleted.withLock { $0 = true }
        }
        #expect(await recorder.wait { events in events.contains { if case .generationCancelled(_, reason: .removed) = $0 { true } else { false } } })
        #expect(!deleted.withLock { $0 })
        #expect(setup.text.exists(setup.text.snapshot), "cancel acknowledgement cannot remove files under a live generation")
        #expect(provider.active == 1 && provider.unloads == 0)
        provider.finishAllGenerations()
        try await deleting.value
        await #expect(throws: CancellationError.self) { try await measuring.value }
        #expect(!setup.text.exists(setup.text.snapshot))
        #expect(provider.unloadsWhileGenerating == 0)
        #expect(await coordinator.snapshot().leases.isEmpty)
    }
}

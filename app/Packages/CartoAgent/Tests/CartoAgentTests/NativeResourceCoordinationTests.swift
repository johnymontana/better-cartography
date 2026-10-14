// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Dispatch
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

struct NativeResourceCoordinationTests {
    private func profile(_ bytes: Int64 = 200) -> ResourceProfile {
        ResourceProfile(id: "native-test", physicalMemoryUpperBound: nil, residentModelLimit: 2,
                        weightsBudgetBytes: bytes, kvCacheBudgetBytes: bytes, declaredBudgetBytes: bytes)
    }
    private func ledger(_ bytes: Int64 = 200) -> ReservationLedger {
        ReservationLedger(profile: profile(bytes), pressure: FakeMemoryPressureSource(),
                          thermal: FakeThermalStateSource(), broadcaster: Broadcaster())
    }
    private func request(_ bytes: Int64, kind: ResourceKind = .preview,
                         priority: WorkPriority = .visibleUI) -> ReservationRequest {
        ReservationRequest(kind: kind, bytes: bytes, priority: priority, label: "native regression")
    }
    private func grant(_ ledger: ReservationLedger, bytes: Int64, scope: UInt64) throws -> Reservation {
        switch ledger.reserveNative(request(bytes), at: .now, scope: scope) {
        case .granted(let reservation): return reservation
        case .refused(let refusal, _): throw refusal
        }
    }

    @Test func parallelWeightsKVAndNativeReservationsShareOneAtomicBudget() throws {
        let store = ledger(100)
        let accepted = Mutex<[Reservation]>([])
        DispatchQueue.concurrentPerform(iterations: 48) { index in
            let kind: ResourceKind = index % 3 == 0 ? .modelWeights(.text) : index % 3 == 1 ? .kvCache(.text) : .preview
            let request = request(20, kind: kind)
            if let reservation = try? store.reserve(request, at: .now) {
                accepted.withLock { $0.append(reservation) }
            }
        }
        let reservations = accepted.withLock { $0 }
        #expect(reservations.count == 5)
        #expect(store.declaredBytes == 100)
        #expect(store.weightsBytes + store.kvBytes <= 100)
        for reservation in reservations { #expect(store.release(reservation.id)) }
        #expect(store.declaredBytes == 0 && store.weightsBytes == 0 && store.kvBytes == 0)
    }

    @Test func recoveryBeforeRefusalPublicationSurvivesOwnCleanupWithoutSpin() throws {
        let store = ledger(100)
        let own = try grant(store, bytes: 20, scope: 11)
        let other = try grant(store, bytes: 80, scope: 22)
        guard case .refused(_, let refusedEpoch) = store.reserveNative(request(30), at: .now, scope: 11) else {
            Issue.record("expected contention refusal"); return
        }
        #expect(refusedEpoch == 0)
        // External release races the native worker publishing its refusal.
        #expect(store.release(other.id))
        let externalEpoch = store.capacityEpoch(for: 11)
        #expect(externalEpoch > refusedEpoch)
        #expect(store.release(own.id))
        #expect(store.capacityEpoch(for: 11) == externalEpoch)
        // B/A/B/A retains the last different scope, without unbounded history.
        let a = try grant(store, bytes: 1, scope: 11)
        let b = try grant(store, bytes: 1, scope: 22)
        #expect(store.release(b.id))
        let nextExternalEpoch = store.capacityEpoch(for: 11)
        #expect(nextExternalEpoch > externalEpoch)
        #expect(store.release(a.id))
        #expect(store.capacityEpoch(for: 11) == nextExternalEpoch)
    }

    @Test func onlyOwnCleanupCannotRetryAFailedWorkScope() throws {
        let store = ledger(100)
        let own = try grant(store, bytes: 100, scope: 33)
        guard case .refused(_, let epoch) = store.reserveNative(request(1), at: .now, scope: 33) else {
            Issue.record("expected refusal"); return
        }
        #expect(store.release(own.id))
        #expect(store.capacityEpoch(for: 33) == epoch)
        #expect(store.capacityEpoch > epoch, "host/model input still observes real release")
    }

    @Test func boundedMetadataRejectsZeroByteFloodAndRepeatedRelease() throws {
        let store = ledger(1)
        var grants: [Reservation] = []
        for _ in 0..<ReservationLedger.reservationLimit { grants.append(try grant(store, bytes: 0, scope: 1)) }
        guard case .refused(let refusal, _) = store.reserveNative(request(0), at: .now, scope: 1) else {
            Issue.record("expected metadata bound"); return
        }
        #expect(refusal.reason == .reservationLimit(limit: ReservationLedger.reservationLimit))
        #expect(store.reservations.count == ReservationLedger.reservationLimit)
        for grant in grants { #expect(store.release(grant.id)) }
        #expect(!store.release(grants[0].id))
        #expect(store.reservations.isEmpty && store.declaredBytes == 0)
    }

    @Test func memoryAndThermalInputsRefuseBackgroundButKeepVisiblePriority() throws {
        let pressure = FakeMemoryPressureSource(), thermal = FakeThermalStateSource()
        let store = ReservationLedger(profile: profile(), pressure: pressure, thermal: thermal, broadcaster: Broadcaster())
        thermal.set(.serious)
        guard case .refused(let thermalRefusal, _) = store.reserveNative(request(1, priority: .background), at: .now, scope: 1) else {
            Issue.record("expected thermal refusal"); return
        }
        #expect(thermalRefusal.reason == .thermal(.serious))
        pressure.set(.critical)
        guard case .refused(let pressureRefusal, _) = store.reserveNative(request(1, priority: .userRequest), at: .now, scope: 2) else {
            Issue.record("expected pressure refusal"); return
        }
        #expect(pressureRefusal.reason == .pressure(.critical))
        let visible = try grant(store, bytes: 1, scope: 3)
        #expect(store.release(visible.id))
        let beforeRecovery = store.capacityEpoch(for: 3)
        pressure.set(.normal); thermal.set(.nominal)
        #expect(store.capacityEpoch(for: 3) > beforeRecovery)
    }

    @Test func knownWeightsAreReservedDuringSuspendedLoadAndRolledBackAfterFailure() async throws {
        let coordinator = ResourceCoordinator(profile: profile(), pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let provider = ScriptedProvider(role: .text, weightsBytes: 128)
        let gate = provider.holdLoads()
        provider.failLoads(.loadFailed("controlled failure"))
        await coordinator.register(provider, role: .text)
        let loading = Task { try await coordinator.acquireModel(role: .text, priority: .userRequest) }
        #expect(await Coordination.eventually { await coordinator.snapshot().declaredBytes == 128 })
        #expect(await coordinator.snapshot().residentModels.isEmpty)
        let source = coordinator.nativeResourceAdmission()
        let decision = source.reserve(request: NativeResourceRequest(kind: .preview, bytes: 80, priority: .visibleUi,
                                                                      label: "visible frame", scopeId: 51))
        guard case .refused = decision else { Issue.record("model load and native callback overcommitted"); gate.open(); return }
        gate.open()
        await #expect(throws: ResourceRefusal.self) { try await loading.value }
        #expect(provider.unloads == 1)
        #expect(await coordinator.snapshot().declaredBytes == 0)
        guard case .granted(let id) = source.reserve(request: NativeResourceRequest(kind: .preview, bytes: 80,
              priority: .visibleUi, label: "retry", scopeId: 52)) else { Issue.record("weights rollback did not recover"); return }
        source.release(leaseId: id)
        #expect(await coordinator.snapshot().declaredBytes == 0)
    }
}

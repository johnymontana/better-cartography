// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct TerrainAdmissionTests {
    private static func terrain(_ id: String, state: JobState) -> JobRecord {
        var job = Coordination.job(id, kind: .terrain, state: state, label: "Generate contours")
        job.operationId = "terrain.contours.run"
        return job
    }

    /// Exercise the actual admission callback and cross-document accounting. The
    /// fake supplies explicit physical ownership separately from logical outcomes;
    /// it does not claim that an actual CPU/GPU worker ran.
    @Test(arguments: [
        (false, MemoryPressureLevel.warning), (true, .warning),
        (false, .normal), (true, .normal),
    ])
    func terrainHoldsLaterHeavyWorkersThroughCancellationAndPhysicalSettlement(
        inline: Bool, pressure: MemoryPressureLevel
    ) async throws {
        for waitingKind in [JobKind.export, .import, .terrain] {
            let coordinator = ResourceCoordinator(
                profile: Coordination.higher, pressure: FakeMemoryPressureSource(pressure),
                thermal: FakeThermalStateSource(pressure == .normal ? .serious : .nominal)
            )
            let controls = [FakeJobControl(), FakeJobControl()]
            let bridges = controls.map { coordinator.attach(to: $0) }
            defer { bridges.forEach { $0.detach() } }
            let registration = try #require(controls[0].registrations.first)
            let terrain = Self.terrain("terrain", state: .queued)
            registration.setSnapshots([JobRetirementSnapshot(
                registryId: "test-registry", jobs: [], sequence: .max,
                physicalLiveJobIds: [terrain.id], settled: true
            )])
            #expect(bridges[0].admit(request: Coordination.admissionRequest(for: terrain, inline: inline), live: []) == .admit)
            // Before even the first queued event, its provisional grant counts in
            // another document's decision.
            #expect(coordinator.admission.current.runningExportOrImportCount == 1)
            let waiting = Coordination.job("waiting", kind: waitingKind, state: .queued)
            #expect(bridges[1].admit(request: Coordination.admissionRequest(for: waiting), live: []) == .hold)
            bridges[1].jobChanged(event: JobEvent(sequence: 1, job: waiting))
            bridges[0].jobChanged(event: JobEvent(sequence: 1, job: terrain))
            bridges[0].jobChanged(event: JobEvent(sequence: 2, job: Self.terrain(terrain.id, state: .running)))
            #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == [waiting.id] })

            #expect(try bridges[0].cancel(jobID: terrain.id))
            #expect(controls[0].cancelled == [terrain.id])
            bridges[0].jobChanged(event: JobEvent(sequence: 3, job: Self.terrain(terrain.id, state: .cancelling)))
            #expect(coordinator.admission.current.runningExportOrImportCount == 1)
            #expect(controls[1].released.isEmpty, "Cancellation acknowledgement cannot release a worker slot")

            bridges[0].jobChanged(event: JobEvent(sequence: 4, job: Self.terrain(terrain.id, state: .cancelled)))
            #expect(await Coordination.eventually { !(await coordinator.snapshot().liveJobIDs.contains(terrain.id)) })
            #expect(coordinator.admission.current.runningExportOrImportCount == 1)
            #expect(controls[1].released.isEmpty, "Even logical cancellation retains a still-owned handle")

            registration.setSnapshots([JobRetirementSnapshot(
                registryId: "test-registry", jobs: [], sequence: .max,
                physicalLiveJobIds: [], settled: true
            )])
            #expect(await Coordination.eventually { controls[1].released == [waiting.id] })
            #expect(coordinator.admission.current.runningExportOrImportCount == 1,
                    "Only the released waiting worker remains counted")
            #expect(coordinator.admission.current.heldExportOrImportCount == 0)
            #expect(controls[0].released.isEmpty)
        }
    }

    /// Inline work must never be held under the engine lock, even behind another
    /// heavy job. Critical pressure still refuses it, as with imports/exports.
    @Test(arguments: [false, true])
    func terrainAdmissionPreservesInlineAndCriticalRules(inline: Bool) {
        let request = Coordination.admissionRequest(for: Self.terrain("new", state: .queued), inline: inline)
        let running = Self.terrain("running", state: .running)
        let cancelling = Self.terrain("cancelling", state: .cancelling)
        func snapshot(_ pressure: MemoryPressureLevel, thermal: ThermalStateLevel = .nominal) -> AdmissionSnapshot {
            AdmissionSnapshot(pressure: pressure, declaredBytes: 0, budgetBytes: 1,
                              runningExportOrImportCount: 0, thermal: thermal)
        }
        #expect(AdmissionDecider.decide(request, live: [running], snapshot: snapshot(.normal)) == .admit)
        for job in [running, cancelling] {
            #expect(AdmissionDecider.decide(request, live: [job], snapshot: snapshot(.warning)) == (inline ? .admit : .hold))
            #expect(AdmissionDecider.decide(request, live: [job], snapshot: snapshot(.normal, thermal: .serious)) == (inline ? .admit : .hold))
        }
        #expect(AdmissionDecider.decide(request, live: [], snapshot: snapshot(.critical))
                == .refuse(reason: AdmissionDecider.criticalReason))
    }
}

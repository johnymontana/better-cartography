// Better Cartography — proprietary, see app/LICENSE.
// Debug builds only, like ProviderProbe.
#if DEBUG
import CartoEngine
import Foundation
import FoundationModels
import Synchronization

/// Native evidence for #325's coordinator, run from a debug build of the app:
///
///     Better Cartography -AgentProbe coordinator [-AgentResourceProfile memory-16gb] [-AgentProbeExit YES] <map.bcarto>
///
/// It registers the catalog's text and vision MLX providers with a coordinator on the
/// selected resource profile, acquires text, then vision (on memory-16gb the text model
/// is unloaded first), logs every coordinator event, each acquisition's duration and
/// the process footprint before and after, then starts a background text generation
/// and forces critical pressure through a fake source: the generation is cancelled, idle
/// models unload and a recovery is required. Real system pressure (for example
/// `sudo memory_pressure -l critical` in another terminal) reaches the same coordinator,
/// since its source merges the system's level with the forced one. Nothing is
/// downloaded; a missing model is logged as refused. The log is `ProbeLog`'s, metadata
/// only (event names, roles, reasons, byte counts, durations), never prompt or response
/// text. These are probe observations, not #509 measurements.
enum CoordinatorProbe {
    static let host = ModelIdentity(reference: ModelReference(kind: .system, repo: "probe.coordinator"), runtime: "CartoAgent probe")

    static func run(engine: Engine) async {
        guard let log = try? ProbeLog() else { return }
        let store = UserDefaults.standard.string(forKey: "AgentProbeModels").map {
            LocalModelStore(rootDirectory: URL(filePath: $0, directoryHint: .isDirectory))
        } ?? LocalModelStore()
        let profile = ResourceProfile.forProcess(store: ResourceProfileStore(store: store))
        let forced = FakeMemoryPressureSource()
        let pressure = MergedPressureSource(SystemMemoryPressureSource(), forced)
        let coordinator = ResourceCoordinator(profile: profile, pressure: pressure)
        log.record(ProbeEntry(provider: host, event: "coordinator.start",
                              detail: ProviderProbe.hostDetail().merging([
                                  "profile": profile.id, "residentModelLimit": String(profile.residentModelLimit),
                                  "weightsBudgetBytes": String(profile.weightsBudgetBytes),
                                  "footprintBytes": footprint(pressure)]) { $1 }))

        let watcher = Task {
            for await event in coordinator.subscribe() { log.record(entry(for: event)) }
        }
        // The document already attached the app's coordinator to this engine (one bridge
        // per engine), so the probe's own coordinator observes models only.
        _ = engine

        let catalog = try? ModelCatalog.shipped()
        for (role, subject) in [(ModelRole.text, TestSubjects.text), (.vision, TestSubjects.vision)] {
            let reference = catalog?.entry(repo: subject.repo)?.reference ?? subject
            await coordinator.register(MLXModelProvider(reference: reference, role: role, store: store,
                catalogEntry: catalog?.entry(repo: subject.repo)), role: role)
        }

        let text = await acquire(.text, priority: .userRequest, coordinator, pressure, log)
        if let text { await coordinator.release(text) }
        let vision = await acquire(.vision, priority: .userRequest, coordinator, pressure, log)
        if let vision { await coordinator.release(vision) }

        // A background generation, then forced critical pressure.
        if let lease = await acquire(.text, priority: .background, coordinator, pressure, log) {
            do {
                let handle = try await coordinator.generate(GenerationRequest(
                    instructions: ProviderProbe.instructions,
                    prompt: Prompt("Write a detailed 500-word essay about the history of map projections."),
                    options: GenerationOptions(maximumResponseTokens: 800)), lease: lease)
                let start = ContinuousClock.now
                Task {
                    try? await Task.sleep(for: .seconds(1))
                    forced.set(.critical)
                }
                var terminal = "none"
                for await event in handle.events {
                    switch event {
                    case .canceled: terminal = "canceled"
                    case .completed: terminal = "completed"
                    case .failed(let error): terminal = "failed: \(ProviderProbe.describe(error))"
                    default: continue
                    }
                }
                log.record(ProbeEntry(provider: lease.identity, event: "coordinator.backgroundGeneration",
                                      durationMs: start.duration(to: .now).milliseconds, ok: terminal == "canceled",
                                      detail: ["terminal": terminal, "footprintBytes": footprint(pressure)]))
            } catch {
                log.record(refusal(error, event: "coordinator.generate.refused", role: .text))
            }
            await coordinator.release(lease)
        }
        try? await Task.sleep(for: .seconds(2))
        let after = await coordinator.snapshot()
        log.record(ProbeEntry(provider: host, event: "coordinator.snapshot",
                              detail: ["pressure": "\(after.pressure)", "resident": after.residentModels.keys.map(\.rawValue).sorted().joined(separator: ","),
                                       "declaredBytes": String(after.declaredBytes), "footprintBytes": footprint(pressure)]))
        forced.set(.normal)
        for subject in [TestSubjects.text, TestSubjects.vision] {
            await coordinator.unload(reference: catalog?.entry(repo: subject.repo)?.reference ?? subject)
        }
        try? await Task.sleep(for: .milliseconds(200))
        watcher.cancel()
        log.record(ProbeEntry(provider: host, event: "coordinator.done", ok: true,
                              detail: ["log": log.fileURL.lastPathComponent, "footprintBytes": footprint(pressure)]))
    }

    static func acquire(_ role: ModelRole, priority: WorkPriority, _ coordinator: ResourceCoordinator,
                        _ pressure: any MemoryPressureSource, _ log: ProbeLog) async -> ModelLease? {
        let before = footprint(pressure)
        let start = ContinuousClock.now
        do {
            let lease = try await coordinator.acquireModel(role: role, priority: priority)
            log.record(ProbeEntry(provider: lease.identity, event: "coordinator.acquire", durationMs: start.duration(to: .now).milliseconds,
                                  ok: true, detail: ["role": role.rawValue, "priority": "\(priority)",
                                                     "footprintBeforeBytes": before, "footprintAfterBytes": footprint(pressure)]))
            return lease
        } catch {
            log.record(refusal(error, event: "coordinator.acquire.refused", role: role))
            return nil
        }
    }

    static func footprint(_ pressure: any MemoryPressureSource) -> String {
        pressure.processFootprintBytes().map(String.init) ?? "-"
    }

    static func refusal(_ refusal: ResourceRefusal, event: String, role: ModelRole) -> ProbeEntry {
        ProbeEntry(provider: host, event: event, ok: false,
                   detail: ["role": role.rawValue, "reason": describe(refusal.reason),
                            "choices": refusal.choices.map(describe).joined(separator: ",")])
    }

    /// Event names, roles, reasons and sizes; no content.
    static func entry(for event: CoordinatorEvent) -> ProbeEntry {
        switch event {
        case .pressureChanged(let level):
            ProbeEntry(provider: host, event: "coordinator.pressure", detail: ["level": "\(level)"])
        case .thermalChanged(let level):
            ProbeEntry(provider: host, event: "coordinator.thermal", detail: ["level": "\(level)"])
        case .modelLoading(let role, let progress):
            ProbeEntry(provider: host, event: "coordinator.modelLoading",
                       detail: ["role": role.rawValue, "stage": progress.stage.rawValue,
                                "fraction": progress.fraction.map { String(format: "%.2f", $0) } ?? "-"])
        case .modelLoaded(let role, let identity, let duration):
            ProbeEntry(provider: identity, event: "coordinator.modelLoaded", durationMs: duration.milliseconds, ok: true,
                       detail: ["role": role.rawValue, "weightsBytes": identity.weightsBytes.map(String.init) ?? "-"])
        case .modelEvicted(let role, let reason):
            ProbeEntry(provider: host, event: "coordinator.modelEvicted", detail: ["role": role.rawValue, "reason": describe(reason)])
        case .generationCancelled(_, let reason):
            ProbeEntry(provider: host, event: "coordinator.generationCancelled", detail: ["reason": describe(reason)])
        case .reservationGranted(let reservation):
            ProbeEntry(provider: host, event: "coordinator.reservationGranted",
                       detail: ["kind": "\(reservation.request.kind)", "bytes": String(reservation.request.bytes)])
        case .reservationReleased:
            ProbeEntry(provider: host, event: "coordinator.reservationReleased")
        case .nativeCapacityChanged(let epoch):
            ProbeEntry(provider: host, event: "coordinator.nativeCapacityChanged", detail: ["epoch": String(epoch)])
        case .reservationRefused(let request, let refusal):
            ProbeEntry(provider: host, event: "coordinator.reservationRefused",
                       detail: ["kind": "\(request.kind)", "bytes": String(request.bytes), "reason": describe(refusal.reason)])
        case .jobHeld(let jobID, _):
            ProbeEntry(provider: host, event: "coordinator.jobHeld", detail: ["job": jobID])
        case .jobReleased(let jobID):
            ProbeEntry(provider: host, event: "coordinator.jobReleased", detail: ["job": jobID])
        case .jobRefused(let kind, _):
            ProbeEntry(provider: host, event: "coordinator.jobRefused", detail: ["kind": "\(kind)"])
        case .recoveryRequired(let refusal):
            ProbeEntry(provider: host, event: "coordinator.recoveryRequired",
                       detail: ["reason": describe(refusal.reason), "choices": refusal.choices.map(describe).joined(separator: ",")])
        }
    }

    static func describe(_ reason: ResourceRefusal.Reason) -> String {
        switch reason {
        case .pressure(let level): "pressure:\(level)"
        case .thermal(let level): "thermal:\(level)"
        case .budgetExceeded(let declared, let requested, let budget): "budget:\(declared)+\(requested)>\(budget)"
        case .residentLimit(let limit): "residentLimit:\(limit)"
        case .reservationLimit(let limit): "reservationLimit:\(limit)"
        case .busy(let holder, let role): "busy:\(role.rawValue):\(holder)"
        case .providerUnavailable(let why): "unavailable:\(ProviderProbe.describe(.unavailable(why)))"
        case .loadFailed(let error): "loadFailed:\(ProviderProbe.describe(error))"
        case .jobRefused: "jobRefused"
        }
    }

    static func describe(_ reason: EvictionReason) -> String {
        switch reason {
        case .serializedForRole(let role): "serializedFor:\(role.rawValue)"
        case .pressure(let level): "pressure:\(level)"
        case .thermal(let level): "thermal:\(level)"
        case .released: "released"
        case .removed: "removed"
        case .profileChanged: "profileChanged"
        }
    }

    static func describe(_ choice: RecoveryChoice) -> String {
        switch choice {
        case .retry: "retry"
        case .cancelBackgroundWork: "cancelBackgroundWork"
        case .unloadModel(let role): "unload:\(role.rawValue)"
        case .waitForJob: "waitForJob"
        case .waitForGeneration: "waitForGeneration"
        case .useProfile(let id): "useProfile:\(id)"
        }
    }
}

/// The system's pressure and a forced level, whichever is higher.
final class MergedPressureSource: MemoryPressureSource {
    private let first: any MemoryPressureSource
    private let second: any MemoryPressureSource

    init(_ first: any MemoryPressureSource, _ second: any MemoryPressureSource) {
        self.first = first
        self.second = second
    }

    var current: MemoryPressureLevel { max(first.current, second.current) }

    var levels: AsyncStream<MemoryPressureLevel> {
        let (stream, continuation) = AsyncStream.makeStream(of: MemoryPressureLevel.self)
        let sources = [first, second]
        let combined = Task { [weak self] in
            await withTaskGroup(of: Void.self) { group in
                for source in sources {
                    let levels = source.levels
                    group.addTask {
                        for await _ in levels {
                            guard let self else { return }
                            continuation.yield(self.current)
                        }
                    }
                }
            }
            continuation.finish()
        }
        continuation.onTermination = { _ in combined.cancel() }
        return stream
    }

    func processFootprintBytes() -> Int64? { first.processFootprintBytes() ?? second.processFootprintBytes() }
}
#endif

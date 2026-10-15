// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Synchronization

/// The shared resource coordinator (#325): the single policy owner for local model
/// loading, declared memory reservations and engine job admission. Weights are reserved
/// on load; KV cache, previews, exports, imports and terrain renders have reservation
/// kinds whose declaring call sites are #329 (KV cache per generation) and M6 #70
/// (renderer, terrain and database budgets): nothing declares them yet. M6 #70
/// extends this actor; it does not add a second policy owner.
///
/// Fixed architecture it sits in (docs/m3-readiness-review.md §3): the capability
/// registry and `invoke` are Rust-owned and Swift tools are derived at runtime (#502);
/// revisions and change events come from the engine (#496); the job registry is Rust's
/// (#497) and this coordinator only admits, holds, releases and observes its jobs; host
/// context is pushed into the session (#323/#549); `CartoAgent` is the runtime's home;
/// proposals are staged in a shadow project (#501).
///
/// Policy:
/// - Memory is the system's pressure level plus declared reservations, never
///   `physicalMemory` read as available. A profile (`ResourceProfile`) sets the resident
///   model limit and the byte budgets; on memory-16gb one model is resident, so text and
///   vision are serialized (#499): `.modelEvicted(_, reason: .serializedForRole(_))`
///   precedes the other role's `.modelLoading`.
/// - Visible UI and cancellation first: cancellation never waits on this actor
///   (`cancel(_:)` is nonisolated; job cancel goes straight to the engine), and work is
///   only ever displaced by more important work. A `.userRequest` or `.visibleUI`
///   generation is never cancelled by pressure or by a lower- or equal-priority request:
///   the request gets a `ResourceRefusal` with local choices instead.
/// - A loaded provider is unloaded only after every generation tracked on it ended.
/// - Nothing is replaced silently: the coordinator never changes the selected model
///   profile or a terrain quality tier, and never reloads after pressure on its own.
///   Refusals carry `RecoveryChoice`s, applied only in `resolve(_:choice:)`.
/// - Thermal state is a separate input: serious refuses new background work and
///   serializes further heavy jobs; critical also cancels background generations.
///   User-request and visible-UI work retain their priority and selected models.
/// - Local only: no choice, provider or fallback leaves the Mac.
/// - Job admission is process-wide (`AdmissionDecider`): at warning pressure heavy
///   workers (exports, imports and terrain computation) wait behind heavy work in any
///   document and never pass a held admission. Inline jobs cannot wait under the engine
///   lock, so they are admitted unless pressure is critical, while still counting as
///   heavy until physical settlement. Held workers are released oldest first. A hold
///   behind visible terrain rendering alone is bounded to one scheduling response;
///   this admission policy never cancels the canvas.
/// - Native terrain/cache/GPU guards and provisional model weights/KV use one Mutex
///   check-and-reserve ledger. Logical cancellation retains accounting until the
///   final physical owner drops. Capacity wakes are coalesced off allocation stacks.
///
/// One coordinator per process; one `EngineJobBridge` per `Engine`, and its job events
/// carry the bridge's id.
public actor ResourceCoordinator {
    /// One subscriber's stream, made at init; others call `subscribe()`. It keeps only
    /// the newest `eventsBufferLimit` unread events, so a process that never reads it
    /// (the app's coordinator, whose consumers all `subscribe()`) does not grow without
    /// bound.
    public nonisolated let events: AsyncStream<CoordinatorEvent>
    public static let eventsBufferLimit = 256
    private nonisolated let broadcaster: Broadcaster<CoordinatorEvent>
    private nonisolated let reservationLedger: ReservationLedger
    nonisolated let admission: AdmissionBox
    private nonisolated let pressureSource: any MemoryPressureSource
    private nonisolated let pressureWatch = Locked<Task<Void, Never>?>(nil)
    private nonisolated let thermalSource: any ThermalStateSource
    private nonisolated let thermalWatch = Locked<Task<Void, Never>?>(nil)
    private let clock: ContinuousClock

    public private(set) var profile: ResourceProfile
    private var pressureLevel: MemoryPressureLevel
    private var thermalLevel: ThermalStateLevel

    private struct Resident {
        let provider: any AgentModelProvider
        /// The `providerTokens` value of the registration it was loaded from: a
        /// different current token means its provider was replaced since.
        let token: UUID
        /// This load, so a retirement unloads only the load it retired.
        let loadID = UUID()
        let identity: ModelIdentity
        let weights: Reservation
    }

    private struct Tracked {
        let handle: GenerationHandle
        let role: ModelRole
        let priority: WorkPriority
    }

    private struct BridgeEntry {
        weak var control: (any JobOperations)?
        weak var bridge: EngineJobBridge?
        var retiring = false
        var liveOrder: [String] = []
        var live: [String: JobRecord] = [:]
        var sequences: [String: UInt64] = [:]
        var terminalOrder: [String] = []
    }

    private struct HeldJob: Equatable {
        let bridge: EngineJobBridge.ID
        let jobID: String
        var sequence: UInt64 = .max
        var admittedAt: ContinuousClock.Instant = .now

        static func == (lhs: Self, rhs: Self) -> Bool {
            lhs.bridge == rhs.bridge && lhs.jobID == rhs.jobID
        }
    }

    /// A visible render may delay an export/import by this much at warning pressure.
    /// Afterward exports/imports remain serialized with each other, and may overlap
    /// the existing render rather than cancelling or degrading the visible canvas.
    public static let renderHoldLimit = Duration.seconds(1)
    private var renderHoldWake: Task<Void, Never>?

    private enum WaitTarget {
        case generations(Set<GenerationHandle.ID>)
        case job(String)
    }

    private struct PendingWait {
        let id = UUID()
        let target: WaitTarget
        let waiter: Waiter
    }

    private var providers: [ModelRole: any AgentModelProvider] = [:]
    /// One token per `register` call, so a replaced provider is recognised.
    private var providerTokens: [ModelRole: UUID] = [:]
    /// Roles whose leases were revoked and generations cancelled, waiting (outside the
    /// gate) for those generations to end before unloading.
    private var retiring: [ModelRole: EvictionReason] = [:]
    private var resident: [ModelRole: Resident] = [:]
    private var leases: [UUID: ModelLease] = [:]
    private var generations: [GenerationHandle.ID: Tracked] = [:]
    private var reservations: [Reservation] { reservationLedger.reservations }
    /// Roles critical pressure unloaded, oldest first, that nothing loaded or unloaded
    /// since: what `.retry` may reload.
    private var unloadedByPressure: [ModelRole] = []
    /// A critical-pressure unload pass is wanted / running (`schedulePressureUnload`).
    private var pressureUnloadRequested = false
    private var pressureUnloadRunning = false
    private var downgradeProfiles: [ModelProfile.ID] = []
    private var bridges: [EngineJobBridge.ID: BridgeEntry] = [:]
    /// Held exports and imports of every bridge, sorted by shared admission sequence.
    private var held: [HeldJob] = []
    private var waits: [PendingWait] = []
    private var gateBusy = false
    private var gateQueue: [CheckedContinuation<Void, Never>] = []

    public init(profile: ResourceProfile, pressure: any MemoryPressureSource,
                thermal: any ThermalStateSource = SystemThermalStateSource(), clock: ContinuousClock = ContinuousClock()) {
        self.profile = profile
        self.pressureSource = pressure
        self.thermalSource = thermal
        self.clock = clock
        let broadcaster = Broadcaster<CoordinatorEvent>()
        self.broadcaster = broadcaster
        self.reservationLedger = ReservationLedger(profile: profile, pressure: pressure, thermal: thermal,
                                                   broadcaster: broadcaster)
        let levels = pressure.levels
        let level = pressure.current
        self.pressureLevel = level
        let thermalLevels = thermal.levels
        let thermalLevel = thermal.current
        self.thermalLevel = thermalLevel
        self.admission = AdmissionBox(AdmissionSnapshot(pressure: level, declaredBytes: 0,
                                                        budgetBytes: profile.declaredBudgetBytes,
                                                        runningExportOrImportCount: 0, thermal: thermalLevel))
        self.events = broadcaster.stream(bufferingPolicy: .bufferingNewest(Self.eventsBufferLimit))
        let watch = Task { [weak self] in
            for await level in levels {
                guard let self else { return }
                await self.pressureChanged(level)
            }
        }
        pressureWatch.withLock { $0 = watch }
        let thermalTask = Task { [weak self] in
            for await level in thermalLevels {
                guard let self else { return }
                await self.thermalChanged(level)
            }
        }
        thermalWatch.withLock { $0 = thermalTask }
    }

    deinit {
        pressureWatch.withLock { $0?.cancel() }
        thermalWatch.withLock { $0?.cancel() }
        renderHoldWake?.cancel()
        broadcaster.finish()
    }

    /// Another stream of every later event.
    public nonisolated func subscribe() -> AsyncStream<CoordinatorEvent> { broadcaster.stream() }

    /// App startup only, before any engine/canvas. The native source retains
    /// this selected coordinator; callbacks only use its synchronized ledger.
    public nonisolated func installNativeResources() throws {
        try installProcessNativeResources(admission: nativeResourceAdmission())
    }
    /// Testable adapter construction without installing a process-global policy.
    nonisolated func nativeResourceAdmission() -> NativeResourceBridge {
        NativeResourceBridge(owner: self, ledger: reservationLedger)
    }
    /// Latest capacity recovery only: a slow canvas cannot retain per-allocation
    /// events or obsolete wakes. Ordinary model/KV events keep their own stream.
    public nonisolated var nativeCapacityChanges: AsyncStream<UInt64> {
        reservationLedger.capacityChanges
    }
    public nonisolated func nativeCapacityEpoch(scopeId: UInt64) -> UInt64 {
        reservationLedger.capacityEpoch(for: scopeId)
    }

    private func emit(_ event: CoordinatorEvent) { broadcaster.send(event) }

    // MARK: - Profiles and providers

    /// A new resource profile (not a model profile). Models beyond its limit or budget
    /// are unloaded when nothing uses them; the rest wait for the next acquisition.
    public func setProfile(_ profile: ResourceProfile) async {
        self.profile = profile
        refreshAdmission()
        await enterGate()
        defer { leaveGate() }
        for role in residentRoles where overProfile {
            guard !leases.values.contains(where: { $0.role == role }), !generations.values.contains(where: { $0.role == role })
            else { continue }
            await unloadResident(role, reason: .profileChanged)
        }
    }

    /// Local model profiles a refusal may offer as `.useProfile` (catalog ids, chosen by
    /// the caller); the coordinator never switches to one itself.
    public func setDowngradeProfiles(_ ids: [ModelProfile.ID]) {
        downgradeProfiles = ids
    }

    /// The active model profile's provider for `role`. It is the role's provider at once:
    /// every later acquisition (also one already queued) loads it, never the one it
    /// replaces. The replaced model, if loaded, is retired: its leases end, its
    /// generations are cancelled and, once they ended, it unloads with
    /// `.modelEvicted(role, reason: .profileChanged)`. That wait does not hold the
    /// coordinator, so a generation that does not end delays only this role.
    public func register(_ provider: any AgentModelProvider, role: ModelRole) async {
        await enterGate()
        providers[role] = provider
        providerTokens[role] = UUID()
        guard resident[role] != nil else {
            leaveGate()
            return
        }
        await retire(role, reason: .profileChanged)
    }

    /// A document starting chat reuses an identical registered reference. It must
    /// never retire another document's live provider as a side effect of opening a
    /// panel. Check and replacement share the acquisition gate; no snapshot/register
    /// race can replace a provider after another document obtained its lease.
    public func ensureProvider(_ provider: any AgentModelProvider, role: ModelRole) async throws(ResourceRefusal) {
        await enterGate()
        defer { leaveGate() }
        if providers[role]?.identity.reference == provider.identity.reference {
            return
        }
        let holders = leases.values.filter { $0.role == role }.map(\.priority)
        guard holders.isEmpty, !hasGenerations(role), retiring[role] == nil else {
            throw ResourceRefusal(reason: .busy(holder: holders.min() ?? .userRequest, role: role),
                                  choices: [.retry] + generations.values.filter { $0.role == role }.map { .waitForGeneration($0.handle.id) })
        }
        if resident[role] != nil { await unloadResident(role, reason: .profileChanged) }
        providers[role] = provider
        providerTokens[role] = UUID()
    }

    // MARK: - Models

    /// A lease on the loaded model of `role`, loading it (and making room first) when
    /// needed. Room is made only from models whose leases are all less important than
    /// `priority`: their generations are cancelled, waited for (at most the profile's
    /// `schedulingResponse`), then the model is unloaded. Otherwise, and under pressure,
    /// the request is refused with local choices, and nothing changed (the one exception
    /// is documented on `ResourceRefusal`). The provider is the one registered when the
    /// acquisition gets its turn, never one a `register` replaced meanwhile.
    public func acquireModel(role: ModelRole, priority: WorkPriority,
                             progress: @Sendable @escaping (LoadProgress) -> Void = { _ in }) async throws(ResourceRefusal) -> ModelLease {
        try await acquire(role: role, priority: priority, makingRoom: true, progress: progress)
    }

    /// `acquireModel`; with `makingRoom == false` a load that needs room is refused
    /// (`.residentLimit` or `.budgetExceeded`) instead of making it.
    private func acquire(role: ModelRole, priority: WorkPriority, makingRoom: Bool,
                         progress: @Sendable @escaping (LoadProgress) -> Void) async throws(ResourceRefusal) -> ModelLease {
        try refuseUnderPressure(priority: priority, needsLoad: resident[role] == nil)
        guard providers[role] != nil else {
            throw ResourceRefusal(reason: .providerUnavailable(.modelNotReady), choices: [.retry] + profileChoices())
        }
        await enterGate()
        defer { leaveGate() }
        // Read again inside the gate: a `register` may have replaced it while this waited.
        try refuseUnderThermal(priority: priority)
        guard let provider = providers[role], let token = providerTokens[role] else {
            throw ResourceRefusal(reason: .providerUnavailable(.modelNotReady), choices: [.retry] + profileChoices())
        }
        if retiring[role] != nil { throw busyRetiring(role, priority: priority) }
        if let loaded = resident[role], loaded.token != token {
            // A replaced provider still resident (its retirement's wait was cancelled).
            if hasGenerations(role) { throw busyRetiring(role, priority: priority) }
            await unloadResident(role, reason: .profileChanged)
        }
        if resident[role] == nil {
            try refuseUnderPressure(priority: priority, needsLoad: true)
            try await load(role, provider: provider, token: token, priority: priority, makingRoom: makingRoom, progress: progress)
        }
        try refuseUnderThermal(priority: priority)
        guard let loaded = resident[role] else {
            throw ResourceRefusal(reason: .providerUnavailable(.modelNotReady), choices: [.retry])
        }
        let lease = ModelLease(role: role, identity: loaded.identity, priority: priority)
        leases[lease.id] = lease
        return lease
    }

    /// The lease ends; the weights stay resident until evicted. A lease already ended
    /// (released, or revoked by an eviction) is ignored.
    public func release(_ lease: ModelLease) async {
        leases.removeValue(forKey: lease.id)
    }

    /// Start a generation on the lease's model and track it until it ends. A stale
    /// lease, or background work under pressure, is refused.
    public func generate(_ request: GenerationRequest, lease: ModelLease) async throws(ResourceRefusal) -> GenerationHandle {
        guard leases[lease.id] != nil, let loaded = resident[lease.role] else {
            throw ResourceRefusal(reason: .providerUnavailable(.modelNotReady), choices: [.retry])
        }
        try refuseUnderThermal(priority: lease.priority)
        if lease.priority == .background, pressureLevel >= .warning {
            throw ResourceRefusal(reason: .pressure(pressureLevel), choices: pressureChoices())
        }
        let handle = loaded.provider.generate(request)
        let id = handle.id
        generations[id] = Tracked(handle: handle, role: lease.role, priority: lease.priority)
        // `events` has one consumer (the caller); termination is learnt from `result()`.
        Task { [weak self] in
            _ = try? await handle.result()
            await self?.generationEnded(id)
        }
        return handle
    }

    /// Prepare history for the actual leased provider at a quiescent boundary. The
    /// configured ceiling caps a provider's declared window; an unknown window uses
    /// that explicit ceiling. Fresh goal/constraint instructions are counted as input
    /// and never interpreted as fresh authorization.
    public func prepareTranscript(_ transcript: Transcript, lease: ModelLease, contextTokens: Int,
                                  reservedOutputTokens: Int, additionalPrompt: String) async throws(ProviderError) -> HandoffPlan {
        guard leases[lease.id] != nil, let loaded = resident[lease.role], loaded.identity == lease.identity else {
            throw .generationFailed("The context handoff's model lease expired.")
        }
        let declared = await loaded.provider.capabilityReport().declared
        guard leases[lease.id] != nil, resident[lease.role]?.identity == lease.identity else {
            throw .generationFailed("The context handoff's model changed.")
        }
        let counter = (loaded.provider as? any TokenCountingProvider)?.tokenCounter()
        let overhead = counter?(additionalPrompt) ?? ((additionalPrompt.count + 3) / 4)
        let ceiling = min(contextTokens, declared.contextTokens ?? contextTokens)
        let available = ceiling - reservedOutputTokens - overhead
        guard available >= 0 else { throw .contextExceeded }
        let history = Transcript(entries: transcript.filter { if case .instructions = $0 { false } else { true } })
        return try ConversationHandoff.prepare(transcript: history, from: loaded.provider, to: loaded.provider,
                                               budget: ContextBudget(contextTokens: available, reservedOutputTokens: 0), inFlight: nil)
    }

    /// Fresh instructions and actual live definitions participate in the same
    /// whole-input measurement/compaction as retained history. No inference occurs.
    func prepareInputContext(_ transcript: Transcript, lease: ModelLease, contextTokens: Int,
                             reservedOutputTokens: Int, instructions: String, prompt: String,
                             tools: [any Tool]) async throws -> GenerationInputContext {
        guard leases[lease.id] != nil, let loaded = resident[lease.role], loaded.identity == lease.identity else {
            throw ProviderError.generationFailed("The input context's model lease expired.")
        }
        let declared = await loaded.provider.capabilityReport().declared
        let result = try await GenerationInputContext.prepare(history: transcript, instructions: instructions, prompt: prompt,
            tools: tools, provider: loaded.provider, contextTokens: min(contextTokens, declared.contextTokens ?? contextTokens),
            reservedOutputTokens: reservedOutputTokens)
        guard leases[lease.id] != nil, resident[lease.role]?.identity == lease.identity else {
            throw ProviderError.generationFailed("The input context's model changed.")
        }
        return result
    }

    func measureActualInput(_ request: LanguageModelExecutorGenerationRequest, lease: ModelLease,
                            contextTokens: Int, reservedOutputTokens: Int) async throws -> GenerationInputContext {
        guard leases[lease.id] != nil, let loaded = resident[lease.role], loaded.identity == lease.identity else {
            throw ProviderError.generationFailed("The actual input's model lease expired.")
        }
        let declared = await loaded.provider.capabilityReport().declared
        let result = try await GenerationInputContext.actual(request, provider: loaded.provider,
            contextTokens: min(contextTokens, declared.contextTokens ?? contextTokens), reservedOutputTokens: reservedOutputTokens)
        guard leases[lease.id] != nil, resident[lease.role]?.identity == lease.identity else {
            throw ProviderError.generationFailed("The actual input's model changed.")
        }
        return result
    }

    /// Cancel at once: never waits on the actor.
    public nonisolated func cancel(_ handle: GenerationHandle) {
        handle.cancel()
    }

    /// The model manager's unload target (#42's `live(unload:)`): before a model's files are removed, its
    /// tracked generations are cancelled and ended, then the provider unloads.
    /// It returns once they ended and the model unloaded; that wait does not hold the
    /// coordinator, so other roles and visible-UI work go on meanwhile.
    public func unload(reference: ModelReference) async {
        for role in [ModelRole.text, .vision] {
            await enterGate()
            if let loaded = resident[role], Self.same(loaded.identity.reference, reference) {
                await retire(role, reason: .removed)
            } else {
                leaveGate()
            }
        }
    }

    // MARK: - Reservations

    /// Declare memory for a piece of work. Refused under pressure (background from
    /// warning, everything but visible UI at critical) and when the declared total or the
    /// kind's own budget (weights, KV cache) would be exceeded.
    public func reserve(_ request: ReservationRequest) async throws(ResourceRefusal) -> Reservation {
        refreshAdmission()
        let reservation = try reservationLedger.reserve(request, at: clock.now)
        refreshAdmission()
        return reservation
    }

    /// A reservation already released (or never granted here) is ignored.
    public func release(_ reservation: Reservation) async {
        releaseReservation(reservation.id)
    }

    // MARK: - Recovery

    /// Apply one of a refusal's choices. A choice the refusal did not offer is refused
    /// again unchanged. `.useProfile` is the caller's to apply (the model manager, #42), so
    /// here it does nothing: the coordinator never changes the selected model profile.
    public func resolve(_ refusal: ResourceRefusal, choice: RecoveryChoice) async throws(ResourceRefusal) {
        guard refusal.choices.contains(choice) else { throw refusal }
        switch choice {
        case .retry:
            let thermal = thermalSource.current
            if thermal != thermalLevel { thermalChanged(thermal) }
            if case .thermal = refusal.reason, thermalLevel >= .serious {
                throw ResourceRefusal(reason: .thermal(thermalLevel), choices: pressureChoices())
            }
            let now = pressureSource.current
            if now != pressureLevel { pressureChanged(now) }
            if pressureLevel == .critical {
                throw ResourceRefusal(reason: .pressure(.critical), choices: pressureChoices())
            }
            // Explicit reload of what pressure unloaded; other refusals are retried by
            // the caller re-issuing its request.
            try await reloadUnloadedByPressure()
        case .cancelBackgroundWork:
            await cancelBackgroundWork()
        case .unloadModel(let role):
            await enterGate()
            guard resident[role] != nil else {
                leaveGate()
                return
            }
            await retire(role, reason: .released)
        case .waitForJob(let jobID):
            _ = await wait(for: .job(jobID), timeout: nil)
        case .waitForGeneration(let id):
            _ = await wait(for: .generations([id]), timeout: nil)
        case .useProfile:
            return
        }
    }

    /// `.retry`'s reload: only roles pressure unloaded that are still unloaded, at most the
    /// most recent one when one model is resident at a time, and only into free room. A
    /// model loaded since (the user's choice) is never evicted for it: such a role is
    /// dropped, as is one whose reload finds no room or no provider.
    private func reloadUnloadedByPressure() async throws(ResourceRefusal) {
        var roles = unloadedByPressure.filter { resident[$0] == nil }
        if profile.residentModelLimit <= 1, let latest = roles.last { roles = [latest] }
        unloadedByPressure = roles
        for role in roles {
            guard unloadedByPressure.contains(role), resident[role] == nil, let provider = providers[role],
                  !needsRoom(for: Self.weights(of: provider.identity)) else {
                unloadedByPressure.removeAll { $0 == role }
                continue
            }
            do {
                let lease = try await acquire(role: role, priority: .userRequest, makingRoom: false, progress: { _ in })
                await release(lease)
            } catch {
                switch error.reason {
                case .residentLimit, .budgetExceeded:
                    // Room went to something else meanwhile: not this retry's to take.
                    unloadedByPressure.removeAll { $0 == role }
                default:
                    throw error
                }
            }
        }
    }

    /// Cancel every background generation (a user's recovery choice).
    public func cancelBackgroundWork() async {
        for tracked in generations.values where tracked.priority == .background {
            tracked.handle.cancel()
            emit(.generationCancelled(tracked.handle.id, reason: .released))
        }
    }

    public func snapshot() async -> CoordinatorSnapshot {
        let order: [ModelRole] = [.text, .vision]
        return CoordinatorSnapshot(
            profileID: profile.id, pressure: pressureLevel, thermal: thermalLevel,
            residentModels: resident.mapValues(\.identity),
            leases: leases.values.sorted { (order.firstIndex(of: $0.role) ?? 0, $0.id.uuidString) < (order.firstIndex(of: $1.role) ?? 0, $1.id.uuidString) },
            reservations: reservations, declaredBytes: declaredBytes,
            processFootprintBytes: pressureSource.processFootprintBytes(),
            liveJobIDs: bridges.values.flatMap(\.liveOrder), heldJobIDs: held.map(\.jobID))
    }

    // MARK: - Engine jobs

    /// Connect an engine's job registry: the bridge takes its observer and admission
    /// slots. One bridge per `Engine`; the caller retains it and calls `detach()`.
    public nonisolated func attach(to control: any JobControl) -> EngineJobBridge {
        let bridge = EngineJobBridge(coordinator: self, control: control, admission: admission)
        bridge.start(control: control)
        return bridge
    }

    /// A job changed on the engine of `bridge`.
    func jobChanged(bridge: EngineJobBridge.ID, event: JobEvent) async {
        jobChanged(bridge, event, held: false)
    }

    func bridgeMessage(_ id: EngineJobBridge.ID, _ message: EngineJobBridge.Message) async {
        switch message {
        case .attached(let control, let bridge):
            bridges[id] = BridgeEntry(control: control, bridge: bridge)
        case .event(let event, let held, let admission):
            jobChanged(id, event, held: held, admission: admission)
        case .admissionsChanged:
            releaseHeld()
        case .registrationAbsent(let jobID), .ownershipEnded(let jobID):
            if var entry = bridges[id] {
                entry.live.removeValue(forKey: jobID)
                entry.liveOrder.removeAll { $0 == jobID }
                entry.terminalOrder.append(jobID)
                while entry.terminalOrder.count > EngineJobBridge.pendingAdmissionLimit {
                    entry.sequences.removeValue(forKey: entry.terminalOrder.removeFirst())
                }
                bridges[id] = entry
            }
            held.removeAll { $0.bridge == id && $0.jobID == jobID }
            releaseHeld()
            checkWaits()
        case .refused(let kind, let reason):
            guard bridges[id] != nil else { return }
            emit(.jobRefused(kind: kind, reason: reason))
        case .retiring:
            bridges[id]?.retiring = true
        case .detached:
            // The exact registry receipt proved physical ownership has ended.
            // Document close alone cannot release or forget an issued worker.
            bridges.removeValue(forKey: id)
            held.removeAll { $0.bridge == id }
            releaseHeld()
            checkWaits()
        }
    }

    private func jobChanged(_ id: EngineJobBridge.ID, _ event: JobEvent, held isHeld: Bool,
                            admission stamp: AdmissionBox.Decision? = nil) {
        // Events of a detached (or never attached) bridge are stale.
        guard var entry = bridges[id] else { return }
        let job = event.job
        guard (entry.sequences[job.id] ?? 0) < event.sequence else { return }
        entry.sequences[job.id] = event.sequence
        let key = HeldJob(bridge: id, jobID: job.id,
                          sequence: stamp?.sequence ?? .max, admittedAt: stamp?.admittedAt ?? .now)
        if job.state.isTerminal {
            entry.terminalOrder.append(job.id)
            while entry.terminalOrder.count > EngineJobBridge.pendingAdmissionLimit {
                entry.sequences.removeValue(forKey: entry.terminalOrder.removeFirst())
            }
            entry.live.removeValue(forKey: job.id)
            entry.liveOrder.removeAll { $0 == job.id }
            held.removeAll { $0 == key }
        } else {
            if entry.live[job.id] == nil { entry.liveOrder.append(job.id) }
            entry.live[job.id] = job
            if isHeld, !held.contains(key) {
                held.append(key)
                held.sort { $0.sequence < $1.sequence }
                let cause = pressureLevel == .normal && thermalLevel >= .serious
                    ? "thermal state \(thermalLevel)" : "memory pressure \(pressureLevel)"
                emit(.jobHeld(jobID: job.id, reason: "\(cause): waiting for running export, import, terrain computation or terrain render"))
            } else if job.state.isRunning {
                held.removeAll { $0 == key }
            }
        }
        bridges[id] = entry
        releaseHeld()
        if job.state.isTerminal { checkWaits() }
    }

    private var heavyWorkInFlight: Bool {
        bridges.contains { id, entry in
            entry.live.values.contains { job in
                job.kind.isHeavy && !held.contains(HeldJob(bridge: id, jobID: job.id))
            }
        }
    }

    private var terrainWorkInFlight: Bool {
        bridges.values.contains { entry in
            entry.live.values.contains { $0.kind == .terrainRender && $0.state.isRunning }
        }
    }

    /// FIFO is based on the sequence stamped under the shared admission lock, including
    /// earlier requests whose queued event has not reached this actor. Authoritative
    /// own-registry reconciliation can prove an absent registration and wake us; delayed
    /// or running registrations retain their slots. A later held event stays releasable.
    private func releaseHeld() {
        while let job = held.first {
            // A document close never starts its queued work. Keep its FIFO/counts
            // until exact cancellation/absence evidence arrives from that receipt.
            if bridges[job.bridge]?.retiring == true { return }
            let counts = admission.current
            if let oldest = admission.oldestHeldSequence, oldest < job.sequence { return }
            let constrained = pressureLevel == .warning || thermalLevel >= .serious
            if pressureLevel == .critical { return }
            if constrained {
                // Both views must agree: one may still be waiting for an end/queued
                // event the other already handled. Render-only holds are bounded.
                if heavyWorkInFlight || counts.runningExportOrImportCount > 0 { return }
                if terrainWorkInFlight || counts.runningTerrainRenderCount > 0 {
                    let deadline = job.admittedAt + Self.renderHoldLimit
                    if clock.now < deadline {
                        scheduleRenderHoldWake(deadline)
                        return
                    }
                }
            }
            held.removeFirst()
            renderHoldWake?.cancel()
            renderHoldWake = nil
            let entry = bridges[job.bridge]
            entry?.bridge?.markReleased(job.jobID)
            if entry?.control?.releaseJob(jobId: job.jobID) == true {
                emit(.jobReleased(jobID: job.jobID))
                if constrained { return }
            } else {
                entry?.bridge?.releaseUncertain(job.jobID)
                // A false release may be already-running work. Its slot remains
                // occupied until snapshot reconciliation proves otherwise.
                return
            }
        }
        renderHoldWake?.cancel()
        renderHoldWake = nil
    }

    private func scheduleRenderHoldWake(_ deadline: ContinuousClock.Instant) {
        // A newly arrived earlier admission must also shorten an existing timer.
        renderHoldWake?.cancel()
        renderHoldWake = Task { [weak self] in
            do { try await Task.sleep(until: deadline, clock: ContinuousClock()) }
            catch { return }
            await self?.renderHoldElapsed()
        }
    }

    private func renderHoldElapsed() {
        renderHoldWake = nil
        releaseHeld()
    }

    // MARK: - Pressure

    /// Thermal changes never wait behind a model load. Serious blocks new background
    /// work; critical also stops existing background generations. User/visible work,
    /// resident models and selected model/terrain quality are preserved.
    private func thermalChanged(_ level: ThermalStateLevel) {
        guard level != thermalLevel else { return }
        thermalLevel = level
        emit(.thermalChanged(level))
        refreshAdmission()
        releaseHeld()
        if level == .critical {
            for tracked in generations.values where tracked.priority == .background {
                tracked.handle.cancel()
                emit(.generationCancelled(tracked.handle.id, reason: .thermal(level)))
            }
        }
        if level >= .serious {
            emit(.recoveryRequired(ResourceRefusal(reason: .thermal(level), choices: pressureChoices())))
        }
    }

    private func refuseUnderThermal(priority: WorkPriority) throws(ResourceRefusal) {
        if priority == .background, thermalLevel >= .serious {
            throw ResourceRefusal(reason: .thermal(thermalLevel), choices: pressureChoices())
        }
    }

    /// A new level, applied at once and without suspending: the level, the admission
    /// snapshot, held-job releases and background cancellation never wait behind a model
    /// load. The critical-pressure unload, which needs the gate, runs in its own task.
    private func pressureChanged(_ level: MemoryPressureLevel) {
        guard level != pressureLevel else { return }
        pressureLevel = level
        emit(.pressureChanged(level))
        refreshAdmission()
        releaseHeld()
        guard level == .critical else { return }
        // Background work stops at once; visible UI and user requests are never cancelled
        // by pressure.
        for tracked in generations.values where tracked.priority == .background {
            tracked.handle.cancel()
            emit(.generationCancelled(tracked.handle.id, reason: .pressure(.critical)))
        }
        schedulePressureUnload()
    }

    /// Coalesced: one pass runs at a time, and a request made while it runs gets one more.
    private func schedulePressureUnload() {
        pressureUnloadRequested = true
        guard !pressureUnloadRunning else { return }
        pressureUnloadRunning = true
        Task { await self.runPressureUnloads() }
    }

    private func runPressureUnloads() async {
        while pressureUnloadRequested {
            pressureUnloadRequested = false
            await enterGate()
            // Pressure may have eased while a load held the gate.
            guard pressureLevel == .critical else {
                leaveGate()
                continue
            }
            for role in residentRoles where !leases.values.contains(where: { $0.role == role }) {
                let ids = Set(generations.values.filter { $0.role == role }.map(\.handle.id))
                _ = await wait(for: .generations(ids), timeout: profile.targets.schedulingResponse)
                guard pressureLevel == .critical, resident[role] != nil, !hasGenerations(role),
                      !leases.values.contains(where: { $0.role == role }) else { continue }
                await unloadResident(role, reason: .pressure(.critical))
                unloadedByPressure.removeAll { $0 == role }
                unloadedByPressure.append(role)
            }
            leaveGate()
            // Reloading is explicit: `.retry` once pressure eases.
            if pressureLevel == .critical {
                emit(.recoveryRequired(ResourceRefusal(reason: .pressure(.critical), choices: pressureChoices())))
            }
        }
        pressureUnloadRunning = false
    }

    private func refuseUnderPressure(priority: WorkPriority, needsLoad: Bool) throws(ResourceRefusal) {
        try refuseUnderThermal(priority: priority)
        switch pressureLevel {
        case .critical where needsLoad || priority == .background:
            throw ResourceRefusal(reason: .pressure(.critical), choices: pressureChoices())
        case .warning where priority == .background:
            throw ResourceRefusal(reason: .pressure(.warning), choices: pressureChoices())
        default:
            return
        }
    }

    // MARK: - Loading and eviction (inside the gate)

    private func load(_ role: ModelRole, provider: any AgentModelProvider, token: UUID, priority: WorkPriority, makingRoom: Bool,
                      progress: @Sendable @escaping (LoadProgress) -> Void) async throws(ResourceRefusal) {
        let identity = provider.identity
        let weights = Self.weights(of: identity)
        if weights > profile.weightsBudgetBytes || weights > profile.declaredBudgetBytes {
            throw ResourceRefusal(reason: .budgetExceeded(declared: weightsBytes, requested: weights, budget: profile.weightsBudgetBytes),
                                  choices: profileChoices())
        }
        for victim in residentRoles where makingRoom && victim != role && needsRoom(for: weights) {
            try await evict(victim, priority: priority, reason: .serializedForRole(role))
        }
        if resident.count >= profile.residentModelLimit {
            throw ResourceRefusal(reason: .residentLimit(limit: profile.residentModelLimit),
                                  choices: residentRoles.map { .unloadModel($0) } + [.retry])
        }
        if needsRoom(for: weights) {
            throw ResourceRefusal(reason: .budgetExceeded(declared: declaredBytes, requested: weights, budget: profile.declaredBudgetBytes),
                                  choices: budgetChoices())
        }
        // Reserve before the provider can allocate/load asynchronously. Native
        // callbacks and KV cannot consume this same budget while loading waits.
        let reservation = try await reserve(ReservationRequest(kind: .modelWeights(role), bytes: weights,
            priority: priority, label: "weights \(identity.reference.repo)"))
        let events = broadcaster
        events.send(.modelLoading(role, LoadProgress(stage: .resolvingAssets)))
        let start = clock.now
        do {
            try await provider.load { step in
                events.send(.modelLoading(role, step))
                progress(step)
            }
        } catch {
            await provider.unload()
            releaseReservation(reservation.id)
            throw ResourceRefusal(reason: .loadFailed(ProviderError(error)), choices: [.retry] + profileChoices())
        }
        let elapsed = start.duration(to: clock.now)
        let loadedIdentity = provider.identity
        resident[role] = Resident(provider: provider, token: token, identity: loadedIdentity, weights: reservation)
        // Loaded again (by anyone): a later `.retry` has nothing of this role to reload.
        unloadedByPressure.removeAll { $0 == role }
        refreshAdmission()
        emit(.modelLoaded(role, loadedIdentity, in: elapsed))
    }

    /// Unload `victim` for a request at `priority`, or refuse with the choices that would
    /// free it. Its leases and its running generations (also those whose lease was
    /// released) must all be less important than the request; otherwise it is refused
    /// before anything changes. Then the eviction is committed: the victim's leases are
    /// revoked and its generations cancelled (`.generationCancelled`), and it unloads once
    /// they ended. If they do not end within `schedulingResponse`, the request is refused
    /// (`.busy`, with `.waitForGeneration` choices) though that cancellation stands; the
    /// model stays resident with no lease (see `ResourceRefusal`).
    private func evict(_ victim: ModelRole, priority: WorkPriority, reason: EvictionReason) async throws(ResourceRefusal) {
        let running = generations.values.filter { $0.role == victim }
        let blocking = leases.values.filter { $0.role == victim && $0.priority.outranksOrEquals(priority) }
        if let holder = blocking.map(\.priority).min() {
            throw ResourceRefusal(reason: .busy(holder: holder, role: victim),
                                  choices: running.map { .waitForGeneration($0.handle.id) } + [.unloadModel(victim), .retry])
        }
        let important = running.filter { $0.priority.outranksOrEquals(priority) }
        if let holder = important.map(\.priority).min() {
            throw ResourceRefusal(reason: .busy(holder: holder, role: victim),
                                  choices: important.map { .waitForGeneration($0.handle.id) } + [.unloadModel(victim), .retry])
        }
        revokeLeases(of: victim)
        for tracked in running {
            tracked.handle.cancel()
            emit(.generationCancelled(tracked.handle.id, reason: reason))
        }
        let ids = Set(running.map(\.handle.id))
        if !(await wait(for: .generations(ids), timeout: profile.targets.schedulingResponse)) || hasGenerations(victim) {
            let remaining = generations.values.filter { $0.role == victim }
            throw ResourceRefusal(reason: .busy(holder: remaining.map(\.priority).min() ?? priority, role: victim),
                                  choices: remaining.map { .waitForGeneration($0.handle.id) } + [.unloadModel(victim), .retry])
        }
        await unloadResident(victim, reason: reason)
    }

    /// Called inside the gate; returns with the gate left. Revokes `role`'s leases,
    /// cancels its generations and waits for them to end *outside* the gate, so a
    /// generation that does not end (an MLX call that cannot be interrupted, a provider
    /// bug) never blocks other roles, visible-UI acquisitions or the pressure handler.
    /// Meanwhile acquisitions of `role` are refused (`.busy`, `.waitForGeneration`). It
    /// unloads the load it retired once none of its generations runs (invariant 1); if the
    /// wait is cancelled first, the model stays resident.
    private func retire(_ role: ModelRole, reason: EvictionReason) async {
        let loadID = resident[role]?.loadID
        revokeLeases(of: role)
        // A second retirement of the same role joins the first: its generations were
        // cancelled already, and only the first clears `retiring`.
        let owner = retiring[role] == nil
        let ids = owner ? cancelGenerations(of: role, reason: reason)
            : Set(generations.values.filter { $0.role == role }.map(\.handle.id))
        if !ids.isEmpty {
            if owner { retiring[role] = reason }
            leaveGate()
            _ = await wait(for: .generations(ids), timeout: nil)
            await enterGate()
            if owner { retiring.removeValue(forKey: role) }
        }
        if let loadID, resident[role]?.loadID == loadID, !hasGenerations(role) {
            await unloadResident(role, reason: reason)
        }
        leaveGate()
    }

    private func busyRetiring(_ role: ModelRole, priority: WorkPriority) -> ResourceRefusal {
        let remaining = generations.values.filter { $0.role == role }
        return ResourceRefusal(reason: .busy(holder: remaining.map(\.priority).min() ?? priority, role: role),
                               choices: remaining.map { .waitForGeneration($0.handle.id) } + [.retry])
    }

    private func unloadResident(_ role: ModelRole, reason: EvictionReason) async {
        guard let loaded = resident.removeValue(forKey: role) else { return }
        // Unloaded for another reason (the user's choice, removal, a profile change): not
        // pressure's to reload. The pressure pass records its own unload after this.
        unloadedByPressure.removeAll { $0 == role }
        revokeLeases(of: role)
        // The removed resident is logically retired, but its provider may
        // still own weights while an asynchronous unload is suspended.
        await loaded.provider.unload()
        releaseReservation(loaded.weights.id)
        emit(.modelEvicted(role, reason: reason))
    }

    // MARK: - Bookkeeping

    private func generationEnded(_ id: GenerationHandle.ID) {
        // A generation that is no longer tracked (stale callback) changes nothing.
        guard generations.removeValue(forKey: id) != nil else { return }
        checkWaits()
    }

    private func revokeLeases(of role: ModelRole) {
        leases = leases.filter { $0.value.role != role }
    }

    private func cancelGenerations(of role: ModelRole, reason: EvictionReason) -> Set<GenerationHandle.ID> {
        var ids = Set<GenerationHandle.ID>()
        for tracked in generations.values where tracked.role == role {
            tracked.handle.cancel()
            emit(.generationCancelled(tracked.handle.id, reason: reason))
            ids.insert(tracked.handle.id)
        }
        return ids
    }

    private func hasGenerations(_ role: ModelRole) -> Bool {
        generations.values.contains { $0.role == role }
    }

    private func releaseReservation(_ id: Reservation.ID) {
        guard reservationLedger.release(id) else { return }
        refreshAdmission()
    }

    private var residentRoles: [ModelRole] {
        [ModelRole.text, .vision].filter { resident[$0] != nil }
    }

    private var declaredBytes: Int64 { reservationLedger.declaredBytes }

    private var weightsBytes: Int64 {
        reservationLedger.weightsBytes
    }

    private var kvCacheBytes: Int64 {
        reservationLedger.kvBytes
    }

    /// Whether loading one more model with `weights` needs room first.
    private func needsRoom(for weights: Int64) -> Bool {
        residentRoles.count + 1 > profile.residentModelLimit
            || weightsBytes + weights > profile.weightsBudgetBytes
            || declaredBytes + weights > profile.declaredBudgetBytes
    }

    /// Whether the resident models exceed the profile (after `setProfile`).
    private var overProfile: Bool {
        residentRoles.count > profile.residentModelLimit
            || weightsBytes > profile.weightsBudgetBytes
            || declaredBytes > profile.declaredBudgetBytes
    }

    /// The coordinator's part of the admission snapshot; the job counts are the bridges'
    /// (`AdmissionBox.set` keeps them).
    private func refreshAdmission() {
        reservationLedger.update(profile: profile, pressureChoices: pressureChoices(), budgetChoices: budgetChoices())
        admission.set(AdmissionSnapshot(pressure: pressureLevel, declaredBytes: declaredBytes,
                                        budgetBytes: profile.declaredBudgetBytes, runningExportOrImportCount: 0,
                                        thermal: thermalLevel))
    }

    private func profileChoices() -> [RecoveryChoice] { downgradeProfiles.map { .useProfile($0) } }

    private func runningJobIDs() -> [String] {
        bridges.values.flatMap { entry in entry.liveOrder.filter { entry.live[$0]?.state.isRunning ?? false } }
    }

    private func pressureChoices() -> [RecoveryChoice] {
        var choices: [RecoveryChoice] = [.retry]
        if generations.values.contains(where: { $0.priority == .background }) { choices.append(.cancelBackgroundWork) }
        choices += residentRoles.map { .unloadModel($0) }
        choices += runningJobIDs().map { .waitForJob(jobID: $0) }
        return choices + profileChoices()
    }

    private func budgetChoices() -> [RecoveryChoice] {
        var choices: [RecoveryChoice] = []
        if generations.values.contains(where: { $0.priority == .background }) { choices.append(.cancelBackgroundWork) }
        choices += residentRoles.map { .unloadModel($0) }
        return choices + [.retry] + profileChoices()
    }

    /// Declared weights: `ModelIdentity.weightsBytes`; the system model's are the OS's (0).
    static func weights(of identity: ModelIdentity) -> Int64 {
        identity.reference.kind == .system ? 0 : max(0, identity.weightsBytes ?? 0)
    }

    /// Same model: kind and repository, and the revision when both name one.
    static func same(_ lhs: ModelReference, _ rhs: ModelReference) -> Bool {
        lhs.kind == rhs.kind && lhs.repo == rhs.repo
            && (lhs.revision == nil || rhs.revision == nil || lhs.revision == rhs.revision)
    }

    // MARK: - Waiting

    /// Wait until `target` is satisfied, `timeout` passes or the task is cancelled;
    /// true when satisfied.
    private func wait(for target: WaitTarget, timeout: Duration?) async -> Bool {
        if satisfied(target) { return true }
        let pending = PendingWait(target: target, waiter: Waiter())
        waits.append(pending)
        let waiter = pending.waiter
        let timer: Task<Void, Never>? = timeout.map { timeout in
            Task { [clock] in
                try? await clock.sleep(for: timeout)
                waiter.resume()
            }
        }
        await withTaskCancellationHandler {
            await withCheckedContinuation { waiter.install($0) }
        } onCancel: {
            waiter.resume()
        }
        timer?.cancel()
        waits.removeAll { $0.id == pending.id }
        return satisfied(target)
    }

    private func satisfied(_ target: WaitTarget) -> Bool {
        switch target {
        case .generations(let ids): ids.allSatisfy { generations[$0] == nil }
        case .job(let id): !bridges.values.contains { $0.live[id] != nil }
        }
    }

    private func checkWaits() {
        for pending in waits where satisfied(pending.target) {
            pending.waiter.resume()
        }
    }

    /// One load, eviction or unload at a time, in arrival order, so the resident count
    /// and budgets hold across the actor's suspensions.
    private func enterGate() async {
        guard gateBusy else {
            gateBusy = true
            return
        }
        await withCheckedContinuation { gateQueue.append($0) }
    }

    private func leaveGate() {
        if gateQueue.isEmpty {
            gateBusy = false
        } else {
            gateQueue.removeFirst().resume()
        }
    }
}

/// A continuation resumed once, by whichever comes first: the condition, the timeout or
/// cancellation.
final class Waiter: Sendable {
    private struct State {
        var continuation: CheckedContinuation<Void, Never>?
        var done = false
    }

    private let state = Mutex(State())

    func install(_ continuation: CheckedContinuation<Void, Never>) {
        let resumeNow = state.withLock { state -> Bool in
            if state.done { return true }
            state.continuation = continuation
            return false
        }
        if resumeNow { continuation.resume() }
    }

    func resume() {
        let continuation = state.withLock { state -> CheckedContinuation<Void, Never>? in
            state.done = true
            defer { state.continuation = nil }
            return state.continuation
        }
        continuation?.resume()
    }
}

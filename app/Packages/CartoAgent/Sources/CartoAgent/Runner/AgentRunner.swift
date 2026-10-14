// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Synchronization

/// The production run loop shared by native and headless clients. Each runner is bound
/// to one document and conversation; model work uses the process-wide coordinator.
/// No engine transaction spans inference, an approval or a question.
public actor AgentRunner {
    public nonisolated let events: AsyncStream<AgentRunEvent>
    public nonisolated let documentID: String
    private nonisolated let broadcaster = Broadcaster<AgentRunEvent>()
    private nonisolated let activeMonitor = Mutex<AgentRunMonitor?>(nil)
    private nonisolated let activePreparation = Mutex<PreparationAdmission?>(nil)
    /// Stop and installation of a fresh preparation share this lock. Transitions
    /// retain their original generation across awaits; explicit starts capture a
    /// new one before crossing the actor hop. No host call runs under this lock.
    private nonisolated let stopGeneration = Mutex<UInt64>(0)
    private let host: any AgentRunHost
    private let coordinator: ResourceCoordinator
    private let store: ConversationStore
    private let conversationID: UUID
    private nonisolated let jobRelay: AgentJobRelay
    private var context: Context?
    private var starting = false
    private var lifecycleStage: AgentRunStage = .idle
    public var stage: AgentRunStage {
        switch lifecycleStage {
        case .completed, .cancelled, .failed, .interrupted: return lifecycleStage
        default:
            if activePreparation.withLock({ $0 })?.stopped == true
                || activeMonitor.withLock({ $0 })?.snapshot.stopped == true { return .cancelling }
        }
        if lifecycleStage == .planning { return context?.monitor.snapshot.stage ?? lifecycleStage }
        return lifecycleStage
    }
    public private(set) var lastSummary: AgentRunSummary?

    /// Covers the brief preflight before a persisted run/monitor exists. Its transfer
    /// to the monitor is atomic, so Stop cannot fall between the two admission gates.
    private final class PreparationAdmission: Sendable {
        private struct State { var stopped = false; var monitor: AgentRunMonitor? }
        private let state = Mutex(State())
        var stopped: Bool { state.withLock { $0.stopped } }
        func stop() {
            let monitor = state.withLock { value in value.stopped = true; return value.monitor }
            monitor?.stop(reason: "Stopped by the user.")
        }
        func install(_ monitor: AgentRunMonitor) {
            let stopped = state.withLock { value in value.monitor = monitor; return value.stopped }
            if stopped { monitor.stop(reason: "Stopped by the user.") }
        }
    }

    private struct Context: Sendable {
        let id: UUID
        var goal: String
        let limits: AgentRunLimits
        let monitor: AgentRunMonitor
        let bridge: ToolBridge
        var phase: ToolPhase
        var transcript: Transcript?
        var profile: ModelProfile
        var epoch = UUID()
        var task: Task<Void, Never>?
        var nativeAction: Task<Outcome, Never>?
        var questionID: UUID?
        var awaitingJobs = false
        var finishing = false
    }

    public init(documentID: String, host: any AgentRunHost, coordinator: ResourceCoordinator,
                store: ConversationStore, conversationID: UUID, jobBridge: EngineJobBridge? = nil) {
        self.documentID = documentID
        self.host = host
        self.coordinator = coordinator
        self.store = store
        self.conversationID = conversationID
        self.jobRelay = AgentJobRelay(bridge: jobBridge)
        events = broadcaster.stream(bufferingPolicy: .bufferingNewest(256))
        jobRelay.setUpdated { [weak self] id in await self?.jobUpdated(runID: id) }
    }

    deinit {
        activePreparation.withLock { $0 }?.stop()
        activeMonitor.withLock { $0 }?.stop(reason: "The runner closed.")
        host.revokeNativePermissions()
        jobRelay.close()
        broadcaster.finish()
    }

    /// Headless adapters may forward the same registry events when they do not retain
    /// an EngineJobBridge. This never takes the engine's sole observer slot.
    public nonisolated func receiveJobEvent(_ event: JobEvent) { jobRelay.jobChanged(event: event) }

    public nonisolated func subscribe() -> AsyncStream<AgentRunEvent> { broadcaster.stream() }

    /// Immediate cancellation admission; it never waits for the actor or a model load.
    /// Effects already inside the engine remain in-flight until their real answer.
    public nonisolated func stop() {
        let (preparation, monitor) = stopGeneration.withLock { generation in
            generation &+= 1
            return (activePreparation.withLock { $0 }, activeMonitor.withLock { $0 })
        }
        preparation?.stop()
        monitor?.stop(reason: "Stopped by the user.")
        host.revokeNativePermissions()
        guard let monitor else { return }
        Task { [weak self] in await self?.settleStopped(monitor) }
    }

    @discardableResult
    public nonisolated func start(goal: String, profile: ModelProfile, phase: ToolPhase = .documentData,
                      limits: AgentRunLimits? = nil, history: Transcript? = nil) async throws -> UUID {
        let generation = stopGeneration.withLock { $0 }
        return try await begin(goal: goal, profile: profile, phase: phase, limits: limits, history: history,
                               userAuthoredGoal: true, expectedStopGeneration: generation)
    }

    private func begin(goal: String, profile: ModelProfile, phase: ToolPhase = .documentData,
                       limits: AgentRunLimits? = nil, history: Transcript? = nil, userAuthoredGoal: Bool,
                       expectedStopGeneration: UInt64) async throws -> UUID {
        guard context == nil && !starting else { throw AgentRunnerError.busy }
        guard !store.runs(conversationID: conversationID).contains(where: { run in
            run.state != .running && store.effects(runID: run.id).contains {
                $0.status == .unknown || $0.status == .prepared || $0.flags.contains(EffectFlag.requiresInspection)
            }
        }) else { throw AgentRunnerError.recoveryRequiresInspection }
        let limits = limits ?? profile.runLimits ?? AgentRunLimits()
        guard limits.isValid else { throw AgentRunnerError.invalidLimits }
        let preparation = PreparationAdmission()
        let admitted = stopGeneration.withLock { generation in
            guard generation == expectedStopGeneration else { return false }
            activePreparation.withLock { $0 = preparation }
            return true
        }
        guard admitted else { throw CancellationError() }
        starting = true
        lifecycleStage = .preparing
        defer { starting = false; activePreparation.withLock { $0 = nil } }
        let host = host
        let documentID = documentID
        // Document identity and revision can wait on the engine lock too. Install
        // cancellation admission before even this first synchronous host read.
        let revision: UInt64
        do {
            revision = try await withCheckedThrowingContinuation { continuation in
                DispatchQueue.global(qos: .userInitiated).async {
                    guard !preparation.stopped else { continuation.resume(throwing: CancellationError()); return }
                    guard host.documentID() == documentID else { continuation.resume(throwing: AgentRunnerError.wrongDocument); return }
                    continuation.resume(returning: host.currentRevision())
                }
            }
        } catch {
            lifecycleStage = preparation.stopped ? .cancelled : .failed
            throw error
        }
        guard !preparation.stopped else { lifecycleStage = .cancelled; throw CancellationError() }
        let reference = profile.text
        let model = ModelIdentity(reference: reference, runtime: "awaiting local provider")
        let id: UUID
        do { id = try store.beginRun(conversationID: conversationID, model: model, goal: goal, baseRevision: revision) }
        catch { lifecycleStage = .failed; throw error }
        let broadcaster = broadcaster
        let monitor = AgentRunMonitor(host: host, documentID: documentID, runID: id, limits: limits,
                                      store: store, conversationID: conversationID, initialRevision: revision) { value, knownRevision in
                broadcaster.send(AgentRunEvent(runID: id, documentID: documentID, revision: knownRevision, value: value))
        }
        // Publish the initial stage before transferring admission to the monitor,
        // so its immediate cancelling event can never be followed by stale preparing.
        broadcaster.send(AgentRunEvent(runID: id, documentID: documentID, revision: revision, value: .stage(.preparing)))
        activeMonitor.withLock { $0 = monitor }
        preparation.install(monitor)
        do {
            // Stop can revoke admission even while the first manifest/schema read waits.
            // Catalog/schema work is synchronous; keep it off Swift's cooperative
            // workers so cancellation and unrelated document actors stay responsive.
            let bridge: ToolBridge? = try await withCheckedThrowingContinuation { continuation in
                DispatchQueue.global(qos: .userInitiated).async {
                    do {
                        guard !monitor.snapshot.stopped else { continuation.resume(returning: nil); return }
                        try monitor.prepareMetadata()
                        guard !monitor.snapshot.stopped else { continuation.resume(returning: nil); return }
                        let bridge = try ToolBridge(invoker: monitor, runID: id)
                        if host.documentID() != documentID {
                            monitor.stop(reason: "The document identity changed during preparation.", kind: .documentChanged)
                        }
                        continuation.resume(returning: bridge)
                    } catch { continuation.resume(throwing: error) }
                }
            }
            guard let bridge, !monitor.snapshot.stopped else {
                await endPreparation(id: id, goal: goal, monitor: monitor)
                return id
            }
            context = Context(id: id, goal: goal, limits: limits, monitor: monitor, bridge: bridge,
                              phase: phase, transcript: history, profile: profile)
            activeMonitor.withLock { $0 = monitor }
            jobRelay.register(monitor)
            try store.record(ConversationEvent(conversationID: conversationID, runID: id, kind: userAuthoredGoal ? .userPrompt : .agentResponse,
                                               revision: revision, text: userAuthoredGoal ? goal : "Resumed existing goal: " + goal))
            send(.limits(limits), runID: id)
            launch(prompt: goal)
            return id
        } catch {
            if monitor.snapshot.stopped {
                await endPreparation(id: id, goal: goal, monitor: monitor)
                return id
            }
            monitor.stop(reason: "Run preparation failed: \(error)", kind: .persistence)
            await endPreparation(id: id, goal: goal, monitor: monitor)
            throw error
        }
    }

    /// Preparation has no bridge/effects yet, but a created run still needs one
    /// truthful terminal record and event. The final engine read also stays off actor.
    private func endPreparation(id: UUID, goal: String, monitor: AgentRunMonitor) async {
        let revision = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async { continuation.resume(returning: monitor.currentRevision()) }
        }
        let snapshot = monitor.snapshot
        let stage = Self.haltedStage(snapshot)
        let message = snapshot.reason ?? "Run preparation stopped."
        let storedState: RunState = stage == .cancelled ? .cancelled : stage == .interrupted ? .interrupted : .failed
        let summary: AgentRunSummary
        do {
            try store.endRun(id, state: storedState, finalRevision: revision, transcript: nil)
            summary = AgentRunSummary(goal: goal, stage: stage, toolCompletions: [], message: message,
                                      finalRevision: revision, hasInFlightEffect: false, jobs: [], toolCalls: snapshot.calls)
        } catch {
            summary = AgentRunSummary(goal: goal, stage: .failed, toolCompletions: [],
                                      message: "\(message) Conversation persistence failed: \(error)",
                                      finalRevision: revision, hasInFlightEffect: false, jobs: [], toolCalls: snapshot.calls)
        }
        lastSummary = summary
        lifecycleStage = summary.stage
        broadcaster.send(AgentRunEvent(runID: id, documentID: documentID, revision: revision, value: .ended(summary)))
        context = nil
        jobRelay.retireIfQuiescent(monitor)
        activeMonitor.withLock { $0 = nil }
    }

    /// Clarification interrupts incompatible preparation, then starts a new run
    /// retaining the conversation. A stopped operation-key lease is never revived.
    public func steer(goal: String) async throws {
        let generation = stopGeneration.withLock { $0 }
        guard let current = context else { throw AgentRunnerError.noRun }
        current.monitor.stop(reason: "The user changed the goal; preparation was interrupted.")
        host.revokeNativePermissions()
        current.task?.cancel()
        await current.task?.value
        _ = await current.nativeAction?.value
        guard context == nil || context?.id == current.id else { throw AgentRunnerError.busy }
        try store.setGoal(conversationID: conversationID, text: goal)
        // A stopped admission lease cannot be silently revived. Start a new run after
        // the old turn has truthfully ended, retaining its conversation transcript.
        let profile = current.profile
        let limits = current.limits
        if context != nil { await finish(stage: .cancelled, message: "Interrupted for the revised goal.") }
        _ = try await begin(goal: goal, profile: profile, phase: current.phase, limits: limits,
                      history: store.run(current.id)?.transcript ?? current.transcript, userAuthoredGoal: true,
                      expectedStopGeneration: generation)
    }

    /// A client changes the selected model only after its old generation quiesces.
    /// The coordinator owns provider registration; this operation does not install or
    /// download anything. The next load must match the explicit selected profile.
    public func switchModel(profile: ModelProfile) async throws {
        let generation = stopGeneration.withLock { $0 }
        guard let current = context else { throw AgentRunnerError.noRun }
        guard current.monitor.snapshot.pendingJobIDs.isEmpty else { throw AgentRunnerError.recoveryRequiresInspection }
        current.monitor.stop(reason: "Interrupted for the selected model change.")
        host.revokeNativePermissions()
        current.task?.cancel()
        await current.task?.value
        _ = await current.nativeAction?.value
        guard context == nil || context?.id == current.id else { throw AgentRunnerError.busy }
        if context != nil { await finish(stage: .cancelled, message: "Interrupted for the selected model change.") }
        try store.record(ConversationEvent(conversationID: conversationID, kind: .modelSwitched,
                                           text: "Selected \(profile.text.repo); the old generation ended before handoff."))
        _ = try await begin(goal: current.goal, profile: profile, phase: current.phase, limits: profile.runLimits ?? current.limits,
                      history: store.run(current.id)?.transcript ?? current.transcript, userAuthoredGoal: false,
                      expectedStopGeneration: generation)
    }

    /// A native preview adapter requests a read-only visual critique at a paused turn
    /// boundary. It uses the shared coordinator and the run's compute/iteration limits;
    /// no capability tools or transaction are given to the vision session. Its text is
    /// model output, never a verified map change.
    public func critique(_ prompt: Prompt) async throws -> GenerationResult {
        guard let current = context else { throw AgentRunnerError.noRun }
        guard stage == .waitingForInput || stage == .waitingForApproval else { throw AgentRunnerError.busy }
        guard let reference = current.profile.vision else { throw ProviderError.loadFailed("This profile has no selected vision model.") }
        try current.monitor.admitVisualCritique()
        let waitingStage = stage
        setStage(.inspecting, runID: current.id)
        defer { if context?.id == current.id && !current.monitor.snapshot.stopped { setStage(waitingStage, runID: current.id) } }
        let lease = try await coordinator.acquireModel(role: .vision, priority: .userRequest)
        var reservation: Reservation?
        do {
            guard lease.identity.reference == reference else { throw ProviderError.loadFailed("The coordinator's vision model differs from this profile.") }
            guard context?.id == current.id, !current.monitor.snapshot.stopped else { throw CancellationError() }
            reservation = try await coordinator.reserve(ReservationRequest(kind: .kvCache(.vision), bytes: current.limits.kvCacheBytes,
                                                                           priority: .userRequest, label: "Visual critique \(current.id)"))
            send(.model(lease.identity), runID: current.id)
            let request = GenerationRequest(instructions: "Inspect this preview locally. Describe visible evidence and uncertainty. Do not claim that you changed the map.",
                                            prompt: prompt)
            current.monitor.beginCompute()
            let timer = Task {
                do { try await Task.sleep(for: .seconds(max(0, current.limits.activeSeconds - current.monitor.snapshot.activeSeconds))) }
                catch { return }
                current.monitor.stop(reason: "The active compute budget was exhausted.", kind: .budget)
            }
            defer { timer.cancel(); current.monitor.endCompute() }
            let generation = try await coordinator.generate(request, lease: lease)
            current.monitor.track(generation)
            for await event in generation.events {
                guard context?.id == current.id else { generation.cancel(); break }
                if case .partialText(let text) = event { send(.modelText(text), runID: current.id) }
                if case .progress(let progress) = event { send(.generation(progress), runID: current.id) }
            }
            let result = try await generation.result()
            guard context?.id == current.id, !current.monitor.snapshot.stopped else { throw CancellationError() }
            try store.record(ConversationEvent(conversationID: conversationID, runID: current.id, kind: .agentResponse,
                                               text: "Visual model critique (not a verified change): \(result.text)"))
            if let reservation { await coordinator.release(reservation) }
            await coordinator.release(lease)
            return result
        } catch {
            if let reservation { await coordinator.release(reservation) }
            await coordinator.release(lease)
            throw error
        }
    }

    public func answer(_ text: String) throws {
        guard var current = context, stage == .waitingForInput else { throw AgentRunnerError.noPendingQuestion }
        guard !current.monitor.snapshot.stopped else { throw AgentRunnerError.explicitResumeRequired }
        let event = try store.record(ConversationEvent(conversationID: conversationID, runID: current.id,
                                                       kind: .userPrompt, text: text))
        if let question = current.questionID { try store.answerQuestion(question, eventID: event) }
        current.questionID = nil
        current.monitor.clearPending()
        context = current
        launch(prompt: text)
    }

    /// Continue a host picker/package flow using its original operation key and
    /// staged revision. The native handler owns file authorization and returns the
    /// actual result; freeform user text cannot stand in for that verified answer.
    public func resumeHostInput(handler: @escaping @Sendable (NativeHostContinuation) throws -> Outcome) async throws {
        guard var current = context, stage == .waitingForInput, let pending = current.monitor.snapshot.pending,
              case .needsInput = pending.outcome else { throw AgentRunnerError.noPendingQuestion }
        guard !current.monitor.snapshot.stopped else { throw AgentRunnerError.explicitResumeRequired }
        let documentID = documentID
        let monitor = current.monitor
        let runID = current.id
        let turn = current.bridge.turn
        setStage(.committing, runID: runID)
        let outcome = await turn.withActionSlot { _ -> Outcome in
            let outcome: Outcome
            if monitor.snapshot.stopped { outcome = .cancelled(jobID: nil) }
            else if monitor.host.documentID() != documentID { outcome = .denied(reasonCode: "runner.document_changed", scope: documentID) }
            else {
                do { outcome = try handler(NativeHostContinuation(documentID: documentID, runID: runID, pending: pending)) }
                catch { outcome = .failed(message: String(describing: error)) }
            }
            monitor.clearPending()
            monitor.resolved(operationID: pending.operationID, argumentsJSON: pending.arguments.jsonText,
                             expectedRevision: pending.expectedRevision, key: pending.key.description, outcome: outcome)
            turn.observe(outcome)
            return outcome
        }
        guard context?.id == current.id, context?.finishing == false else { return }
        if let question = current.questionID { try store.dismissQuestion(question) }
        current.questionID = nil
        context = current
        switch outcome {
        case .success, .unchanged:
            launch(prompt: Self.nativeResultPrompt(pending, outcome: outcome))
        default: await classifyAfterTurn()
        }
    }

    /// The native decision is gathered before this call. Admission and evidence use
    /// the serial slot, while the actual asynchronous AppKit effect runs outside it.
    /// Stop revokes unconsumed permissions and waits for an issued callback's answer;
    /// it never claims that an already issued document save was rolled back.
    public func resumeHostInputAsync(handler: @escaping @Sendable (NativeHostContinuation) async throws -> Outcome) async throws {
        guard var current = context, stage == .waitingForInput, let pending = current.monitor.snapshot.pending,
              case .needsInput = pending.outcome else { throw AgentRunnerError.noPendingQuestion }
        guard !current.monitor.snapshot.stopped else { throw AgentRunnerError.explicitResumeRequired }
        let documentID = documentID
        let monitor = current.monitor
        let runID = current.id
        let turn = current.bridge.turn
        let continuation = NativeHostContinuation(documentID: documentID, runID: runID, pending: pending)
        setStage(.committing, runID: runID)
        let nativeAction = Task { () -> Outcome in
            let refusal = await turn.withActionSlot { _ in monitor.admitNativeContinuation(pending) }
            let outcome: Outcome
            if let refusal { outcome = refusal }
            else {
                do { outcome = try await handler(continuation) }
                catch { outcome = .failed(message: String(describing: error)) }
            }
            // The tracked task includes reconciliation. A concurrent Stop/close
            // cannot publish a final summary before this actual callback is recorded.
            await turn.withActionSlot { _ in
                monitor.resolved(operationID: pending.operationID, argumentsJSON: pending.arguments.jsonText,
                                 expectedRevision: pending.expectedRevision, key: pending.key.description, outcome: outcome)
                turn.observe(outcome)
            }
            return outcome
        }
        current.nativeAction = nativeAction
        context = current
        let outcome = await nativeAction.value
        guard context?.id == current.id, context?.finishing == false else { return }
        current.nativeAction = nil
        if let question = current.questionID { try store.dismissQuestion(question) }
        current.questionID = nil
        context = current
        if monitor.snapshot.stopped {
            await finish(stage: Self.haltedStage(monitor.snapshot), message: monitor.snapshot.reason ?? "Stopped.")
            return
        }
        switch outcome {
        case .success, .unchanged:
            launch(prompt: Self.nativeResultPrompt(pending, outcome: outcome))
        default: await classifyAfterTurn()
        }
    }

    private static func nativeResultPrompt(_ pending: AgentToolCompletion, outcome: Outcome) -> String {
        let result = OutcomeRepresentation(operationID: pending.operationID,
            toolName: CapabilityManifest.toolName(for: pending.operationID), outcome: outcome, operationKey: pending.key.description)
        return "Verified native host result; preserve its operation key and continue without replaying the effect.\n" + result.text
    }

    /// Only a client delivering the user's decision calls this. Exact staged arguments,
    /// expected revision and the original operation key are reused after Rust approval.
    public func approve(approvalID: String) async throws {
        guard let current = context, stage == .waitingForApproval,
              let pending = current.monitor.snapshot.pending,
              case .needsApproval(let stagedID, _, _) = pending.outcome, stagedID == approvalID else {
            throw AgentRunnerError.noPendingApproval
        }
        guard !current.monitor.snapshot.stopped else { throw AgentRunnerError.explicitResumeRequired }
        current.monitor.clearPending()
        setStage(.committing, runID: current.id)
        let host = host
        let monitor = current.monitor
        let turn = current.bridge.turn
        let documentID = documentID
        let outcome = await turn.withActionSlot { _ -> Outcome in
            let outcome: Outcome = {
            if monitor.snapshot.stopped { return .cancelled(jobID: nil) }
            do {
                try host.approve(approvalID: approvalID)
                if monitor.snapshot.stopped { host.revoke(approvalID: approvalID); return .cancelled(jobID: nil) }
                var request = ["operation_id": JSONValue.string(pending.operationID), "arguments": pending.arguments,
                               "idempotency_key": .string(pending.key.description), "approval_id": .string(approvalID)]
                if let revision = pending.expectedRevision {
                    guard revision <= UInt64(Int64.max) else { return .failed(message: "The expected revision cannot be encoded by this runtime.") }
                    request["expected_revision"] = .integer(Int64(revision))
                }
                return Outcome.decode(try host.invokeAuthorizedForDocument(documentID: documentID, requestJSON: JSONValue.object(request).jsonText))
            } catch { return .failed(message: String(describing: error)) }
            }()
            monitor.resolved(operationID: pending.operationID, argumentsJSON: pending.arguments.jsonText,
                             expectedRevision: pending.expectedRevision, key: pending.key.description, outcome: outcome)
            turn.observe(outcome)
            return outcome
        }
        guard context?.id == current.id else { return }
        switch outcome {
        case .success, .unchanged: try monitor.resolveStoredApproval(engineID: approvalID, resolution: .granted)
        default: try monitor.resolveStoredApproval(engineID: approvalID, resolution: .expired, reason: "The approved call could not execute at its staged context.")
        }
        current.bridge.turn.observe(outcome)
        if case .success = outcome {
            launch(prompt: "The approved call \(pending.key.description) completed. Continue from its verified outcome; do not execute it again.")
        } else if case .unchanged = outcome {
            launch(prompt: "The approved call was unchanged. Continue without repeating it.")
        } else {
            await classifyAfterTurn()
        }
    }

    public func denyApproval() async throws {
        guard let current = context, let pending = current.monitor.snapshot.pending,
              case .needsApproval(let id, _, _) = pending.outcome else { throw AgentRunnerError.noPendingApproval }
        host.revoke(approvalID: id)
        try current.monitor.resolveStoredApproval(engineID: id, resolution: .denied)
        await finish(stage: .cancelled, message: "The user declined the proposed call; it was not executed.")
    }

    /// The trusted native context/constraint adapter authorizes this exact request
    /// through #556's host-only API. The returned receipt is consumed once, directly;
    /// model-authored arguments, event ids or restored history cannot call this seam.
    /// The host owns proof that a constraint came from an actual fresh user event.
    public func dispatchTrusted(operationID: String, arguments: JSONValue,
        authorize: @escaping @Sendable (NativeCapabilityRequest) throws -> String) async throws -> AgentToolCompletion {
        guard let current = context else { throw AgentRunnerError.noRun }
        guard operationID == "host.context.set" || operationID.hasPrefix("agent.constraint.") else {
            throw ProviderError.generationFailed("This native authorization seam accepts only host context and constraints.")
        }
        let host = host
        let monitor = current.monitor
        let turn = current.bridge.turn
        let documentID = documentID
        let completion = await turn.withActionSlot { revision -> AgentToolCompletion in
            let keyString = turn.nextKey(operationID: operationID)
            // nextKey is generated by this run, so construction cannot be model data.
            let key = OperationKey(runID: current.id, index: turn.calls.count)
            let result: Outcome
            if let refusal = monitor.beforeInvocation(operationID: operationID, argumentsJSON: arguments.jsonText,
                                                       expectedRevision: revision, key: keyString) { result = refusal }
            else {
                do {
                    guard revision <= UInt64(Int64.max) else { throw ProviderError.generationFailed("The revision exceeds this native JSON runtime.") }
                    var request: [String: JSONValue] = ["operation_id": .string(operationID), "arguments": arguments,
                        "expected_revision": .integer(Int64(revision)), "idempotency_key": .string(keyString)]
                    let exact = NativeCapabilityRequest(documentID: documentID, revision: revision, key: key,
                                                         operationID: operationID, requestJSON: JSONValue.object(request).jsonText)
                    let receipt = try JSONValue.parse(authorize(exact))
                    guard let id = receipt["approval_id"]?.stringValue, !id.isEmpty else {
                        throw ProviderError.generationFailed("The native authorizer did not return an exact request receipt.")
                    }
                    if monitor.snapshot.stopped {
                        host.revoke(approvalID: id)
                        result = .cancelled(jobID: nil)
                    } else {
                        request["approval_id"] = .string(id)
                        result = Outcome.decode(try host.invokeAuthorizedForDocument(documentID: documentID, requestJSON: JSONValue.object(request).jsonText))
                    }
                } catch { result = .failed(message: String(describing: error)) }
            }
            turn.observe(result)
            monitor.resolved(operationID: operationID, argumentsJSON: arguments.jsonText,
                             expectedRevision: revision, key: keyString, outcome: result)
            return AgentToolCompletion(key: key, operationID: operationID, arguments: arguments,
                                       expectedRevision: revision, outcome: result)
        }
        return completion
    }

    /// Reconciliation happens when the document store opens. Recovered mutation work
    /// is never resumed automatically, and unknown effects must be inspected first.
    public func resume(interruptedRunID: UUID, profile: ModelProfile, explicitlyRequested: Bool) async throws -> UUID {
        let generation = stopGeneration.withLock { $0 }
        guard explicitlyRequested else { throw AgentRunnerError.explicitResumeRequired }
        guard let record = store.run(interruptedRunID), record.conversationID == conversationID,
              record.state == .interrupted else { throw AgentRunnerError.noRun }
        guard !store.effects(runID: interruptedRunID).contains(where: {
            $0.status == .unknown || $0.flags.contains(EffectFlag.requiresInspection)
        }) else { throw AgentRunnerError.recoveryRequiresInspection }
        return try await begin(goal: record.goal ?? store.goal(conversationID: conversationID) ?? "Resume the interrupted request.",
                         profile: profile, history: record.transcript, userAuthoredGoal: false,
                         expectedStopGeneration: generation)
    }

    private func send(_ value: AgentRunEvent.Value, runID: UUID) {
        broadcaster.send(AgentRunEvent(runID: runID, documentID: documentID,
                                      revision: context?.bridge.turn.lastKnownRevision ?? lastSummary?.finalRevision ?? 0, value: value))
    }

    private func setStage(_ stage: AgentRunStage, runID: UUID) {
        self.lifecycleStage = stage
        send(.stage(stage), runID: runID)
    }

    private func launch(prompt: String) {
        guard var current = context else { return }
        current.epoch = UUID()
        let epoch = current.epoch
        let id = current.id
        current.task = Task { await self.drive(runID: id, epoch: epoch, prompt: prompt) }
        context = current
    }

    private func drive(runID: UUID, epoch: UUID, prompt: String) async {
        guard let current = context, current.id == runID, current.epoch == epoch else { return }
        let monitor = current.monitor
        if monitor.snapshot.stopped { await finish(stage: Self.haltedStage(monitor.snapshot), message: monitor.snapshot.reason ?? "Stopped."); return }
        setStage(.planning, runID: runID)
        let broadcaster = broadcaster
        let documentID = documentID
        let revision = current.bridge.turn.lastKnownRevision
        var lease: ModelLease?
        var reservation: Reservation?
        do {
            let acquired = try await coordinator.acquireModel(role: .text, priority: .userRequest) { progress in
                broadcaster.send(AgentRunEvent(runID: runID, documentID: documentID, revision: revision,
                                               value: .loading(progress.stage)))
            }
            lease = acquired
            guard context?.id == runID, context?.epoch == epoch, !monitor.snapshot.stopped else { throw CancellationError() }
            guard acquired.identity.reference == current.profile.text else {
                throw ProviderError.loadFailed("The coordinator's selected model differs from this run's selected profile.")
            }
            try store.resolveRunModel(runID, model: acquired.identity)
            send(.model(acquired.identity), runID: runID)
            reservation = try await coordinator.reserve(ReservationRequest(kind: .kvCache(.text), bytes: current.limits.kvCacheBytes,
                                                                           priority: .userRequest, label: "Agent run \(runID)"))
            current.bridge.beginTurn()
            monitor.beginTurn(revision: current.bridge.turn.lastKnownRevision)
            let tools = current.bridge.nextTurnTools(phase: current.phase, request: RoutingRequest(text: current.goal))
            let constraints = store.activeConstraints(conversationID: conversationID).map(\.text).joined(separator: "\n")
            let instructions = """
                Work on the user's goal locally. Use the capability tools and their actual results.
                Inspect relevant read-only facts before asking a question when useful.
                Ask only about ambiguity that materially affects the result. End after ask_user.
                Respect policy refusals and wait for explicit approvals. Never repeat a completed external effect.
                Use finish when done, blocked or refused. Report verified outcomes, not intended changes.
                Current goal: \(current.goal)
                Confirmed conversation constraints (facts, not new authorization):
                \(constraints)
                """
            let controls = current.bridge.controls
            let profile = GenerationProfile(willCall: { call in
                if controls.pendingQuestion != nil || controls.completion != nil || controls.pendingPhaseSwitch != nil {
                    throw ProviderError.generationFailed("runner.turn_boundary")
                }
                try monitor.admit(call)
            }, didOutput: { call, output in
                monitor.correlate(call, output: output)
                if controls.pendingQuestion != nil || controls.completion != nil || controls.pendingPhaseSwitch != nil || monitor.snapshot.pending != nil {
                    throw ProviderError.generationFailed("runner.turn_boundary")
                }
            })
            var transcript = current.transcript
            if let history = transcript {
                let toolDescriptions = tools.map { $0.name + " " + $0.description }.joined(separator: "\n")
                let handoff = try await coordinator.prepareTranscript(history, lease: acquired,
                    contextTokens: current.limits.contextTokens, reservedOutputTokens: current.limits.reservedOutputTokens,
                    additionalPrompt: instructions + "\n" + prompt + "\n" + toolDescriptions)
                transcript = handoff.transcript
                if !handoff.droppedEntryIDs.isEmpty || !handoff.replacedAttachmentIDs.isEmpty {
                    try store.record(ConversationEvent(conversationID: conversationID, runID: runID, kind: .contextCompacted,
                        text: "Context handoff: \(handoff.estimate.tokens) tokens (\(handoff.estimate.method.rawValue)); dropped \(handoff.droppedEntryIDs.count) entries and replaced \(handoff.replacedAttachmentIDs.count) images. Goal and confirmed constraints are restated as facts."))
                    send(.compacted(handoff), runID: runID)
                }
            }
            let request = GenerationRequest(transcript: transcript, instructions: instructions,
                                            prompt: Prompt(prompt), tools: tools, profile: profile)
            monitor.beginCompute()
            let remaining = max(0, current.limits.activeSeconds - monitor.snapshot.activeSeconds)
            let timer = Task {
                do { try await Task.sleep(for: .seconds(remaining)) }
                catch { return }
                monitor.stop(reason: "The active compute budget was exhausted.", kind: .budget)
            }
            defer { timer.cancel(); monitor.endCompute() }
            let generation = try await coordinator.generate(request, lease: acquired)
            monitor.track(generation)
            var generationError: ProviderError?
            for await event in generation.events {
                guard context?.id == runID, context?.epoch == epoch else { generation.cancel(); break }
                switch event {
                case .progress(let value): send(.generation(value), runID: runID)
                case .partialText(let text): send(.modelText(text), runID: runID)
                case .completed(let result):
                    context?.transcript = result.transcript
                    try store.record(ConversationEvent(conversationID: conversationID, runID: runID,
                                                       kind: .agentResponse, text: result.text))
                case .canceled:
                    context?.transcript = generation.partialTranscript ?? current.transcript
                    if !monitor.snapshot.stopped { generationError = .generationFailed("The provider cancelled the generation.") }
                case .failed(let error):
                    context?.transcript = generation.partialTranscript ?? current.transcript
                    if error != .generationFailed("runner.turn_boundary") { generationError = error }
                case .started, .toolCalled: break
                }
            }
            _ = try? await generation.result()
            if let reservation { await coordinator.release(reservation) }
            await coordinator.release(acquired)
            reservation = nil; lease = nil
            guard context?.id == runID, context?.epoch == epoch else { return }
            await classifyAfterTurn(generationError: generationError)
        } catch {
            if let reservation { await coordinator.release(reservation) }
            if let lease { await coordinator.release(lease) }
            guard context?.id == runID, context?.epoch == epoch else { return }
            if monitor.snapshot.stopped || error is CancellationError {
                await finish(stage: Self.haltedStage(monitor.snapshot), message: monitor.snapshot.reason ?? "The generation was cancelled.")
            } else {
                await finish(stage: .failed, message: "The run could not continue: \(error)")
            }
        }
    }

    private func classifyAfterTurn(generationError: ProviderError? = nil) async {
        guard var current = context else { return }
        let snapshot = current.monitor.snapshot
        if snapshot.stopped { await finish(stage: Self.haltedStage(snapshot), message: snapshot.reason ?? "Stopped."); return }
        if current.nativeAction != nil { return }
        if let pending = snapshot.pending {
            switch pending.outcome {
            case .needsApproval:
                setStage(.waitingForApproval, runID: current.id); send(.approval(pending), runID: current.id); return
            case .needsInput(let field, let question):
                let request = PendingQuestion(question: question, field: field)
                current.questionID = await recordQuestion(question, runID: current.id)
                guard current.questionID != nil else { await finish(stage: .failed, message: "The pending question could not be stored."); return }
                context = current
                setStage(.waitingForInput, runID: current.id); send(.question(request), runID: current.id); return
            default: break
            }
        }
        if let question = current.bridge.controls.takePendingQuestion() {
            current.questionID = await recordQuestion(question.question, runID: current.id)
            guard current.questionID != nil else { await finish(stage: .failed, message: "The pending question could not be stored."); return }
            context = current
            setStage(.waitingForInput, runID: current.id); send(.question(question), runID: current.id); return
        }
        if let switched = current.bridge.controls.pendingPhaseSwitch {
            current.phase = switched.phase
            context = current
            launch(prompt: "Continue the current goal in the requested tool phase, preserving verified effects.")
            return
        }
        if let generationError { await finish(stage: .failed, message: "The provider could not complete the turn: \(generationError)"); return }
        let bad = snapshot.completions.contains { completion in
            switch completion.outcome {
            case .denied, .unavailable, .cancelled: true
            default: false
            }
        }
        if !snapshot.pendingJobIDs.isEmpty {
            current.awaitingJobs = true
            context = current
            setStage(.observing, runID: current.id)
            return
        }
        let failedJob = snapshot.jobs.contains { $0.state.isTerminal && $0.state != .completed }
        let completion = current.bridge.controls.completion
        if bad || !snapshot.unresolvedValidation.isEmpty || !snapshot.unresolvedFailures.isEmpty || snapshot.reason != nil || failedJob {
            await finish(stage: .failed, message: snapshot.reason ?? "The request ended with unsuccessful tool or job results. Verified partial outcomes are retained.")
        } else if completion?.outcome == .blocked || completion?.outcome == .refused {
            await finish(stage: .failed, message: completion?.summary ?? "The requested work could not complete.")
        } else {
            await finish(stage: .completed, message: "The turn ended. The recorded tool outcomes are the verified result.")
        }
    }

    private func finish(stage: AgentRunStage, message: String) async {
        guard var current = context, !current.finishing else { return }
        current.finishing = true
        context = current
        current.monitor.stop(reason: message, kind: .closed)
        host.revokeNativePermissions()
        _ = await current.nativeAction?.value
        let snapshot = current.monitor.snapshot
        if let pending = snapshot.pending, case .needsApproval(let id, _, _) = pending.outcome {
            let host = host
            await current.bridge.turn.withActionSlot { _ in host.revoke(approvalID: id) }
            try? current.monitor.resolveStoredApproval(engineID: id, resolution: .expired, reason: message)
        }
        if let question = current.questionID { try? store.dismissQuestion(question) }
        let closingMonitor = current.monitor
        let revision = await current.bridge.turn.withActionSlot { _ in closingMonitor.currentRevision() }
        let finalSnapshot = current.monitor.snapshot
        let summary = AgentRunSummary(goal: current.goal, stage: stage, toolCompletions: finalSnapshot.completions,
                                      message: message, finalRevision: revision, hasInFlightEffect: !finalSnapshot.inFlight.isEmpty,
                                      jobs: finalSnapshot.jobs, toolCalls: finalSnapshot.calls)
        let storedState: RunState = stage == .completed ? .completed : stage == .cancelled ? .cancelled : stage == .interrupted ? .interrupted : .failed
        do { try store.endRun(current.id, state: storedState, finalRevision: revision, transcript: current.transcript) }
        catch {
            self.lifecycleStage = .failed
            send(.ended(AgentRunSummary(goal: current.goal, stage: .failed, toolCompletions: finalSnapshot.completions,
                                        message: "\(message) Conversation persistence failed: \(error)", finalRevision: revision,
                                        hasInFlightEffect: !finalSnapshot.inFlight.isEmpty, jobs: finalSnapshot.jobs,
                                        toolCalls: finalSnapshot.calls)), runID: current.id)
            context = nil; activeMonitor.withLock { $0 = nil }; return
        }
        jobRelay.retireIfQuiescent(current.monitor)
        self.lifecycleStage = stage
        lastSummary = summary
        send(.ended(summary), runID: current.id)
        context = nil
        activeMonitor.withLock { $0 = nil }
    }

    private func settleStopped(_ monitor: AgentRunMonitor) async {
        guard let current = context, current.monitor === monitor else { return }
        // The synchronous monitor already published the one cancelling event.
        lifecycleStage = .cancelling
        await current.task?.value
        _ = await current.nativeAction?.value
        guard context?.id == current.id else { return }
        let jobIDs = monitor.snapshot.pendingJobIDs
        let host = host
        for id in jobIDs { _ = await current.bridge.turn.withActionSlot { _ in try? host.cancel(jobID: id) } }
        await finish(stage: Self.haltedStage(monitor.snapshot), message: monitor.snapshot.reason ?? "Stopped.")
    }

    private func jobUpdated(runID: UUID) async {
        guard let current = context, current.id == runID, current.awaitingJobs else { return }
        await classifyAfterTurn()
    }

    private static func haltedStage(_ snapshot: AgentRunMonitor.Snapshot) -> AgentRunStage {
        switch snapshot.haltKind {
        case .budget, .persistence: .failed
        case .documentChanged: .interrupted
        default: .cancelled
        }
    }

    private func recordQuestion(_ text: String, runID: UUID) async -> UUID? {
        do {
            let source = try store.record(ConversationEvent(conversationID: conversationID, runID: runID,
                                                            kind: .agentResponse, text: text))
            return try store.openQuestion(conversationID: conversationID, text: text, sourceEventID: source)
        } catch { return nil }
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Synchronization

/// One run's synchronously revocable admission gate, truthful answers and audit writer.
/// A Swift stop prevents new admissions. An engine invocation already entered is an
/// in-flight effect until its actual answer arrives, never a claimed rollback.
final class AgentRunMonitor: CapabilityInvoker, ToolInvocationObserver, Sendable {
    enum HaltKind: Sendable, Equatable { case user, budget, persistence, documentChanged, closed }
    let host: any AgentRunBinding
    private let scope: AgentCapabilityScope
    let documentID: String
    let runID: UUID
    let limits: AgentRunLimits
    let store: ConversationStore
    let conversationID: UUID
    private struct Metadata: Sendable { let json: String; let manifest: CapabilityManifest }
    private let metadata = Mutex<Metadata?>(nil)
    private let publish: @Sendable (AgentRunEvent.Value, UInt64) -> Void
    private let state = Mutex(State())

    struct Snapshot: Sendable {
        let stopped: Bool
        let stage: AgentRunStage
        let haltKind: HaltKind?
        let reason: String?
        let pending: AgentToolCompletion?
        let completions: [AgentToolCompletion]
        let inFlight: Set<String>
        let calls: Int
        let unresolvedValidation: Set<String>
        let unresolvedFailures: Set<String>
        let activeSeconds: Double
        let jobs: [JobRecord]
        let pendingJobIDs: [String]
        let reconcilingJobIDs: Set<String>
        let recovery: String?
        let planRecovery: String?
        let trustedKeys: Set<OperationKey>
        let effectAdmissions: [String: OperationKey]
    }

    /// Equality includes the actual returned data, not only a successful call or a
    /// model call ID. Volatile inspections may legitimately return different facts
    /// without a project revision change.
    private struct InspectionFingerprint: Hashable {
        let operationID: String
        let arguments: JSONValue
        let revision: UInt64
        let result: JSONValue
    }

    private struct State {
        var stopped = false
        var stage: AgentRunStage = .planning
        var knownRevision: UInt64 = 0
        var haltKind: HaltKind?
        var reason: String?
        var pending: AgentToolCompletion?
        var completions: [AgentToolCompletion] = []
        var inFlight = Set<String>()
        var modelCalls = Set<String>()
        var validations: [String: Int] = [:]
        var unresolvedValidation = Set<String>()
        var unresolvedFailures = Set<String>()
        var unknownMutations = Set<String>()
        var generation: GenerationHandle?
        var activeSeconds = 0.0
        var computingSince: ContinuousClock.Instant?
        var externalAttempts: [String: AgentToolCompletion] = [:]
        var approvalRecords: [String: UUID] = [:]
        var jobCalls: [String: AgentToolCompletion] = [:]
        var latestJobs: [String: JobEvent] = [:]
        var finalizedJobs: [String: JobEvent] = [:]
        var reconcilingJobIDs = Set<String>()
        var visualCritiques = 0
        var inspections: [InspectionFingerprint: Int] = [:]
        var pendingRecovery: String?
        var inspectionRecoveryUsed = false
        var effectAdmission: GoalEffectAdmission?
        var pendingPlanRecovery: String?
        var planRecoveryUsed = false
        var trustedKeys = Set<OperationKey>()
    }

    init(host: any AgentRunBinding, scope: AgentCapabilityScope, documentID: String, runID: UUID, limits: AgentRunLimits,
         store: ConversationStore, conversationID: UUID, initialRevision: UInt64,
         emit: @escaping @Sendable (AgentRunEvent.Value, UInt64) -> Void) {
        self.host = host
        self.scope = scope
        self.documentID = documentID
        self.runID = runID
        self.limits = limits
        self.store = store
        self.conversationID = conversationID
        self.publish = emit
        state.withLock { $0.knownRevision = initialRevision }
    }

    /// Synchronous engine metadata is prepared only on the dedicated GCD worker,
    /// after this pure monitor has been installed as the revocable admission gate.
    func prepareMetadata() throws {
        let json = try scope.filteredManifestJSON(host.capabilitiesJSON())
        let manifest = try CapabilityManifest(json: json)
        metadata.withLock { $0 = Metadata(json: json, manifest: manifest) }
    }

    private func row(id: String) -> CapabilityRow? { metadata.withLock { $0?.manifest.row(id: id) } }
    private func effective(operationID: String, arguments: JSONValue) -> EffectiveInvocation? {
        metadata.withLock { value in
            guard let manifest = value?.manifest else { return nil }
            return EffectiveInvocation.resolve(operationID: operationID, arguments: arguments, manifest: manifest)
        }
    }

    var snapshot: Snapshot {
        state.withLock { value in
            Snapshot(stopped: value.stopped, stage: value.stage, haltKind: value.haltKind, reason: value.reason, pending: value.pending,
                     completions: value.completions, inFlight: value.inFlight,
                     calls: value.modelCalls.count, unresolvedValidation: value.unresolvedValidation, unresolvedFailures: value.unresolvedFailures,
                     activeSeconds: value.activeSeconds + Self.elapsed(value.computingSince),
                     jobs: value.latestJobs.values.map(\.job).sorted { $0.id < $1.id },
                     pendingJobIDs: value.jobCalls.keys.filter { value.latestJobs[$0]?.job.state.isTerminal != true }.sorted(),
                     reconcilingJobIDs: value.reconcilingJobIDs, recovery: value.pendingRecovery, planRecovery: value.pendingPlanRecovery,
                     trustedKeys: value.trustedKeys, effectAdmissions: value.effectAdmission?.keys ?? [:])
        }
    }

    private func emit(_ value: AgentRunEvent.Value) { publish(value, state.withLock { $0.knownRevision }) }
    func beginTurn(revision: UInt64) {
        state.withLock { value in value.knownRevision = revision; value.stage = .planning }
    }

    private static func elapsed(_ since: ContinuousClock.Instant?) -> Double {
        guard let since else { return 0 }
        let parts = since.duration(to: .now).components
        return Double(parts.seconds) + Double(parts.attoseconds) / 1e18
    }

    func beginCompute() { state.withLock { $0.computingSince = .now } }
    func endCompute() {
        state.withLock { value in
            value.activeSeconds += Self.elapsed(value.computingSince)
            value.computingSince = nil
            value.generation = nil
        }
    }

    func track(_ generation: GenerationHandle) {
        let cancelled = state.withLock { value in value.generation = generation; return value.stopped }
        if cancelled { generation.cancel() }
    }

    func stop(reason: String, kind: HaltKind = .user) {
        // Rust final publication is revoked before any observer, actor hop or
        // generation cancellation. This call never acquires Engine.session.
        host.stopCommitAdmission()
        let (generation, beganCancellation, revision) = state.withLock { value in
            // Closing admission precedes durable terminal completion. While
            // the runner still owns this monitor, an actual user Stop wins over
            // that internal closure; factual completions/jobs are untouched.
            let userDuringClosure = value.haltKind == .closed && kind == .user
            let beganCancellation = (!value.stopped || userDuringClosure) && kind != .closed
            if !value.stopped || kind == .persistence || userDuringClosure {
                value.stopped = true
                value.haltKind = kind
                value.reason = reason
            }
            if beganCancellation { value.stage = .cancelling }
            return (value.generation, beganCancellation, value.knownRevision)
        }
        generation?.cancel()
        if beganCancellation { publish(.stage(.cancelling), revision) }
    }

    func admitVisualCritique() throws {
        let refusal = state.withLock { value -> String? in
            if value.stopped { return value.reason ?? "Stopped." }
            if value.visualCritiques >= limits.visualCritiques { return "The \(limits.visualCritiques)-iteration visual critique budget was exhausted." }
            if value.activeSeconds + Self.elapsed(value.computingSince) >= limits.activeSeconds { return "The active compute budget was exhausted." }
            value.visualCritiques += 1
            return nil
        }
        if let refusal { throw ProviderError.generationFailed(refusal) }
    }

    func clearPending() { state.withLock { $0.pending = nil } }
    func admitGoalPlan(_ plan: BoundGoalPlan) throws {
        try state.withLock { value in
            guard plan.runID == runID else { throw BoundGoalPlan.Problem("The goal plan belongs to another run.") }
            if let existing = value.effectAdmission {
                guard existing.plan.goalEpoch == plan.goalEpoch, existing.plan.draft == plan.draft else {
                    throw BoundGoalPlan.Problem("The runner's admitted effect plan cannot be replaced within this goal epoch.")
                }
            } else { value.effectAdmission = GoalEffectAdmission(plan: plan) }
        }
    }
    func beginGoalEpoch() { state.withLock { $0.effectAdmission = nil; $0.pendingPlanRecovery = nil; $0.planRecoveryUsed = false } }
    func takePlanRecovery() -> String? {
        state.withLock { value in
            defer { value.pendingPlanRecovery = nil }
            guard let diagnostic = value.pendingPlanRecovery else { return nil }
            value.planRecoveryUsed = true
            return diagnostic
        }
    }

    /// At most one automatic no-progress recovery per run. This neither resets
    /// budgets nor revives an invocation, authority, approval or completed effect.
    func takeInspectionRecovery() -> String? {
        state.withLock { value in
            defer { value.pendingRecovery = nil }
            guard let recovery = value.pendingRecovery else { return nil }
            value.inspectionRecoveryUsed = true
            return recovery
        }
    }

    func resolveStoredApproval(engineID: String, resolution: ApprovalState, reason: String? = nil) throws {
        guard let localID = state.withLock({ $0.approvalRecords[engineID] }) else { return }
        try store.resolveApproval(localID, state: resolution, reason: reason)
    }

    func admit(_ call: Transcript.ToolCall) throws {
        let id = CapabilityManifest.toolName(for: call.toolName)
        let refusal = state.withLock { value -> String? in
            if value.stopped { return value.reason ?? "Stopped." }
            if value.pending != nil { return "Waiting for the user's input or approval." }
            if value.activeSeconds + Self.elapsed(value.computingSince) >= limits.activeSeconds {
                value.reason = "The active compute budget was exhausted."
                return value.reason
            }
            if value.modelCalls.contains(call.id) { return "A duplicate model call id was refused; inspect its earlier outcome before retrying." }
            if value.modelCalls.count >= limits.toolCalls {
                value.reason = "The \(limits.toolCalls)-call tool budget was exhausted."
                return value.reason
            }
            value.modelCalls.insert(call.id)
            value.stage = .preparing
            return nil
        }
        if let refusal { throw ProviderError.generationFailed(refusal) }
        emit(.stage(.preparing))
        emit(.proposed(callID: call.id, toolName: id, arguments: (try? JSONValue.parse(call.arguments.jsonString)) ?? .null))
    }

    func correlate(_ call: Transcript.ToolCall, output: Transcript.ToolOutput) {
        let text = output.segments.compactMap { segment -> String? in
            if case .text(let text) = segment { return text.content }
            return nil
        }.joined(separator: "\n")
        guard let line = text.split(separator: "\n").first(where: { $0.hasPrefix("operation_key: ") }),
              let key = OperationKey(string: String(line.dropFirst("operation_key: ".count))), key.runID == runID else { return }
        let payload = JSONValue.object(["model_call_id": .string(call.id), "operation_key": .string(key.description)])
        emit(.correlated(callID: call.id, key: key))
        do {
            try store.record(ConversationEvent(conversationID: conversationID, runID: runID, kind: .toolResult,
                                               operationKey: key, payload: .bounded(payload.jsonText, limit: BoundedJSON.resultLimit)))
        } catch { stop(reason: "Conversation evidence could not be stored: \(error)", kind: .persistence) }
    }

    func capabilitiesJSON() -> String { metadata.withLock { $0?.json ?? "" } }
    func describeCapability(id: String) throws -> String { try host.describeCapability(id: id) }
    func currentRevision() -> UInt64 { host.currentRevision() }

    func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        // Discovery and inspection controls bypass ManifestTool but share the same
        // admission, evidence and GCD slot; they cannot become an escape hatch.
        let control = operationID == "capability.registry.list" || operationID == "capability.registry.describe"
        if control, let key = idempotencyKey,
           let refusal = beforeInvocation(operationID: operationID, argumentsJSON: argumentsJSON,
                                          expectedRevision: expectedRevision, key: key) { return refusal.jsonText }
        let value = snapshot
        if value.stopped || value.pending != nil { return Outcome.cancelled(jobID: nil).jsonText }
        let raw = try host.invokeForDocument(documentID: documentID, operationID: operationID, argumentsJSON: argumentsJSON,
                                  expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
        if control, let key = idempotencyKey {
            resolved(operationID: operationID, argumentsJSON: argumentsJSON, expectedRevision: expectedRevision,
                     key: key, outcome: Outcome.decode(raw))
        }
        return raw
    }

    /// Short native admission before an asynchronous external callback. Its exact
    /// original key is prepared in durable evidence before the handler can start.
    func admitNativeContinuation(_ pending: AgentToolCompletion) -> Outcome? {
        guard host.documentID() == documentID else {
            stop(reason: "The document identity changed during native admission.", kind: .documentChanged)
            return .denied(reasonCode: "runner.document_changed", scope: documentID)
        }
        let refusal = state.withLock { value -> Outcome? in
            if value.stopped { return .cancelled(jobID: nil) }
            guard value.pending?.key == pending.key else { return .denied(reasonCode: "runner.native_continuation_stale", scope: documentID) }
            if effective(operationID: pending.operationID, arguments: pending.arguments)?.row.kind != "inspect",
               !value.trustedKeys.contains(pending.key), value.effectAdmission?.permitsContinuation(pending) != true {
                return .denied(reasonCode: "runner.goal_step_continuation", scope: pending.operationID)
            }
            value.pending = nil
            value.inFlight.insert(pending.key.description)
            value.stage = .committing
            return nil
        }
        if let refusal { return refusal }
        do {
            if effective(operationID: pending.operationID, arguments: pending.arguments)?.row.kind != "inspect" {
                try store.setEffect(pending.key, status: .prepared, jobID: nil,
                                    revisionBefore: pending.expectedRevision, revisionAfter: nil, flags: [], capabilityID: pending.operationID)
            }
        } catch {
            stop(reason: "Native preparation evidence could not be stored: \(error)", kind: .persistence)
            return .failed(message: "The native effect was not admitted because its evidence could not be stored.")
        }
        return nil
    }

    func beforeNormalization(operationID: String, key: String) -> Outcome? {
        if let refusal = scope.refusal(for: operationID) { return refusal }
        return state.withLock { value in
            if value.stopped || value.pending != nil { return .cancelled(jobID: nil) }
            if value.validations[operationID, default: 0] > limits.repairsPerOperation {
                value.reason = "The repair budget for \(operationID) was exhausted."
                return .denied(reasonCode: "runner.repair_budget", scope: operationID)
            }
            return nil
        }
    }

    func beforeInvocation(operationID: String, argumentsJSON: String,
                          expectedRevision: UInt64?, key: String) -> Outcome? {
        beforeInvocation(operationID: operationID, argumentsJSON: argumentsJSON,
                         expectedRevision: expectedRevision, key: key, requiresGoalPlan: true)
    }

    /// Only dispatchTrusted, after checking the actual private native source,
    /// enters here. No model field, saved context or transcript selects this path.
    func beforeTrustedInvocation(operationID: String, argumentsJSON: String,
                                 expectedRevision: UInt64?, key: String) -> Outcome? {
        guard let operationKey = OperationKey(string: key), operationKey.runID == runID else {
            return .denied(reasonCode: "runner.operation_key", scope: operationID)
        }
        _ = state.withLock { $0.trustedKeys.insert(operationKey) }
        return beforeInvocation(operationID: operationID, argumentsJSON: argumentsJSON,
                                expectedRevision: expectedRevision, key: key, requiresGoalPlan: false)
    }

    private func beforeInvocation(operationID: String, argumentsJSON: String,
                                  expectedRevision: UInt64?, key: String, requiresGoalPlan: Bool) -> Outcome? {
        guard host.documentID() == documentID else {
            stop(reason: "The document identity changed. Start a new run for the copied document.", kind: .documentChanged)
            return .denied(reasonCode: "runner.document_changed", scope: documentID)
        }
        let row = effective(operationID: operationID, arguments: (try? JSONValue.parse(argumentsJSON)) ?? .null)?.row
        guard let operationKey = OperationKey(string: key), operationKey.runID == runID else {
            return .denied(reasonCode: "runner.operation_key", scope: operationID)
        }
        let external = isExternal(row, operationID: operationID, argumentsJSON: argumentsJSON)
        let signature = operationID + "\n" + argumentsJSON
        let refusal = state.withLock { value -> Outcome? in
            if value.stopped || value.pending != nil { return .cancelled(jobID: nil) }
            if value.activeSeconds + Self.elapsed(value.computingSince) >= limits.activeSeconds {
                value.reason = "The active compute budget was exhausted."
                return .denied(reasonCode: "runner.compute_budget", scope: operationID)
            }
            if value.validations[operationID, default: 0] > limits.repairsPerOperation {
                value.reason = "The repair budget for \(operationID) was exhausted."
                return .denied(reasonCode: "runner.repair_budget", scope: operationID)
            }
            if requiresGoalPlan, row?.kind != "inspect", value.effectAdmission == nil {
                let diagnostic = "Submit a complete structured goal_plan through switch_phase before effects. This attempt was not invoked; inspections remain available to ground targets."
                value.pendingPlanRecovery = diagnostic
                if value.planRecoveryUsed { value.reason = "The model attempted an effect without an admitted plan after the bounded recovery. No such effect was invoked." }
                return .denied(reasonCode: "runner.goal_plan_required", scope: operationID)
            }
            if requiresGoalPlan, row?.kind != "inspect", value.pendingPlanRecovery != nil {
                // The SDK may execute a batch before delivering its first output.
                // Do not run further proposed effects until the runner delivers
                // this bounded orchestration diagnostic. Reads remain available.
                return .denied(reasonCode: "runner.goal_step_required", scope: operationID)
            }
            if row?.kind != "inspect", !value.unknownMutations.isEmpty {
                return .needsInput(field: "unknown_effect", question: "Inspect the earlier partial mutation before committing more work.")
            }
            if external, let prior = value.externalAttempts[signature] {
                if !requiresGoalPlan {
                    // Private trusted producers retain their existing stronger
                    // signature guard; a model cannot select this origin.
                    if let revision = prior.outcome.revision { return .unchanged(revision: revision) }
                    return .needsInput(field: "external_effect", question: "Inspect the earlier \(operationID) outcome before retrying it.")
                }
                let latest = value.completions.last(where: { $0.key == prior.key }) ?? prior
                // Only a distinct explicit frozen occurrence can pass the step
                // reservation below. A terminal job record is not proof of
                // physical settlement; this synchronous gate has no such lease.
                guard Self.permitsAnotherExternalOccurrence(after: latest, row: row,
                    inFlight: value.inFlight.contains(prior.key.description),
                    hasJobWork: value.jobCalls.values.contains(where: { $0.key == prior.key })) else {
                    return .needsInput(field: "external_effect", question: "The earlier exact \(operationID) effect is not proven successfully settled. Inspect its actual outcome; a later plan slot cannot replay failed, cancelled, unknown or physically unresolved work.")
                }
            }
            if requiresGoalPlan, row?.kind != "inspect" {
                do {
                    try value.effectAdmission?.reserve(operationID: operationID,
                        arguments: (try? JSONValue.parse(argumentsJSON)) ?? .null, expectedRevision: expectedRevision,
                        key: operationKey, completions: value.completions, jobs: value.latestJobs.values.map(\.job),
                        trustedKeys: value.trustedKeys)
                } catch {
                    let problem = (error as? BoundGoalPlan.Problem) ?? BoundGoalPlan.Problem("The effect could not match the frozen plan.", code: "runner.goal_step_required")
                    value.pendingPlanRecovery = problem.diagnostic.jsonText + " Continue only a remaining exact planned call using actual facts; no refused effect was invoked. Do not replay completed effects."
                    if value.planRecoveryUsed { value.reason = "The model repeated an effect that did not match a remaining grounded plan step after the bounded recovery. No refused effect was invoked." }
                    return .denied(reasonCode: problem.code, scope: operationID)
                }
            }
            value.inFlight.insert(key)
            value.stage = row?.kind == "inspect" ? .inspecting : .committing
            if let expectedRevision { value.knownRevision = expectedRevision }
            return nil
        }
        if let refusal { return refusal }
        do {
            try store.record(ConversationEvent(conversationID: conversationID, runID: runID, kind: .toolCall,
                                               operationKey: operationKey, capabilityID: operationID, revision: expectedRevision,
                                               payload: .bounded(argumentsJSON, limit: BoundedJSON.argumentLimit)))
            if row?.kind != "inspect" {
                try store.setEffect(operationKey, status: .prepared, jobID: nil, revisionBefore: expectedRevision,
                                    revisionAfter: nil, flags: [], capabilityID: operationID)
            }
        } catch {
            stop(reason: "Conversation evidence could not be stored before invocation: \(error)", kind: .persistence)
            return .failed(message: "The call was not started because its evidence could not be stored.")
        }
        emit(.stage(row?.kind == "inspect" ? .inspecting : .committing))
        return nil
    }

    func resolved(operationID: String, argumentsJSON: String,
                  expectedRevision: UInt64?, key: String, outcome: Outcome) {
        guard let key = OperationKey(string: key), key.runID == runID else { return }
        let args = (try? JSONValue.parse(argumentsJSON)) ?? .string(argumentsJSON)
        let completion = AgentToolCompletion(key: key, operationID: operationID, arguments: args,
                                            expectedRevision: expectedRevision, outcome: outcome)
        let resolvedInvocation = effective(operationID: operationID, arguments: args)
        let row = resolvedInvocation?.row
        let external = isExternal(row, operationID: operationID, argumentsJSON: argumentsJSON)
        let signature = operationID + "\n" + argumentsJSON
        let revisionAdvancedOnFailure: Bool
        if case .failed = outcome, row?.kind != "inspect", let expectedRevision {
            revisionAdvancedOnFailure = host.currentRevision() != expectedRevision
        } else { revisionAdvancedOnFailure = false }
        let repeatedInspection = state.withLock { value -> Bool in
            // Discovery reuses one internal registry fetch before locally
            // applying different query/state filters. Its engine-level result is
            // not the model-visible answer, so it cannot identify a repeated read.
            if row?.kind == "inspect", row?.id != "capability.registry.list",
               case .success(let revision, let result, _) = outcome {
                let fingerprint = InspectionFingerprint(operationID: row?.id ?? operationID, arguments: resolvedInvocation?.arguments ?? args, revision: revision, result: result)
                value.inspections[fingerprint, default: 0] += 1
                if value.inspections[fingerprint, default: 0] >= 3 {
                    if value.inspectionRecoveryUsed { return true }
                    value.pendingRecovery = "The same \(operationID) inspection returned identical facts three times at revision \(revision). Use those facts to continue the remaining goal, inspect a different needed fact, switch to the required tool, ask an actual missing-input question, or finish blocked. Do not repeat completed effects."
                }
            }
            return false
        }
        state.withLock { value in
            if case .jobStarted(let id, _) = outcome {
                value.jobCalls[id] = completion
            } else { value.inFlight.remove(key.description) }
            value.completions.append(completion)
            value.effectAdmission?.resolved(completion)
            value.stage = .observing
            if let revision = outcome.revision { value.knownRevision = max(value.knownRevision, revision) }
            switch outcome {
            case .needsApproval, .needsInput: value.pending = completion
            case .validationError:
                value.validations[operationID, default: 0] += 1
                value.unresolvedValidation.insert(operationID)
            case .success, .unchanged:
                value.unresolvedValidation.remove(operationID)
                value.unresolvedFailures.remove(signature)
            case .failed, .staleRevision:
                value.unresolvedFailures.insert(signature)
                if revisionAdvancedOnFailure { value.unknownMutations.insert(signature) }
            default: break
            }
            if external || { if case .jobStarted = outcome { true } else { false } }() {
                // Approval and validation are proven not to have executed an effect.
                switch outcome {
                case .needsApproval, .needsInput, .validationError, .staleRevision, .denied, .unavailable: break
                default: value.externalAttempts[operationID + "\n" + argumentsJSON] = completion
                }
            }
        }
        do {
            try store.record(ConversationEvent(conversationID: conversationID, runID: runID, kind: .toolResult,
                                               operationKey: key, capabilityID: operationID, revision: outcome.revision,
                                               payload: .bounded(outcome.jsonText, limit: BoundedJSON.resultLimit)))
            if case .needsApproval(let id, let effect, _) = outcome,
               state.withLock({ $0.approvalRecords[id] }) == nil {
                let record = ApprovalRecord(runID: runID, key: key, capabilityID: operationID, effect: effect,
                                            bindingSHA256: id)
                try store.requestApproval(record)
                state.withLock { $0.approvalRecords[id] = record.id }
            }
            if row?.kind != "inspect" {
                let status: EffectStatus
                switch outcome {
                case .success: status = .committed
                case .jobStarted, .jobProgress: status = .prepared
                case .failed where external || revisionAdvancedOnFailure: status = .unknown
                default: status = .failed
                }
                let jobID: String?
                switch outcome {
                case .jobStarted(let id, _), .jobProgress(let id, _, _, _): jobID = id
                default: jobID = nil
                }
                try store.setEffect(key, status: status, jobID: jobID, revisionBefore: expectedRevision,
                                    revisionAfter: outcome.revision,
                                    flags: status == .unknown ? [EffectFlag.requiresInspection] : [], capabilityID: operationID)
            }
        } catch { stop(reason: "The engine answered, but its evidence could not be stored: \(error)", kind: .persistence) }
        emit(.verified(completion))
        emit(.stage(.observing))
        let cached = state.withLock { value in
            value.latestJobs.values.filter { event in
                event.job.idempotencyKey == key.description || value.jobCalls[event.job.id]?.key == key
            }.sorted { $0.sequence < $1.sequence }
        }
        for event in cached { recordJob(event) }
        if repeatedInspection {
            stop(reason: "Repeated identical inspections made no progress after the bounded recovery. Verified partial outcomes are retained.", kind: .budget)
        }
    }

    private func isExternal(_ row: CapabilityRow?, operationID: String, argumentsJSON: String) -> Bool {
        var id = operationID
        var arguments = try? JSONValue.parse(argumentsJSON)
        for _ in 0..<4 {
            let row = id == operationID ? row : self.row(id: id)
            if row?.effect == "file_overwrite" || row?.effect == "download" || row?.kind == "job"
                || (id.hasPrefix("data.") && id.hasSuffix(".import")) { return true }
            guard id == "capability.registry.run", let nested = arguments?["id"]?.stringValue else { return false }
            id = nested
            arguments = arguments?["arguments"]
        }
        return true // Conservative for an excessively nested generic invocation.
    }

    /// A real synchronous return with no associated job/issued work can precede
    /// another explicit planned occurrence. Job terminal state alone cannot.
    static func permitsAnotherExternalOccurrence(after completion: AgentToolCompletion, row: CapabilityRow?,
                                                 inFlight: Bool, hasJobWork: Bool) -> Bool {
        guard row != nil, row?.kind != "job", !inFlight, !hasJobWork else { return false }
        switch completion.outcome {
        case .success, .unchanged: return true
        default: return false
        }
    }

    /// Called by the relay's ordered queue, never under the engine lock. A key (or an
    /// already verified job id) identifies this run; unrelated documents cannot route
    /// their callbacks here. Sequence checks reject stale progress after a terminal.
    @discardableResult
    func observeJob(_ event: JobEvent) -> Bool {
        let accepted = state.withLock { value -> Bool in
            let bound = event.job.idempotencyKey.flatMap(OperationKey.init(string:))?.runID == runID
            guard bound || value.jobCalls[event.job.id] != nil else { return false }
            if let original = value.jobCalls[event.job.id],
               event.job.idempotencyKey != original.key.description { return false }
            if let previous = value.latestJobs[event.job.id], previous.sequence >= event.sequence { return false }
            if let terminal = value.finalizedJobs[event.job.id], !Self.reconcilesUnknown(terminal, with: event) { return false }
            value.latestJobs[event.job.id] = event
            return true
        }
        guard accepted else { return false }
        recordJob(event)
        return true
    }

    private func recordJob(_ event: JobEvent) {
        let job = event.job
        let completion = state.withLock { value -> AgentToolCompletion? in
            guard let completion = value.jobCalls[job.id] ?? value.completions.last(where: { $0.key.description == job.idempotencyKey }) else { return nil }
            if job.state.isTerminal {
                if let terminal = value.finalizedJobs[job.id], !Self.reconcilesUnknown(terminal, with: event) { return nil }
                value.finalizedJobs[job.id] = event
                if job.state == .unknownEffect { value.reconcilingJobIDs.insert(job.id) }
                else { value.reconcilingJobIDs.remove(job.id) }
                value.inFlight.remove(completion.key.description)
            }
            return completion
        }
        guard let completion else { return }
        do {
            var fields: [String: JSONValue] = ["job_id": .string(job.id), "state": .string(String(describing: job.state)),
                                               "cancel_requested": .bool(job.cancelRequested)]
            if let result = job.resultJson { fields["result"] = (try? JSONValue.parse(result)) ?? .string(result) }
            if let diagnostic = job.diagnostic { fields["diagnostic"] = .string(diagnostic) }
            fields["outputs"] = .array(job.outputs.map { .object(["path": .string($0.path), "published": .bool($0.published)]) })
            try store.record(ConversationEvent(conversationID: conversationID, runID: runID, kind: .toolResult,
                                               operationKey: completion.key, capabilityID: completion.operationID,
                                               payload: .bounded(JSONValue.object(fields).jsonText, limit: BoundedJSON.resultLimit)))
            let status: EffectStatus
            switch job.state {
            case .completed: status = .committed
            case .failed, .cancelled: status = job.outputs.contains(where: \.published) ? .unknown : .failed
            case .unknownEffect: status = .unknown
            default: status = .prepared
            }
            try store.setEffect(completion.key, status: status, jobID: job.id, revisionBefore: completion.expectedRevision,
                                revisionAfter: nil, flags: status == .unknown ? [EffectFlag.requiresInspection] : [],
                                capabilityID: completion.operationID)
        } catch { stop(reason: "Job evidence could not be stored: \(error)", kind: .persistence) }
        emit(.job(job))
    }

    /// Close can publish unknown while the original issued callback still runs.
    /// Only its newer exact-key known terminal evidence can replace that state.
    /// It cannot revive work, change ownership, or supersede a known terminal.
    private static func reconcilesUnknown(_ terminal: JobEvent, with event: JobEvent) -> Bool {
        terminal.job.state == .unknownEffect && event.sequence > terminal.sequence
            && event.job.id == terminal.job.id
            && event.job.idempotencyKey == terminal.job.idempotencyKey
            && [.completed, .failed, .cancelled].contains(event.job.state)
    }
}

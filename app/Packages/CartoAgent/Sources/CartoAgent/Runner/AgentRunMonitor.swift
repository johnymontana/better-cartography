// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Synchronization

/// One run's synchronously revocable admission gate, truthful answers and audit writer.
/// A Swift stop prevents new admissions. An engine invocation already entered is an
/// in-flight effect until its actual answer arrives, never a claimed rollback.
final class AgentRunMonitor: CapabilityInvoker, ToolInvocationObserver, SkillReadObserving, Sendable {
    static let discoveryAttemptLimit = 3
    enum HaltKind: Sendable, Equatable { case user, budget, persistence, documentChanged, closed }
    let host: any AgentRunBinding
    let requestSelection: AgentRequestSelection?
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
    private let skillReadPromptOrigins: SkillReadPromptOrigins?

    private struct SkillAdmission: Sendable {
        let callID: String
        let id: String
        let arguments: JSONValue
        let promptIndex: Int?
        var key: OperationKey?
    }
    private struct SkillPresentation: Sendable {
        let admission: SkillAdmission
        let receipt: SkillReadReceipt
        let text: String
    }

    struct Snapshot: Sendable {
        let stopped: Bool
        let stage: AgentRunStage
        let haltKind: HaltKind?
        let reason: String?
        let pending: AgentToolCompletion?
        let completions: [AgentToolCompletion]
        let skillReads: [SkillReadReceipt]
        let presentationObservedKeys: Set<OperationKey>
        let resultDeliveries: [OperationKey: ResultDelivery]
        let inFlight: Set<String>
        let calls: Int
        let unresolvedValidation: Set<String>
        let unresolvedFailures: Set<String>
        let activeSeconds: Double
        let jobs: [JobRecord]
        let pendingJobIDs: [String]
        let reconcilingJobIDs: Set<String>
        /// A proposal this run actually staged (#731): the engine answered
        /// agent.proposal.begin with a previewing record.
        let stagedProposal: StagedProposal?
        /// Catalog plans this run actually proposed (#362).
        let catalogPlan: ProposedCatalogPlan?

        var hasUnobservedResult: Bool {
            resultDeliveries.contains { entry in
                entry.value.status == .complete && !presentationObservedKeys.contains(entry.key)
            }
        }
    }

    private struct State {
        var stopped = false
        var stage: AgentRunStage = .planning
        var knownRevision: UInt64 = 0
        var haltKind: HaltKind?
        var reason: String?
        var pending: AgentToolCompletion?
        var completions: [AgentToolCompletion] = []
        var skillAdmissions: [String: SkillAdmission] = [:]
        var skillPresentations: [OperationKey: SkillPresentation] = [:]
        var skillBoundary: OperationKey?
        var skillFailure: String?
        var presentationObservedKeys: Set<OperationKey> = []
        var presentations: [OperationKey: OutcomeRepresentation] = [:]
        var continuationPrompts: [OperationKey: String] = [:]
        var inFlight = Set<String>()
        var modelCalls = Set<String>()
        var workflowCalls = 0
        var discoveryAttempts = 0
        var validations: [String: Int] = [:]
        var unresolvedValidation = Set<String>()
        var unresolvedFailures = Set<String>()
        var unknownMutations = Set<String>()
        var generation: GenerationHandle?
        var activeSeconds = 0.0
        var computingSince: ContinuousClock.Instant?
        var externalAttempts: [String: Outcome] = [:]
        var approvalRecords: [String: UUID] = [:]
        var jobCalls: [String: AgentToolCompletion] = [:]
        var latestJobs: [String: JobEvent] = [:]
        var finalizedJobs: [String: JobEvent] = [:]
        var reconcilingJobIDs = Set<String>()
        var visualCritiques = 0
        var stagedProposal: StagedProposal?
        var catalogPlan: ProposedCatalogPlan?
    }

    init(host: any AgentRunBinding, scope: AgentCapabilityScope, documentID: String, runID: UUID, limits: AgentRunLimits,
         store: ConversationStore, conversationID: UUID, initialRevision: UInt64,
         skillReadPromptOrigins: SkillReadPromptOrigins? = nil, requestSelection: AgentRequestSelection? = nil,
         emit: @escaping @Sendable (AgentRunEvent.Value, UInt64) -> Void) {
        self.host = host
        self.requestSelection = requestSelection
        self.scope = scope
        self.documentID = documentID
        self.runID = runID
        self.limits = limits
        self.store = store
        self.conversationID = conversationID
        self.publish = emit
        self.skillReadPromptOrigins = skillReadPromptOrigins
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

    var snapshot: Snapshot {
        state.withLock { value in
            Snapshot(stopped: value.stopped, stage: value.stage, haltKind: value.haltKind, reason: value.reason, pending: value.pending,
                     completions: value.completions, skillReads: value.skillPresentations.values.map { $0.receipt }.sorted { $0.key.index < $1.key.index }, presentationObservedKeys: value.presentationObservedKeys,
                     resultDeliveries: value.presentations.mapValues(\.delivery), inFlight: value.inFlight,
                     calls: value.modelCalls.count + value.workflowCalls, unresolvedValidation: value.unresolvedValidation, unresolvedFailures: value.unresolvedFailures,
                     activeSeconds: value.activeSeconds + Self.elapsed(value.computingSince),
                     jobs: value.latestJobs.values.map(\.job).sorted { $0.id < $1.id },
                     pendingJobIDs: value.jobCalls.keys.filter { value.latestJobs[$0]?.job.state.isTerminal != true }.sorted(),
                     reconcilingJobIDs: value.reconcilingJobIDs, stagedProposal: value.stagedProposal,
                     catalogPlan: value.catalogPlan)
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
            let beganCancellation = !value.stopped && kind != .closed
            if !value.stopped || kind == .persistence {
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

    func resolveStoredApproval(engineID: String, resolution: ApprovalState, reason: String? = nil) throws {
        guard let localID = state.withLock({ $0.approvalRecords[engineID] }) else { return }
        try store.resolveApproval(localID, state: resolution, reason: reason)
    }

    // Host workflow operations spend the same run budget as SDK calls.
    // Never fabricate a model call ID or claim the model saw a host read.
    var remainingWorkflowCalls: Int {
        state.withLock { limits.toolCalls - $0.modelCalls.count - $0.workflowCalls }
    }
    func reserveWorkflowCall() -> Bool {
        state.withLock {
            guard !$0.stopped, $0.pending == nil,
                  $0.activeSeconds + Self.elapsed($0.computingSince) < limits.activeSeconds,
                  $0.workflowCalls + $0.modelCalls.count < limits.toolCalls else { return false }
            $0.workflowCalls += 1
            return true
        }
    }

    func admit(_ call: Transcript.ToolCall) throws {
        let id = CapabilityManifest.toolName(for: call.toolName)
        let discovery = Self.isDiscoveryAttempt(call)
        let skillID = Self.skillID(in: call)
        let arguments = (try? JSONValue.parse(call.arguments.jsonString)) ?? .null
        let promptIndex = skillReadPromptOrigins?.currentIndex
        var discoveryExhausted = false
        let refusal = state.withLock { value -> String? in
            if value.stopped { return value.reason ?? "Stopped." }
            if value.pending != nil { return "Waiting for the user's input or approval." }
            if value.activeSeconds + Self.elapsed(value.computingSince) >= limits.activeSeconds {
                value.reason = "The active compute budget was exhausted."
                return value.reason
            }
            if value.modelCalls.contains(call.id) { return "A duplicate model call id was refused; inspect its earlier outcome before retrying." }
            if value.modelCalls.count + value.workflowCalls >= limits.toolCalls {
                value.reason = "The \(limits.toolCalls)-call tool budget was exhausted."
                return value.reason
            }
            if discovery {
                guard value.discoveryAttempts < Self.discoveryAttemptLimit else {
                    discoveryExhausted = true
                    return "The \(Self.discoveryAttemptLimit)-call discovery limit was reached. Availability was not established; requested work remains incomplete. No further lookup or effect was issued."
                }
                value.discoveryAttempts += 1
            }
            value.modelCalls.insert(call.id)
            if call.toolName == SkillToolName.read {
                guard let skillID else { return "read_skill requires exactly one valid bundled id." }
                guard skillReadPromptOrigins == nil || promptIndex != nil else {
                    return "read_skill has no originating trusted prompt."
                }
                value.skillAdmissions[call.id] = SkillAdmission(callID: call.id, id: skillID,
                    arguments: arguments, promptIndex: promptIndex)
            }
            value.stage = .preparing
            return nil
        }
        if let refusal {
            // SDKs may recover from a failed tool proposal. Revoke admission
            // through the existing Stop path; an earlier user Stop still wins.
            if discoveryExhausted { stop(reason: refusal, kind: .budget) }
            throw ProviderError.generationFailed(refusal)
        }
        emit(.stage(.preparing))
        emit(.proposed(callID: call.id, toolName: id, arguments: (try? JSONValue.parse(call.arguments.jsonString)) ?? .null))
    }

    private static func skillID(in call: Transcript.ToolCall) -> String? {
        guard call.toolName == SkillToolName.read,
              let arguments = try? JSONValue.parse(call.arguments.jsonString),
              let fields = arguments.objectValue, Set(fields.keys) == ["id"],
              let id = fields["id"]?.stringValue, BundledSkillLibrary.ids.contains(id) else { return nil }
        return id
    }

    private static func isDiscoveryAttempt(_ call: Transcript.ToolCall) -> Bool {
        let name = CapabilityManifest.toolName(for: call.toolName)
        let metadata = ["capability.registry.list", "capability.registry.describe"]
        if name == ControlToolName.discover || name == ControlToolName.inspect
            || metadata.contains(where: { CapabilityManifest.toolName(for: $0) == name }) { return true }
        guard name == CapabilityManifest.toolName(for: "capability.registry.run"),
              let arguments = try? JSONValue.parse(call.arguments.jsonString),
              let target = arguments["id"]?.stringValue else { return false }
        return metadata.contains(target)
    }

    /// Describe actual action receipts, never infer requested postconditions from
    /// prose, successful inspections or a model's finish declaration.
    func actionResults(in snapshot: Snapshot) -> [String] {
        var latest: [OperationKey: AgentToolCompletion] = [:]
        for completion in snapshot.completions { latest[completion.key] = completion }
        var results: [Int: String] = [:]
        for completion in latest.values {
            let id = completion.operationID == "capability.registry.run"
                ? completion.arguments["id"]?.stringValue ?? completion.operationID : completion.operationID
            guard let capability = row(id: id), capability.kind != "inspect",
                  case .success(_, _, let summary) = completion.outcome else { continue }
            let detail = summary.trimmingCharacters(in: .whitespacesAndNewlines)
            results[completion.key.index] = id + ": " + (detail.isEmpty ? "succeeded" : String(detail.prefix(240)))
        }
        for job in snapshot.jobs where job.state == .completed {
            guard let completion = latest.values.first(where: {
                if case .jobStarted(let id, _) = $0.outcome { return id == job.id }
                return false
            }) else { continue }
            results[completion.key.index] = completion.operationID + ": completed job " + job.id
        }
        return results.sorted { $0.key < $1.key }.map(\.value)
    }

    func correlate(_ call: Transcript.ToolCall, output: Transcript.ToolOutput) {
        let text = output.segments.compactMap { segment -> String? in
            if case .text(let text) = segment { return text.content }
            return nil
        }.joined(separator: "\n")
        guard let line = text.split(separator: "\n").first(where: { $0.hasPrefix("operation_key: ") }),
              let key = OperationKey(string: String(line.dropFirst("operation_key: ".count))), key.runID == runID else { return }
        if call.toolName == SkillToolName.read {
            guard output.id == call.id, output.toolName == call.toolName,
                  let id = Self.skillID(in: call), let arguments = try? JSONValue.parse(call.arguments.jsonString),
                  host.documentID() == documentID else { return }
            let receipt = state.withLock { value -> SkillReadReceipt? in
                guard !value.stopped, value.pending == nil,
                      let expected = value.skillPresentations[key], text == expected.text,
                      let admitted = value.skillAdmissions[call.id], admitted.key == key,
                      expected.admission.callID == call.id, expected.admission.id == id,
                      admitted.arguments == expected.admission.arguments,
                      admitted.arguments == arguments,
                      !expected.receipt.observedByModel else { return nil }
                let receipt = SkillReadReceipt(key: key, identity: expected.receipt.identity,
                    delivery: expected.receipt.delivery, observedByModel: true)
                value.skillPresentations[key] = SkillPresentation(admission: expected.admission, receipt: receipt, text: expected.text)
                value.skillBoundary = key
                return receipt
            }
            if let receipt, persistSkill(receipt, kind: .toolResult),
               host.documentID() == documentID, !state.withLock({ $0.stopped }) { emit(.skillRead(receipt)) }
            return
        }
        let delivery = state.withLock { value -> ResultDelivery? in
            guard let expected = value.presentations[key] else { return nil }
            guard text == expected.text else { return nil }
            value.presentationObservedKeys.insert(key)
            return expected.delivery
        }
        var fields: [String: JSONValue] = ["model_call_id": .string(call.id), "operation_key": .string(key.description)]
        if let delivery { fields["result_delivery"] = delivery.metadata }
        let payload = JSONValue.object(fields)
        emit(.correlated(callID: call.id, key: key))
        do {
            try store.record(ConversationEvent(conversationID: conversationID, runID: runID, kind: .toolResult,
                                               operationKey: key, payload: .bounded(payload.jsonText, limit: BoundedJSON.resultLimit)))
        } catch { stop(reason: "Conversation evidence could not be stored: \(error)", kind: .persistence) }
    }

    var skillBoundaryPending: Bool { state.withLock { $0.skillBoundary != nil } }
    var skillReadFailure: String? { state.withLock { $0.skillFailure } }
    func consumeSkillBoundary() -> Bool {
        guard host.documentID() == documentID else { return false }
        return state.withLock { value in
            guard !value.stopped, value.pending == nil, let key = value.skillBoundary,
                  let presentation = value.skillPresentations[key], presentation.receipt.observedByModel,
                  value.skillAdmissions[presentation.admission.callID]?.key == key else { return false }
            value.skillBoundary = nil
            return true
        }
    }

    func beforeSkillRead(key: OperationKey, id: String) -> Bool {
        guard key.runID == runID, host.documentID() == documentID else { return false }
        let admission = state.withLock { value -> SkillAdmission? in
            guard !value.stopped, value.pending == nil, value.skillPresentations[key] == nil,
                  !value.skillAdmissions.values.contains(where: { $0.key == key }) else { return nil }
            // Tool.call receives decoded arguments, not the SDK call ID. Bind only
            // one exact unbound admission; concurrent identical calls are ambiguous.
            let candidates = value.skillAdmissions.values.filter { $0.key == nil && $0.id == id }
            guard candidates.count == 1, var admitted = candidates.first else { return nil }
            admitted.key = key
            value.skillAdmissions[admitted.callID] = admitted
            return admitted
        }
        guard let admission else { return false }
        if let origins = skillReadPromptOrigins {
            guard let index = admission.promptIndex, origins.bind(key, to: index) else { return false }
        }
        guard host.documentID() == documentID, !state.withLock({ $0.stopped || $0.pending != nil }) else { return false }
        do {
            try store.record(ConversationEvent(conversationID: conversationID, runID: runID, kind: .toolCall,
                operationKey: key, payload: .bounded(JSONValue.object(["tool": .string(SkillToolName.read),
                    "id": .string(id)]).jsonText, limit: BoundedJSON.argumentLimit)))
            return host.documentID() == documentID && !state.withLock { $0.stopped }
        } catch { stop(reason: "Skill read evidence could not be stored.", kind: .persistence); return false }
    }
    func preparedSkillRead(_ receipt: SkillReadReceipt, text: String) -> Bool {
        guard receipt.key.runID == runID, host.documentID() == documentID,
              receipt.identity.isValid, receipt.delivery.status == .complete, !receipt.observedByModel else { return false }
        let admitted = state.withLock { value in
            guard !value.stopped, value.pending == nil, value.skillPresentations[receipt.key] == nil,
                  let admission = value.skillAdmissions.values.first(where: { $0.key == receipt.key }),
                  admission.id == receipt.identity.id else { return false }
            value.skillPresentations[receipt.key] = SkillPresentation(admission: admission, receipt: receipt, text: text)
            return true
        }
        return admitted && persistSkill(receipt, kind: .toolResult)
    }
    private func persistSkill(_ receipt: SkillReadReceipt, kind: EventKind) -> Bool {
        guard host.documentID() == documentID, state.withLock({ value in
            !value.stopped && value.pending == nil && value.skillPresentations[receipt.key]?.receipt == receipt
        }) else { return false }
        do {
            try store.record(ConversationEvent(conversationID: conversationID, runID: runID, kind: kind,
                operationKey: receipt.key, text: "Skill \(receipt.identity.id) v\(receipt.identity.version)",
                payload: .bounded(receipt.metadata.jsonText, limit: BoundedJSON.resultLimit)))
            return true
        } catch { stop(reason: "Skill read evidence could not be stored.", kind: .persistence); return false }
    }
    func failedSkillRead(key: OperationKey, message: String) {
        state.withLock { if !$0.stopped { $0.skillFailure = message } }
    }

    func capabilitiesJSON() -> String { metadata.withLock { $0?.json ?? "" } }

    func preparedPresentation(_ representation: OutcomeRepresentation) {
        guard let raw = representation.operationKey, let key = OperationKey(string: raw), key.runID == runID else { return }
        state.withLock { value in
            guard value.completions.contains(where: { $0.key == key && $0.operationID == representation.operationID
                && $0.outcome == representation.outcome }) else { return }
            if value.presentations[key]?.text != representation.text {
                value.presentationObservedKeys.remove(key)
                value.continuationPrompts.removeValue(forKey: key)
            }
            value.presentations[key] = representation
        }
    }

    /// An approved/native replay is returned in the next explicit prompt rather
    /// than replaying a model tool. Verify that prompt in the actual SDK transcript.
    func prepareContinuation(_ pending: AgentToolCompletion, outcome: Outcome) -> String {
        let representation = OutcomeRepresentation(operationID: pending.operationID,
            toolName: CapabilityManifest.toolName(for: pending.operationID), outcome: outcome,
            operationKey: pending.key.description)
        preparedPresentation(representation)
        let prompt = "Verified native host result; preserve its operation key and continue without replaying the effect.\n" + representation.text
        state.withLock { $0.continuationPrompts[pending.key] = prompt }
        return prompt
    }

    func observeContinuationPrompts(in transcript: Transcript) {
        for case .prompt(let prompt) in transcript {
            let text = prompt.segments.compactMap { segment -> String? in
                if case .text(let value) = segment { return value.content }
                return nil
            }.joined(separator: "\n")
            state.withLock { value in
                for (key, expected) in value.continuationPrompts where text == expected {
                    value.presentationObservedKeys.insert(key)
                }
            }
        }
    }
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
        guard requestSelection?.isCurrent != false else {
            return Outcome.denied(reasonCode: "runner.selection_changed", scope: operationID).jsonText
        }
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
        if requestSelection?.allows(pending.arguments) == false {
            return .denied(reasonCode: "runner.selection_changed", scope: pending.operationID)
        }
        guard host.documentID() == documentID else {
            stop(reason: "The document identity changed during native admission.", kind: .documentChanged)
            return .denied(reasonCode: "runner.document_changed", scope: documentID)
        }
        let refusal = state.withLock { value -> Outcome? in
            if value.stopped { return .cancelled(jobID: nil) }
            guard value.pending?.key == pending.key else { return .denied(reasonCode: "runner.native_continuation_stale", scope: documentID) }
            value.pending = nil
            value.inFlight.insert(pending.key.description)
            value.stage = .committing
            return nil
        }
        if let refusal { return refusal }
        do {
            if row(id: pending.operationID)?.kind != "inspect" {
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
        guard host.documentID() == documentID else {
            stop(reason: "The document identity changed. Start a new run for the copied document.", kind: .documentChanged)
            return .denied(reasonCode: "runner.document_changed", scope: documentID)
        }
        let row = row(id: operationID)
        if let requestSelection {
            guard requestSelection.isCurrent else {
                stop(reason: "The original selection changed. Review the selection and ask again.", kind: .documentChanged)
                return .denied(reasonCode: "runner.selection_changed", scope: operationID)
            }
            if row?.kind != "inspect" {
                guard let arguments = try? JSONValue.parse(argumentsJSON), requestSelection.allows(arguments) else {
                    stop(reason: "The action named a different target. Inspect the selection before retrying.", kind: .documentChanged)
                    return .denied(reasonCode: "runner.selection_mismatch", scope: operationID)
                }
            }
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
            if row?.kind != "inspect", !value.unknownMutations.isEmpty {
                return .needsInput(field: "unknown_effect", question: "Inspect the earlier partial mutation before committing more work.")
            }
            if external, let prior = value.externalAttempts[signature] {
                if let revision = prior.revision { return .unchanged(revision: revision) }
                return .needsInput(field: "external_effect", question: "Inspect the earlier \(operationID) outcome before retrying it.")
            }
            value.inFlight.insert(key)
            value.stage = row?.kind == "inspect" ? .inspecting : .committing
            if let expectedRevision { value.knownRevision = expectedRevision }
            return nil
        }
        if let refusal { return refusal }
        do {
            guard let operationKey = OperationKey(string: key), operationKey.runID == runID else {
                return .denied(reasonCode: "runner.operation_key", scope: operationID)
            }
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
        let row = row(id: operationID)
        let external = isExternal(row, operationID: operationID, argumentsJSON: argumentsJSON)
        let signature = operationID + "\n" + argumentsJSON
        let revisionAdvancedOnFailure: Bool
        if case .failed = outcome, row?.kind != "inspect", let expectedRevision {
            revisionAdvancedOnFailure = host.currentRevision() != expectedRevision
        } else { revisionAdvancedOnFailure = false }
        state.withLock { value in
            if case .jobStarted(let id, _) = outcome {
                value.jobCalls[id] = completion
            } else { value.inFlight.remove(key.description) }
            value.completions.append(completion)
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
                if value.stagedProposal == nil, let staged = StagedProposal(operationID: operationID, arguments: args, outcome: outcome) {
                    value.stagedProposal = staged
                }
                if value.catalogPlan == nil, let plan = ProposedCatalogPlan(operationID: operationID, arguments: args, outcome: outcome) {
                    value.catalogPlan = plan
                }
            case .failed, .staleRevision:
                value.unresolvedFailures.insert(signature)
                if revisionAdvancedOnFailure { value.unknownMutations.insert(signature) }
            default: break
            }
            if external || { if case .jobStarted = outcome { true } else { false } }() {
                // Approval and validation are proven not to have executed an effect.
                switch outcome {
                case .needsApproval, .needsInput, .validationError, .staleRevision, .denied, .unavailable: break
                default: value.externalAttempts[operationID + "\n" + argumentsJSON] = outcome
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

// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Per-profile limits. User waits consume no compute time; inference is never allowed
/// to reset these counters merely by switching a phase or repairing an argument.
public struct AgentRunLimits: Codable, Sendable, Equatable {
    public var toolCalls: Int
    public var repairsPerOperation: Int
    public var visualCritiques: Int
    public var activeSeconds: Double
    public var kvCacheBytes: Int64
    public var contextTokens: Int
    public var reservedOutputTokens: Int

    public init(toolCalls: Int = 20, repairsPerOperation: Int = 2, visualCritiques: Int = 3,
                activeSeconds: Double = 120, kvCacheBytes: Int64 = 256 * 1024 * 1024,
                contextTokens: Int = 4096, reservedOutputTokens: Int = 512) {
        self.toolCalls = toolCalls
        self.repairsPerOperation = repairsPerOperation
        self.visualCritiques = visualCritiques
        self.activeSeconds = activeSeconds
        self.kvCacheBytes = kvCacheBytes
        self.contextTokens = contextTokens
        self.reservedOutputTokens = reservedOutputTokens
    }

    public var isValid: Bool {
        toolCalls >= 0 && repairsPerOperation >= 0 && visualCritiques >= 0
            && activeSeconds.isFinite && activeSeconds >= 0 && kvCacheBytes >= 0
            && contextTokens > 0 && reservedOutputTokens >= 0 && reservedOutputTokens < contextTokens
    }
}

public enum AgentRunStage: String, Codable, Sendable {
    case idle, planning, inspecting, preparing, committing, observing
    case waitingForInput, waitingForApproval, cancelling, interrupted, completed, cancelled, failed
}

/// A verified engine answer, distinct from the provider's text and proposed action.
public struct AgentToolCompletion: Sendable, Equatable {
    public let key: OperationKey
    public let operationID: String
    public let arguments: JSONValue
    public let expectedRevision: UInt64?
    public let outcome: Outcome

    public init(key: OperationKey, operationID: String, arguments: JSONValue,
                expectedRevision: UInt64?, outcome: Outcome) {
        self.key = key
        self.operationID = operationID
        self.arguments = arguments
        self.expectedRevision = expectedRevision
        self.outcome = outcome
    }
}

/// A proposal a run actually staged (#731), read from the engine's
/// agent.proposal.begin answer: a success whose record is previewing. Never
/// from model text. Staging changes nothing until the user's native Apply.
public struct StagedProposal: Sendable, Equatable {
    public let operationID: String
    public let title: String
    public let baseRevision: UInt64
    public let stepCount: Int

    init?(operationID: String, arguments: JSONValue, outcome: Outcome) {
        var id = operationID
        if id == "capability.registry.run", let nested = arguments["id"]?.stringValue { id = nested }
        guard id == "agent.proposal.begin", case .success(_, let result, _) = outcome,
              result["state"] == .string("previewing"),
              let key = result["operation_id"]?.stringValue, let title = result["title"]?.stringValue,
              case .integer(let base)? = result["base_revision"], base >= 0,
              case .array(let steps)? = result["steps"], !steps.isEmpty else { return nil }
        self.operationID = key
        self.title = title
        self.baseRevision = UInt64(base)
        self.stepCount = steps.count
    }
}

/// A catalog plan proposal a run actually received (#362), read from the
/// engine's catalog.proposal.get answer: a success with at least one candidate.
/// Never from model text. Nothing was sent or added: the user adds from the
/// catalog.
public struct ProposedCatalogPlan: Sendable, Equatable {
    public let proposalID: String
    public let titles: [String]
    public let blocked: Int
    public let unmatched: [String]
    /// Words a bundled dataset matched that no candidate covers (the
    /// three-dataset cap), and words past the eight-word cap.
    public let uncovered: [String]
    public let notSearched: [String]
    public let printIntent: String

    init?(operationID: String, arguments: JSONValue, outcome: Outcome) {
        var id = operationID
        if id == "capability.registry.run", let nested = arguments["id"]?.stringValue { id = nested }
        guard id == "catalog.proposal.get", case .success(_, let result, _) = outcome,
              let proposalID = result["proposal_id"]?.stringValue,
              case .array(let candidates)? = result["candidates"], !candidates.isEmpty else { return nil }
        let titles = candidates.compactMap { $0["title"]?.stringValue }
        guard titles.count == candidates.count else { return nil }
        if let comparison = result["natural_earth"], let reason = comparison["rationale"]?.stringValue,
           let choice = comparison["choices"]?.arrayValue?.first(where: { $0["scale_millions"] == comparison["selected_millions"] }),
           let edition = choice["edition"]?.stringValue {
            self.printIntent = " \(reason) Layer edition \(edition)."
        } else {
            var notes: [String] = []
            for candidate in candidates where candidate["boundary"] != nil {
                if candidate["acquirable"]?.boolValue == true,
                   let detail = candidate["detail"]?.stringValue,
                   let credit = candidate["attribution"]?.stringValue {
                    notes.append("\(detail). Credit \(credit).")
                } else if let reason = candidate["blockers"]?.arrayValue?.compactMap({ $0["owner"]?.stringValue }).first {
                    notes.append(reason)
                }
            }
            self.printIntent = notes.isEmpty ? "" : " " + notes.joined(separator: " ")
        }
        self.proposalID = proposalID
        self.titles = titles
        self.blocked = candidates.filter { $0["acquirable"]?.boolValue != true }.count
        self.unmatched = result["unmatched"]?.arrayValue?.compactMap(\.stringValue) ?? []
        self.uncovered = result["uncovered"]?.arrayValue?.compactMap(\.stringValue) ?? []
        self.notSearched = result["not_searched"]?.arrayValue?.compactMap(\.stringValue) ?? []
    }

    /// What the proposal leaves out, as one or more sentences (each with a
    /// leading space), or "": the run status and the card say the same.
    public static func omissions(unmatched: [String], uncovered: [String], notSearched: [String]) -> String {
        var text = ""
        if !unmatched.isEmpty { text += " No bundled dataset matched: \(unmatched.joined(separator: ", "))." }
        if !uncovered.isEmpty {
            text += " Not in this plan (at most three datasets; search the catalog for them): \(uncovered.joined(separator: ", "))."
        }
        if !notSearched.isEmpty { text += " Not searched (at most eight words): \(notSearched.joined(separator: ", "))." }
        return text
    }
}

public struct AgentRunSummary: Sendable {
    /// The original local history entry, never a model turn or resumed text.
    public let userEventID: Int64?
    public let skillReads: [SkillReadReceipt]
    public let goal: String
    public let stage: AgentRunStage
    /// Only answers actually received from the engine. A model claim never adds one.
    public let toolCompletions: [AgentToolCompletion]
    /// Exact representations observed in SDK tool output or continuation prompts.
    /// These are separate from native completions and from answer correctness.
    public let presentationObservedKeys: Set<OperationKey>
    /// Only representations actually prepared by the shared structured bridge;
    /// a raw completion alone never creates a delivery witness.
    public let resultDeliveries: [OperationKey: ResultDelivery]
    /// Distinct SDK tool-call attempts and reviewed host page operations
    /// admitted against the run's tool budget.
    /// Approval/native replays can yield multiple completions for one attempt.
    public let toolCalls: Int
    /// The SDK finish tool's declared disposition, not proof that map work
    /// succeeded. Verified outcomes and assertions must be checked separately.
    public let completion: CompletionKind?
    /// A successful `finish.summary`, authored by the model, never engine evidence.
    /// Nil for unsuccessful/stopped runs, empty summaries, or text already recorded
    /// as the generation's visible response. Distinct paraphrases are retained.
    public let finishSummary: String?
    public let message: String
    public let finalRevision: UInt64
    public let hasInFlightEffect: Bool
    /// Exact issued operations still pending at this terminal snapshot.
    public let pendingEffectKeys: Set<String>
    public let jobs: [JobRecord]
    /// The proposal this run staged, if the host ended its turn there (#731).
    public let stagedProposal: StagedProposal?
    /// The catalog plans this run proposed, if the host ended its turn there (#362).
    public let catalogPlan: ProposedCatalogPlan?
    /// Transient native review only. Never restored from history or a model message.
    public let mapDescription: MapDescriptionDraft?
    /// Live native handoff only. Never reconstructed from conversation text.
    var sensitivity: AnalysisSensitivity.Offer?

    public init(goal: String, stage: AgentRunStage, toolCompletions: [AgentToolCompletion],
                message: String, finalRevision: UInt64, hasInFlightEffect: Bool = false,
                pendingEffectKeys: Set<String> = [], jobs: [JobRecord] = [],
                toolCalls: Int = 0, completion: CompletionKind? = nil, finishSummary: String? = nil,
                presentationObservedKeys: Set<OperationKey> = [], resultDeliveries: [OperationKey: ResultDelivery] = [:],
                skillReads: [SkillReadReceipt] = [], stagedProposal: StagedProposal? = nil,
                catalogPlan: ProposedCatalogPlan? = nil, userEventID: Int64? = nil,
                mapDescription: MapDescriptionDraft? = nil) {
        self.mapDescription = mapDescription
        self.userEventID = userEventID
        self.skillReads = skillReads
        self.stagedProposal = stagedProposal
        self.catalogPlan = catalogPlan
        self.goal = goal
        self.stage = stage
        self.toolCompletions = toolCompletions
        self.presentationObservedKeys = presentationObservedKeys
        self.resultDeliveries = resultDeliveries
        self.toolCalls = toolCalls
        self.completion = completion
        self.finishSummary = finishSummary
        self.message = message
        self.finalRevision = finalRevision
        self.hasInFlightEffect = hasInFlightEffect || !pendingEffectKeys.isEmpty
        self.pendingEffectKeys = pendingEffectKeys
        self.jobs = jobs
    }
}

/// Only a trusted native/headless client chooses this value. The runner uses its
/// private current binding to mint one exact request; no authority is returned to
/// the client, model arguments or saved history.
public enum TrustedRequestSource: Sendable {
    case userConstraint(userEventID: Int64)
    case hostContext
}

/// A staged native picker/package call. The handler must keep this explicit document
/// target and return its real answer using the original expected revision and key.
public struct NativeHostContinuation: Sendable {
    public let documentID: String
    public let runID: UUID
    public let pending: AgentToolCompletion
}

/// Exact request handed only to a native host authorizer. Opaque leases stay in the
/// host closure and never enter the model's tools, prompt or transcript.
public struct NativeCapabilityRequest: Sendable {
    public let documentID: String
    public let revision: UInt64
    public let key: OperationKey
    public let operationID: String
    public let requestJSON: String
}

/// One stream contract for chat, command bar and headless clients. Progress is named
/// work, never a synthetic percentage or hidden reasoning.
public struct AgentRunEvent: Sendable {
    public enum Value: Sendable {
        /// Forwarded only from the provider/SDK stream's actual .started event.
        case generationStarted
        /// Actual provider stream timing and reported usage, including partial
        /// measurements after a boundary/failure. No generated content.
        case generationMeasured(GenerationMeasurement)
        /// The actual immutable host-selected boundary, for presentation only.
        /// Retained facts restrict tools; they never restore mutation authority.
        case capabilityScopeSelected(name: String, retainedConstraints: Bool)
        case stage(AgentRunStage)
        case loading(LoadProgress.Stage)
        case model(ModelIdentity)
        case generation(GenerationStage)
        case modelText(String)
        case proposed(callID: String, toolName: String, arguments: JSONValue)
        case correlated(callID: String, key: OperationKey)
        case verified(AgentToolCompletion)
        case skillRead(SkillReadReceipt)
        case job(JobRecord)
        case compacted(HandoffPlan)
        case question(PendingQuestion)
        case approval(AgentToolCompletion)
        case limits(AgentRunLimits)
        case ended(AgentRunSummary)
    }

    public let runID: UUID
    public let documentID: String
    public let revision: UInt64
    public let value: Value

    public init(runID: UUID, documentID: String, revision: UInt64, value: Value) {
        self.runID = runID
        self.documentID = documentID
        self.revision = revision
        self.value = value
    }
}

public enum AgentRunnerError: Error, Sendable, Equatable {
    case busy, noRun, invalidLimits, wrongDocument, noPendingQuestion, noPendingApproval
    case explicitResumeRequired, recoveryRequiresInspection
}

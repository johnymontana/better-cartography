// Better Cartography — proprietary, see app/LICENSE.
import Dispatch
import Foundation
import Synchronization

/// A host-only restriction on one ordinary run. This grants no permissions.
/// Approval still happens via the original keyed request and engine policy.
public enum WorkflowRunStep: Sendable, Equatable {
    case design(revision: UInt64)
    case png(revision: UInt64, path: String)

    case mapImage(revision: UInt64, operation: String, arguments: JSONValue)

    public func admits(_ operation: String, arguments: String, revision: UInt64) -> Bool {
        switch self {
        case .mapImage(let expected, let id, let payload):
            guard expected == revision, operation == id, ["export.raster.run", "export.svg.run"].contains(id),
                  let path = payload["path"]?.stringValue, let args = try? JSONValue.parse(arguments),
                  let file = args["path"]?.stringValue, path.utf8.elementsEqual(file.utf8),
                  args["terrain_layer"] == nil, args["world_file"] == nil, args["link_images"] == nil else { return false }
            return args.jsonText == payload.jsonText
        case .design(let expected):
            return expected == revision && operation == "agent.proposal.begin"
        case .png(let expected, let path):
            guard expected == revision, operation == "export.raster.run",
                  let args = try? JSONValue.parse(arguments), let file = args["path"]?.stringValue,
                  file.utf8.elementsEqual(path.utf8) else { return false }
            return args["format"] == .string("png")
                && args["world_file"]?.boolValue != true && args["terrain_layer"] == nil
                && args["extent"] == nil && (args["extent_mode"] ?? .string("current_view")) == .string("current_view")
        }
    }
}

/// The per-run state every tool call of the bridge shares (#502, #564): the revision the
/// agent last saw, the next idempotency key and the run's engine queue. #329 creates one
/// per agent run and calls `ToolBridge.beginTurn()` before each turn.
///
/// - Every tool call, manifest or control, takes the next key, `OperationKey(runID:index:)`
///   with a 1-based index, so a key's index is the call's ordinal in the run (#324) and
///   the engine sees it as `idempotency_key` on every `invoke` (#535).
/// - Every engine call of the run (action, job, inspect, discovery) runs inside an action
///   slot: on the run's serial GCD queue, one at a time. GCD threads are not Swift's
///   cooperative pool, so a blocking engine call never occupies a cooperative thread, and
///   read → invoke → observe of one call cannot interleave with another call's (#564).
/// - `action` and `job` rows are sent with `expectedRevision` read inside the slot;
///   `inspect` rows with none. `lastKnownRevision` follows every `success` and
///   `unchanged` outcome, never a `stale_revision`, and never moves backwards: after a
///   stale call the agent must read again (an inspection reports the current revision)
///   before it can act.
public final class TurnContext: Sendable {
    public let runID: UUID
    private let state: Mutex<State>
    private let queue: DispatchQueue

    struct State {
        var lastKnownRevision: UInt64
        var proposalRequired = false
        var joinReview = false
        var classificationReview = false
        var workflowStep: WorkflowRunStep?
        var issuedWorkflowAction = false
        var labelOverlapRequired = false
        var catalogLookouts = false
        var catalogPlanRequired = false
        var guidedImport = false
        var inspectionOnly = false
        var index = 0
        var calls: [(key: String, operationID: String)] = []
    }

    /// Only host request routing may tighten this latch. Phase-switch text and
    /// discovery never loosen it for an already admitted run.
    func requireProposal(for request: RoutingRequest, ranking: PhaseRanking) {
        if state.withLock({ $0.catalogPlanRequired }) { return }
        if ranking.collaborationRoute(for: request) == .proposal {
            state.withLock {
                $0.proposalRequired = true
                if PhaseRouter.isLabelOverlapRequest(request) { $0.labelOverlapRequired = true }
            }
        }
    }
    /// #362: a data request proposes catalog plans; it is not a map design
    /// proposal, and it never adds data. Only the trusted host goal sets this
    /// latch (`requireRoute(forGoal:ranking:)`); model-authored `switch_phase`
    /// text goes through `requireProposal` alone and cannot set it.
    var catalogLookouts: Bool { state.withLock { $0.catalogLookouts } }

    func requireCatalogPlan(forGoal request: RoutingRequest, ranking: PhaseRanking) {
        guard PhaseRouter.isCatalogDataRequest(request), ranking.catalog.manifest.row(id: "catalog.proposal.get") != nil else { return }
        let words = request.text.lowercased().split { !$0.isLetter }
        let asksForLookouts = words.contains { ["gnis", "lookout", "lookouts"].contains($0) }
        state.withLock {
            if !$0.proposalRequired {
                $0.catalogPlanRequired = true
                $0.catalogLookouts = $0.catalogLookouts || asksForLookouts
            }
        }
    }
    /// The trusted host goal's routes: the catalog route first, then the
    /// map-proposal route, which the catalog latch excludes.
    func requireRoute(forGoal request: RoutingRequest, ranking: PhaseRanking) {
        if RateMapRequest.recognizes(request.text) { requireImportReview() }
        if request.text == RateMapRequest.proof { requireInspectionOnly() }
        if ThematicGoal.intent(SkillDiscovery.intent(request.text)) != nil {
            state.withLock { $0.classificationReview = true }
        }
        if AttributeJoin.requestedKey(request.text) != nil {
            state.withLock { $0.joinReview = true }
        }
        requireCatalogPlan(forGoal: request, ranking: ranking)
        requireProposal(for: request, ranking: ranking)
    }
    var requiresLabelOverlap: Bool { state.withLock { $0.labelOverlapRequired } }
    var requiresProposal: Bool { state.withLock { $0.proposalRequired } }
    var requiresCatalogPlan: Bool { state.withLock { $0.catalogPlanRequired } }
    func requireWorkflowStep(_ step: WorkflowRunStep) {
        state.withLock {
            $0.workflowStep = step
            if case .design = step { $0.proposalRequired = true }
        }
    }

    var workflowStep: WorkflowRunStep? { state.withLock { $0.workflowStep } }

    func requireInspectionOnly() { state.withLock { $0.inspectionOnly = true } }
    var inspectionOnly: Bool { state.withLock { $0.inspectionOnly } }

    func requireImportReview() { state.withLock { $0.guidedImport = true } }
    var requiresImportReview: Bool { state.withLock { $0.guidedImport } }

    func collaborationRefusal(row: CapabilityRow, argumentsJSON: String) -> Outcome? {
        if state.withLock({ $0.joinReview }), !["layer.tree.list", "data.layer.describe"].contains(row.id) {
            return .denied(reasonCode: "join.review_required", scope: row.id,
                diagnostic: "Inspect the selected layer schema. The user chooses the table and confirms the keys in Join Table.")
        }
        if state.withLock({ $0.classificationReview }), row.kind != "inspect" {
            return .denied(reasonCode: "classification.review_required", scope: row.id,
                diagnostic: "Check the layer with data.layer.describe. Preview and Apply need native classification review.")
        }
        if inspectionOnly, row.kind != "inspect" {
            return .denied(reasonCode: "workflow.review_required", scope: row.id,
                           diagnostic: "This request permits advice only. Leave any change to explicit user review.")
        }
        if requiresImportReview, row.id != "layer.tree.list" {
            return .denied(reasonCode: "workflow.review_required", scope: row.id,
                diagnostic: "Choose the local file and confirm the import in native review.")
        }
        if row.kind != "inspect", let step = state.withLock({ $0.workflowStep }) {
            guard step.admits(row.id, arguments: argumentsJSON, revision: lastKnownRevision),
                  state.withLock({ state in
                      if state.issuedWorkflowAction { return false }
                      state.issuedWorkflowAction = true
                      return true
                  }) else {
                return .denied(reasonCode: "workflow.review_required", scope: row.id,
                    diagnostic: "The action is outside this reviewed step or already issued. Return to the user.")
            }
        }
        if requiresCatalogPlan, row.kind != "inspect" {
            // #362: the assistant proposes; Add stays the user's network job in the
            // catalog. A generic dispatcher is still a non-inspection.
            return .denied(reasonCode: "catalog.plan_only", scope: row.id,
                diagnostic: "A data request proposes catalog plans with catalog.proposal.get; only the user adds data, from the catalog.")
        }
        guard requiresProposal else { return nil }
        if row.kind == "inspect" || ["agent.proposal.begin", "agent.proposal.begin_labels", "agent.proposal.cancel", "agent.proposal.retry"].contains(row.id) { return nil }
        // A generic dispatcher is still an action. It cannot hide changeset or
        // direct writes behind discovery/phase changes; ordinary inspections
        // remain exposed individually and retain their engine policy checks.
        return .denied(reasonCode: "collaboration.proposal_required", scope: row.id,
            diagnostic: "This broad design request requires an unapplied proposal. Read the current map, then use agent.proposal.begin; only the user can Apply.")
    }

    /// Set on every run's engine queue to that run's id.
    private static let queueKey = DispatchSpecificKey<UUID>()

    public init(runID: UUID, startingRevision: UInt64) {
        self.runID = runID
        state = Mutex(State(lastKnownRevision: startingRevision))
        queue = DispatchQueue(label: "com.bettercartography.agent.turn.\(runID.uuidString.lowercased())", qos: .userInitiated)
        queue.setSpecific(key: Self.queueKey, value: runID)
    }

    /// Whether the caller runs inside an action slot (on a run's engine queue).
    public static var isOnEngineQueue: Bool { DispatchQueue.getSpecific(key: queueKey) != nil }

    public var lastKnownRevision: UInt64 { state.withLock { $0.lastKnownRevision } }

    /// Runs `body` on the run's serial engine queue; no other call of the run runs an
    /// engine operation meanwhile. `expectedRevision` is `lastKnownRevision` read inside
    /// the slot, so a call sent after another call committed carries that commit's
    /// revision.
    public func withActionSlot<T: Sendable>(_ body: @escaping @Sendable (_ expectedRevision: UInt64) -> T) async -> T {
        await withCheckedContinuation { continuation in
            queue.async {
                continuation.resume(returning: body(self.lastKnownRevision))
            }
        }
    }

    /// `withActionSlot`, blocking the caller. Must not be called from inside a slot.
    public func withActionSlotSync<T>(_ body: (_ expectedRevision: UInt64) -> T) -> T {
        dispatchPrecondition(condition: .notOnQueue(queue))
        return queue.sync { body(lastKnownRevision) }
    }

    /// The next key of the run. `operationID` (an operation id, or a control tool's name)
    /// is recorded in `calls` with it.
    public func nextKey(operationID: String? = nil) -> String {
        state.withLock { state in
            state.index += 1
            let key = OperationKey(runID: runID, index: state.index).description
            if let operationID { state.calls.append((key, operationID)) }
            return key
        }
    }

    /// Every keyed call so far, in execution order (not transcript order: #329 maps keys
    /// to transcript call ids, never by position).
    public var calls: [(key: String, operationID: String)] { state.withLock { $0.calls } }

    /// Records the revision a `success` or `unchanged` outcome reported; the revision
    /// never moves backwards (an inspection finishing after an action reports an older
    /// one).
    public func observe(_ outcome: Outcome) {
        guard let revision = outcome.revision else { return }
        state.withLock { $0.lastKnownRevision = max($0.lastKnownRevision, revision) }
    }

    /// Sets the revision the next turn's context was read at: an explicit set, which may
    /// lower it (an undo elsewhere). Between turns only, through `ToolBridge.beginTurn()`.
    public func resync(to revision: UInt64) {
        state.withLock { $0.lastKnownRevision = revision }
    }
}

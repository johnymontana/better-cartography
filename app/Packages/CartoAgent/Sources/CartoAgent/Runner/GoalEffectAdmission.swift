// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// At most eight runner-owned reservations for a frozen model-authored plan.
/// Matching is an orchestration prerequisite, never permission. No call is
/// generated, rewritten, retried or authorized by this value.
struct GoalEffectAdmission: Sendable {
    let plan: BoundGoalPlan
    private var reservations: [String: Reservation] = [:]

    private struct Reservation: Sendable {
        let key: OperationKey
        let operationID: String
        let arguments: JSONValue
        let expectedRevision: UInt64?
    }

    init(plan: BoundGoalPlan) { self.plan = plan }

    var keys: [String: OperationKey] { reservations.mapValues(\.key) }

    static let refusalCodes: Set<String> = ["runner.goal_plan_required", "runner.goal_step_required",
        "runner.goal_step_ambiguous", "runner.goal_step_binding", "runner.goal_step_duplicate",
        "runner.goal_step_continuation"]

    mutating func reserve(operationID: String, arguments: JSONValue, expectedRevision: UInt64?,
                          key: OperationKey, completions: [AgentToolCompletion], jobs: [JobRecord],
                          trustedKeys: Set<OperationKey>) throws {
        guard reservations.count < 8, key.runID == plan.runID, key.index > plan.admittedAfterIndex,
              !trustedKeys.contains(key), !reservations.values.contains(where: { $0.key == key }) else {
            throw BoundGoalPlan.Problem("An effect needs a fresh actual key in this admitted plan's run/epoch.", code: "runner.goal_step_duplicate")
        }
        let sources = factualSources(completions: completions, jobs: jobs, before: key,
                                     revision: expectedRevision, trustedKeys: trustedKeys)
        let remaining = plan.draft.steps.filter { $0.kind == .effect && reservations[$0.id] == nil && $0.operationID == operationID }
        let matches = remaining.filter {
            plan.arguments(for: $0, sources: sources, before: key, revision: expectedRevision, jobs: jobs) == arguments
        }
        guard let step = matches.first else {
            let unresolved = remaining.contains { !(($0.bindings ?? []).isEmpty) &&
                plan.arguments(for: $0, sources: sources, before: key, revision: expectedRevision, jobs: jobs) == nil }
            throw BoundGoalPlan.Problem(unresolved
                ? "The remaining effect's typed identifier binding needs an actual earlier successful step/current-revision inspection. No effect was invoked."
                : "This operation and its complete argument object do not match a remaining frozen effect step. Extra mutation fields and replayed effects are refused before invocation.",
                code: unresolved ? "runner.goal_step_binding" : "runner.goal_step_required")
        }
        // Explicit identical occurrences have a declared order and distinct real
        // keys. Different provenance templates that happen to converge are not
        // silently interpreted as the same requested occurrence.
        guard matches.allSatisfy({ $0.operationID == step.operationID && $0.arguments == step.arguments && $0.bindings == step.bindings }) else {
            throw BoundGoalPlan.Problem("Different remaining binding templates resolve to the same effect; the call is ambiguous and was not invoked.", code: "runner.goal_step_ambiguous")
        }
        reservations[step.id] = Reservation(key: key, operationID: operationID, arguments: arguments,
                                             expectedRevision: expectedRevision)
    }

    /// Approval/native callbacks continue only the original exact reservation.
    /// Their actual authorization and engine revision/policy checks still apply.
    func permitsContinuation(_ completion: AgentToolCompletion) -> Bool {
        reservations.values.contains { $0.key == completion.key && $0.operationID == completion.operationID
            && $0.arguments == completion.arguments && $0.expectedRevision == completion.expectedRevision }
    }

    mutating func resolved(_ completion: AgentToolCompletion) {
        guard let entry = reservations.first(where: { $0.value.key == completion.key }),
              permitsContinuation(completion) else { return }
        switch completion.outcome {
        case .validationError, .staleRevision:
            // These outcomes prove no effect occurred. The next actual attempt
            // still needs exact frozen arguments, fresh facts and a fresh key.
            reservations.removeValue(forKey: entry.key)
        default: break // Pending, succeeded, failed, cancelled and unknown stay consumed.
        }
    }

    private func factualSources(completions: [AgentToolCompletion], jobs: [JobRecord], before key: OperationKey,
                                revision: UInt64?, trustedKeys: Set<OperationKey>) -> [String: AgentToolCompletion] {
        var sources: [String: AgentToolCompletion] = [:]
        // Later factual resolutions for one key supersede pending/earlier results;
        // the append-only evidence itself is never discarded.
        var latest: [OperationKey: AgentToolCompletion] = [:]
        for completion in completions where completion.key.runID == plan.runID && completion.key.index < key.index {
            latest[completion.key] = completion
        }
        for step in plan.draft.steps where step.kind != .answer {
            if step.kind == .effect {
                guard let reservation = reservations[step.id], !trustedKeys.contains(reservation.key),
                      let completion = latest[reservation.key], permitsContinuation(completion),
                      let result = BoundGoalPlan.successResult(completion, jobs: jobs),
                      step.proof != .receipt || (step.resultChecks ?? []).allSatisfy({ JSONPointer.value(at: $0.pointer, in: result) == $0.equals }) else { continue }
                sources[step.id] = completion
                continue
            }
            let lowerBound = step.kind == .inspection ? plan.epochStartIndex : plan.admittedAfterIndex
            let reads = latest.values.filter { completion in
                guard completion.key.index > lowerBound, completion.operationID == step.operationID,
                      case .success(let inspectedRevision, let result, _) = completion.outcome,
                      inspectedRevision == revision,
                      let expected = plan.arguments(for: step, sources: sources, before: completion.key,
                          revision: inspectedRevision, jobs: jobs)?.objectValue,
                      let actual = completion.arguments.objectValue,
                      expected.allSatisfy({ actual[$0.key] == $0.value }),
                      (step.resultChecks ?? []).allSatisfy({ JSONPointer.value(at: $0.pointer, in: result) == $0.equals }) else { return false }
                return true
            }
            sources[step.id] = reads.max(by: { $0.key.index < $1.key.index })
        }
        return sources
    }
}

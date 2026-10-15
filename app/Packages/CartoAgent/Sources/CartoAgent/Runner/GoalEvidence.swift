// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A bounded model interpretation of this goal, not a semantic proof of the user's
/// intent and never permission. Only the runner binds it to a live run/goal epoch.
struct GoalPlanDraft: Codable, Sendable, Equatable {
    let version: Int
    let steps: [GoalStep]
}

struct GoalStep: Codable, Sendable, Equatable {
    enum Kind: String, Codable, Sendable { case effect, verification, answer }
    let id: String
    let description: String
    let kind: Kind
    let operationID: String?
    let arguments: JSONValue?
    let resultChecks: [GoalResultCheck]?
    let verifies: [String]?
    let grounding: [GoalTargetGrounding]?

    enum CodingKeys: String, CodingKey {
        case id, description, kind, arguments, verifies, grounding
        case operationID = "operation_id", resultChecks = "result_checks"
    }
}

struct GoalResultCheck: Codable, Sendable, Equatable {
    let pointer: String
    let equals: JSONValue
}

/// Literal target facts from an actual inspection, not a model's name-to-ID guess.
struct GoalTargetGrounding: Codable, Sendable, Equatable {
    let argument: String
    let operationKey: String
    let pointer: String
    enum CodingKeys: String, CodingKey { case argument, pointer; case operationKey = "operation_key" }
}

struct GoalWitness: Codable, Sendable, Equatable {
    let stepID: String
    let operationKey: String?
    enum CodingKeys: String, CodingKey { case stepID = "step_id", operationKey = "operation_key" }
}

public struct GoalEvidenceReport: Sendable, Equatable {
    /// The plan and answer remain model-authored. Verified means only that the
    /// specified literal checks match actual tool evidence, not that no user intent
    /// was omitted or misinterpreted. That remains actual-model qualification.
    public let verifiedStepIDs: [String]
    public let modelAuthoredAnswerStepIDs: [String]
    public let unresolved: [String]
    public var isComplete: Bool { unresolved.isEmpty }
}

struct BoundGoalPlan: Sendable {
    static let byteLimit = 12 * 1024
    let draft: GoalPlanDraft
    let runID: UUID
    let goalEpoch: Int
    let admittedAfterIndex: Int

    static func admit(json: String, runID: UUID, goalEpoch: Int, afterIndex: Int,
                      manifest: CapabilityManifest, completions: [AgentToolCompletion],
                      epochStartIndex: Int, revision: UInt64) throws -> Self {
        guard json.utf8.count <= byteLimit else { throw Problem("The goal plan exceeds 12 KiB.") }
        let plan = try JSONDecoder().decode(GoalPlanDraft.self, from: Data(json.utf8))
        guard plan.version == 1, (1...8).contains(plan.steps.count) else {
            throw Problem("Use goal plan version 1 with one to eight steps.")
        }
        let ids = plan.steps.map(\.id)
        guard Set(ids).count == ids.count, ids.allSatisfy({ !$0.isEmpty && $0.utf8.count <= 64 }) else {
            throw Problem("Goal step IDs must be unique, nonempty and at most 64 bytes.")
        }
        guard plan.steps.allSatisfy({ !$0.description.isEmpty && $0.description.utf8.count <= 512 }),
              plan.steps.reduce(0, { $0 + ($1.resultChecks?.count ?? 0) }) <= 8,
              plan.steps.reduce(0, { $0 + ($1.grounding?.count ?? 0) }) <= 8 else {
            throw Problem("Use bounded descriptions, at most eight result checks and eight target facts.")
        }
        let earlierEffects = completions.contains { completion in
            completion.key.index > epochStartIndex && manifest.row(id: completion.operationID)?.kind != "inspect"
        }
        guard !earlierEffects else {
            throw Problem("A plan cannot be admitted retroactively after an effect attempt. Its factual partial outcomes are retained; start a new user goal to revise the work.")
        }
        let effects = Set(plan.steps.filter { $0.kind == .effect }.map(\.id))
        for step in plan.steps {
            if step.kind == .answer {
                guard step.operationID == nil, step.arguments == nil, (step.resultChecks ?? []).isEmpty,
                      (step.verifies ?? []).isEmpty, (step.grounding ?? []).isEmpty else {
                    throw Problem("Answer step \(step.id) cannot claim engine state or an operation.")
                }
                continue
            }
            guard let operationID = step.operationID, let row = manifest.row(id: operationID), row.isImplemented else {
                throw Problem("Step \(step.id) needs an implemented operation in this run's immutable scope.")
            }
            guard let arguments = step.arguments?.objectValue,
                  Set(arguments.keys).isSubset(of: Set(row.arguments.map(\.name))),
                  row.arguments.filter(\.required).allSatisfy({ arguments[$0.name] != nil }) else {
                throw Problem("Step \(step.id) needs an argument object with known names and required fields. The engine still validates the actual invocation.")
            }
            guard (step.kind == .verification) == (row.kind == "inspect") else {
                throw Problem("Step \(step.id) cannot use a read as an effect or an action as verification.")
            }
            let checks = step.resultChecks ?? []
            let verifies = step.verifies ?? []
            guard step.kind == .verification ? !checks.isEmpty : checks.isEmpty && verifies.isEmpty,
                  Set(verifies).count == verifies.count, Set(verifies).isSubset(of: effects),
                  checks.allSatisfy({ $0.pointer.utf8.count <= 512 && JSONPointer.isValid($0.pointer) }) else {
                throw Problem("Step \(step.id) needs literal result checks and valid effect references.")
            }
            let grounding = step.grounding ?? []
            guard Set(grounding.map(\.argument)).count == grounding.count else {
                throw Problem("Step \(step.id) repeats a target fact.")
            }
            for parameter in row.arguments where ["layer_id", "feature_id", "node_id", "preset_id"].contains(parameter.type) && arguments[parameter.name] != nil {
                guard let fact = grounding.first(where: { $0.argument == parameter.name }),
                      let key = OperationKey(string: fact.operationKey), key.runID == runID,
                      let completion = completions.first(where: { $0.key == key }),
                      manifest.row(id: completion.operationID)?.kind == "inspect",
                      case .success(let inspectedRevision, let result, _) = completion.outcome,
                      inspectedRevision == revision,
                      JSONPointer.value(at: fact.pointer, in: result) == arguments[parameter.name] else {
                    throw Problem("Step \(step.id) target \(parameter.name) needs its literal ID from an actual current-revision inspection, not a name or guessed UUID.")
                }
            }
            guard grounding.allSatisfy({ arguments[$0.argument] != nil }) else {
                throw Problem("Step \(step.id) has an unrelated target fact.")
            }
        }
        for effect in effects where !plan.steps.contains(where: { ($0.verifies ?? []).contains(effect) }) {
            throw Problem("Effect step \(effect) needs a later current-state verification step.")
        }
        return Self(draft: plan, runID: runID, goalEpoch: goalEpoch, admittedAfterIndex: afterIndex)
    }

    func report(witnessJSON: String?, completions: [AgentToolCompletion], finalRevision: UInt64,
                hasModelAnswer: Bool) -> GoalEvidenceReport {
        guard let witnessJSON, witnessJSON.utf8.count <= Self.byteLimit,
              let witnesses = try? JSONDecoder().decode([GoalWitness].self, from: Data(witnessJSON.utf8)),
              witnesses.count <= 8, Set(witnesses.map(\.stepID)).count == witnesses.count,
              Set(witnesses.map(\.stepID)).isSubset(of: Set(draft.steps.map(\.id))) else {
            return GoalEvidenceReport(verifiedStepIDs: [], modelAuthoredAnswerStepIDs: [],
                                      unresolved: ["Supply at most eight unique plan-step witnesses as witnesses_json."])
        }
        var verified: [String] = [], answers: [String] = [], unresolved: [String] = []
        var matches: [String: AgentToolCompletion] = [:]
        for step in draft.steps {
            guard let witness = witnesses.first(where: { $0.stepID == step.id }) else {
                unresolved.append("\(step.id): no witness"); continue
            }
            if step.kind == .answer {
                if witness.operationKey == nil && hasModelAnswer { answers.append(step.id) }
                else { unresolved.append("\(step.id): no actual model-authored answer") }
                continue
            }
            guard let raw = witness.operationKey, let key = OperationKey(string: raw), key.runID == runID,
                  key.index > admittedAfterIndex,
                  let completion = completions.first(where: { $0.key == key }),
                  completion.operationID == step.operationID,
                  let expected = step.arguments?.objectValue, let actual = completion.arguments.objectValue,
                  expected.allSatisfy({ actual[$0.key] == $0.value }) else {
                unresolved.append("\(step.id): operation, arguments or run-local key do not match"); continue
            }
            if step.kind == .effect {
                switch completion.outcome {
                case .success, .unchanged: matches[step.id] = completion; verified.append(step.id)
                default: unresolved.append("\(step.id): actual effect outcome is \(completion.outcome.tag)")
                }
            } else if case .success(let revision, let result, _) = completion.outcome,
                      revision == finalRevision,
                      (step.resultChecks ?? []).allSatisfy({ JSONPointer.value(at: $0.pointer, in: result) == $0.equals }) {
                matches[step.id] = completion; verified.append(step.id)
            } else {
                unresolved.append("\(step.id): current-revision literal result checks are unverified")
            }
        }
        for step in draft.steps where step.kind == .verification {
            for effect in step.verifies ?? [] {
                if let read = matches[step.id], let action = matches[effect], read.key.index > action.key.index { continue }
                unresolved.append("\(step.id): verification must follow the matching \(effect) effect")
            }
        }
        return GoalEvidenceReport(verifiedStepIDs: verified, modelAuthoredAnswerStepIDs: answers, unresolved: unresolved)
    }

    struct Problem: Error, LocalizedError { let message: String; init(_ message: String) { self.message = message }; var errorDescription: String? { message } }
}

/// RFC 6901 literal lookup only. No query, condition, coercion, tolerance, array
/// search or expression evaluation is accepted. Equality uses the actual JSON.
enum JSONPointer {
    static func tokens(_ pointer: String) -> [String]? {
        if pointer.isEmpty { return [] }
        guard pointer.hasPrefix("/"), pointer.utf8.count <= 512 else { return nil }
        let parts = pointer.dropFirst().split(separator: "/", omittingEmptySubsequences: false)
        var decoded: [String] = []
        for part in parts {
            var token = "", index = part.startIndex
            while index < part.endIndex {
                if part[index] == "~" {
                    index = part.index(after: index)
                    guard index < part.endIndex else { return nil }
                    switch part[index] { case "0": token += "~"; case "1": token += "/"; default: return nil }
                } else { token.append(part[index]) }
                index = part.index(after: index)
            }
            decoded.append(token)
        }
        return decoded
    }
    static func isValid(_ pointer: String) -> Bool { tokens(pointer) != nil }
    static func value(at pointer: String, in value: JSONValue) -> JSONValue? {
        guard let tokens = tokens(pointer) else { return nil }
        var current = value
        for token in tokens {
            switch current {
            case .object(let object): guard let next = object[token] else { return nil }; current = next
            case .array(let array):
                guard !token.isEmpty, token == "0" || !token.hasPrefix("0"),
                      token.allSatisfy({ $0 >= "0" && $0 <= "9" }), let index = Int(token), array.indices.contains(index) else { return nil }
                current = array[index]
            default: return nil
            }
        }
        return current
    }
}

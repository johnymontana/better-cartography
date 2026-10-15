// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// A bounded model interpretation of this goal, not a semantic proof of the user's
/// intent and never permission. Only the runner binds it to a live run/goal epoch.
struct GoalPlanDraft: Codable, Sendable, Equatable {
    let version: Int
    let steps: [GoalStep]
}

struct GoalStep: Codable, Sendable, Equatable {
    enum Kind: String, Codable, Sendable { case effect, inspection, verification, answer }
    let id: String
    let description: String
    let kind: Kind
    let operationID: String?
    let arguments: JSONValue?
    let resultChecks: [GoalResultCheck]?
    let verifies: [String]?
    let grounding: [GoalTargetGrounding]?
    let bindings: [GoalTargetBinding]?
    enum Proof: String, Codable, Sendable { case state, receipt }
    let proof: Proof?

    enum CodingKeys: String, CodingKey {
        case id, description, kind, arguments, verifies, grounding, bindings, proof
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

/// Frozen provenance for a newly created identifier. This is never a template or
/// instruction to execute: the model must supply the matching actual argument.
struct GoalTargetBinding: Codable, Sendable, Equatable {
    let argument: String
    let fromStep: String
    let pointer: String
    enum CodingKeys: String, CodingKey { case argument, pointer; case fromStep = "from_step" }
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
    public let inspectionRevisions: [String: UInt64]
    public let receiptStepIDs: [String]
    public let acknowledgementStepIDs: [String]
    public let completedJobStepIDs: [String]
    init(verifiedStepIDs: [String], modelAuthoredAnswerStepIDs: [String], unresolved: [String], inspectionRevisions: [String: UInt64] = [:], receiptStepIDs: [String] = [],
         acknowledgementStepIDs: [String] = [], completedJobStepIDs: [String] = []) {
        self.verifiedStepIDs = verifiedStepIDs; self.modelAuthoredAnswerStepIDs = modelAuthoredAnswerStepIDs
        self.unresolved = unresolved; self.inspectionRevisions = inspectionRevisions
        self.receiptStepIDs = receiptStepIDs; self.acknowledgementStepIDs = acknowledgementStepIDs
        self.completedJobStepIDs = completedJobStepIDs
    }
    public var isComplete: Bool { unresolved.isEmpty }
}

struct BoundGoalPlan: Sendable {
    static let byteLimit = 12 * 1024
    let draft: GoalPlanDraft
    let runID: UUID
    let goalEpoch: Int
    let admittedAfterIndex: Int
    let manifest: CapabilityManifest
    /// These rows return an acknowledgement, never physical cancellation or the
    /// final asynchronous result. This list classifies evidence, not engine policy.
    static let acknowledgementIDs: Set<String> = ["job.registry.cancel", "export.job.cancel", "terrain.operation.cancel",
        "terrain.render.cancel", "terrain.render.retry", "model.weights.cancel"]

    static func admit(json: String, runID: UUID, goalEpoch: Int, afterIndex: Int,
                      manifest: CapabilityManifest, completions: [AgentToolCompletion],
                      epochStartIndex: Int, revision: UInt64, trustedKeys: Set<OperationKey> = []) throws -> Self {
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
              plan.steps.reduce(0, { $0 + ($1.grounding?.count ?? 0) + ($1.bindings?.count ?? 0) }) <= 8 else {
            throw Problem("Use bounded descriptions, at most eight result checks and eight target facts.")
        }
        let earlierEffects = completions.contains { completion in
            if trustedKeys.contains(completion.key) { return false }
            if case .denied(let code, _) = completion.outcome, code == "runner.goal_plan_required" { return false }
            return completion.key.index > epochStartIndex && EffectiveInvocation.resolve(operationID: completion.operationID, arguments: completion.arguments, manifest: manifest)?.row.kind != "inspect"
        }
        guard !earlierEffects else {
            throw Problem("A plan cannot be admitted retroactively after an effect attempt. Its factual partial outcomes are retained; start a new user goal to revise the work.")
        }
        let effects = Set(plan.steps.filter { $0.kind == .effect }.map(\.id))
        let stateEffects = Set(plan.steps.filter { $0.kind == .effect && $0.proof != .receipt }.map(\.id))
        for (stepIndex, step) in plan.steps.enumerated() {
            if step.kind == .answer {
                guard step.operationID == nil, step.arguments == nil, (step.resultChecks ?? []).isEmpty,
                      (step.verifies ?? []).isEmpty, (step.grounding ?? []).isEmpty, (step.bindings ?? []).isEmpty, step.proof == nil else {
                    throw Problem("Answer step \(step.id) cannot claim engine state or an operation.")
                }
                continue
            }
            guard let operationID = step.operationID, let row = manifest.row(id: operationID), row.isImplemented || row.availability.state == "host-only" else {
                throw Problem("Step \(step.id) needs an implemented operation in this run's immutable scope.")
            }
            let bindings = step.bindings ?? []
            let boundNames = Set(bindings.map(\.argument))
            guard boundNames.count == bindings.count,
                  bindings.allSatisfy({ binding in
                      JSONPointer.isValid(binding.pointer) && plan.steps.prefix(stepIndex).contains { $0.id == binding.fromStep && $0.kind != .answer }
                  }) else { throw Problem("Step \(step.id) needs unique typed target bindings from earlier planned steps; cycles/future references are refused.") }
            guard let arguments = step.arguments?.objectValue,
                  Set(arguments.keys).isSubset(of: Set(row.arguments.map(\.name))),
                  row.arguments.filter(\.required).allSatisfy({ arguments[$0.name] != nil || (operationID != "capability.registry.run" && boundNames.contains($0.name)) }) else {
                throw Problem("Step \(step.id) needs an argument object with known names and required fields. The engine still validates the actual invocation.")
            }
            guard let resolved = EffectiveInvocation.resolve(operationID: operationID, arguments: step.arguments ?? .null, manifest: manifest),
                  (resolved.row.isImplemented || resolved.row.availability.state == "host-only"), let resolvedArguments = resolved.arguments.objectValue,
                  Set(resolvedArguments.keys).isSubset(of: Set(resolved.row.arguments.map(\.name))),
                  resolved.row.arguments.filter(\.required).allSatisfy({ resolvedArguments[$0.name] != nil || boundNames.contains($0.name) }) else {
                throw Problem("Step \(step.id) needs a concrete implemented inner operation; nested or unresolved wrappers cannot prove a goal.")
            }
            guard bindings.allSatisfy({ binding in
                resolvedArguments[binding.argument] == nil && resolved.row.arguments.contains {
                    $0.name == binding.argument && TargetFacts.isIdentifierShape(type: $0.type, of: $0.of)
                }
            }) else { throw Problem("Step \(step.id) bindings may fill only omitted typed identifier/ID-array arguments, never text, SQL, resources or arbitrary JSON.") }
            guard (step.kind != .effect) == (resolved.row.kind == "inspect") else {
                throw Problem("Step \(step.id) cannot use a read as an effect or an action as verification.")
            }
            let checks = step.resultChecks ?? []
            let verifies = step.verifies ?? []
            let receipt = step.kind == .effect && step.proof == .receipt
            guard step.kind == .effect || step.proof == nil,
                  !receipt || ["file_overwrite", "host_mediated"].contains(resolved.row.effect) || acknowledgementIDs.contains(resolved.row.id),
                  (step.kind != .effect || receipt) ? !checks.isEmpty : checks.isEmpty && verifies.isEmpty,
                  step.kind == .verification || verifies.isEmpty,
                  Set(verifies).count == verifies.count, Set(verifies).isSubset(of: effects),
                  checks.allSatisfy({ $0.pointer.utf8.count <= 512 && JSONPointer.isValid($0.pointer) }),
                  !receipt || checks.allSatisfy({ Self.hasReceiptValue($0.equals) }) else {
                throw Problem("Step \(step.id) needs literal result checks and valid effect references.")
            }
            let grounding = step.grounding ?? []
            guard Set(grounding.map(\.argument)).count == grounding.count else {
                throw Problem("Step \(step.id) repeats a target fact.")
            }
            var groundedPaths: [String] = []
            for fact in grounding {
                let path = fact.argument.hasPrefix("/") ? fact.argument : "/" + JSONPointer.escape(fact.argument)
                guard let target = JSONPointer.value(at: path, in: resolved.arguments),
                      let key = OperationKey(string: fact.operationKey), key.runID == runID,
                      let completion = completions.last(where: { $0.key == key }),
                      EffectiveInvocation.resolve(operationID: completion.operationID, arguments: completion.arguments, manifest: manifest)?.row.kind == "inspect",
                      case .success(let inspectedRevision, let result, _) = completion.outcome,
                      inspectedRevision == revision,
                      JSONPointer.value(at: fact.pointer, in: result) == target else {
                    throw Problem("Step \(step.id) target \(fact.argument) needs its literal value from an actual current-revision inspection.")
                }
                groundedPaths.append(path)
            }
            for parameter in resolved.row.arguments {
                guard let value = resolvedArguments[parameter.name] else { continue }
                for path in TargetFacts.identifierPaths(type: parameter.type, of: parameter.of, value: value,
                    path: "/" + JSONPointer.escape(parameter.name)) {
                    guard groundedPaths.contains(where: { path == $0 || path.hasPrefix($0 + "/") }) else {
                        throw Problem("Step \(step.id) target \(path) needs a literal ID fact, individually or as an inspected ID array; names and guessed UUIDs cannot ground it.")
                    }
                }
            }
        }
        for effect in stateEffects where !plan.steps.contains(where: { $0.kind == .verification && ($0.verifies ?? []).contains(effect) }) {
            throw Problem("Effect step \(effect) needs a later current-state verification step.")
        }
        return Self(draft: plan, runID: runID, goalEpoch: goalEpoch, admittedAfterIndex: afterIndex,
                    manifest: manifest)
    }

    func report(witnessJSON: String?, completions: [AgentToolCompletion], finalRevision: UInt64,
                hasModelAnswer: Bool, jobs: [JobRecord] = [], trustedKeys: Set<OperationKey> = []) -> GoalEvidenceReport {
        guard let witnessJSON, witnessJSON.utf8.count <= Self.byteLimit,
              let witnesses = try? JSONDecoder().decode([GoalWitness].self, from: Data(witnessJSON.utf8)),
              witnesses.count <= 8, Set(witnesses.map(\.stepID)).count == witnesses.count,
              Set(witnesses.map(\.stepID)).isSubset(of: Set(draft.steps.map(\.id))) else {
            return GoalEvidenceReport(verifiedStepIDs: [], modelAuthoredAnswerStepIDs: [],
                                      unresolved: ["Supply at most eight unique plan-step witnesses as witnesses_json."])
        }
        var verified: [String] = [], answers: [String] = [], unresolved: [String] = []
        var matches: [String: AgentToolCompletion] = [:]
        var inspectionRevisions: [String: UInt64] = [:]
        var receipts: [String] = [], acknowledgements: [String] = [], completedJobs: [String] = []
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
                  key.index > admittedAfterIndex, step.kind != .effect || !trustedKeys.contains(key),
                  let completion = completions.last(where: { $0.key == key }),
                  completion.operationID == step.operationID,
                  let operationID = step.operationID, let template = step.arguments,
                  let planned = EffectiveInvocation.resolve(operationID: operationID, arguments: template, manifest: manifest),
                  var expectedInner = planned.arguments.objectValue else {
                unresolved.append("\(step.id): operation, arguments or run-local key do not match"); continue
            }
            var bindingsValid = true
            for binding in step.bindings ?? [] {
                guard let source = matches[binding.fromStep], source.key.index < completion.key.index,
                      let result = Self.successResult(source, jobs: jobs),
                      let value = JSONPointer.value(at: binding.pointer, in: result),
                      let parameter = planned.row.arguments.first(where: { $0.name == binding.argument }),
                      TargetFacts.isIdentifierValue(value, type: parameter.type, of: parameter.of) else {
                    bindingsValid = false; break
                }
                if let sourceStep = draft.steps.first(where: { $0.id == binding.fromStep }), sourceStep.kind == .inspection {
                    let consumingRevision = completion.expectedRevision ?? completion.outcome.revision
                    guard source.outcome.revision == consumingRevision else { bindingsValid = false; break }
                }
                expectedInner[binding.argument] = value
            }
            var expected = template.objectValue ?? [:]
            if operationID == "capability.registry.run" { expected["arguments"] = .object(expectedInner) }
            else { expected = expectedInner }
            guard bindingsValid, let actual = completion.arguments.objectValue,
                  (step.kind == .effect ? expected == actual : expected.allSatisfy({ actual[$0.key] == $0.value })) else {
                unresolved.append("\(step.id): operation, arguments or run-local key do not match"); continue
            }
            if step.kind == .effect {
                let succeeded: Bool
                switch completion.outcome {
                case .success, .unchanged: succeeded = true
                case .jobStarted: succeeded = Self.successResult(completion, jobs: jobs) != nil
                default: succeeded = false
                }
                let receiptResult = Self.successResult(completion, jobs: jobs)
                let checkedReceipt = step.proof != .receipt || receiptResult.map { result in
                    (step.resultChecks ?? []).allSatisfy { JSONPointer.value(at: $0.pointer, in: result) == $0.equals }
                } == true
                if succeeded && checkedReceipt {
                    matches[step.id] = completion; verified.append(step.id)
                    if step.proof == .receipt {
                        if Self.acknowledgementIDs.contains(planned.row.id) { acknowledgements.append(step.id) }
                        else { receipts.append(step.id) }
                    }
                    if case .jobStarted = completion.outcome { completedJobs.append(step.id) }
                } else { unresolved.append("\(step.id): actual effect/receipt remains unverified (\(completion.outcome.tag))") }
            } else if case .success(let revision, let result, _) = completion.outcome,
                      (step.kind == .inspection || revision == finalRevision),
                      (step.resultChecks ?? []).allSatisfy({ JSONPointer.value(at: $0.pointer, in: result) == $0.equals }) {
                matches[step.id] = completion; verified.append(step.id)
                if step.kind == .inspection { inspectionRevisions[step.id] = revision }
            } else {
                unresolved.append("\(step.id): current-revision literal result checks are unverified")
            }
        }
        let effectWitnesses = Set(draft.steps.filter { $0.kind == .effect }.compactMap { matches[$0.id]?.key })
        for completion in completions where completion.key.index > admittedAfterIndex && !trustedKeys.contains(completion.key)
            && EffectiveInvocation.resolve(operationID: completion.operationID, arguments: completion.arguments, manifest: manifest)?.row.kind != "inspect" {
            switch completion.outcome {
            case .success, .unchanged, .jobStarted:
                if !effectWitnesses.contains(completion.key) {
                    unresolved.append("An actual \(completion.operationID) effect has no matching planned effect witness.")
                }
            default: break
            }
        }
        for step in draft.steps where step.kind == .verification {
            for effect in step.verifies ?? [] {
                if let read = matches[step.id], let action = matches[effect], read.key.index > action.key.index { continue }
                unresolved.append("\(step.id): verification must follow the matching \(effect) effect")
            }
        }
        return GoalEvidenceReport(verifiedStepIDs: verified, modelAuthoredAnswerStepIDs: answers, unresolved: unresolved, inspectionRevisions: inspectionRevisions,
                                  receiptStepIDs: receipts, acknowledgementStepIDs: acknowledgements, completedJobStepIDs: completedJobs)
    }

    private static func hasReceiptValue(_ value: JSONValue) -> Bool {
        switch value {
        case .null: false
        case .string(let text): !text.isEmpty
        case .object(let object): !object.isEmpty
        case .array(let array): !array.isEmpty
        default: true
        }
    }
    private static func successResult(_ completion: AgentToolCompletion, jobs: [JobRecord]) -> JSONValue? {
        if case .success(_, let result, _) = completion.outcome { return result }
        if case .jobStarted(let id, _) = completion.outcome,
           let job = jobs.last(where: { $0.id == id && $0.idempotencyKey == completion.key.description }),
           job.state == .completed, let json = job.resultJson { return try? JSONValue.parse(json) }
        return nil
    }

    struct Problem: Error, LocalizedError { let message: String; init(_ message: String) { self.message = message }; var errorDescription: String? { message } }
}

/// RFC 6901 literal lookup only. No query, condition, coercion, tolerance, array
/// search or expression evaluation is accepted. Equality uses the actual JSON.
enum TargetFacts {
    /// All explicit identifier kinds in ValueType. Resource paths/URLs are checked
    /// by Rust policy/native file authorization, not an invented prior-file-read
    /// requirement (a new export destination need not exist). Nested JSON payload
    /// schemas remain the engine's responsibility, never a second schema language.
    static let identifierTypes: Set<String> = ["layer_id", "feature_id", "node_id", "preset_id"]
    static func isIdentifierShape(type: String, of: JSONValue?) -> Bool {
        if identifierTypes.contains(type) { return true }
        guard type == "array", let elementType = of?["type"]?.stringValue else { return false }
        return isIdentifierShape(type: elementType, of: of?["of"])
    }
    static func isIdentifierValue(_ value: JSONValue, type: String, of: JSONValue?) -> Bool {
        if type == "feature_id" { if case .integer = value { return true }; return false }
        if identifierTypes.contains(type) { return value.stringValue != nil }
        guard type == "array", let values = value.arrayValue, let elementType = of?["type"]?.stringValue else { return false }
        return values.allSatisfy { isIdentifierValue($0, type: elementType, of: of?["of"]) }
    }
    static func identifierPaths(type: String, of: JSONValue?, value: JSONValue, path: String) -> [String] {
        if identifierTypes.contains(type) { return value == .null ? [] : [path] }
        guard type == "array", let values = value.arrayValue, let element = of,
              let elementType = element["type"]?.stringValue else { return [] }
        return values.enumerated().flatMap { index, value in
            identifierPaths(type: elementType, of: element["of"], value: value, path: path + "/" + String(index))
        }
    }
}

enum JSONPointer {
    static func escape(_ token: String) -> String { token.replacingOccurrences(of: "~", with: "~0").replacingOccurrences(of: "/", with: "~1") }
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

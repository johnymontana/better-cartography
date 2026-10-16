// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// A factual guard for an unplanned observation response, not a goal plan or a
/// proof of answer correctness/user-intent coverage. Effects use BoundGoalPlan.
enum ReadAnswerCompletion {
    /// Shared factual classification only. Callers still establish the run,
    /// epoch, current revision and absence of unsettled work separately.
    static func successfulSubstantiveInspection(_ completion: AgentToolCompletion,
                                               manifest: CapabilityManifest) -> CapabilityRow? {
        guard let effective = EffectiveInvocation.resolve(operationID: completion.operationID, arguments: completion.arguments, manifest: manifest),
              effective.row.kind == "inspect", effective.row.effect == "inspect",
              !["capability.registry.list", "capability.registry.describe"].contains(effective.row.id),
              case .success = completion.outcome else { return nil }
        return effective.row
    }

    static func problem(runID: UUID, epochStartIndex: Int, snapshot: AgentRunMonitor.Snapshot, manifest: CapabilityManifest,
                        revision: UInt64, hasAnswer: Bool) -> String? {
        guard hasAnswer else { return "A current read needs an actual generated answer before completion." }
        guard (!snapshot.stopped || snapshot.haltKind == .closed), snapshot.pending == nil,
              snapshot.inFlight.isEmpty, snapshot.pendingJobIDs.isEmpty, snapshot.reconcilingJobIDs.isEmpty,
              snapshot.unresolvedValidation.isEmpty, snapshot.unresolvedFailures.isEmpty,
              snapshot.jobs.allSatisfy({ $0.state == .completed }) else {
            return "The run has stopped, unsuccessful results or unsettled work; an observation answer cannot close it."
        }
        let actual = snapshot.completions.filter { $0.key.runID == runID && $0.key.index > epochStartIndex && !snapshot.trustedKeys.contains($0.key) }
        guard actual.allSatisfy({
            EffectiveInvocation.resolve(operationID: $0.operationID, arguments: $0.arguments, manifest: manifest)?.row.kind == "inspect"
        }) else { return "An action was attempted; an observation answer cannot complete requested effects. Use the effect plan and verification path." }
        let latest = Dictionary(grouping: actual, by: \.key).values.compactMap(\.last)
        guard latest.allSatisfy({ if case .success = $0.outcome { true } else { false } }) else {
            return "An inspection has no successful settled result; an observation answer cannot close it."
        }
        let read = latest.contains { completion in
            guard successfulSubstantiveInspection(completion, manifest: manifest) != nil,
                  case .success(let inspected, _, _) = completion.outcome else { return false }
            return inspected == revision
        }
        return read ? nil : "No substantive current-revision read from this user goal is available. A schema description or earlier read is insufficient."
    }
}

/// A bounded model interpretation of this goal, not a semantic proof of the user's
/// intent and never permission. Only the runner binds it to a live run/goal epoch.
struct GoalPlanDraft: Codable, Sendable, Equatable {
    let version: Int
    let steps: [GoalStep]

    func json() throws -> JSONValue {
        try JSONValue.parse(String(decoding: JSONEncoder().encode(self), as: UTF8.self))
    }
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
    let epochStartIndex: Int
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
        let normalized = try GoalPlanNormalization.normalize(json, runID: runID, manifest: manifest,
            completions: completions, epochStartIndex: epochStartIndex, revision: revision, trustedKeys: trustedKeys)
        let plan = try decodePlan(normalized, manifest: manifest)
        guard plan.version == 1, (1...8).contains(plan.steps.count) else {
            throw Problem("Use goal plan version 1 with one to eight steps.", code: "goal_plan.version_or_count")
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
                throw Problem("Use an implemented operation from this run's immutable manifest.", code: "goal_plan.operation_unavailable", stepID: step.id, field: "operation_id")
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
                throw Problem("A read is inspection or verification; an action is an effect. The actual manifest row is \(resolved.row.kind).", code: "goal_plan.operation_kind", stepID: step.id, field: "kind")
            }
            let checks = step.resultChecks ?? []
            let verifies = step.verifies ?? []
            let receipt = step.kind == .effect && step.proof == .receipt
            let requiresChecks = step.kind == .verification || receipt
            let permitsChecks = step.kind == .inspection || requiresChecks
            guard checks.allSatisfy({ $0.pointer.utf8.count <= 512 && JSONPointer.isValid($0.pointer) }) else {
                throw Problem("Use a literal RFC6901 pointer: empty for root, /0/name for an array row. Dot paths and queries are not supported.", code: "goal_plan.result_pointer", stepID: step.id, field: "result_checks.pointer")
            }
            guard step.kind == .effect || step.proof == nil,
                  !receipt || ["file_overwrite", "host_mediated"].contains(resolved.row.effect) || acknowledgementIDs.contains(resolved.row.id),
                  !requiresChecks || !checks.isEmpty, permitsChecks || checks.isEmpty,
                  step.kind == .verification || verifies.isEmpty,
                  Set(verifies).count == verifies.count, Set(verifies).isSubset(of: effects),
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
                      let key = OperationKey(string: fact.operationKey), key.runID == runID, key.index > epochStartIndex,
                      let completion = completions.last(where: { $0.key == key }),
                      EffectiveInvocation.resolve(operationID: completion.operationID, arguments: completion.arguments, manifest: manifest)?.row.kind == "inspect",
                      case .success(let inspectedRevision, let result, _) = completion.outcome,
                      inspectedRevision == revision,
                      JSONPointer.value(at: fact.pointer, in: result) == target else {
                    throw Problem("Target needs its literal value from an actual current-revision inspection after this user goal epoch began.", code: "goal_plan.target_grounding", stepID: step.id, field: fact.argument)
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
        return Self(draft: plan, runID: runID, goalEpoch: goalEpoch, epochStartIndex: epochStartIndex, admittedAfterIndex: afterIndex,
                    manifest: manifest)
    }

    /// Mechanical name resolution only: no invented argument, identifier, check
    /// or semantic intent. Canonical frozen data is recorded separately from the
    /// model's original tool payload, which remains in its actual transcript.
    static func decodePlan(_ json: String, manifest: CapabilityManifest) throws -> GoalPlanDraft {
        guard json.utf8.count <= byteLimit else { throw Problem("The goal plan exceeds 12 KiB.", code: "goal_plan.size") }
        let raw: GoalPlanDraft
        do { raw = try JSONDecoder().decode(GoalPlanDraft.self, from: Data(json.utf8)) }
        catch DecodingError.keyNotFound(let key, let context) {
            throw Problem("Required plan field is missing.", code: "goal_plan.missing_field",
                          field: diagnosticPath(context.codingPath + [key]))
        } catch DecodingError.typeMismatch(_, let context) {
            throw Problem("Use the structured plan field's declared JSON type; do not put the plan or arguments in a JSON string.", code: "goal_plan.field_type", field: diagnosticPath(context.codingPath))
        } catch DecodingError.valueNotFound(_, let context) {
            throw Problem("Required plan field cannot be null.", code: "goal_plan.missing_value", field: diagnosticPath(context.codingPath))
        } catch DecodingError.dataCorrupted(let context) where !context.codingPath.isEmpty {
            throw Problem("Use a declared plan field value, including the documented kind/proof choices.", code: "goal_plan.field_value", field: diagnosticPath(context.codingPath))
        } catch {
            throw Problem("Use a structured version-1 goal_plan object with literal JSON arguments and values.", code: "goal_plan.invalid_json")
        }
        let steps = try raw.steps.enumerated().map { index, step -> GoalStep in
            if let arguments = step.arguments, arguments.objectValue == nil {
                throw Problem("Plan arguments must be a literal JSON object, not JSON text or another value.", code: "goal_plan.field_type", stepID: step.id, field: "/steps/\(index)/arguments")
            }
            guard let name = step.operationID else { return step }
            let matches = manifest.rows.filter { $0.id == name || $0.toolName == name }
            guard matches.count == 1, let id = matches.first?.id else {
                throw Problem("Operation must be an exact unambiguous ID or tool name in this run's immutable manifest.",
                              code: "goal_plan.unknown_operation", stepID: step.id, field: "operation_id")
            }
            return GoalStep(id: step.id, description: step.description, kind: step.kind, operationID: id,
                            arguments: step.arguments, resultChecks: step.resultChecks, verifies: step.verifies,
                            grounding: step.grounding, bindings: step.bindings, proof: step.proof)
        }
        return GoalPlanDraft(version: raw.version, steps: steps)
    }

    private static func diagnosticPath(_ keys: [any CodingKey]) -> String {
        String(keys.map { "/" + JSONPointer.escape($0.intValue.map(String.init) ?? $0.stringValue) }.joined().prefix(512))
    }

    /// Reject noncanonical plan transport before freezing it. The actual tool's
    /// existing normalizer/schema supplies the comparison; the plan is never
    /// silently rewritten. Omitted bound identifiers are filled by later factual
    /// provenance, so only those declared argument names are excluded here.
    func requireCanonicalArguments(catalog: ToolCatalog) throws {
        for step in draft.steps where step.kind != .answer {
            guard let id = step.operationID, let arguments = step.arguments?.objectValue,
                  let row = manifest.row(id: id), let tool = catalog.tool(named: row.toolName) else {
                throw Problem("The frozen operation's actual normalization schema is unavailable.", code: "goal_plan.normalization_unavailable", stepID: step.id)
            }
            let normalized: JSONValue
            switch ArgumentNormalizer.normalize(JSONValue.object(arguments).jsonText, bridged: tool.bridged) {
            case .invalid(let problems):
                throw Problem("Plan arguments are not literal engine JSON: " + String((problems.first?.message ?? "invalid transport").prefix(256)),
                    code: "goal_plan.noncanonical_arguments", stepID: step.id, field: problems.first?.path)
            case .arguments(let json):
                guard let parsed = try? JSONValue.parse(json) else { throw Problem("The actual normalizer did not return literal JSON.", code: "goal_plan.normalization_unavailable", stepID: step.id) }
                normalized = parsed
            }
            let bound = id == "capability.registry.run" ? Set<String>() : Set((step.bindings ?? []).map(\.argument))
            let expected = normalized.objectValue ?? [:]
            let names = Set(arguments.keys).union(expected.keys).subtracting(bound).sorted()
            if let name = names.first(where: { arguments[$0] != expected[$0] }) {
                let original = arguments[name].map { String($0.jsonText.prefix(128)) } ?? "<omitted>"
                let required = expected[name].map { String($0.jsonText.prefix(128)) } ?? "<omitted>"
                throw Problem("Noncanonical plan argument: original \(original); required engine literal \(required). Submit the required literal form before admission; no value was rewritten or invoked. Values shown are bounded to128 characters.",
                    code: "goal_plan.noncanonical_arguments", stepID: step.id, field: "/" + JSONPointer.escape(name))
            }
        }
    }

    /// Shared literal resolver for pre-effect admission and terminal evidence.
    /// Sources are actual earlier completions selected by the runner/report, never
    /// model-provided values. This resolves provenance; it cannot execute a call.
    func arguments(for step: GoalStep, sources: [String: AgentToolCompletion],
                   before key: OperationKey, revision: UInt64?, jobs: [JobRecord]) -> JSONValue? {
        guard let operationID = step.operationID, let template = step.arguments,
              let planned = EffectiveInvocation.resolve(operationID: operationID, arguments: template, manifest: manifest),
              var expectedInner = planned.arguments.objectValue else { return nil }
        for binding in step.bindings ?? [] {
            guard let source = sources[binding.fromStep], source.key.runID == runID,
                  source.key.index > epochStartIndex, source.key.index < key.index,
                  let result = Self.successResult(source, jobs: jobs),
                  let value = JSONPointer.value(at: binding.pointer, in: result),
                  let parameter = planned.row.arguments.first(where: { $0.name == binding.argument }),
                  TargetFacts.isIdentifierValue(value, type: parameter.type, of: parameter.of) else { return nil }
            if draft.steps.first(where: { $0.id == binding.fromStep })?.kind == .inspection,
               source.outcome.revision != revision { return nil }
            expectedInner[binding.argument] = value
        }
        if operationID == "capability.registry.run" {
            guard var expected = template.objectValue else { return nil }
            expected["arguments"] = .object(expectedInner)
            return .object(expected)
        }
        return .object(expectedInner)
    }

    func report(witnessJSON: String?, completions: [AgentToolCompletion], finalRevision: UInt64,
                hasModelAnswer: Bool, effectAdmissions: [String: OperationKey],
                jobs: [JobRecord] = [], trustedKeys: Set<OperationKey> = []) -> GoalEvidenceReport {
        guard let witnessJSON, witnessJSON.utf8.count <= Self.byteLimit,
              let witnesses = try? JSONDecoder().decode([GoalWitness].self, from: Data(witnessJSON.utf8)),
              witnesses.count <= 8, Set(witnesses.map(\.stepID)).count == witnesses.count,
              Set(witnesses.map(\.stepID)).isSubset(of: Set(draft.steps.map(\.id))) else {
            return GoalEvidenceReport(verifiedStepIDs: [], modelAuthoredAnswerStepIDs: [],
                                      unresolved: ["Supply at most eight unique structured plan-step witnesses."])
        }
        var verified: [String] = [], answers: [String] = [], unresolved: [String] = []
        let assignedKeys = draft.steps.filter { $0.kind == .effect }.compactMap { effectAdmissions[$0.id] }
        guard Set(assignedKeys).count == assignedKeys.count else {
            return GoalEvidenceReport(verifiedStepIDs: [], modelAuthoredAnswerStepIDs: [],
                                      unresolved: ["Each planned effect occurrence needs its own actual admitted operation key."])
        }
        var matches: [String: AgentToolCompletion] = [:]
        let hasEffects = draft.steps.contains { $0.kind == .effect }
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
                  key.index > (step.kind == .inspection ? epochStartIndex : admittedAfterIndex),
                  step.kind != .effect || !trustedKeys.contains(key),
                  step.kind != .effect || effectAdmissions[step.id] == key,
                  let completion = completions.last(where: { $0.key == key }),
                  completion.operationID == step.operationID,
                  let operationID = step.operationID, let template = step.arguments,
                  let planned = EffectiveInvocation.resolve(operationID: operationID, arguments: template, manifest: manifest),
                  let expected = arguments(for: step, sources: matches, before: key,
                      revision: completion.expectedRevision ?? completion.outcome.revision, jobs: jobs)?.objectValue else {
                unresolved.append("\(step.id): operation, arguments or run-local key do not match"); continue
            }
            guard let actual = completion.arguments.objectValue,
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
                      (step.kind == .inspection && hasEffects || revision == finalRevision),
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
    static func successResult(_ completion: AgentToolCompletion, jobs: [JobRecord]) -> JSONValue? {
        if case .success(_, let result, _) = completion.outcome { return result }
        if case .jobStarted(let id, _) = completion.outcome,
           let job = jobs.last(where: { $0.id == id && $0.idempotencyKey == completion.key.description }),
           job.state == .completed, let json = job.resultJson { return try? JSONValue.parse(json) }
        return nil
    }

    struct Problem: Error, LocalizedError {
        let message: String
        let code: String
        let stepID: String?
        let field: String?
        init(_ message: String, code: String = "goal_plan.invalid", stepID: String? = nil, field: String? = nil) {
            self.message = String(message.prefix(1_024)); self.code = code
            self.stepID = stepID.map { String($0.prefix(64)) }; self.field = field.map { String($0.prefix(512)) }
        }
        var diagnostic: JSONValue {
            var object: [String: JSONValue] = ["code": .string(code), "message": .string(message)]
            if let stepID { object["step_id"] = .string(stepID) }
            if let field { object["field"] = .string(field) }
            return .object(object)
        }
        var errorDescription: String? { diagnostic.jsonText }
    }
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

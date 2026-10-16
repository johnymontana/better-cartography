// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Compact presentation of the existing plan, not an intent interpreter. Only
/// omitted mechanical metadata/provenance is expanded; literal arguments,
/// checks, bindings and explicitly supplied legacy fields are never repaired.
enum GoalPlanNormalization {
    private static let stepFields: Set<String> = ["id", "description", "kind", "operation_id", "arguments",
        "result_checks", "verifies", "grounding", "bindings", "proof"]

    static func validateTransport(_ value: JSONValue) throws {
        let root = try object(value, fields: ["version", "steps"], path: "")
        if let version = root["version"], case .integer = version {} else if root["version"] != nil {
            throw problem("Use an integer version when supplied.", path: "/version")
        }
        guard let steps = root["steps"]?.arrayValue, (1...8).contains(steps.count) else {
            throw problem("Supply one to eight structured steps.", path: "/steps")
        }
        for (index, value) in steps.enumerated() {
            let path = "/steps/\(index)"
            let step = try object(value, fields: stepFields, path: path)
            for field in ["id", "description", "kind"] where step[field] != nil {
                guard step[field]?.stringValue != nil else { throw problem("Supplied metadata must be a string, never null.", path: path + "/" + field) }
            }
            for field in ["operation_id", "proof"] {
                if let value = step[field], value != .null, value.stringValue == nil {
                    throw problem("Optional metadata must be a string or null.", path: path + "/" + field)
                }
            }
            if let arguments = step["arguments"], arguments.objectValue == nil,
               !(arguments == .null && step["kind"] == .string("answer")) {
                throw problem("Arguments must be a literal object; only an answer may omit them or use null.", path: path + "/arguments")
            }
            if let verifies = step["verifies"], verifies != .null {
                guard let values = verifies.arrayValue, values.allSatisfy({ $0.stringValue != nil }) else {
                    throw problem("verifies must be an array of step IDs.", path: path + "/verifies")
                }
            }
            if let checks = step["result_checks"], checks != .null {
                for (checkIndex, value) in try array(checks, path: path + "/result_checks").enumerated() {
                    let checkPath = path + "/result_checks/\(checkIndex)"
                    let check = try object(value, fields: ["pointer", "equals"], path: checkPath)
                    try strings(check, required: ["pointer"], path: checkPath)
                    guard check["equals"] != nil else { throw GoalLiteralDecodingProblem.missingEquals }
                }
            }
            for (field, keys) in [("grounding", ["argument", "operation_key", "pointer"]),
                                  ("bindings", ["argument", "from_step", "pointer"])] {
                if let values = step[field], values != .null {
                    for (factIndex, value) in try array(values, path: path + "/" + field).enumerated() {
                        let factPath = path + "/" + field + "/\(factIndex)"
                        let fact = try object(value, fields: Set(keys), path: factPath)
                        try strings(fact, required: keys, path: factPath)
                    }
                }
            }
        }
    }

    static func normalize(_ json: String, runID: UUID, manifest: CapabilityManifest,
                          completions: [AgentToolCompletion], epochStartIndex: Int, revision: UInt64,
                          trustedKeys: Set<OperationKey>) throws -> String {
        guard json.utf8.count <= BoundGoalPlan.byteLimit else {
            throw BoundGoalPlan.Problem("The goal plan exceeds 12 KiB.", code: "goal_plan.size")
        }
        let value: JSONValue
        do { value = try JSONValue.parse(json) }
        catch { throw BoundGoalPlan.Problem("Use a structured goal_plan object.", code: "goal_plan.invalid_json") }
        try validateTransport(value)
        var root = value.objectValue ?? [:]
        if root["version"] == nil { root["version"] = .integer(1) }
        let reads = eligibleReads(completions, runID: runID, manifest: manifest,
            epochStartIndex: epochStartIndex, revision: revision, trustedKeys: trustedKeys)
        var steps: [JSONValue] = []
        var targetCount = 0
        for (index, value) in (root["steps"]?.arrayValue ?? []).enumerated() {
            var step = value.objectValue ?? [:]
            if step["id"] == nil { step["id"] = .string(String(index + 1)) }
            let name = step["operation_id"]?.stringValue
            let matches = name.map { name in manifest.rows.filter { $0.id == name || $0.toolName == name } } ?? []
            if name != nil, matches.count != 1 {
                throw BoundGoalPlan.Problem("Operation must be an exact unambiguous ID or tool name in this run's immutable manifest.",
                    code: "goal_plan.unknown_operation", stepID: step["id"]?.stringValue, field: "operation_id")
            }
            if let row = matches.first {
                if step["description"] == nil { step["description"] = .string(row.id) }
                if let effective = EffectiveInvocation.resolve(operationID: row.id,
                    arguments: step["arguments"] ?? .null, manifest: manifest) {
                    if step["kind"] == nil {
                        let verifies = step["verifies"]?.arrayValue ?? []
                        step["kind"] = .string(effective.row.kind == "inspect" ? (verifies.isEmpty ? "inspection" : "verification") : "effect")
                    }
                    if step["grounding"] == nil {
                        let facts = try grounding(arguments: effective.arguments, row: effective.row, reads: reads)
                        if !facts.isEmpty { step["grounding"] = .array(facts) }
                    }
                }
            }
            targetCount += (step["grounding"]?.arrayValue?.count ?? 0) + (step["bindings"]?.arrayValue?.count ?? 0)
            guard targetCount <= 8 else { throw BoundGoalPlan.Problem("Use at most eight target facts.") }
            steps.append(.object(step))
        }
        root["steps"] = .array(steps)
        let expanded = JSONValue.object(root).jsonText
        guard expanded.utf8.count <= BoundGoalPlan.byteLimit else {
            throw BoundGoalPlan.Problem("The expanded goal plan exceeds 12 KiB.", code: "goal_plan.size")
        }
        return expanded
    }

    private static func eligibleReads(_ completions: [AgentToolCompletion], runID: UUID, manifest: CapabilityManifest,
                                      epochStartIndex: Int, revision: UInt64, trustedKeys: Set<OperationKey>) -> [AgentToolCompletion] {
        // Latest outcome for each key wins. A later failure cannot revive an
        // earlier successful delivery under that same key.
        let latest = Dictionary(grouping: completions, by: \.key).values.compactMap(\.last)
        return latest.filter { completion in
            guard completion.key.runID == runID, completion.key.index > epochStartIndex,
                  !trustedKeys.contains(completion.key),
                  let effective = EffectiveInvocation.resolve(operationID: completion.operationID, arguments: completion.arguments, manifest: manifest),
                  effective.row.kind == "inspect", effective.row.effect == "inspect",
                  !["capability.registry.list", "capability.registry.describe"].contains(effective.row.id),
                  case .success(let inspected, _, _) = completion.outcome else { return false }
            return inspected == revision
        }.sorted { $0.key.index > $1.key.index }
    }

    private static func grounding(arguments: JSONValue, row: CapabilityRow, reads: [AgentToolCompletion]) throws -> [JSONValue] {
        var facts: [JSONValue] = []
        for parameter in row.arguments where TargetFacts.isIdentifierShape(type: parameter.type, of: parameter.of) {
            guard let value = arguments[parameter.name],
                  TargetFacts.isIdentifierValue(value, type: parameter.type, of: parameter.of) else { continue }
            let rootPath = "/" + JSONPointer.escape(parameter.name)
            // Preserve an exact inspected ID array as one fact when available;
            // otherwise the existing identifier paths ground individual IDs.
            if let fact = try fact(value: value, argument: parameter.name, reads: reads) {
                facts.append(fact)
            } else {
                for path in TargetFacts.identifierPaths(type: parameter.type, of: parameter.of, value: value, path: rootPath) {
                    guard let identifier = JSONPointer.value(at: path, in: arguments),
                          let fact = try fact(value: identifier, argument: path, reads: reads) else { continue }
                    facts.append(fact)
                    guard facts.count <= 8 else { throw BoundGoalPlan.Problem("Use at most eight target facts.") }
                }
            }
        }
        return facts
    }

    private static func fact(value: JSONValue, argument: String, reads: [AgentToolCompletion]) throws -> JSONValue? {
        for read in reads {
            guard case .success(_, let result, _) = read.outcome else { continue }
            if let pointer = try pointer(to: value, in: result) {
                return .object(["argument": .string(argument), "operation_key": .string(read.key.description), "pointer": .string(pointer)])
            }
        }
        return nil
    }

    /// Literal equality search only. Sorted object keys and array order produce
    /// a stable RFC6901 pointer. The node budget covers every node of a 12 KiB
    /// reply even at minimal JSON encoding; depth/pointer bounds fail closed.
    private static func pointer(to target: JSONValue, in result: JSONValue) throws -> String? {
        var remaining = BoundGoalPlan.byteLimit
        func visit(_ value: JSONValue, path: String, depth: Int) throws -> String? {
            guard remaining > 0, depth <= 64, path.utf8.count <= 512 else {
                throw BoundGoalPlan.Problem("Inspection provenance exceeds bounded literal traversal; supply explicit grounding.", code: "goal_plan.target_provenance_limit")
            }
            remaining -= 1
            if value == target { return path }
            switch value {
            case .object(let object):
                for key in object.keys.sorted() {
                    if let value = object[key], let found = try visit(value, path: path + "/" + JSONPointer.escape(key), depth: depth + 1) { return found }
                }
            case .array(let array):
                for (index, value) in array.enumerated() {
                    if let found = try visit(value, path: path + "/" + String(index), depth: depth + 1) { return found }
                }
            default: break
            }
            return nil
        }
        return try visit(result, path: "", depth: 0)
    }

    private static func object(_ value: JSONValue, fields: Set<String>, path: String) throws -> [String: JSONValue] {
        guard let object = value.objectValue else { throw problem("Use a structured object.", path: path) }
        if let field = object.keys.sorted().first(where: { !fields.contains($0) }) {
            throw BoundGoalPlan.Problem("Unknown plan field is refused rather than discarded.", code: "goal_plan.unknown_field", field: path + "/" + JSONPointer.escape(field))
        }
        return object
    }

    private static func array(_ value: JSONValue, path: String) throws -> [JSONValue] {
        guard let values = value.arrayValue else { throw problem("Use a structured array, never null.", path: path) }
        return values
    }

    private static func strings(_ object: [String: JSONValue], required: [String], path: String) throws {
        for key in required where object[key]?.stringValue == nil {
            throw problem("Supply the required string field.", path: path + "/" + key)
        }
    }

    private static func problem(_ message: String, path: String) -> BoundGoalPlan.Problem {
        BoundGoalPlan.Problem(message, code: "goal_plan.field_type", field: path)
    }
}

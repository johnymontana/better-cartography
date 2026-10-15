// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// Structured model-authored data on the existing controls. GeneratedContent
/// leaves carry literal JSON arguments/check values, never an expression or an
/// instruction to execute. The runner validates and freezes its own Codable plan.
@Generable
public struct GoalPlanInput {
    @Guide(description: "The goal plan format version: 1", .range(1...1))
    public var version: Int
    @Guide(description: "Every requested action, actual inspection/verification and answer; at most eight steps", .count(1...8))
    public var steps: [GoalStepInput]
}

@Generable
public struct GoalStepInput {
    @Guide(description: "Unique short step ID, such as read, rename or answer")
    public var id: String
    @Guide(description: "The requested work this step represents")
    public var description: String
    @Guide(description: "inspection reads unknown facts; effect changes state; verification checks final values; answer is model-authored text", .anyOf(["effect", "inspection", "verification", "answer"]))
    public var kind: String
    @Guide(description: "Actual operation ID from inspect, e.g. layer.tree.list; an exact unambiguous tool name is also resolved through this run's manifest. Omit for answer.")
    public var operation_id: String?
    @Guide(description: "The literal argument JSON object, e.g. {} for layer.tree.list. Omit for answer. Do not write JSON inside a string or guess identifiers.")
    public var arguments: GeneratedContent?
    @Guide(description: "Literal RFC6901 checks on actual results, e.g. /0/name equals Diagnostic Rivers. Required for final verification and receipt proof; inspection may omit unknown expected values.", .maximumCount(8))
    public var result_checks: [GoalResultCheckInput]?
    @Guide(description: "Effect step IDs this final verification follows; omit for other kinds", .maximumCount(8))
    public var verifies: [String]?
    @Guide(description: "Literal typed IDs from actual current-run inspection result keys/pointers; inspection of tool schema is not inspection of map state", .maximumCount(8))
    public var grounding: [GoalTargetGroundingInput]?
    @Guide(description: "Only omitted typed IDs from an earlier planned actual creation/read result; no text, path or SQL substitution", .maximumCount(8))
    public var bindings: [GoalTargetBindingInput]?
    @Guide(description: "Effects default to state plus final verification. Only eligible native/file/acknowledgement effects can use receipt with literal result checks.", .anyOf(["state", "receipt"]))
    public var proof: String?
}

public struct GoalResultCheckInput: Generable {
    public var pointer: String
    public var equals: GeneratedContent

    public static var generationSchema: GenerationSchema {
        GenerationSchema(type: Self.self, properties: [
            .init(name: "pointer", description: "Literal RFC6901 result pointer: empty for root, /0/name for first array row's name. No dot paths or queries.", type: String.self),
            .init(name: "equals", description: "Expected literal JSON value, preserving its actual type. Never invent an unknown result.", type: GeneratedContent.self),
        ])
    }

    public init(_ content: GeneratedContent) throws {
        pointer = try content.value(String.self, forProperty: "pointer")
        // The generated required-value accessor treats a literal null as an
        // absent property. Presence in the public structure API keeps it exact.
        guard case .structure(let properties, _) = content.kind, let literal = properties["equals"] else {
            throw GoalLiteralDecodingProblem.missingEquals
        }
        equals = literal
    }

    public var generatedContent: GeneratedContent {
        GeneratedContent(properties: ["pointer": pointer, "equals": equals])
    }
}

enum GoalLiteralDecodingProblem: Error, LocalizedError {
    case missingEquals
    var errorDescription: String? { "Required literal property equals is omitted; explicit JSON null is a value." }
}

@Generable
public struct GoalTargetGroundingInput {
    @Guide(description: "Target identifier argument name or literal pointer into an ID array")
    public var argument: String
    @Guide(description: "The actual operation_key returned by a current-run map-state inspection, not the tool name or a schema inspection")
    public var operation_key: String
    @Guide(description: "Literal RFC6901 pointer to the inspected identifier or identifier array")
    public var pointer: String
}

@Generable
public struct GoalTargetBindingInput {
    @Guide(description: "Omitted target identifier or identifier-array argument name")
    public var argument: String
    @Guide(description: "Earlier planned inspection or creation step ID")
    public var from_step: String
    @Guide(description: "Literal RFC6901 pointer to that step's actual successful result identifier")
    public var pointer: String
}

@Generable
public struct GoalWitnessInput {
    @Guide(description: "The admitted plan step ID")
    public var step_id: String
    @Guide(description: "Actual current-run operation_key returned by this step's tool. Omit only for model-authored answer steps.")
    public var operation_key: String?
}

/// The SDK's GeneratedContent schema omits null from its recursive union even
/// though its literal representation can carry null. Extend only that union for
/// the actual callable control schema; never convert omitted fields to values.
enum GoalControlSchema {
    enum Problem: Error { case unsupportedLiteralSchema }

    static func includingLiteralNull(in schema: GenerationSchema) throws -> GenerationSchema {
        let actual = try JSONValue.parse(String(decoding: JSONEncoder().encode(schema), as: UTF8.self))
        let changed = try includingLiteralNull(in: actual)
        return try JSONDecoder().decode(GenerationSchema.self, from: Data(changed.jsonText.utf8))
    }

    static func includingLiteralNull(in schema: JSONValue) throws -> JSONValue {
        guard var root = schema.objectValue, var defs = root["$defs"]?.objectValue else {
            throw Problem.unsupportedLiteralSchema
        }
        let names = defs.filter { $0.value["title"] == .string("GeneratedContent") }.map(\.key)
        guard names.count == 1, let name = names.first, var literal = defs[name]?.objectValue,
              var choices = literal["anyOf"]?.arrayValue else { throw Problem.unsupportedLiteralSchema }
        let reference = JSONValue.object(["$ref": .string("#/$defs/" + name)])
        let expected: Set<JSONValue> = [
            .object(["type": .string("object"), "additionalProperties": reference]),
            .object(["type": .string("array"), "items": reference]),
            .object(["type": .string("boolean")]), .object(["type": .string("number")]),
            .object(["type": .string("string")]),
        ]
        let null = JSONValue.object(["type": .string("null")])
        guard Set(choices) == expected || Set(choices) == expected.union([null]),
              choices.count == Set(choices).count else { throw Problem.unsupportedLiteralSchema }
        if !choices.contains(null) { choices.append(null) }
        literal["anyOf"] = .array(choices); defs[name] = .object(literal)
        root["$defs"] = .object(defs)
        return .object(root)
    }
}

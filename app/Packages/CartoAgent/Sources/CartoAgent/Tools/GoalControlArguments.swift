// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// Structured model-authored data on the existing controls. GeneratedContent
/// leaves carry literal JSON arguments/check values, never an expression or an
/// instruction to execute. The runner validates and freezes its own Codable plan.
/// Present only the compact fields. Keep the actual object intact so legacy
/// metadata and unknown fields reach strict admission instead of disappearing in
/// an @Generable round trip. This transport does not infer facts or admit a plan.
public struct GoalPlanInput: Generable {
    private let original: GeneratedContent
    public static var generationSchema: GenerationSchema { CompactGoalPlanInput.generationSchema }

    public init(_ content: GeneratedContent) throws {
        try GoalPlanNormalization.validateTransport(JSONValue.parse(content.jsonString))
        original = content
    }

    public var generatedContent: GeneratedContent { original }
}

@Generable
private struct CompactGoalPlanInput {
    @Guide(description: "All requested edits and final verification,1–8 steps", .count(1...8))
    var steps: [GoalStepInput]
}

@Generable
public struct GoalStepInput {
    @Guide(description: "Exact operation ID or tool name")
    public var operation_id: String
    @Guide(description: "Exact literal argument object")
    public var arguments: GeneratedContent
    @Guide(description: "This read step's literal result checks; also used for receipt proof", .maximumCount(8))
    public var result_checks: [GoalResultCheckInput]?
    @Guide(description: "Read verification step only: edited step numbers, e.g.1", .maximumCount(8))
    public var verifies: [String]?
    @Guide(description: "Omitted typed IDs from an earlier planned result", .maximumCount(8))
    public var bindings: [GoalTargetBindingInput]?
    @Guide(description: "state:later verification(default); receipt:eligible actual receipt with checks", .anyOf(["state", "receipt"]))
    public var proof: String?
}

public struct GoalResultCheckInput: Generable {
    public var pointer: String
    public var equals: GeneratedContent

    public static var generationSchema: GenerationSchema {
        GenerationSchema(type: Self.self, properties: [
            .init(name: "pointer", description: "RFC6901 pointer: empty=root,/0/name=first name; no queries", type: String.self),
            .init(name: "equals", description: "Expected literal JSON value; null is a value", type: GeneratedContent.self),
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
    @Guide(description: "ID argument name or pointer into ID array")
    public var argument: String
    @Guide(description: "Actual current-run map-inspection key")
    public var operation_key: String
    @Guide(description: "RFC6901 pointer to inspected ID(s)")
    public var pointer: String
}

@Generable
public struct GoalTargetBindingInput {
    @Guide(description: "Omitted ID argument name")
    public var argument: String
    @Guide(description: "Earlier inspection/creation step ID")
    public var from_step: String
    @Guide(description: "RFC6901 pointer to actual result ID(s)")
    public var pointer: String
}

@Generable
public struct GoalWitnessInput {
    @Guide(description: "Admitted step ID")
    public var step_id: String
    @Guide(description: "Actual current-run tool key; omit only for answer")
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

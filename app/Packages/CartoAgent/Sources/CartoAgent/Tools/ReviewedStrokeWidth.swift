// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A single native Scope Width review, rechecked by the engine for this run.
/// The model supplies a proposal and a width. Only the host supplies its scope.
public struct ReviewedStrokeWidth: Sendable {
    let revision: UInt64
    let layer: String
    let points: Double
    private let patch: JSONValue

    public init(revision: UInt64, layer: String, rule: Int, pass: Int, points: Double, expression: String) {
        self.revision = revision
        self.layer = layer
        self.points = points
        patch = .object([
            "operation": .string("layer.style.set_patch"),
            "arguments": .object(["layer_id": .string(layer), "patch": .array([.object([
                "op": .string("replace"),
                "path": .string("/rules/\(rule)/symbol/layers/\(pass)/width"),
                "value": .object(["sql": .string(expression)])
            ])])])
        ])
    }

    /// Bind only the exact single-width intent. Leave any other call for the
    /// restriction below to refuse. Do this before logging or invoking the tool.
    func scopedArguments(_ json: String) -> String {
        let canonical = ProposalReplay.canonicalArguments(json)
        guard var payload = (try? JSONValue.parse(canonical))?.objectValue, let expected = Int64(exactly: revision),
              payload["base_revision"] == .integer(expected), (payload["alternative_steps"] ?? .null) == .null,
              let steps = payload["steps"]?.arrayValue, steps.count == 1,
              let step = steps.first?.objectValue, step.count == 2,
              step["operation"] == .string("style.simple.set"),
              let args = step["arguments"]?.objectValue, args.count == 2,
              args["layer_id"] == .string(layer), args["width"]?.doubleValue == points else { return canonical }
        payload["steps"] = .array([patch])
        return JSONValue.object(payload).jsonText
    }

    func permits(_ json: String, at current: UInt64) -> Bool {
        guard current == revision, let expected = Int64(exactly: revision),
              let payload = try? JSONValue.parse(json), payload["base_revision"] == .integer(expected),
              (payload["alternative_steps"] ?? .null) == .null, let steps = payload["steps"] else { return false }
        // Swift string equality normalizes Unicode. DuckDB name equality does not.
        return steps.jsonText.utf8.elementsEqual(JSONValue.array([patch]).jsonText.utf8)
    }
}

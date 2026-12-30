// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A host restriction for a deliberate Re-prepare. Compare validated proposal
/// steps, including all values and both treatments, before staging anything.
/// This cannot authorize an operation or bypass the engine's current checks.
public struct ProposalReplay: Sendable, Equatable {
    public let previousID: String
    public let steps: [JSONValue]
    public let alternative: [JSONValue]?

    public init(previousID: String, steps: [JSONValue], alternative: [JSONValue]?) {
        self.previousID = previousID
        self.steps = steps
        self.alternative = alternative
    }

    /// ChangeStep accepts either an object or its JSON text. Pass the
    /// canonical object to both the comparison and the engine so they cannot
    /// disagree about the meaning of a nested string.
    static func canonicalArguments(_ json: String) -> String {
        guard var payload = (try? JSONValue.parse(json))?.objectValue else { return json }
        for name in ["steps", "alternative_steps"] {
            guard let steps = payload[name]?.arrayValue else { continue }
            payload[name] = .array(steps.map { step in
                guard var row = step.objectValue, let text = row["arguments"]?.stringValue,
                      let args = try? JSONValue.parse(text), args.objectValue != nil else { return step }
                row["arguments"] = args
                return .object(row)
            })
        }
        return JSONValue.object(payload).jsonText
    }

    func matches(_ arguments: String, revision: UInt64) -> Bool {
        guard !previousID.isEmpty, !steps.isEmpty, let current = Int64(exactly: revision),
              let payload = try? JSONValue.parse(arguments),
              let id = payload["operation_id"]?.stringValue, !id.isEmpty, id != previousID,
              payload["base_revision"] == .integer(current),
              payload["steps"] == .array(steps) else { return false }
        return (payload["alternative_steps"] ?? .null) == (alternative.map(JSONValue.array) ?? .null)
    }
}

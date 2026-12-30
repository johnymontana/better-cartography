// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation

extension AgentProposalRecord {
    /// Copy the engine's exact validated step arguments. Do not try to
    /// reconstruct commands from the preview table, its units or its row cap.
    var replay: ProposalReplay? {
        func encode(_ steps: [Step]) -> [JSONValue]? {
            let rows = steps.compactMap { step -> JSONValue? in
                guard let arguments = step.arguments, arguments.objectValue != nil else { return nil }
                return .object(["operation": .string(step.operation), "arguments": arguments])
            }
            return rows.count == steps.count && !rows.isEmpty ? rows : nil
        }
        guard let primary = encode(steps) else { return nil }
        let secondary = alternativeSteps.flatMap(encode)
        guard secondary != nil || alternativeSteps == nil else { return nil }
        return ProposalReplay(previousID: operationID, steps: primary, alternative: secondary)
    }
}

/// These explanations grant no edit authority. The actual proposal is staged
/// on a fresh engine snapshot, and still requires a new review before Apply.
struct ProposalRefreshReview: Equatable {
    let id = UUID()
    let proposal: String
    let revision: UInt64
    let summary: String
    let requiresDecision: Bool

    init(status: AgentProposalStatus, engine: Engine) {
        let record = status.record
        proposal = record.operationID
        revision = status.currentRevision
        let rows = record.steps.compactMap { step -> (original: Double, target: Double, current: Double)? in
            guard step.operation == "style.simple.set", let id = step.layerID,
                  let args = step.arguments?.objectValue, Set(args.keys) == ["layer_id", "width"],
                  args["layer_id"]?.stringValue == id, let target = args["width"]?.doubleValue,
                  let current = try? JSONValue.parse(engine.getStyle(layerId: id)),
                  let after = step.after,
                  let result = Self.widths(before: step.before, after: after, current: current),
                  result.target == target else { return nil }
            return result
        }
        guard !rows.isEmpty, rows.count == record.allSteps.count, rows.count == record.targets.count else {
            summary = "The map changed. Check the original targets before requesting another preview."
            requiresDecision = true
            return
        }
        let conflicts = rows.filter { $0.original != $0.current }
        requiresDecision = !conflicts.isEmpty
        if let changed = conflicts.first {
            summary = "Stroke width changed from \(changed.original) pt to \(changed.current) pt. Review \(changed.target) pt against your edit?"
        } else if rows.count == 1, let row = rows.first {
            summary = "The width is still \(row.current) pt. Preview \(row.target) pt with the current ink and label placement."
        } else {
            summary = "The widths on \(rows.count) layers are unchanged. Preview the original widths with the current ink and label placement."
        }
    }

    /// Identify the actual changed stroke in the original style. A different
    /// structure or expression falls back to explicit review.
    private static func widths(before: JSONValue, after: JSONValue, current: JSONValue)
        -> (original: Double, target: Double, current: Double)? {
        func layers(_ json: JSONValue) -> [JSONValue]? {
            json["rules"]?.arrayValue?.first?["symbol"]?["layers"]?.arrayValue
        }
        func width(_ value: JSONValue) -> Double? {
            value["width"]?.doubleValue ?? value["width"]?["constant"]?.doubleValue ??
                value["width"]?["constant"]?["value"]?.doubleValue
        }
        guard let original = layers(before), let proposed = layers(after), let now = layers(current),
              original.count == proposed.count, original.count == now.count,
              let index = original.firstIndex(where: { $0["type"]?.stringValue == "stroke" }),
              now.firstIndex(where: { $0["type"]?.stringValue == "stroke" }) == index,
              original.indices.filter({ original[$0] != proposed[$0] }) == [index],
              proposed[index]["type"]?.stringValue == "stroke",
              let first = width(original[index]), let next = width(proposed[index]), first != next,
              let latest = width(now[index]) else { return nil }
        return (first, next, latest)
    }
}

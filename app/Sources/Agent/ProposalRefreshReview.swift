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

/// A conservative explanation of engine staleness. Only offer width replay
/// if the actual before/after difference is width alone and the current
/// rule and symbol stack still match, apart from ink and width.
struct ProposalRefreshReview: Equatable {
    let id = UUID()
    let revision: UInt64
    let summary: String
    let requiresDecision: Bool
    let replay: ProposalReplay?

    init(status: AgentProposalStatus, engine: Engine) {
        revision = status.currentRevision
        let record = status.record
        let layers = engine.listLayers()
        var requests: [JSONValue] = []
        var changes: [String] = []
        var conflicts: [String] = []
        for step in record.steps {
            guard step.operation == "style.simple.set", let id = step.layerID,
                  let name = layers.first(where: { $0.id == id })?.name,
                  step.arguments?["layer_id"]?.stringValue == id,
                  let target = step.arguments?["width"], let amount = target.doubleValue,
                  let current = try? JSONValue.parse(engine.getStyle(layerId: id)),
                  let after = step.after,
                  let widths = Self.widths(before: step.before, after: after, current: current),
                  widths.target == amount else { continue }
            // A model may have repeated the old stroke color. Project just
            // the difference proved above, never replay that redundant ink.
            requests.append(.object(["operation": .string(step.operation), "arguments":
                .object(["layer_id": .string(id), "width": target])]))
            let layer = "\(name) · \(id.prefix(8))"
            if widths.original == widths.current {
                changes.append("\(layer) · The width is still \(widths.current) pt. Preview \(amount) pt with the current ink and label placement.")
            } else {
                conflicts.append("\(layer) · Stroke width changed from \(widths.original) pt to \(widths.current) pt. Review \(amount) pt against your edit?")
            }
        }
        guard !requests.isEmpty, requests.count == record.allSteps.count,
              requests.count == record.targets.count else {
            summary = "The original targets or values can’t be verified. Keep the current map and request a new preview in Chat."
            requiresDecision = false
            replay = nil
            return
        }
        replay = ProposalReplay(previousID: record.operationID, steps: requests, alternative: nil)
        requiresDecision = !conflicts.isEmpty
        summary = (conflicts + changes).joined(separator: "\n")
    }

    static func widths(before: JSONValue, after: JSONValue, current: JSONValue)
        -> (original: Double, target: Double, current: Double)? {
        // A stroke has no stable ID. Do not guess between duplicate rules
        // or passes. Preserve the predicate, scale range and every other
        // property in the equality proof.
        func scope(_ json: JSONValue, ignoringInk: Bool) -> (JSONValue, Double)? {
            guard var style = json.objectValue, let rules = style["rules"]?.arrayValue, rules.count == 1,
                  var rule = rules.first?.objectValue, var symbol = rule["symbol"]?.objectValue,
                  var layers = symbol["layers"]?.arrayValue else { return nil }
            let strokes = layers.indices.filter { layers[$0]["type"]?.stringValue == "stroke" }
            guard strokes.count == 1, let index = strokes.first,
                  var stroke = layers[index].objectValue, let raw = stroke.removeValue(forKey: "width"),
                  let width = raw.doubleValue ?? raw["constant"]?.doubleValue ??
                    raw["constant"]?["value"]?.doubleValue else { return nil }
            if ignoringInk { stroke["color"] = nil }
            layers[index] = .object(stroke)
            symbol["layers"] = .array(layers)
            rule["symbol"] = .object(symbol)
            style["rules"] = .array([.object(rule)])
            return (.object(style), width)
        }
        guard let old = scope(before, ignoringInk: false), let proposed = scope(after, ignoringInk: false),
              old.0 == proposed.0, old.1 != proposed.1,
              let baseline = scope(before, ignoringInk: true), let now = scope(current, ignoringInk: true),
              baseline.0 == now.0 else { return nil }
        return (old.1, proposed.1, now.1)
    }
}

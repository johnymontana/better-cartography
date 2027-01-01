// Better Cartography — proprietary, see app/LICENSE.
import Foundation

extension MapComparison {
    struct Key: Decodable {
        struct Bin: Decodable, Equatable {
            let label, color: String
            let lowerInclusive, upperExclusive: Double?
        }
        struct Counts: Decodable {
            let counts: [Int]
            let nulls, zeroDenominators, invalid, nonFinite, excluded: Int
        }
        let classes: [Bin]
        let summary: Counts
        let affectedLegends: [String]

        var detail: String {
            let cuts = classes.compactMap(\.upperExclusive).map { $0.formatted() }.joined(separator: ", ")
            return "Cuts [\(cuts)] · counts \(summary.counts) · missing \(summary.nulls), invalid \(summary.invalid), zero divisors \(summary.zeroDenominators), nonfinite \(summary.nonFinite)"
        }

        func index(_ value: Double) -> Int? {
            classes.firstIndex { ($0.lowerInclusive ?? -.infinity) <= value && value < ($0.upperExclusive ?? .infinity) }
        }

        static func read(_ period: Period, spec: JSONValue, _ session: Session) throws -> (Key, JSONValue) {
            let result = try session.read("style.thematic.preview", .object(["layer_id": .string(period.layer.id), "spec": spec]))
            let key = try decode(Key.self, result)
            guard let review = result["review"], review["layer_id"] == .string(period.layer.id),
                  review["revision"]?.jsonText == String(session.revision), review["spec"] == spec,
                  key.summary.counts.count == key.classes.count, !key.classes.isEmpty,
                  key.summary.counts.reduce(0, +) + key.summary.excluded == period.values.count else {
                throw Block("The classification preview changed. Repeat the comparison.")
            }
            return (key, review)
        }
    }

    private static func decode<T: Decodable>(_ type: T.Type, _ value: JSONValue) throws -> T {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(type, from: Data(value.jsonText.utf8))
    }

    static func preview(_ first: Period, _ second: Period, _ session: Session) throws -> Result {
        let request: JSONValue = .object(["field": .string(second.field),
                                          "denominator": second.denominator.map(JSONValue.string) ?? .null,
                                          "policy": .string("fixed")])
        let fixed = try session.read("style.thematic.query_binding", .object([
            "layer_id": .string(second.layer.id), "spec": first.spec, "request": request
        ]))
        let (reference, _) = try Key.read(first, spec: first.spec, session)
        let (current, _) = try Key.read(second, spec: second.spec, session)
        let (proposed, review) = try Key.read(second, spec: fixed, session)
        guard reference.classes == proposed.classes, fixed["fixed_domain"] == first.spec["fixed_domain"],
              let missing = fixed["null_color"], let invalid = fixed["invalid_color"], missing != invalid,
              missing == first.spec["null_color"], invalid == first.spec["invalid_color"],
              !reference.classes.contains(where: { .string($0.color) == missing || .string($0.color) == invalid }) else {
            throw Block("Use identical fixed breaks and distinct colors for valid, missing and invalid observations.")
        }
        let shared = reference.classes == current.classes && second.spec["null_color"] == missing
            && second.spec["invalid_color"] == invalid
        let frameReport = try proofs([first.layer.id: reference, second.layer.id: current], session)
        let report = """
            \(first.year) reference · \(first.field) (\(first.units)) · \(reference.detail)
            \(second.year) current · \(second.field) (\(second.units)) · \(current.detail)
            \(second.year) fixed preview · \(proposed.detail)
            \(shared ? "Both keys match, including empty classes." : "The current keys differ. Compare the shared preview before reading a trend.")
            \(changes(first, second, reference, current))
            \(frameReport)
            """
        guard !shared, !second.layer.locked, !second.layer.assistantProtected, session.monitor.remainingWorkflowCalls > 0 else {
            return .done(report + "\nBoth maps are unchanged.")
        }
        let args: JSONValue = .object(["layer_id": .string(second.layer.id), "review": review])
        let question = PendingQuestion(question: """
            \(report)
            Replace only the classification on \(second.layer.title) with the \(first.year) key? This includes colors for missing and invalid data. Recheck \(proposed.affectedLegends.count) linked legends afterward.
            """, options: [keep, apply])
        return .ask(.init(revision: session.revision, question: question, comparison: .change(arguments: args, report: report)))
    }

    private static func changes(_ first: Period, _ second: Period, _ reference: Key, _ current: Key) -> String {
        var falseChanges = [String](), stable = [String]()
        var up = 0, down = 0
        for (id, old) in first.values {
            guard let new = second.values[id], old.isFinite, new.isFinite,
                  let i = reference.index(old), let j = current.index(new) else { continue }
            if old < new { up += 1 }
            else if old > new { down += 1 }
            else {
                let evidence = "\(id) at \(old.formatted()) \(first.units) stays in class \(i + 1) with shared cuts"
                if reference.classes[i].color != current.classes[j].color { falseChanges.append(evidence) }
                else { stable.append(evidence) }
            }
        }
        let unchanged = stable.count + falseChanges.count
        var result = ["Paired levels · \(up) higher, \(down) lower, \(unchanged) unchanged, \(first.values.count - up - down - unchanged) unchecked."]
        if !falseChanges.isEmpty { result.append("False color change · " + falseChanges.sorted().prefix(3).joined(separator: ", ") + ".") }
        if !stable.isEmpty { result.append("Unchanged · " + stable.sorted().prefix(3).joined(separator: ", ") + ".") }
        result.append("A difference between percentages is in percentage points. Relative change divides the difference by the earlier level and is undefined at zero. Check uncertainty before claiming a trend.")
        return result.joined(separator: "\n")
    }

    /// Check the two *current* keys. A preview never vouches for future page
    /// artwork. Manual labels, ambiguous links and cropped keys need review.
    private static func proofs(_ keys: [String: Key], _ session: Session) throws -> String {
        let items = try decode([PageComposition.Art].self, session.read("art.tree.list"))
        let frames = items.filter { $0.node.kind.type == "frame" }
        let legends = items.filter { $0.node.kind.type == "legend" }
        guard frames.count == 2, legends.count == 2, (frames + legends).allSatisfy({ $0.node.visible && $0.parentId == nil }) else {
            return "Proofs unverified. Set up two visible frames and linked legends. Check scale, extent, orientation and all classes."
        }
        var byFrame = [String: String]()
        var seen = Set<String>()
        var reference: PageComposition.Frame?
        var referenceBox: [Double]?
        for item in frames {
            let id = item.node.id
            let args = JSONValue.object(["art_id": .string(id)])
            let record = try session.read("art.frame.get", args)
            let frame = try decode(PageComposition.Frame.self, record)
            // The map rotates inside the frame and the frame can turn on the page.
            // Compare the rigid axes and size, ignoring only the page translation.
            guard let node = record["node"], let transform = node["transform"]?.arrayValue?.compactMap(\.doubleValue),
                  transform.count == 6, let width = node["kind"]?["w"]?.doubleValue,
                  let height = node["kind"]?["h"]?.doubleValue else {
                return "Proofs unverified. Check the frame sizes and page rotations."
            }
            let box = Array(transform.prefix(4)) + [width, height]
            let overrides = try session.read("art.frame_override.list", args)
            let layers = try decode([PageComposition.Target.Layer].self, overrides["layers"] ?? .null)
            var hidden: Int?, visible = [String]()
            for layer in layers {
                if let hidden, layer.depth > hidden { continue }
                hidden = layer.frameVisible ? nil : layer.depth
                if layer.frameVisible, keys[layer.layerId] != nil { visible.append(layer.layerId) }
            }
            guard frame.node.id == id, frame.pageId == item.pageId, frame.scaleDenominator > 0,
                  frame.extent.count == 4, overrides["art_id"] == .string(id), visible.count == 1,
                  let layer = visible.first, seen.insert(layer).inserted else {
                return "Proofs unverified. Show exactly one different period in each frame."
            }
            if let reference, referenceBox != box || reference.extent != frame.extent || reference.crs != frame.crs
                || reference.rotationDeg != frame.rotationDeg || reference.scaleDenominator != frame.scaleDenominator {
                return "Proofs differ. Match CRS, extent, scale and orientation before comparing."
            }
            reference = frame
            referenceBox = box
            byFrame[id] = layer
        }
        for item in legends {
            let record = try session.read("page.legend.get", .object(["art_id": .string(item.node.id)]))
            guard let frame = record["frame_id"]?.stringValue, let layer = byFrame.removeValue(forKey: frame),
                  let key = keys[layer], record["node"]?["id"] == .string(item.node.id),
                  record["warning"]?.stringValue == nil, record["overflow"] == .array([]),
                  record["diagnostics"] == .array([]), let entries = record["entries"]?.arrayValue else {
                return "Proofs unverified. Check both legend links, diagnostics and overflow."
            }
            let expected = key.classes.map(\.label) + ["No data", "Invalid or unclassified"]
            let linked = entries.filter { $0["id"]?["layer_id"] == .string(layer) }
            let paired = entries.filter { keys[$0["id"]?["layer_id"]?.stringValue ?? ""] != nil }
            guard paired == linked, linked.count == expected.count, linked.enumerated().allSatisfy({ i, entry in
                entry["id"]?["rule_index"] == .integer(Int64(i)) && entry["label"] == .string(expected[i])
                    && entry["sample_kind"] == .string("fill")
            }) else { return "Check legend labels and swatches, including empty classes, missing and invalid values." }
        }
        return "Frames match in CRS, extent, scale and orientation. Both legends list their current classes. Inspect the rendered proofs at final size."
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A trusted request narrows the tool surface for the entire run. The
/// native workspace owns the preview transaction and any subsequent Add.
enum SpatialAnalysis: String, Sendable, CaseIterable {
    case reading, measure

    static var skills: Set<String> { Set(allCases.map(\.skill)) }
    var skill: String {
        switch self {
        case .reading, .measure: "measure-feature"
        }
    }
    var inspections: [String] {
        if self == .reading {
            return ["host.selection.get", "projection.measurement_policy.get", "projection.measurement.get"]
        }
        return ["host.selection.get", "layer.tree.list", "data.layer.describe", "data.projection.describe",
                "data.derived.describe", "data.derived.preview"]
    }
    static func match(_ text: String) -> Self? {
        let words = Set(text.split { !$0.isLetter && !$0.isNumber }.map(String.init))
        func has(_ values: Set<String>) -> Bool { !words.isDisjoint(with: values) }
        if has(["zoom", "hide", "rename", "export", "projection", "project", "scale", "palette"]) { return nil }
        if text.hasPrefix("how long is ") || text.hasPrefix("how far is this ") ||
            (has(["length", "area", "perimeter", "acreage", "measure", "acres", "hectares", "mileage"]) &&
             has(["this", "selected", "selection", "trail", "trails", "parcel", "parcels", "polygon", "feature", "its", "line"])) {
            if has(["save", "add", "calculate", "create", "derive"]) && has(["field", "fields", "layer", "column", "copy"]) {
                return .measure
            }
            if has(["study", "buffer", "within", "search", "near", "inside", "clip", "coverage", "preserve"]) { return nil }
            return .reading
        }
        return nil
    }
}

/// Reconstruct an offer from observed receipts, never from generated prose.
/// A replayed conversation cannot supply a live selection or publication.
public struct SpatialReview: Sendable, Equatable, Identifiable {
    public let id: UUID
    public let revision: UInt64
    public let source: String
    public let feature: Int64?
    public let title: String
    public let detail: String
    public let request: JSONValue?

    public init?(summary: AgentRunSummary, run: UUID) {
        let text = SkillDiscovery.intent(summary.goal)
        guard summary.stage == .completed, !summary.hasInFlightEffect,
              let task = SpatialAnalysis.match(text),
              let skill = summary.skillReads.last, skill.key.runID == run,
              skill.identity.id == task.skill, skill.observedByModel, skill.delivery.status == .complete,
              SkillCatalog.entries.contains(where: { $0.identity == skill.identity }) else { return nil }
        func read(_ op: String) -> (input: JSONValue, result: JSONValue)? {
            guard let call = summary.toolCompletions.last(where: { $0.operationID == op }),
                  call.key.runID == run, call.key.index > skill.key.index,
                  summary.presentationObservedKeys.contains(call.key),
                  summary.resultDeliveries[call.key]?.status == .complete,
                  case let .success(revision, value, _) = call.outcome, revision == summary.finalRevision else { return nil }
            return (call.arguments, value)
        }
        id = run
        revision = summary.finalRevision
        guard let selection = read("host.selection.get")?.result,
              let pairs = selection["selected_feature_ids"]?.arrayValue else { return nil }
        if task == .reading {
            guard pairs.count == 1, let pair = pairs[0].arrayValue, pair.count == 2,
                  let layer = pair[0].stringValue, case .integer(let row) = pair[1],
                  selection["revision"]?.doubleValue == Double(summary.finalRevision),
                  let policy = read("projection.measurement_policy.get")?.result["policy"],
                  let record = read("projection.measurement.get")?.result, record["policy"] == policy,
                  let measured = record["recipe"]?["source"], measured["type"] == .string("feature"),
                  measured["layer_id"] == pair[0], measured["feature_id"] == pair[1],
                  let method = policy["method"]?.stringValue,
                  let area = record["area_m2"]?.doubleValue, let length = record["length_m"]?.doubleValue,
                  let answer = Self.format(text, length: length, area: area) else { return nil }
            source = layer
            feature = row
            title = answer
            detail = (method == "ellipsoidal" ? "Ellipsoidal" : "Planar · " + (policy["processing_crs"]?.stringValue ?? ""))
                + " · Horizontal only. Elevation and slope are excluded."
            request = nil
        } else {
            guard let estimate = read("data.derived.describe"), let preview = read("data.derived.preview"),
                  let spec = preview.input["request"], estimate.input["request"] == spec,
                  let layer = spec["source"]?.stringValue, let key = spec["key_column"]?.stringValue, !key.isEmpty,
                  spec["replace"]?.stringValue == nil, spec["sample"]?.objectValue == nil,
                  spec["process"]?["operation"]?["kind"] == .string(task.rawValue),
                  preview.result["conflicts"] == .array([]), let rows = preview.result["rows"]?.doubleValue,
                  let count = UInt64(exactly: rows), count > 0 else { return nil }
            source = layer
            feature = nil
            title = "Review \(task.rawValue) · \(count) rows"
            detail = "Key \(key). Check inputs and run a fresh native preview before adding a separate layer."
            request = spec
        }
    }

    static func format(_ text: String, length: Double, area: Double) -> String? {
        let words = Set(text.split { !$0.isLetter }.map(String.init))
        func has(_ values: Set<String>) -> Bool { !words.isDisjoint(with: values) }
        let squared = has(["area", "square", "acreage", "hectare", "hectares", "acres", "acre"])
        guard !squared || area > 0 else { return nil }
        let factor: Double, unit: String
        if has(["feet", "foot", "ft"]) {
            guard has(["international", "survey"]) else { return nil }
            factor = has(["survey"]) ? 1200 / 3937 : 0.3048
            unit = has(["survey"]) ? "US survey ft" : "international ft"
        } else if has(["mile", "miles", "mi"]) { factor = 1609.344; unit = "mi" }
        else if has(["km", "kilometers", "kilometres"]) { factor = 1000; unit = "km" }
        else { factor = 1; unit = "m" }
        func display(_ value: Double, _ suffix: String) -> String {
            value.formatted(.number.precision(.significantDigits(1...6))) + " " + suffix
        }
        if has(["acres", "acre", "acreage"]) { return display(area / 4046.8564224, "acres") }
        if has(["hectares", "hectare"]) { return display(area / 10_000, "ha") }
        return squared ? display(area / (factor * factor), unit + "²") : display(length / factor, unit)
    }
}

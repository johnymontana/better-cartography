// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A trusted request narrows the tool surface for the entire run. The
/// native workspace owns the preview transaction and any subsequent Add.
enum SpatialAnalysis: String, Sendable, CaseIterable {
    case reading, measure, geometryCheck, repair
    case clip, intersect, difference
    case merge, dissolve
    case buffer
    case byLocation = "by_location", nearestJoin = "nearest_join", nearest

    static var skills: Set<String> { Set(allCases.map(\.skill)) }
    var skill: String {
        switch self {
        case .reading, .measure: "measure-feature"
        case .geometryCheck, .repair: "geometry-check"
        case .clip, .intersect, .difference: "study-area-overlay"
        case .merge, .dissolve: "aggregate-regions"
        case .buffer: "distance-buffer"
        case .byLocation, .nearestJoin, .nearest: "spatial-relationships"
        }
    }
    var inspections: [String] {
        if self == .reading {
            return ["host.selection.get", "projection.measurement_policy.get", "projection.measurement.get"]
        }
        if self == .geometryCheck || self == .repair {
            let inspection = ["host.selection.get", "layer.tree.list", "data.layer.describe", "data.geometry.check"]
            return self == .repair ? inspection + ["data.derived.describe", "data.derived.preview"] : inspection
        }
        let review = ["host.selection.get", "layer.tree.list", "data.layer.describe", "data.projection.describe",
                      "data.derived.describe", "data.derived.preview"]
        return self == .buffer ? review + ["table.page.query"] : review
    }
    static func match(_ text: String) -> Self? {
        guard !AnalysisSensitivity.matches(text) else { return nil }
        let words = Set(text.split { !$0.isLetter && !$0.isNumber }.map(String.init))
        func has(_ values: Set<String>) -> Bool { !words.isDisjoint(with: values) }
        if has(["zoom", "hide", "rename", "export", "projection", "project", "scale", "palette"]) { return nil }
        if !has(["download", "fetch", "get", "data", "labels", "legend", "frame", "raster", "mask", "segments",
                 "parts", "pieces", "clip", "portions", "cut", "table", "buffer", "buffers"]) {
            let features = has(["site", "sites", "points", "point", "trails", "routes", "features", "parcels",
                                "zones", "zone", "park", "parks", "districts", "roads", "schools", "polygons"])
            if features && has(["closest", "nearest"]) {
                return has(["join", "fields", "name", "names", "attributes", "attach", "assign"]) ? .nearestJoin : .nearest
            }
            let relation = has(["inside", "covered", "covers", "contains", "touch", "touches", "touching",
                                "cross", "crosses", "intersects", "intersecting"]) ||
                (has(["within"]) && !has(["m", "meters", "metres", "feet", "km", "miles"]))
            if text.contains("join by location") || text.contains("spatial join") ||
                (features && relation && has(["sites", "points", "whole", "entire", "pairs", "select", "which", "summarize"])) {
                return .byLocation
            }
        }
        if !has(["find", "search", "download", "catalog", "data", "labels", "style", "legend", "widths", "nearest"]) {
            let distance = has(["m", "metres", "metre", "meters", "meter", "km", "kilometres", "kilometers", "ft", "feet", "miles"])
            let area = has(["land", "area", "corridor", "strip", "zone", "radius"])
            if text.hasPrefix("buffer ") || (has(["create", "make", "draw", "build", "show", "dissolve"]) &&
                has(["buffer", "buffers", "corridor"])) || (distance && has(["within"]) && area) { return .buffer }
        }
        if !has(["attributes", "join", "table", "tables", "buffer", "buffers", "raster", "images", "styles", "labels", "legend"]) {
            let grouping = has(["by", "into", "per"]) && has(["region", "regions", "district", "districts"])
            if has(["dissolve"]) || (has(["combine", "merge", "group"]) && grouping) ||
                text.contains("remove internal boundaries") { return .dissolve }
            if has(["append", "stack", "merge", "combine"]) && has(["layers", "features", "vectors"]) { return .merge }
        }
        if !has(["whole", "entire", "touch", "touching", "labels", "frame", "raster", "image", "legend"]) {
            let mask = has(["park", "parks", "masks", "mask", "reserve", "boundary", "polygons", "districts"])
            let parts = has(["segments", "pieces", "portions", "parts", "clip", "cut"])
            if (parts || text.hasPrefix("also keep ") || has(["intersect", "intersection"])) && mask &&
                has(["name", "names", "fields", "attributes", "pair", "each", "intersect", "intersection"]) { return .intersect }
            if mask && has(["subtract", "outside", "difference", "erase"]) { return .difference }
            if (parts && mask) || text.hasPrefix("clip ") && text.contains("study area") { return .clip }
        }
        if has(["geometry", "geometries", "polygons", "parcels", "rings", "boundaries", "vertices"]) &&
            has(["overlap", "overlapping", "gaps", "invalid", "valid", "duplicates", "crossing", "repair",
                 "makevalid", "check", "fix", "topology"]) {
            if has(["repair", "makevalid", "fix"]) && !has(["why", "without", "explain", "avoid", "never"]) &&
                !text.contains("do not") && !text.contains("don't") { return .repair }
            return .geometryCheck
        }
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

    /// A rate needs a separately agreed denominator and weighting method.
    /// The native reductions only compute simple summaries.
    static func canDissolve(_ operation: JSONValue, goal: String) -> Bool {
        guard let groups = operation["group_by"]?.arrayValue,
              let summaries = operation["aggregates"]?.arrayValue else { return false }
        if groups.isEmpty {
            let words = Set(goal.split { !$0.isLetter })
            guard !words.contains("by"), !words.contains("regions"),
                  ["as one", "one region", "single region", "dissolve all", "no grouping"].contains(where: goal.contains)
            else { return false }
        }
        func rate(_ phrase: String) -> Bool {
            phrase.lowercased().split { !$0.isLetter }.contains { ["rate", "rates", "density", "percent", "percentage", "pct"].contains($0) }
        }
        return !rate(goal) && !summaries.contains { row in
            row["function"] == .string("sum") && rate(row["field"]?.stringValue ?? "")
        }
    }
}

/// Reconstruct an offer from observed receipts, never from generated prose.
/// A replayed conversation cannot supply a live selection or publication.
public struct SpatialReview: Sendable, Equatable, Identifiable {
    public let id: UUID
    public let revision: UInt64
    public let source: String
    public let feature: Int64?
    public let selectedRows: Set<Int64>?
    public let title: String
    public let detail: String
    public let request: JSONValue?
    public let geometryCheck: JSONValue?

    public init?(summary: AgentRunSummary, run: UUID) {
        if let offer = summary.sensitivity {
            guard summary.stage == .completed, !summary.hasInFlightEffect, offer.revision == summary.finalRevision,
                  AnalysisSensitivity.matches(summary.goal),
                  let receipt = summary.skillReads.last, receipt.key.runID == run, receipt.observedByModel,
                  receipt.identity.id == MapCheck.sensitivity.rawValue,
                  SkillCatalog.entries.contains(where: { $0.identity == receipt.identity }) else { return nil }
            id = run
            revision = offer.revision
            source = offer.source
            feature = nil
            selectedRows = offer.selection
            geometryCheck = nil
            request = offer.request
            title = offer.title
            detail = offer.detail
            return
        }
        let text = SkillDiscovery.intent(summary.goal)
        guard summary.stage == .completed, !summary.hasInFlightEffect,
              let task = SpatialAnalysis.match(text),
              let skill = summary.skillReads.last, skill.key.runID == run,
              skill.identity.id == task.skill, skill.observedByModel, skill.delivery.status == .complete,
              SkillCatalog.entries.contains(where: { $0.identity == skill.identity }) else { return nil }
        func read(_ op: String, layer: String? = nil) -> (input: JSONValue, result: JSONValue)? {
            guard let call = summary.toolCompletions.last(where: {
                $0.operationID == op && (layer == nil || $0.arguments["layer_id"]?.stringValue == layer)
            }),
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
        selectedRows = task == .buffer ? Set(pairs.compactMap { pair -> Int64? in
            guard let values = pair.arrayValue, values.count == 2, case let .integer(row) = values[1] else { return nil }
            return row
        }) : nil
        let geometry = read("data.geometry.check")?.result
        geometryCheck = geometry?["request"]
        if task == .geometryCheck || task == .repair {
            guard let check = geometryCheck, let layer = check["source"]?.stringValue,
                  let key = check["key_column"]?.stringValue, !key.isEmpty,
                  let findings = geometry?["findings"], let invalid = findings["invalid"]?.doubleValue,
                  let problems = findings["problem_count"]?.doubleValue else { return nil }
            if task == .geometryCheck {
                let coverage = findings["coverage_checked"] == .bool(true) ? "Edges checked" : "Edges not checked"
                let issues = findings["diagnostics"]?.arrayValue?.prefix(3).compactMap { row -> String? in
                    guard let name = row["key"]?.stringValue, let reason = row["reason"]?.stringValue else { return nil }
                    return "\(name.prefix(48)) · " + reason.replacingOccurrences(of: "_", with: " ")
                } ?? []
                source = layer
                feature = nil
                title = "\(invalid.formatted()) invalid · \(problems.formatted()) findings"
                detail = ([coverage] + issues).joined(separator: "\n")
                request = .object(["source": .string(layer), "key_column": .string(key),
                                   "name": .string("Repaired geometry"), "repair": .bool(true)])
                return
            }
            guard invalid > 0 else { return nil }
        }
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
                  preview.result["conflicts"] == .array([]), let rows = preview.result["rows"]?.doubleValue,
                  let count = UInt64(exactly: rows), count > 0 else { return nil }
            if task == .repair {
                guard spec["repair"] == .bool(true), spec["process"]?.objectValue == nil,
                      geometryCheck?["source"] == .string(layer), geometryCheck?["key_column"] == .string(key),
                      let repair = preview.result["repair"], let changed = repair["changed"]?.doubleValue,
                      changed > 0, let collapsed = repair["collapsed"]?.doubleValue else { return nil }
                detail = "\(changed.formatted()) repaired · \(collapsed.formatted()) with collapsed parts. Check feature changes before Add."
            } else {
                guard let operation = spec["process"]?["operation"], operation["kind"] == .string(task.rawValue),
                      let epsg = spec["process"]?["processing_epsg"]?.doubleValue,
                      let fields = preview.result["process"]?["fields"]?.arrayValue else { return nil }
                func hasKey(_ id: String, _ name: String) -> Bool {
                    guard let schema = read("data.layer.describe", layer: id)?.result,
                          schema["geometry_column"] != .string(name) else { return false }
                    return schema["columns"]?.arrayValue?.contains { $0["name"] == .string(name) } == true
                }
                guard hasKey(layer, key) else { return nil }
                if task == .dissolve && !SpatialAnalysis.canDissolve(operation, goal: text) { return nil }
                if let other = operation["other"] {
                    guard let second = other["layer"]?.stringValue, second != layer,
                          let otherKey = other["key_column"]?.stringValue, hasKey(second, otherKey) else { return nil }
                }
                let names = fields.compactMap { $0["name"]?.stringValue }.prefix(8).joined(separator: ", ")
                var lines = ["EPSG \(Int(epsg)) · Key \(key)"]
                if task == .buffer {
                    guard let rows = selectedRows, rows.count == pairs.count,
                          pairs.allSatisfy({ $0.arrayValue?.first == .string(layer) }),
                          Self.matchesSelection(rows, key: key, keys: spec["keys"],
                              page: read("table.page.query", layer: layer)?.result),
                          let suggestion = read("data.projection.describe", layer: layer),
                          suggestion.input["key_column"] == .string(key),
                          suggestion.result["suggested"] == .bool(true),
                          let distance = preview.result["process"]?["distance"],
                          distance["projection"]?["target_crs"] == .string("EPSG:\(Int(epsg))"),
                          let scale = distance["projection"]?["max_sampled_scale_error"]?.doubleValue, scale <= 0.01,
                          let unit = distance["unit"]?.stringValue, let error = distance["max_chord_error"]?.doubleValue,
                          let collapsed = distance["collapsed_keys"]?.arrayValue else { return nil }
                    lines.append("Maximum chord error \(error.formatted()) \(unit) · \(collapsed.count) collapsed")
                    if let radius = operation["settings"]?["radius"]?["value"]?.doubleValue {
                        lines.append("Radius \(radius.formatted()) \(unit)")
                    }
                }
                if let groups = operation["group_by"]?.arrayValue {
                    lines.append(groups.isEmpty ? "One combined region" : "Grouped by " + groups.compactMap(\.stringValue).joined(separator: ", "))
                }
                if task == .byLocation || task == .nearestJoin || task == .nearest {
                    guard let process = preview.result["process"],
                          let evidence = Self.relationshipDetails(goal: text, operation: operation, process: process)
                    else { return nil }
                    lines += evidence
                }
                lines += [names, "Preview the current inputs in Geoprocessing before Add."]
                detail = lines.joined(separator: "\n")
            }
            source = layer
            feature = nil
            let label = task.rawValue.replacingOccurrences(of: "_", with: " ")
            title = "Review \(label) · \(count) " + (count == 1 ? "row" : "rows")
            request = spec
        }
    }

    static func relationshipDetails(goal: String, operation: JSONValue, process: JSONValue) -> [String]? {
        guard let otherKey = operation["other"]?["key_column"]?.stringValue else { return nil }
        var lines = ["Second key \(otherKey)"]
        if operation["kind"] == .string("by_location") {
            guard let predicate = operation["predicate"]?.stringValue,
                  let location = process["location"], let pairs = location["pairs"]?.doubleValue,
                  let unmatched = location["unmatched"]?.doubleValue, let multiple = location["multiple"]?.doubleValue,
                  let matched = location["selected_keys"]?.arrayValue else { return nil }
            if goal.contains("strictly inside") && predicate != "within" { return nil }
            if goal.contains("covered by") && predicate != "covered_by" { return nil }
            let name = predicate.replacingOccurrences(of: "_", with: " ")
            lines.append("\(name) · \(pairs.formatted()) pairs · \(multiple.formatted()) multiple · \(unmatched.formatted()) unmatched")
            let sample = matched.compactMap(\.stringValue).prefix(5).map { String($0.prefix(40)) }
            if !sample.isEmpty { lines.append("Matched keys · " + sample.joined(separator: ", ")) }
        } else {
            guard let distance = process["distance"], distance["method"] == .string("planar"),
                  let unit = distance["unit"]?.stringValue, let tied = distance["tied"]?.doubleValue,
                  let unmatched = distance["unmatched"]?.doubleValue else { return nil }
            let limit = operation["maximum"]?.doubleValue.map { "≤ \($0.formatted()) " } ?? ""
            lines.append("\(limit)\(unit) · \(tied.formatted()) tied · \(unmatched.formatted()) unmatched")
        }
        if let prefix = (operation["output"]?["prefix"] ?? operation["prefix"])?.stringValue {
            lines.append("Field prefix \(prefix)")
        }
        return lines
    }

    /// Row IDs only identify the current selection. Require an observed
    /// mapping to durable keys before filling a selected-feature recipe.
    static func matchesSelection(_ rows: Set<Int64>, key: String, keys: JSONValue?, page: JSONValue?) -> Bool {
        guard !rows.isEmpty else { return true }
        guard let values = keys?.arrayValue, values.count == rows.count,
              let column = page?["columns"]?.arrayValue?.firstIndex(where: { $0["name"] == .string(key) }),
              let records = page?["rows"]?.arrayValue else { return false }
        var found: Set<Int64> = [], actual: Set<Data> = []
        for record in records {
            guard case let .integer(id) = record["feature_id"], rows.contains(id),
                  let cells = record["cells"]?.arrayValue, cells.indices.contains(column) else { continue }
            let name: String
            switch cells[column] {
            case .string(let value): name = value
            case .integer(let value): name = String(value)
            default: return false
            }
            found.insert(id)
            actual.insert(Data(name.utf8))
        }
        return found == rows && actual.count == rows.count &&
            actual == Set(values.compactMap { $0.stringValue.map { Data($0.utf8) } })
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

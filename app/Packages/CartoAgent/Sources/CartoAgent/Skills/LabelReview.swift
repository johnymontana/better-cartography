// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A diagnostic belongs to a single measured view. Neither an old canvas
/// array nor text from a model is evidence for an individual label.
enum LabelReview {
    struct Result: Sendable {
        let verified: Bool
        let message: String
    }

    struct Target: Hashable, Sendable {
        let layer: String
        let feature: Int64

        init?(layer: String?, feature: JSONValue?) {
            guard let layer, !layer.isEmpty, case .integer(let id) = feature else { return nil }
            self.layer = layer
            self.feature = id
        }

        var arguments: JSONValue { .object(["layer_id": .string(layer)]) }
    }

    private struct Block: Error {
        let message: String
        init(_ message: String) { self.message = message }
    }

    /// All reads share the runner's serial action slot and spend its budget.
    private struct Inspection {
        let bridge: ToolBridge
        let monitor: AgentRunMonitor
        let revision: UInt64
        func read(_ id: String, _ arguments: JSONValue = .object([:])) throws -> JSONValue {
            guard let tool = bridge.catalog.tool(named: CapabilityManifest.toolName(for: id)),
                  tool.row.kind == "inspect", tool.row.isImplemented,
                  monitor.currentRevision() == revision, monitor.reserveWorkflowCall() else {
                throw Block("The map moved, a read is unavailable or the run reached its limit. Request a fresh check.")
            }
            let response = tool.run(argumentsJSON: arguments.jsonText, expectedRevision: nil)
            guard case .success(let current, let result, _) = response.outcome, current == revision else {
                throw Block("\(id) returned \(response.outcome.tag). Check a smaller area or refresh the view.")
            }
            return result
        }

        func report(goal: String) throws -> String {
            let selection = try read("host.selection.get")
            let labels = selection["selected_label_ids"]?.arrayValue ?? []
            let features = selection["selected_feature_ids"]?.arrayValue ?? []
            let targets = Set((labels.isEmpty ? features : labels).compactMap { item -> Target? in
                guard let pair = item.arrayValue, pair.count == 2 else { return nil }
                return Target(layer: pair[0].stringValue, feature: pair[1])
            })
            guard targets.count < 2 else { throw Block("Select one feature to check its name.") }
            if !targets.isEmpty {
                guard selection["revision"] == .integer(Int64(clamping: revision)),
                      selection["stale"]?.arrayValue?.isEmpty == true else {
                    throw Block("The selection changed. Select the feature again.")
                }
            }
            let target = targets.first
            let size: JSONValue = .object(["width": .integer(640), "height": .integer(480)])
            let scale = try read("view.scale.get", size).doubleValue
            let record = try read("label.preview.render", size)["preview"]
            guard let record, let id = record["preview_id"]?.stringValue, !id.isEmpty,
                  record["revision"] == .integer(Int64(clamping: revision)) else {
                throw Block("A current measured preview is required.")
            }
            let report = try read("label.placed.list", .object(["preview_id": .string(id)]))
            guard report["preview"] == record, let placement = report["placement"],
                  let decisions = placement["decisions"]?.arrayValue else {
                throw Block("The label report no longer matches this preview. Render again.")
            }
            var lines = [LabelReview.summary(placement, collisions: record["collision_count"], scale: scale)]
            if let target {
                let style = try read("layer.style.get", target.arguments)
                let edits = try read("label.override.list", target.arguments).arrayValue ?? []
                let edit = edits.first { $0["feature_id"] == .integer(target.feature) }?["override"]
                let matches = decisions.filter {
                    $0["feature_id"] == .integer(target.feature) && $0["layer_id"] == .string(target.layer)
                }
                if edit?["hidden"] == .bool(true) {
                    lines.append("Feature \(target.feature) is deliberately hidden. Its manual edit was preserved.")
                } else if matches.isEmpty {
                    lines.append(try missing(target, style: style, edit: edit, scale: scale,
                                             truncated: placement["truncated"] == .bool(true)))
                } else {
                    lines.append(contentsOf: matches.prefix(4).map(LabelReview.reason))
                    if matches.count > 4 { lines.append("Only the first four classes are shown.") }
                }
            } else {
                let problems = decisions.filter { $0["state"] != .string("placed") }
                lines.append(contentsOf: problems.prefix(3).map(LabelReview.reason))
                lines.append("Select one feature to check its overrides and source text.")
            }
            let words = Set(SkillDiscovery.intent(goal).split { !$0.isLetter })
            if words.contains("page") || words.contains("frame") {
                let proof = try read("page.preflight.run", .object(["profile": .string("proof")]))
                guard let findings = proof["findings"]?.arrayValue else { throw Block("Review page preflight in Layout.") }
                let warnings = findings.filter { $0["code"] == .string("LABEL-01") }
                let frames = warnings.compactMap { $0["target"]?["art_id"]?.stringValue }.prefix(4)
                lines.append("Page preflight returned \(warnings.count) LABEL-01 findings. " +
                    (frames.isEmpty ? "" : "Frames \(frames.joined(separator: ", ")). ") +
                    "Check unavailable map data and review the page proof separately.")
            } else {
                lines.append("This check covers the view only. Run page preflight for frames.")
            }
            guard monitor.currentRevision() == revision else { throw Block("The map changed. Render a fresh preview.") }
            return lines.joined(separator: "\n")
        }

        func missing(_ target: Target, style: JSONValue, edit: JSONValue?, scale: Double?, truncated: Bool) throws -> String {
            let prefix = "Feature \(target.feature) · "
            if truncated { return prefix + "the report is incomplete. Zoom closer and check again." }
            let rules = (style["rules"]?.arrayValue ?? []).filter { rule in
                rule["symbol"]?["layers"]?.arrayValue?.contains { $0["type"] == .string("label") } == true
            }
            guard !rules.isEmpty else { return prefix + "this layer has no label rule." }
            let active = rules.filter { rule in
                guard let scale, scale > 0 else { return true }
                return (rule["min_scale"]?.doubleValue ?? 0) <= scale && (rule["max_scale"]?.doubleValue ?? .infinity) >= scale
            }
            if active.isEmpty { return prefix + "all label rules exclude this scale." }
            // Only diagnose a blank source from a simple column and an exact
            // matching feature. Never copy an expression into a table filter.
            let symbols = active.flatMap { $0["symbol"]?["layers"]?.arrayValue ?? [] }.filter { $0["type"] == .string("label") }
            if symbols.count == 1, edit?["text"]?.stringValue == nil,
               let field = symbols.first?["text"]?["sql"]?.stringValue {
                let rows = try read("table.page.query", .object(["layer_id": .string(target.layer),
                    "offset": .integer(0), "limit": .integer(64)]))
                if LabelReview.isBlank(field: field, feature: target.feature, page: rows) {
                    return prefix + "the source name is blank. Choose a fallback field before changing placement."
                }
            }
            return prefix + "no decision at this scale. Check view bounds, rule filters and the name expression."
        }
    }

    static func inspect(goal: String, bridge: ToolBridge, monitor: AgentRunMonitor) async -> Result {
        await bridge.turn.withActionSlot { revision in
            guard bridge.turn.requiresLabelEvidence, bridge.turn.requiresAdviceOnly else {
                return Result(verified: false, message: "Request a read-only label check.")
            }
            do {
                let run = Inspection(bridge: bridge, monitor: monitor, revision: revision)
                return Result(verified: true, message: try run.report(goal: goal))
            } catch let error as Block {
                return Result(verified: false, message: error.message)
            } catch {
                return Result(verified: false, message: "Label inspection did not finish. Refresh the view.")
            }
        }
    }

    static func isBlank(field: String, feature: Int64, page: JSONValue) -> Bool {
        guard let index = page["columns"]?.arrayValue?.firstIndex(where: { $0["name"] == .string(field) }),
              let cells = page["rows"]?.arrayValue?.first(where: { $0["feature_id"] == .integer(feature) })?["cells"]?.arrayValue,
              cells.indices.contains(index) else { return false }
        return cells[index] == .null || cells[index].stringValue?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == true
    }

    static func summary(_ info: JSONValue, collisions: JSONValue?, scale: Double?) -> String {
        let scaleText = scale.flatMap { $0.isFinite && $0 > 0 ? " at 1∶\($0.rounded().formatted())" : nil } ?? ""
        var line = "640 × 480 view\(scaleText) · \(collisions?.jsonText ?? "?") glyph overlaps"
        for key in ["unplaced", "clipped", "hidden", "suppressed"] {
            line += ", \(info[key]?.jsonText ?? "?") \(key)"
        }
        if info["truncated"] == .bool(true) || info["evidence_limited"] == .bool(true) {
            line += ". Limited evidence. Zoom closer and repeat."
        }
        return line
    }

    static func reason(_ row: JSONValue) -> String {
        let id = row["id"]?.stringValue ?? "Unknown feature"
        let other = row["other_label"]?.stringValue.map { " by \($0)" } ?? ""
        let note: String = switch row["reason"]?.stringValue {
        case "hidden_by_editor": "Hidden intentionally"
        case "duplicate_name": "Duplicate suppressed" + other
        case "outside_viewport": "Clipped by the view"
        case "cannot_measure": "Glyph measurement failed"
        case "shield_limit": "Backplate exceeds its size or text limit"
        case "no_candidate": "No usable candidate geometry"
        case "label_collision": "Blocked" + other
        case "obstacle": "Blocked by obstacle \(row["obstacle"]?.jsonText ?? "?") \(row["obstacle_box"]?.jsonText ?? "")"
        case "no_free_position": "No free position found"
        case "manual_position": "Manually positioned"
        case "automatic": "Placed automatically"
        default: "No measured cause"
        }
        return "\(id) · \(note)"
    }
}

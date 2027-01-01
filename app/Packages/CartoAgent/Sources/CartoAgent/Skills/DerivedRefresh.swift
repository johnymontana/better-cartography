// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Compare persisted generations. Provider refresh has its own preview and
/// network authority. A rerun never edits a source or invents a new recipe.
enum DerivedRefresh {
    typealias Block = MapCheck.Block
    typealias Session = MapCheck.Session
    typealias Result = MapCheck.Result
    static let replace = "Replace result"
    static let keep = "Keep previous"
    static let local = "No download. A provider update needs a separate catalog.refresh.preview and network permission."

    static func matches(_ goal: String) -> Bool {
        let pattern = #"^(?:(?:which|what|do any) (?:of my )?(?:(?:saved|derived|analysis) )?(?:results|clips|analysis layers|derived layers) need (?:updating|refreshing|a refresh|to be rerun)|(?:which|what) (?:saved |derived )?(?:results|clips|layers) are (?:stale|outdated|out of date)|(?:check|review|update|rerun|refresh) (?:my |the )?(?:stale |outdated |saved |derived |analysis )+(?:results|layers|clips)(?: for changes)?)[.!?]?$"#
        return SkillDiscovery.intent(goal).range(of: pattern, options: .regularExpression) != nil
    }

    enum Plan: Sendable {
        case choose([String: String])
        case replace(status: JSONValue, report: JSONValue, summary: String)
    }

    private struct Parent: Decodable {
        let layer, saved: String
        let current: String?
        let changed: Bool
    }

    private struct Status: Decodable {
        let layer: String
        let request: JSONValue
        let parents: [Parent]
        let stale: Bool
        let rows: Int
        var name: String { String((request["name"]?.stringValue ?? layer).prefix(64)) }
    }

    private struct Report: Decodable {
        let document_id: String
        let revision: UInt64
        let operation_id: String
        let request: JSONValue
        let rows, added, removed, changed, affected_labels, affected_overrides: Int
        let schema_changed: Bool
        let warnings, conflicts: [String]
    }

    private static func describe(_ status: Status, report: Report, changed: String) -> String {
        let request = status.request
        let process = request["process"]?["operation"]
        let kind = process?["kind"]?.stringValue ?? (request["repair"] == .bool(true) ? "repair" : request["sample"] == nil ? "extract" : "sample")
        let keys = request["key_column"]?.stringValue ?? "saved"
        let secondary = process?["other"]?["key_column"]?.stringValue.map { ", secondary key \($0)" } ?? ""
        let crs = request["process"]?["processing_epsg"].map { " in EPSG:\($0.jsonText)" } ?? ""
        let selection = request["keys"]?.arrayValue.map { "\($0.count) selected" } ?? "all"
        let lines = [
            "\(status.name) · \(status.layer.prefix(8)) needs updating. Changed inputs — \(changed).",
            "Rerun \(kind)\(crs) at revision \(report.revision) using \(keys) (\(selection) keys)\(secondary).",
            "\(status.rows) → \(report.rows) rows. \(report.added) added, \(report.removed) removed, \(report.changed) changed.",
            "Fields \(report.schema_changed ? "changed" : "unchanged"). Affected label overrides \(report.affected_labels), feature overrides \(report.affected_overrides).",
            report.conflicts.isEmpty ? "No conflicts." : "Conflicts — " + report.conflicts.joined(separator: " "),
            report.warnings.isEmpty ? "" : "Warnings — " + report.warnings.joined(separator: " ")
        ]
        return lines.filter { !$0.isEmpty }.joined(separator: "\n")
    }

    static func inspect(plan: Plan?, reply: String, session: inout Session) throws -> Result {
        if case let .replace(status, report, summary) = plan {
            guard reply == replace else { return .done(summary + "\nKept the previous result.") }
            return try publish(status: status, report: report, summary: summary, session: &session)
        }
        let raw = try session.read("data.derived.list")
        let statuses = try JSONDecoder().decode([Status].self, from: Data(raw.jsonText.utf8))
        let stale = statuses.filter(\.stale)
        guard !stale.isEmpty else {
            return .done((statuses.isEmpty ? "No saved results to update." : "All \(statuses.count) saved results match their local sources.") + " " + local)
        }

        let target: Status
        if case .choose(let options) = plan {
            guard let id = options[reply] else { return .done("Kept all previous results.") }
            guard let found = stale.first(where: { $0.layer == id }) else { throw Block("Check the source snapshots again.") }
            target = found
        } else if stale.count == 1 {
            target = stale[0]
        } else {
            var options = [String: String]()
            let choices = stale.prefix(6).enumerated().map { index, item in
                let choice = "\(index + 1). \(item.name.prefix(40)) · \(item.layer.prefix(8))"
                options[choice] = item.layer
                return choice
            }
            let question = PendingQuestion(question: "\(stale.count) results need checking. Which of these \(choices.count) should I preview first?", options: choices + [keep])
            return .ask(.init(revision: session.revision, question: question, refresh: .choose(options)))
        }

        let layers = try MapDiagnostics.tree(session)
        guard let status = raw.arrayValue?.first(where: { $0["layer"] == .string(target.layer) }),
              target.request["replace"] == .string(target.layer), !target.parents.isEmpty,
              let layer = layers.first(where: { $0.id == target.layer }) else {
            throw Block("Incomplete lineage. Keep the previous result or create a separate layer.")
        }
        let changed = target.parents.filter(\.changed).map { parent in
            let title = layers.first { $0.id == parent.layer }?.name ?? parent.layer
            return "\(title.prefix(48)) (\(parent.saved.prefix(8)) → \(parent.current?.prefix(8) ?? "unknown"))"
        }.joined(separator: ", ")
        guard !changed.isEmpty, target.parents.allSatisfy({ parent in
            parent.current != nil && !stale.contains { $0.layer == parent.layer }
        }) else {
            throw Block("Kept \(target.name). Check missing or stale parents first. \(changed). " + local)
        }
        var next: MapDiagnostics.Layer? = layer
        var seen = Set<String>()
        while let item = next {
            guard seen.insert(item.id).inserted, !item.locked, !item.assistantProtected else {
                throw Block("Kept \(target.name). \(item.name) is locked or protected. Changed inputs — \(changed).")
            }
            guard let parent = item.parentId else { break }
            guard let ancestor = layers.first(where: { $0.id == parent }) else { throw Block("The layer tree is incomplete.") }
            next = ancestor
        }
        let review = try session.read("data.derived.preview", .object(["request": target.request]))
        let report = try JSONDecoder().decode(Report.self, from: Data(review.jsonText.utf8))
        guard report.request == target.request, report.revision == session.revision,
              report.document_id == session.monitor.documentID, !report.operation_id.isEmpty else {
            throw Block("The preview no longer matches the saved operation. Kept the previous result.")
        }
        let summary = describe(target, report: report, changed: changed) + "\n" + local
        guard report.conflicts.isEmpty, !report.schema_changed, report.affected_labels == 0,
              report.affected_overrides == 0 else {
            throw Block(summary + "\nKept the previous version. Resolve edits or create a separate layer.")
        }
        let question = PendingQuestion(question: summary + "\nReplace this result in one Undo step?", options: [replace, keep])
        return .ask(.init(revision: session.revision, question: question, refresh: .replace(status: status, report: review, summary: summary)))
    }

    private static func publish(status: JSONValue, report: JSONValue, summary: String, session: inout Session) throws -> Result {
        guard session.monitor.remainingWorkflowCalls >= 3, let layer = status["layer"],
              let before = try session.read("data.derived.list").arrayValue, before.contains(status) else {
            throw Block("The sources changed or the check reached its limit. Kept the previous result.")
        }
        // The engine compares the entire receipt again at publication, including
        // the old table, output fingerprint and linked files.
        let result = try session.edit("data.derived.apply", .object(["report": report]))
        guard result["layer"] == layer, result["report"] == report,
              let after = try session.read("data.derived.list").arrayValue,
              let current = after.first(where: { $0["layer"] == layer }), current["stale"] == .bool(false),
              current["request"] == status["request"], current["rows"] == report["rows"],
              let priorParents = status["parents"]?.arrayValue, let parents = current["parents"]?.arrayValue,
              parents.count == priorParents.count, zip(priorParents, parents).allSatisfy({ prior, now in
                  prior["layer"] == now["layer"] && prior["current"] == now["saved"] && now["saved"] == now["current"]
              }),
              before.filter({ $0["layer"] != layer }) == after.filter({ $0["layer"] != layer }) else {
            throw Block("Could not verify the reviewed result and its dependencies.")
        }
        return .done(summary + "\nReplaced and verified at revision \(session.revision). Use Undo to restore the previous result.")
    }
}

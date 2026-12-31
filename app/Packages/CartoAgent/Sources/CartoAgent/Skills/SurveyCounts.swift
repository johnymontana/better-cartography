// Better Cartography — proprietary, see app/LICENSE.
import Foundation

extension EstimateReliability {
    enum Status: String, CaseIterable {
        case withheld = "Suppressed"
        case missing = "Missing"
        case denominator = "Invalid denominator"
        case zero = "Observed zero"
        case high = "High uncertainty"
        case reliable = "Reliable positive"
        case unresolved = "Unresolved"
    }

    /// Quote only the exact schema names checked in Fields. All status literals
    /// are constants. The operator and finite number come from the parsed rule.
    static func expression(_ fields: Fields, _ rule: Rule) -> String {
        let flag = "CAST(\"\(fields.suppression)\" AS DOUBLE)"
        let estimate = "\"\(fields.estimate)\"", base = "\"\(fields.base)\"", margin = "\"\(fields.margin)\""
        return """
            CASE WHEN \(flag)=1 THEN '\(Status.withheld.rawValue)'
            WHEN \(flag) IS DISTINCT FROM 0 THEN '\(Status.unresolved.rawValue)'
            WHEN \(estimate) IS NULL THEN '\(Status.missing.rawValue)'
            WHEN NOT coalesce(isfinite(\(base)) AND \(base)>0,false) THEN '\(Status.denominator.rawValue)'
            WHEN NOT isfinite(\(estimate)) OR \(estimate)<0 THEN '\(Status.unresolved.rawValue)'
            WHEN \(estimate)=0 THEN '\(Status.zero.rawValue)'
            WHEN NOT coalesce(isfinite(\(margin)) AND \(margin)>=0,false) THEN '\(Status.unresolved.rawValue)'
            WHEN \(margin) \(rule.comparison) THEN '\(Status.high.rawValue)'
            ELSE '\(Status.reliable.rawValue)' END
            """
    }

    static func summarize(_ target: Target, _ fields: Fields, _ rule: Rule, _ session: Session) throws -> Result {
        guard session.monitor.remainingWorkflowCalls >= Status.allCases.count * 2 else {
            throw Block("Insufficient calls to verify every status. Start a new reliability review.")
        }
        let status = expression(fields, rule)
        var counts = [Status: Int64](), remaining = target.rows
        for category in Status.allCases {
            let condition = "(\(status)) = '\(category.rawValue)'"
            var args: [String: JSONValue] = ["layer_id": .string(target.id), "filter": .string(condition)]
            guard try session.read("table.filter.check", .object(args)) == .null else {
                throw Block("The survey filter could not be verified. Check numeric field types.")
            }
            // Offset is the verified *unfiltered* table length. Even a filter
            // matching every row returns total only, with an empty rows array.
            args["offset"] = .integer(target.rows)
            args["limit"] = .integer(1)
            let page = try session.read("table.page.query", .object(args))
            guard page["rows"] == .array([]), case .integer(let total) = page["total"], (0...remaining).contains(total) else {
                throw Block("The survey totals could not be verified. Refresh and try again.")
            }
            remaining -= total
            counts[category] = total
        }
        guard remaining == 0 else { throw Block("The groups do not reconcile to the survey total.") }

        let diagnostics = try checkClasses(status, counts, target, session)
        let breakdown = Status.allCases.map { "\($0.rawValue) · \(counts[$0, default: 0])" }.joined(separator: "\n")
        return .done("""
            \(target.title) · revision \(session.revision) · \(target.rows) records
            \(rule.description)
            \(breakdown)
            Order · suppression first, then missing values, invalid denominators and observed zero. Only valid positive estimates with a margin use the rule. Unknown flags and unusable inputs remain unresolved.
            \(diagnostics)
            Suggested key · Show zero separately. Mark high uncertainty with a hatch. Distinguish missing, suppressed, invalid and unresolved records. Cite \(rule.source).
            This rule cannot establish significant differences. Review any styling and exclusions in Classification. Recheck after a refresh.
            """)
    }

    /// Classify the status text alone. Skip thematic diagnostics when a
    /// previous classification might disclose withheld values via its domain.
    private static func checkClasses(_ sql: String, _ counts: [Status: Int64], _ target: Target,
                                     _ session: Session) throws -> String {
        guard counts[.withheld] == 0, counts[.unresolved] == 0, sql.utf8.count <= 512,
              target.rows <= 100_000, session.monitor.remainingWorkflowCalls > 0 else {
            return "Counts only. No classification preview was requested."
        }
        let spec: JSONValue = .object([
            "value_sql": .string(sql), "method": .string("categorical"), "units": .string(""),
            "classes": .integer(Int64(Status.allCases.count)), "low": .string("#eaf2f8"),
            "high": .string("#255378"), "null_color": .string("#cccccc"), "invalid_color": .string("#984ea3")
        ])
        let proof = try session.read("style.thematic.preview", .object(["layer_id": .string(target.id), "spec": spec]))
        guard let classes = proof["classes"]?.arrayValue, let bins = proof["summary"]?["counts"]?.arrayValue,
              classes.count == bins.count, classes.count == counts.values.filter({ $0 > 0 }).count,
              proof["summary"]?["excluded"] == .integer(0) else { throw Block("The class counts differ. Review the source.") }
        var seen = Set<Status>()
        for (item, bin) in zip(classes, bins) {
            guard let name = item["category"]?.stringValue, let category = Status(rawValue: name),
                  seen.insert(category).inserted, let expected = counts[category], expected > 0, bin == .integer(expected) else {
                throw Block("The status classes disagree with the survey filters.")
            }
        }
        return "The class preview confirms the totals. Its colors are diagnostic only."
    }
}

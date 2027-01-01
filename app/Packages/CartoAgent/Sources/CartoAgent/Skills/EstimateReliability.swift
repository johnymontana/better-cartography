// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A human supplies the survey's absolute margin-of-error rule. No row or
/// model response may choose the threshold, the dataset or a style edit.
enum EstimateReliability {
    typealias Session = MapCheck.Session
    typealias Block = MapCheck.Block
    typealias Result = MapCheck.Result
    static let confirm = "Confirm survey rule"
    static let unknown = "Rule unavailable"
    static let cancel = "Cancel"

    static func matches(_ goal: String) -> Bool {
        let text = SkillDiscovery.intent(goal)
        let words = Set(text.split { !$0.isLetter }.map(String.init))
        guard !words.isDisjoint(with: ["survey", "estimates", "estimate", "moe"]),
              words.isDisjoint(with: ["palette", "colors", "grayscale", "export", "hide", "delete"]) else { return false }
        return !words.isDisjoint(with: ["uncertainty", "reliability", "reliable", "unreliable", "warnings", "warning"])
            || text.contains("margin of error") || text.contains("margins of error")
    }

    struct Target: Sendable {
        let id, title: String
        let rows: Int64
        let fields: [String: String]
        let selection: JSONValue

        static func read(_ session: Session) throws -> Target? {
            let selected = try session.read("host.selection.get")
            let ids = selected["selected_layer_ids"]?.arrayValue ?? []
            let layers = try MapDiagnostics.tree(session).filter { $0.kind == "vector" }
            let candidates = ids.isEmpty ? layers : layers.filter { ids.contains(.string($0.id)) }
            guard ids.count <= 1, candidates.count == 1, let layer = candidates.first,
                  ids.isEmpty || selected["revision"]?.jsonText == String(session.revision) else { return nil }
            let schema = try session.read("data.layer.describe", .object(["layer_id": .string(layer.id)]))
            guard case .integer(let count) = schema["row_count"], count > 0, let columns = schema["columns"]?.arrayValue else {
                throw Block("Select a nonempty survey table and check its schema.")
            }
            var fields = [String: String]()
            for column in columns {
                guard let name = column["name"]?.stringValue, let type = column["data_type"]?.stringValue,
                      name.range(of: #"^[A-Za-z_][A-Za-z0-9_ ]{0,62}$"#, options: .regularExpression) != nil,
                      type.range(of: #"^(?:U?(?:TINYINT|SMALLINT|INTEGER|BIGINT|HUGEINT)|FLOAT|DOUBLE|BOOLEAN|DECIMAL\(\d+,\d+\))$"#,
                                 options: .regularExpression) != nil else { continue }
                fields[name] = type
            }
            return Target(id: layer.id, title: layer.title, rows: count, fields: fields, selection: selected)
        }
    }

    struct Fields: Sendable {
        let estimate, margin, base, suppression: String

        init?(_ names: [String], in target: Target) {
            guard names.count == 4, Set(names).count == 4,
                  names.allSatisfy({ target.fields[$0] != nil }),
                  names.prefix(3).allSatisfy({ target.fields[$0] != "BOOLEAN" }) else { return nil }
            estimate = names[0]
            margin = names[1]
            base = names[2]
            suppression = names[3]
        }

        var description: String {
            "Estimate \(estimate) · margin of error \(margin) · denominator \(base) · suppression flag \(suppression) (1 withheld, 0 released)"
        }
    }

    struct Rule: Sendable {
        let source, units: String
        let confidence, threshold: Double
        let inclusive: Bool
        var comparison: String { "\(inclusive ? ">=" : ">") \(threshold)" }

        init?(_ text: String) {
            let parts = EstimateReliability.parts(text)
            guard parts.count == 5, (1...100).contains(parts[0].count), (1...40).contains(parts[1].count),
                  !["unknown", "none", "n/a", "?"].contains(parts[0].lowercased()),
                  !["unknown", "none", "n/a", "?"].contains(parts[1].lowercased()),
                  text.rangeOfCharacter(from: .controlCharacters) == nil,
                  let level = Double(parts[2]), level > 0, level < 100, Double(parts[3]) == level,
                  parts[4].range(of: #"^>=? *\d{1,12}(\.\d{1,8})?$"#, options: .regularExpression) != nil,
                  let number = Double(parts[4].drop { "> =".contains($0) }), number > 0 else { return nil }
            source = parts[0]
            units = parts[1]
            confidence = level
            threshold = number
            inclusive = parts[4].hasPrefix(">=")
        }

        var description: String {
            "\(source) · \(confidence.formatted())% confidence · warn when margin of error \(comparison) \(units)"
        }
    }

    enum Plan: Sendable {
        case fields(Target)
        case policy(Target, Fields)
        case review(Target, Fields, Rule)
    }

    private static func parts(_ text: String) -> [String] {
        text.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
    }

    static func inspect(plan: Plan?, reply: String, session: Session) throws -> Result {
        func ask(_ question: String, _ options: [String], _ next: Plan, field: String? = nil) -> Result {
            .ask(.init(revision: session.revision, question: PendingQuestion(question: question, field: field, options: options),
                       reliability: next))
        }
        func policy(_ target: Target, _ fields: Fields) -> Result {
            ask("""
                \(target.title)
                \(fields.description)
                For nonnegative estimates, enter the published absolute margin rule. Separate five values with |.
                Source and year | margin units | published confidence % | field confidence % | warning threshold
                Format example only · Survey guide 2024 | percentage points | 90 | 90 | >= 5
                Use > for a strict threshold. If the flag, units or rule differ, cancel.
                """, [unknown, cancel], .policy(target, fields), field: "survey-rule")
        }
        if reply == cancel { return .done("Cancelled. Values, styles and legends are unchanged.") }
        switch plan {
        case nil:
            guard let target = try Target.read(session) else {
                return .done("Select one survey layer and attach it to review reliability. No estimates were assessed.")
            }
            if let fields = Fields(["estimate", "moe", "denominator", "suppressed"], in: target) {
                return policy(target, fields)
            }
            guard target.fields.count >= 4 else {
                return .done("Reliability unresolved. Supply numeric estimates, margins of error, denominators and a suppression flag.")
            }
            return ask("""
                \(target.title)
                Enter four exact column names separated by |.
                Estimate | margin of error | denominator | suppression flag
                The flag must mean 1 withheld and 0 released. Check source definitions before proceeding.
                Available fields · \(target.fields.keys.sorted().prefix(12).joined(separator: ", "))
                """, [cancel], .fields(target), field: "survey-fields")
        case .fields(let target):
            guard let fields = Fields(parts(reply), in: target) else {
                return .done("Reliability unresolved. Check the four distinct fields and numeric types.")
            }
            return policy(target, fields)
        case .policy(let target, let fields):
            guard let rule = Rule(reply) else {
                return .done("Reliability unresolved. Supply the published rule, margin units, matching confidence levels and a positive threshold. No values were assessed.")
            }
            return ask("""
                \(target.title) · \(target.rows) rows · revision \(session.revision)
                \(fields.description)
                \(rule.description)
                Confirm the source rule, field units and confidence levels. Withheld values stay hidden. This review only counts records.
                """, [confirm, cancel], .review(target, fields, rule))
        case .review(let target, let fields, let rule):
            guard reply == confirm else { return .done("The rule was not confirmed. Nothing changed.") }
            guard try session.read("host.selection.get") == target.selection else {
                throw Block("The selection changed. Review the survey fields again.")
            }
            return try summarize(target, fields, rule, session)
        }
    }
}

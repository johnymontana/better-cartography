// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Keep ordinary style edits separate from paired, scale-dependent labels.
/// Rules use inclusive endpoints. There is no representable scale between
/// a denominator and its nextUp value.
struct NamePlacement: Sendable {
    static func matches(_ goal: String) -> Bool {
        let words = Set(goal.split { !$0.isLetter })
        return !words.isDisjoint(with: ["name", "names", "labels", "lettering"])
            && (!words.isDisjoint(with: ["shorter", "abbreviated", "abbreviations", "abbreviate"])
                || (words.contains("detail") && words.contains("overview")))
    }
    private var revision: UInt64?
    private var unlabelled: Set<String> = []
    private var overrides: Set<String> = []
    private var checked: [String: Set<String>] = [:]

    mutating func observe(_ operation: String, arguments: String, result: JSONValue, at current: UInt64) {
        guard let args = try? JSONValue.parse(arguments), let id = args["layer_id"]?.stringValue else { return }
        if current != revision {
            unlabelled = []
            overrides = []
            checked = [:]
            revision = current
        }
        switch operation {
        case "label.override.list": overrides.insert(id)
        case "layer.style.get":
            if let rules = result["rules"]?.arrayValue, !rules.isEmpty, rules.allSatisfy({ rule in
                rule["symbol"]?["layers"]?.arrayValue?.allSatisfy { $0["type"] != .string("label") } == true
            }) { unlabelled.insert(id) }
        case "style.sql.check":
            guard result.isNull, args["kind"] == .string("text"), let sql = args["sql"]?.stringValue else { return }
            // A verified first-nonblank list of quoted source fields. No
            // invented literal abbreviations or rewriting source characters.
            let term = #"NULLIF\(TRIM\(CAST\("(?:[^"]|"")+" AS VARCHAR\)\), ''\)"#
            if sql.range(of: "^COALESCE\\(" + term + "(?:, " + term + ")+\\)$", options: .regularExpression) != nil {
                checked[id, default: []].insert(sql)
            }
        default: break
        }
    }

    func permits(_ json: String, at current: UInt64) -> Bool {
        guard current == revision, let args = try? JSONValue.parse(json),
              let steps = args["steps"]?.arrayValue, !steps.isEmpty else { return false }
        return [steps, args["alternative_steps"]?.arrayValue ?? []].allSatisfy { variant in
            var seen: Set<String> = []
            return variant.allSatisfy { step in
                guard step["operation"] == .string("layer.style.set_patch"),
                      let id = step["arguments"]?["layer_id"]?.stringValue,
                      unlabelled.contains(id), overrides.contains(id), seen.insert(id).inserted,
                      let pair = step["arguments"]?["patch"]?.arrayValue, pair.count == 2 else { return false }
                var expressions: Set<String> = []
                for patch in pair {
                    guard patch["op"] == .string("add"), patch["path"] == .string("/rules/-"),
                          let rule = patch["value"], rule["filter"] == nil,
                          let layers = rule["symbol"]?["layers"]?.arrayValue, layers.count == 1,
                          layers[0]["type"] == .string("label"),
                          let sql = layers[0]["text"]?["sql"]?.stringValue,
                          checked[id]?.contains(sql) == true,
                          expressions.insert(sql).inserted else { return false }
                }
                let detail = pair[0]["value"], overview = pair[1]["value"]
                guard detail?["min_scale"] == nil, overview?["max_scale"] == nil,
                      let split = detail?["max_scale"]?.doubleValue, split > 0 && split.nextUp.isFinite else { return false }
                return overview?["min_scale"]?.doubleValue == split.nextUp
            }
        }
    }
}

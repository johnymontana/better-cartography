// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A compound brief starts with a boundary inspection. Each later question
/// comes from a named native review button and needs its own evidence.
public enum RateMapRequest {
    public static func recognizes(_ goal: String) -> Bool {
        matches(SkillDiscovery.intent(goal))
    }

    static func matches(_ intent: String) -> Bool {
        // Require both inputs, the fraction and a map image in one complete
        // request. A standalone import, join, map brief or export stays separate.
        guard intent.contains("vacancy"), intent.contains("png") else { return false }
        let boundaries = #"(?:these |the |my )?district (?:boundaries|polygons)"#
        let table = #"(?:this |the |my )?vacancy (?:table|csv|data)"#
        let inputs = "(?:\(boundaries) (?:and|with) \(table)|\(table) (?:and|with|to) \(boundaries))"
        let use = "(?:use|import|join|combine) \(inputs) to (?:show|map|compare) vacancy rates?"
        let join = "join \(table) (?:to|with) \(boundaries),? (?:and )?(?:shade|color|colour) by vacancy rates?"
        let create = #"(?:create|make) a map of district vacancy rates? from (?:these |the |my )?(?:district )?(?:polygons|boundaries) and (?:this |the |my )?(?:vacancy )?csv"#
        let png = #"(?:give me|save|export|make) (?:a )?(?:map[- ]only )?png(?: of (?:(?:just |only )?the map|the map only))?"#
        let map = #"(?:save|export) (?:just |only )?the map(?: only)? as (?:a )?png"#
        let request = "^(?:\(use)|\(join)|\(create))[.,]? (?:and )?(?:\(png)|\(map))[.!?]?$"
        return intent.range(of: request, options: .regularExpression) != nil
    }

    public static func join(_ key: String) -> String? {
        guard key.range(of: #"^[A-Za-z_][A-Za-z0-9_]{0,62}\z"#, options: .regularExpression) != nil else { return nil }
        let question = "Match this spreadsheet by " + key
        return AttributeJoin.requestedKey(question) == key.lowercased() ? question : nil
    }

    public static let classify = "Shade these districts by vacancy rate"
    public static let proof = "Will this still work in black and white? Check the selected layer’s saved thematic classes."
    public static let image = "Export all data as a 1200 × 800 PNG"

    public static func reviewedPalette(_ summary: AgentRunSummary, run: UUID, layer: String) -> JSONValue? {
        guard summary.goal == proof, let evidence = SkillInspection("color-accessibility", summary: summary, run: run),
              let read = evidence.inspection("style.thematic.get"), read.arguments["layer_id"] == .string(layer),
              read.result["revision"] == .integer(Int64(clamping: summary.finalRevision)) else { return nil }
        return read.result["binding"]
    }
}

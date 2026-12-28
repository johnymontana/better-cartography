// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A compound brief starts with a boundary inspection. Each later question
/// comes from a named native review button and needs its own evidence.
public enum RateMapRequest {
    public static func recognizes(_ goal: String) -> Bool {
        matches(SkillDiscovery.intent(goal))
    }

    static func matches(_ intent: String) -> Bool {
        let boundaries = #"^(?:use|import|join|combine) (?:these |the |my )?district (?:boundaries|polygons) "#
        let table = #"(?:and|with) (?:this |the |my )?vacancy (?:table|csv|data) "#
        let measure = #"to (?:show|map|compare) vacancy rates?[.,]? (?:and )?"#
        let image = #"(?:give me|save|export|make) (?:a )?(?:map-only )?png(?: of (?:(?:just |only )?the map|the map only))?[.!?]?$"#
        return intent.range(of: boundaries + table + measure + image, options: .regularExpression) != nil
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

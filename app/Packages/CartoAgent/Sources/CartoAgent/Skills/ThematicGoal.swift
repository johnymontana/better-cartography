// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Identify the measure, never a field by name. A current schema read
/// qualifies one selected layer for a review, not an edit.
public struct ThematicGoal: Sendable, Equatable, Identifiable {
    public enum Measure: String, Sendable, CaseIterable {
        case undecided = "Choose a measure"
        case rate = "Ratio"
        case density = "Per square kilometre"
        case total = "Raw total"
        case circles = "Circle area"

        var skillID: String { self == .circles ? "proportional-symbols" : "thematic-fill" }
    }

    public let id: UUID
    public let layer: String
    public let revision: UInt64
    public let measure: Measure

    static func intent(_ text: String) -> Measure? {
        guard !MapComparison.matches(text) else { return nil }
        if circleIntent(text) { return .circles }
        let words = Set(text.split { !$0.isLetter }.map(String.init))
        guard ["shade ", "map ", "color ", "colour ", "compare ", "show "].contains(where: text.hasPrefix),
              !words.isDisjoint(with: ["districts", "district", "counties", "regions", "polygons", "wards", "neighborhoods"]),
              words.isDisjoint(with: ["hide", "export", "label", "labels", "preset", "presets", "buffer"]) else { return nil }
        let density = words.contains("density")
        let rate = !words.isDisjoint(with: ["rate", "rates", "ratio", "fraction", "share"])
            || text.contains(" divided by ")
        if density && rate { return .undecided }
        if density { return .density }
        if rate { return .rate }
        if words.contains("total") || words.contains("totals") { return .total }
        return words.isDisjoint(with: ["population", "vacancy", "income", "count", "counts"]) ? nil : .undecided
    }

    static func circleIntent(_ text: String) -> Bool {
        let words = Set(text.split { !$0.isLetter }.map(String.init))
        return ["size ", "scale ", "show ", "compare ", "map "].contains(where: text.hasPrefix) &&
            !words.isDisjoint(with: ["circle", "circles", "markers", "symbols", "dots"]) &&
            !words.isDisjoint(with: ["by", "proportional", "proportionally"]) &&
            !words.isDisjoint(with: ["population", "visitors", "visitor", "counts", "totals", "number", "magnitude"]) &&
            words.isDisjoint(with: ["density", "rate", "labels", "districts"])
    }

    public init?(summary: AgentRunSummary, run: UUID) {
        guard summary.stage == .completed, !summary.hasInFlightEffect,
              let kind = Self.intent(SkillDiscovery.intent(summary.goal)),
              let receipt = summary.skillReads.last, receipt.key.runID == run,
              receipt.identity.id == kind.skillID,
              receipt.observedByModel, receipt.delivery.status == .complete,
              SkillCatalog.entries.contains(where: { $0.identity == receipt.identity }) else { return nil }
        let reads = summary.toolCompletions.filter { $0.operationID == "data.layer.describe" }
        guard let read = reads.last, read.key.runID == run, read.key.index > receipt.key.index,
              summary.presentationObservedKeys.contains(read.key),
              let target = read.arguments["layer_id"]?.stringValue,
              reads.allSatisfy({ $0.arguments["layer_id"] == .string(target) }),
              case .success(let revision, let schema, _) = read.outcome, revision == summary.finalRevision,
              let geometry = schema["geometry_type"]?.stringValue?.uppercased(),
              (kind == .circles ? ["POINT", "MULTIPOINT"] : ["POLYGON", "MULTIPOLYGON"]).contains(geometry) else { return nil }
        id = run
        self.revision = revision
        layer = target
        measure = kind
    }
}

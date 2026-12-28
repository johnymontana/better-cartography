// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Suggestions for a native, one-file map export. Only the human's first
/// request informs the draft. Neither a path nor an overwrite grant can
/// travel from a model tool result into the export.
public struct GuidedMapExport: Sendable, Equatable {
    public enum Area: Sendable { case view, all, custom }
    public struct Size: Sendable, Equatable {
        public let width, height: Int
        public let physical: Bool
    }

    public let id: UUID
    public let revision: UInt64
    public let terrain: Bool
    public let format: String
    public let area: Area
    public let size: Size?
    public let dpi: Int?

    static func intent(_ goal: String) -> String? {
        let text = SkillDiscovery.intent(goal)
        let words = text.split { !$0.isLetter && !$0.isNumber }.map(String.init)
        guard let first = words.first, ["save", "export", "write", "download"].contains(first),
              Set(words).isDisjoint(with: ["pdf", "layout", "page", "pages", "trim", "bleed", "project",
                                           "csv", "geojson", "gpkg", "gpx", "sidecar", "georeferenced", "world"]),
              !text.contains("relief only"), !text.contains("terrain only") else { return nil }
        let formats = Set(words).intersection(["png", "jpeg", "jpg", "svg", "tiff", "tif"])
        guard formats.count == 1, let format = formats.first else { return nil }
        return ["jpg": "jpeg", "tif": "tiff"][format] ?? format
    }

    static func dimensions(_ text: String, svg: Bool) -> Size? {
        guard let match = text.firstMatch(of: #/(?:^|\s)(\d{1,7})\s*[×x]\s*(\d{1,7})(?:\s*(mm|pt|px|pixels?|points?|cm|inches|in))?\b/#),
              let w = Int(match.1), let h = Int(match.2), w > 0, h > 0 else { return nil }
        let unit = String(match.3 ?? "")
        guard unit == "mm" || unit.isEmpty || (svg ? ["pt", "point", "points"] : ["px", "pixel", "pixels"]).contains(unit) else { return nil }
        return Size(width: w, height: h, physical: unit == "mm")
    }

    public init?(summary: AgentRunSummary, run: UUID) {
        guard let format = Self.intent(summary.goal), SkillDiscovery.choose(summary.goal) == .playbook("export"),
              let evidence = SkillInspection("export", summary: summary, run: run),
              let terrain = evidence.inspection("export.terrain.check")?.result.boolValue else { return nil }
        let text = SkillDiscovery.intent(summary.goal)
        id = run
        revision = summary.finalRevision
        self.terrain = terrain
        self.format = format
        size = Self.dimensions(text, svg: format == "svg")
        dpi = text.firstMatch(of: #/\b(\d{1,5})\s*dpi\b/#).flatMap { Int($0.1) }
        if text.contains("all data") || text.contains("all layers") || text.contains("all the map data") { area = .all }
        else if text.contains("bounds") || text.contains("custom") || text.contains("bbox") { area = .custom }
        else { area = .view }
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The model can inspect the current layers. Selecting a file and publishing
/// a reviewed choice stay with native intake, outside the model turn.
public struct GuidedImport: Equatable, Identifiable, Sendable {
    public enum Kind: String, Sendable {
        case local = "local-intake"
        case terrain = "terrain-intake"
    }

    public let id: UUID
    public let revision: UInt64
    public let kind: Kind

    static func intent(_ text: String) -> Kind? {
        if RateMapRequest.matches(text) { return .local }
        let words = text.split { !$0.isLetter && !$0.isNumber }.map(String.init)
        guard let verb = words.first, ["import", "inspect", "choose", "load", "open", "map", "add", "prepare"].contains(verb),
              !words.contains("join"), !words.contains("download") else { return nil }
        let terms = Set(words)
        if !terms.isDisjoint(with: ["dem", "terrain", "elevation"]),
           !terms.isDisjoint(with: ["local", "file", "geotiff", "tiff", "tif", "raster", "dem"]) {
            // A source metadata read needs terrain.source.describe. The
            // intake workflow only lists layers before native file review.
            if verb == "inspect", terms.isDisjoint(with: ["import", "prepare", "load"]),
               !terms.isDisjoint(with: ["driver", "pixel", "pixels", "dimensions", "metadata", "bands"]) {
                return nil
            }
            return .terrain
        }
        guard terms.isDisjoint(with: ["dem", "terrain", "elevation", "relief"]) else { return nil }
        if !terms.isDisjoint(with: ["geopackage", "gpkg", "geojson", "csv", "shapefile", "xlsx", "kml",
                                    "kmz", "tsv", "geoparquet", "parquet", "gpx", "filegdb"]) ||
            (terms.contains("local") && terms.contains("file")) { return .local }
        return nil
    }

    public init?(summary: AgentRunSummary, run: UUID) {
        guard summary.stage == .completed, !summary.hasInFlightEffect,
              let kind = Self.intent(SkillDiscovery.intent(summary.goal)),
              let receipt = summary.skillReads.last, receipt.key.runID == run, receipt.identity.id == kind.rawValue,
              receipt.observedByModel, receipt.delivery.status == .complete,
              SkillCatalog.entries.contains(where: { $0.identity == receipt.identity }),
              let read = summary.toolCompletions.last(where: { $0.operationID == "layer.tree.list" }),
              read.key.runID == run, read.key.index > receipt.key.index,
              summary.presentationObservedKeys.contains(read.key),
              case .success(let revision, .array, _) = read.outcome, revision == summary.finalRevision else { return nil }
        self.id = run
        self.revision = revision
        self.kind = kind
    }
}

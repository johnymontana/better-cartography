// Better Cartography — proprietary, see app/LICENSE.
import Foundation

// STAC imagery (#347): the engine's scene search and the imagery a plan
// asks of a STAC dataset, decoded from its JSON (catalog.schema.json's
// `SceneSearch`, `ServiceOptions`, `ImageryDelivered`). Thin: every field
// is the engine's; nothing is computed here but presentation.

/// Which found scene comes first in a mosaic.
enum CatalogScenePriority: String, Codable, Equatable, Sendable, CaseIterable {
    case leastCloud = "least_cloud"
    case newest

    var title: String {
        switch self {
        case .leastCloud: "Least cloud first"
        case .newest: "Newest first"
        }
    }
}

/// The display stretch, recorded on the layer with the range used.
enum CatalogDisplayStretch: Codable, Equatable, Sendable {
    case percentile(low: Double, high: Double)
    case fixed(min: Double, max: Double)

    static let standard = CatalogDisplayStretch.percentile(low: 2, high: 98)

    private enum Keys: String, CodingKey { case kind, low, high, min, max }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "fixed": self = .fixed(min: try c.decode(Double.self, forKey: .min),
                                    max: try c.decode(Double.self, forKey: .max))
        default: self = .percentile(low: try c.decodeIfPresent(Double.self, forKey: .low) ?? 2,
                                    high: try c.decodeIfPresent(Double.self, forKey: .high) ?? 98)
        }
    }

    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .percentile(let low, let high):
            try c.encode("percentile", forKey: .kind); try c.encode(low, forKey: .low); try c.encode(high, forKey: .high)
        case .fixed(let min, let max):
            try c.encode("fixed", forKey: .kind); try c.encode(min, forKey: .min); try c.encode(max, forKey: .max)
        }
    }

    var title: String {
        switch self {
        case .percentile(let low, let high):
            "Percentile \(low.formatted())–\(high.formatted())"
        case .fixed(let min, let max):
            "Fixed \(min.formatted())–\(max.formatted())"
        }
    }
}

/// The imagery a plan asks of a STAC dataset: explicit scenes, or filters
/// the job searches with.
struct CatalogImageryRequest: Codable, Equatable, Sendable {
    var scenes: [String] = []
    var priority: CatalogScenePriority = .leastCloud
    var maxCloud: Double?
    var datetime: String?
    var maxScenes: UInt32?
    var stretch: CatalogDisplayStretch = .standard

    init(scenes: [String] = [], priority: CatalogScenePriority = .leastCloud, maxCloud: Double? = nil,
         datetime: String? = nil, maxScenes: UInt32? = nil, stretch: CatalogDisplayStretch = .standard) {
        self.scenes = scenes; self.priority = priority; self.maxCloud = maxCloud
        self.datetime = datetime; self.maxScenes = maxScenes; self.stretch = stretch
    }

    private enum Keys: String, CodingKey { case scenes, priority, maxCloud, datetime, maxScenes, stretch }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        scenes = try c.decodeIfPresent([String].self, forKey: .scenes) ?? []
        priority = try c.decodeIfPresent(CatalogScenePriority.self, forKey: .priority) ?? .leastCloud
        maxCloud = try c.decodeIfPresent(Double.self, forKey: .maxCloud)
        datetime = try c.decodeIfPresent(String.self, forKey: .datetime)
        maxScenes = try c.decodeIfPresent(UInt32.self, forKey: .maxScenes)
        stretch = try c.decodeIfPresent(CatalogDisplayStretch.self, forKey: .stretch) ?? .standard
    }

    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        if !scenes.isEmpty { try c.encode(scenes, forKey: .scenes) }
        try c.encode(priority, forKey: .priority)
        try c.encodeIfPresent(maxCloud, forKey: .maxCloud)
        try c.encodeIfPresent(datetime, forKey: .datetime)
        try c.encodeIfPresent(maxScenes, forKey: .maxScenes)
        try c.encode(stretch, forKey: .stretch)
    }
}

/// Provider-specific options, bound to the reviewed plan.
struct CatalogServiceOptions: Codable, Equatable, Sendable {
    var water: CatalogWaterSelection?
    var imagery: CatalogImageryRequest?
    var survey: CatalogSwissSurvey?
    var overture: CatalogOvertureOptions?
}

/// One band asset of a scene, as read (hrefs never carry a query).
struct CatalogSceneAsset: Codable, Equatable, Sendable {
    var key: String
    var role: String
    var href: String
    var mediaType: String?
    var publishedChecksum: String?
    var publishedSize: UInt64?
}

/// Exact evidence for one reviewed classification mask. Scene-level cloud
/// cover never fills an unknown local value.
struct CatalogClearCoverage: Codable, Equatable, Sendable {
    let sceneId: String?
    let assetKey: String?
    let clearPercent: Double?
    let inside: UInt64
    let observed: UInt64
    let clear: UInt64
}

enum CatalogScenePurpose: String, Codable, Sendable {
    case mask = "clear_coverage"
    case preview = "preview_bands"
}

struct CatalogSceneRead: Codable, Equatable, Identifiable, Sendable {
    let searchId: String
    let itemId: String
    let purpose: CatalogScenePurpose
    let area: CatalogAreaKind
    var id: String { itemId + purpose.rawValue }
}

struct CatalogSceneReadResult: Decodable, Sendable {
    let request: CatalogSceneRead
    let bytesRead: UInt64
    let previewPng: String?
    let bandRanges: [[Double]]?
    let coverage: CatalogClearCoverage?
}

/// Approved Landsat metadata. The scene outline is separate from the
/// number of output pixels actually contributed after QA and mosaic order.
struct CatalogLandsatLineage: Codable, Equatable, Sendable {
    let platform, productId, level, processed: String
    let footprint: [[Double]]
    let validPixels: UInt64?
}

/// One item a scene search found.
struct CatalogSceneCandidate: Codable, Equatable, Sendable, Identifiable {
    var itemId: String
    var collection: String
    var datetime: String?
    var cloudCover: Double?
    var bbox: CatalogGeographicBounds?
    var coversArea: Bool
    var epsg: UInt32?
    var landsat: CatalogLandsatLineage?
    var coverage: CatalogClearCoverage?
    /// Metadata only. The view never fetches this link.
    var thumbnail: String?
    var assets: [CatalogSceneAsset]
    /// Why it cannot be composited.
    var problem: String?

    var id: String { itemId }

    private enum Keys: String, CodingKey {
        case itemId, collection, datetime, cloudCover, bbox, coversArea, epsg, thumbnail, assets, problem, coverage, landsat
    }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        itemId = try c.decode(String.self, forKey: .itemId)
        collection = try c.decodeIfPresent(String.self, forKey: .collection) ?? ""
        datetime = try c.decodeIfPresent(String.self, forKey: .datetime)
        cloudCover = try c.decodeIfPresent(Double.self, forKey: .cloudCover)
        bbox = try c.decodeIfPresent(CatalogGeographicBounds.self, forKey: .bbox)
        coversArea = try c.decodeIfPresent(Bool.self, forKey: .coversArea) ?? false
        epsg = try c.decodeIfPresent(UInt32.self, forKey: .epsg)
        landsat = try c.decodeIfPresent(CatalogLandsatLineage.self, forKey: .landsat)
        coverage = try c.decodeIfPresent(CatalogClearCoverage.self, forKey: .coverage)
        thumbnail = try c.decodeIfPresent(String.self, forKey: .thumbnail)
        assets = try c.decodeIfPresent([CatalogSceneAsset].self, forKey: .assets) ?? []
        problem = try c.decodeIfPresent(String.self, forKey: .problem)
    }

    /// The row's text: date, cloud, coverage and CRS (board 04's facts style).
    var summary: String {
        let date = datetime.map { CatalogText.date(String($0.prefix(10))) } ?? "Date unknown"
        let cloud = cloudCover.map { "\(Int($0.rounded()))% cloud" } ?? "cloud unknown"
        let covers = landsat == nil ? (coversArea ? "covers the area" : "covers part of the area")
            : (coversArea ? "scene bounds contain the area" : "check scene footprint")
        let crs = epsg.map { "EPSG:\($0)" } ?? "CRS unknown"
        return "\(date) · \(cloud) · \(covers) · \(crs)"
    }
}

/// What `Engine.catalogStacSearch` returns.
struct CatalogSceneSearch: Codable, Equatable, Sendable {
    var datasetId: String
    var searchId: String?
    var searchedOn: String
    var matched: UInt64?
    var candidates: [CatalogSceneCandidate]
    var truncated: String?
    var requests: UInt64

    private enum Keys: String, CodingKey { case datasetId, searchId, searchedOn, matched, candidates, truncated, requests }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        datasetId = try c.decode(String.self, forKey: .datasetId)
        searchId = try c.decodeIfPresent(String.self, forKey: .searchId)
        searchedOn = try c.decodeIfPresent(String.self, forKey: .searchedOn) ?? ""
        matched = try c.decodeIfPresent(UInt64.self, forKey: .matched)
        candidates = try c.decodeIfPresent([CatalogSceneCandidate].self, forKey: .candidates) ?? []
        truncated = try c.decodeIfPresent(String.self, forKey: .truncated)
        requests = try c.decodeIfPresent(UInt64.self, forKey: .requests) ?? 0
    }
}

/// What `Engine.catalogStacSearch` takes.
struct CatalogSceneSearchRequest: Encodable, Equatable, Sendable {
    var datasetId: String
    var area: CatalogAreaKind
    var datetime: String?
    var maxCloud: Double?
}

/// A delivered composite's record (on a layer's source snapshot).
struct CatalogImageryDelivered: Codable, Equatable, Sendable {
    struct Scene: Codable, Equatable, Sendable {
        var itemId: String
        var datetime: String?
        var cloudCover: Double?
        var coverage: CatalogClearCoverage?
        var landsat: CatalogLandsatLineage?
    }
    var scenes: [Scene]
    var priority: CatalogScenePriority
    var rule: String
    var stretch: CatalogDisplayStretch
    var stretchApplied: [[Double]]
    var materialisation: String
}

/// Presentation of a STAC dataset (#347).
enum CatalogStac {
    static let sentinelC1ID = "stac.sentinel-2-c1-l2a-a7f9cdcd"
    static let landsatID = "stac.landsat-c2-l2-4f81f7d4"
    static let landsatProfile = "landsat-aws"
    /// Whether `datasetId` is a STAC dataset (`stac.<product>`).
    static func isStac(_ datasetId: String) -> Bool { datasetId.hasPrefix("stac.") }

    /// The picker's summary line after a search.
    static func searchSummary(_ s: CatalogSceneSearch) -> String {
        let usable = s.candidates.filter { $0.problem == nil }.count
        var text = "\(s.candidates.count) scene\(s.candidates.count == 1 ? "" : "s") · \(usable) usable"
        if let matched = s.matched { text += " · \(matched) matched" }
        if let truncated = s.truncated { text += " · stopped early: \(truncated)" }
        return text
    }
}

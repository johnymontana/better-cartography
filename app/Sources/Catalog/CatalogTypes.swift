// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation

// Codable mirrors of `schemas/catalog.schema.json` (#51, ADR 0014): the JSON
// the engine's three catalog inspections return. The engine owns every value;
// these types only decode and present it. Unknown object fields are ignored
// and unknown enum words or `kind`s decode to `.other`, so a newer engine
// never makes the catalog fail to open.

/// The one decoder and encoder of catalog JSON: snake_case on the wire.
enum CatalogJSON {
    static let decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }()
    static let encoder: JSONEncoder = {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return encoder
    }()

    static func decode<T: Decodable>(_ type: T.Type, from text: String) throws -> T {
        try decoder.decode(type, from: Data(text.utf8))
    }
    static func encodeText<T: Encodable>(_ value: T) throws -> String {
        String(decoding: try encoder.encode(value), as: UTF8.self)
    }
}

/// A key of any name, for untagged enums whose one key names the case.
private struct CatalogAnyKey: CodingKey {
    let stringValue: String
    var intValue: Int? { nil }
    init(_ string: String) { stringValue = string }
    init?(stringValue: String) { self.stringValue = stringValue }
    init?(intValue: Int) { nil }
}

// MARK: Areas

/// A rectangle in the map CRS (`project.schema.json#/$defs/Bbox`).
struct CatalogBbox: Codable, Equatable, Hashable, Sendable {
    var minX: Double
    var minY: Double
    var maxX: Double
    var maxY: Double
}

/// Longitude/latitude degrees, EPSG:4326, longitude first.
struct CatalogGeographicBounds: Codable, Equatable, Hashable, Sendable {
    var west: Double
    var south: Double
    var east: Double
    var north: Double
}

/// The area a plan is asked for. The app only chooses the kind; the engine
/// freezes it.
enum CatalogAreaKind: Codable, Equatable, Hashable, Sendable {
    case mapExtent
    case currentView(extent: CatalogBbox)
    case other(String)
    /// A named place (#56): looked up through Apple Maps (`apple_maps`) or
    /// typed by hand (`manual`); lon/lat bounds, frozen as given.
    case place(name: String, provider: String, bounds: CatalogGeographicBounds)
    /// The buffer of a line (#778): `line` ([lon, lat] vertices) or a line
    /// `feature`; the engine's frozen kind has both.
    case routeCorridor(line: [[Double]], distanceM: Double, feature: CatalogFeatureBinding?)
    /// A polygon feature, bound to its layer's revision (#778).
    case selectedPolygon(feature: CatalogFeatureBinding)
    /// Bounds typed in EPSG:4326 lon/lat degrees (#778).
    case typedBounds(bounds: CatalogGeographicBounds)

    private enum Keys: String, CodingKey { case kind, extent, name, provider, bounds, line, distanceM, feature }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        let kind = try c.decode(String.self, forKey: .kind)
        switch kind {
        case "map_extent": self = .mapExtent
        case "current_view": self = .currentView(extent: try c.decode(CatalogBbox.self, forKey: .extent))
        case "place":
            self = .place(name: try c.decode(String.self, forKey: .name), provider: try c.decode(String.self, forKey: .provider),
                          bounds: try c.decode(CatalogGeographicBounds.self, forKey: .bounds))
        case "route_corridor":
            self = .routeCorridor(line: try c.decodeIfPresent([[Double]].self, forKey: .line) ?? [],
                                  distanceM: try c.decode(Double.self, forKey: .distanceM),
                                  feature: try c.decodeIfPresent(CatalogFeatureBinding.self, forKey: .feature))
        case "selected_polygon": self = .selectedPolygon(feature: try c.decode(CatalogFeatureBinding.self, forKey: .feature))
        case "typed_bounds": self = .typedBounds(bounds: try c.decode(CatalogGeographicBounds.self, forKey: .bounds))
        default: self = .other(kind)
        }
    }
    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .mapExtent: try c.encode("map_extent", forKey: .kind)
        case .currentView(let extent):
            try c.encode("current_view", forKey: .kind); try c.encode(extent, forKey: .extent)
        case .other(let kind): try c.encode(kind, forKey: .kind)
        case .place(let name, let provider, let bounds):
            try c.encode("place", forKey: .kind); try c.encode(name, forKey: .name)
            try c.encode(provider, forKey: .provider); try c.encode(bounds, forKey: .bounds)
        case .routeCorridor(let line, let distanceM, let feature):
            try c.encode("route_corridor", forKey: .kind)
            if !line.isEmpty { try c.encode(line, forKey: .line) }
            try c.encode(distanceM, forKey: .distanceM)
            try c.encodeIfPresent(feature, forKey: .feature)
        case .selectedPolygon(let feature):
            try c.encode("selected_polygon", forKey: .kind); try c.encode(feature, forKey: .feature)
        case .typedBounds(let bounds):
            try c.encode("typed_bounds", forKey: .kind); try c.encode(bounds, forKey: .bounds)
        }
    }
    /// The engine's name: `map_extent`, `current_view`, `place`,
    /// `route_corridor`, `selected_polygon`, `typed_bounds`.
    var name: String {
        switch self {
        case .mapExtent: "map_extent"
        case .currentView: "current_view"
        case .other(let kind): kind
        case .place: "place"
        case .routeCorridor: "route_corridor"
        case .selectedPolygon: "selected_polygon"
        case .typedBounds: "typed_bounds"
        }
    }
    var title: String {
        switch self {
        case .mapExtent: "Map extent"
        case .currentView: "Current view"
        case .other(let kind): kind
        case .place(let name, _, _): name
        case .routeCorridor(_, let distanceM, _): "Route corridor · \(CatalogAreaChoices.metres(distanceM))"
        case .selectedPolygon: "Selected polygon"
        case .typedBounds: "Typed bounds"
        }
    }
}

/// An area frozen by the engine when the plan was made.
struct CatalogArea: Codable, Equatable, Sendable {
    var kind: CatalogAreaKind
    var bounds: CatalogGeographicBounds
    var crs: String
    var axisOrder: String
    var sourceCrs: String
    var sourceExtent: CatalogBbox
    var frozenAtRevision: UInt64
    /// A corridor's or polygon's exact shape (#778); `nil` for a rectangle.
    var footprint: CatalogAreaFootprint?
}

// MARK: Descriptor

enum CatalogGeometry: Codable, Equatable, Hashable, Sendable {
    case points, lines, polygons, mixed
    case raster(bands: UInt32)
    case other(String)

    init(from decoder: any Decoder) throws {
        if let word = try? decoder.singleValueContainer().decode(String.self) {
            switch word {
            case "points": self = .points
            case "lines": self = .lines
            case "polygons": self = .polygons
            case "mixed": self = .mixed
            default: self = .other(word)
            }
            return
        }
        let c = try decoder.container(keyedBy: CatalogAnyKey.self)
        guard let key = c.allKeys.first else { self = .other("unknown"); return }
        if key.stringValue == "raster" {
            struct Raster: Decodable { var bands: UInt32 }
            if let raster = try? c.decode(Raster.self, forKey: key) { self = .raster(bands: raster.bands); return }
        }
        self = .other(key.stringValue)
    }
    func encode(to encoder: any Encoder) throws {
        switch self {
        case .raster(let bands):
            var c = encoder.container(keyedBy: CatalogAnyKey.self)
            var inner = c.nestedContainer(keyedBy: CatalogAnyKey.self, forKey: CatalogAnyKey("raster"))
            try inner.encode(bands, forKey: CatalogAnyKey("bands"))
        default:
            var c = encoder.singleValueContainer(); try c.encode(word)
        }
    }
    /// The engine's word: `points`, `raster`.
    var word: String {
        switch self {
        case .points: "points"
        case .lines: "lines"
        case .polygons: "polygons"
        case .mixed: "mixed"
        case .raster: "raster"
        case .other(let word): word
        }
    }
    var isRaster: Bool { if case .raster = self { true } else { false } }
    /// As a person reads it: "Polygons", "Raster · 1 band".
    var title: String {
        switch self {
        case .raster(let bands): "Raster · \(bands) band\(bands == 1 ? "" : "s")"
        default: word.capitalized
        }
    }
}

enum CatalogCoverage: Codable, Equatable, Sendable {
    case global
    case bounds(CatalogGeographicBounds)
    case described(String)
    case other(String)

    init(from decoder: any Decoder) throws {
        if let word = try? decoder.singleValueContainer().decode(String.self) {
            self = word == "global" ? .global : .other(word); return
        }
        let c = try decoder.container(keyedBy: CatalogAnyKey.self)
        guard let key = c.allKeys.first else { self = .other("unknown"); return }
        switch key.stringValue {
        case "bounds":
            if let bounds = try? c.decode(CatalogGeographicBounds.self, forKey: key) { self = .bounds(bounds); return }
        case "described":
            if let text = try? c.decode(String.self, forKey: key) { self = .described(text); return }
        default: break
        }
        self = .other(key.stringValue)
    }
    func encode(to encoder: any Encoder) throws {
        switch self {
        case .global: var c = encoder.singleValueContainer(); try c.encode("global")
        case .other(let word): var c = encoder.singleValueContainer(); try c.encode(word)
        case .bounds(let bounds):
            var c = encoder.container(keyedBy: CatalogAnyKey.self); try c.encode(bounds, forKey: CatalogAnyKey("bounds"))
        case .described(let text):
            var c = encoder.container(keyedBy: CatalogAnyKey.self); try c.encode(text, forKey: CatalogAnyKey("described"))
        }
    }
}

struct CatalogOvertureReleaseReview: Codable, Equatable, Sendable {
    var retired: String
    var replacement: String
    var checkedOn: String
    var replacementLicence: String
    var message: String
}

struct CatalogRelease: Codable, Equatable, Sendable {
    var id: String
    var date: String?
    var pinned: Bool
    var verifiedOn: String?
    var note: String?
}

enum CatalogLicenceStatus: Codable, Equatable, Hashable, Sendable {
    case known, check, varies
    case other(String)

    init(from decoder: any Decoder) throws {
        let word = try decoder.singleValueContainer().decode(String.self)
        switch word {
        case "known": self = .known
        case "check": self = .check
        case "varies": self = .varies
        default: self = .other(word)
        }
    }
    func encode(to encoder: any Encoder) throws {
        var c = encoder.singleValueContainer(); try c.encode(word)
    }
    var word: String {
        switch self {
        case .known: "known"
        case .check: "check"
        case .varies: "varies"
        case .other(let word): word
        }
    }
}

struct CatalogPublicationReview: Codable, Equatable, Sendable {
    var releaseId: String
    var printing: Bool?
    var embedding: Bool?
    var redistribution: Bool?
}

enum CatalogUseDecision: String, Codable, Sendable {
    case allowed, conditional, blocked, unknown
}

struct CatalogEditionRights: Codable, Equatable, Sendable {
    var viewing: CatalogUseDecision
    var processing: CatalogUseDecision
    var caching: CatalogUseDecision
    var printing: CatalogUseDecision
    var embedding: CatalogUseDecision
    var redistribution: CatalogUseDecision
    var notice: String?

    var rows: [(String, String)] {
        [("Viewing", viewing), ("Processing", processing), ("Caching", caching),
         ("Printing", printing), ("Embedding", embedding), ("Redistribution", redistribution)]
            .map { ($0.0, $0.1.rawValue.capitalized) }
    }
}

struct CatalogConnectionScope: Codable, Equatable, Sendable {
    var profileId: String
    var providerProfile: String
    var destinationHost: String
    var intendedUse: String
    var cost: String
}

struct CatalogLicence: Codable, Equatable, Sendable {
    var publication: CatalogPublicationReview?
    var status: CatalogLicenceStatus
    var name: String?
    var url: String?
    var attribution: String?
    var checkedOn: String?
    var restrictions: [String]
    var note: String?

    init(status: CatalogLicenceStatus, name: String? = nil, url: String? = nil, attribution: String? = nil,
         checkedOn: String? = nil, restrictions: [String] = [], note: String? = nil) {
        self.status = status; self.name = name; self.url = url; self.attribution = attribution
        self.checkedOn = checkedOn; self.restrictions = restrictions; self.note = note
    }
    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        publication = try c.decodeIfPresent(CatalogPublicationReview.self, forKey: .publication)
        status = try c.decode(CatalogLicenceStatus.self, forKey: .status)
        name = try c.decodeIfPresent(String.self, forKey: .name)
        url = try c.decodeIfPresent(String.self, forKey: .url)
        attribution = try c.decodeIfPresent(String.self, forKey: .attribution)
        checkedOn = try c.decodeIfPresent(String.self, forKey: .checkedOn)
        restrictions = try c.decodeIfPresent([String].self, forKey: .restrictions) ?? []
        note = try c.decodeIfPresent(String.self, forKey: .note)
    }
}

struct CatalogColumn: Codable, Equatable, Sendable {
    var name: String
    var dataType: String
    var doc: String?
}

enum CatalogSurface: Codable, Equatable, Sendable {
    case dsm, dtm, unknown
    case other(String)

    init(from decoder: any Decoder) throws {
        let word = try decoder.singleValueContainer().decode(String.self)
        switch word {
        case "dsm": self = .dsm
        case "dtm": self = .dtm
        case "unknown": self = .unknown
        default: self = .other(word)
        }
    }
    func encode(to encoder: any Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .dsm: try c.encode("dsm")
        case .dtm: try c.encode("dtm")
        case .unknown: try c.encode("unknown")
        case .other(let word): try c.encode(word)
        }
    }
}

struct CatalogElevationFacts: Codable, Equatable, Sendable {
    var surface: CatalogSurface
    var verticalUnit: String
    var verticalReference: String
    var nativeResolutionM: Double?
    var nodata: String?
}

struct CatalogNetworkDisclosure: Codable, Equatable, Sendable {
    var destinationHost: String
    var sends: String
    var canRevealArea: Bool
}

/// What credentials acquisition needs; never a secret.
enum CatalogCredentialNeed: Codable, Equatable, Sendable {
    case none
    case account
    case apiKey(providerProfile: String)
    case other(String)

    init(from decoder: any Decoder) throws {
        if let word = try? decoder.singleValueContainer().decode(String.self) {
            switch word {
            case "none": self = .none
            case "account": self = .account
            default: self = .other(word)
            }
            return
        }
        let c = try decoder.container(keyedBy: CatalogAnyKey.self)
        guard let key = c.allKeys.first else { self = .other("unknown"); return }
        if key.stringValue == "apiKey" || key.stringValue == "api_key" {
            struct Profile: Decodable { var providerProfile: String }
            if let profile = try? c.decode(Profile.self, forKey: key) { self = .apiKey(providerProfile: profile.providerProfile); return }
        }
        self = .other(key.stringValue)
    }
    func encode(to encoder: any Encoder) throws {
        switch self {
        case .none: var c = encoder.singleValueContainer(); try c.encode("none")
        case .account: var c = encoder.singleValueContainer(); try c.encode("account")
        case .other(let word): var c = encoder.singleValueContainer(); try c.encode(word)
        case .apiKey(let profile):
            var c = encoder.container(keyedBy: CatalogAnyKey.self)
            var inner = c.nestedContainer(keyedBy: CatalogAnyKey.self, forKey: CatalogAnyKey("apiKey"))
            try inner.encode(profile, forKey: CatalogAnyKey("providerProfile"))
        }
    }
}

struct CatalogFeatureKey: Codable, Equatable, Sendable {
    var column: String
    var scope: String
    var stability: String
}

struct CatalogResolvedAsset: Codable, Equatable, Sendable {
    var location: String
    var bytes: UInt64?
    var sha256: String?
    var etag: String?
    var lastModified: String?
    /// The provider's item (a The National Map product, #354); `nil` when
    /// the provider lists none.
    var item: CatalogAssetItem?
}

/// One bundled dataset, as `catalog_describe` returns it.
struct CatalogDatasetDescriptor: Codable, Equatable, Sendable {
    var boundary: CatalogBoundaryEdition?
    var naturalEarth: CatalogNaturalEarthEdition?
    var id: String
    var providerId: String
    var providerName: String
    var product: String
    var title: String
    var summary: String
    var geometry: CatalogGeometry
    var coverage: CatalogCoverage
    var release: CatalogRelease
    var licence: CatalogLicence
    var attributionRequired: Bool
    var columns: [CatalogColumn]
    /// Rows copied from the pinned release; empty when the bundle has none.
    var sampleRows: [[String: JSONValue]]
    var elevation: CatalogElevationFacts?
    var detail: String?
    var sourceLocation: String
    var network: CatalogNetworkDisclosure
    var credential: CatalogCredentialNeed
    var featureKey: CatalogFeatureKey?
    var keywords: [String]
    var estimateBasis: String
    var pinnedAssets: [CatalogResolvedAsset]
    var featureCount: UInt64?
    /// How a tiled dataset is addressed and what a pixel measures per zoom
    /// (#352); `nil` for anything else.
    var xyz: CatalogXyzTiles?
    /// A WMS/WMTS layer's offer (#348); `nil` for anything else.
    var service: CatalogServiceImagery?
    /// Why this build cannot add the dataset (#835); `nil` when it can.
    var unavailable: String?

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        providerId = try c.decode(String.self, forKey: .providerId)
        boundary = try c.decodeIfPresent(CatalogBoundaryEdition.self, forKey: .boundary)
        naturalEarth = try c.decodeIfPresent(CatalogNaturalEarthEdition.self, forKey: .naturalEarth)
        providerName = try c.decode(String.self, forKey: .providerName)
        product = try c.decode(String.self, forKey: .product)
        title = try c.decode(String.self, forKey: .title)
        summary = try c.decodeIfPresent(String.self, forKey: .summary) ?? ""
        geometry = try c.decode(CatalogGeometry.self, forKey: .geometry)
        coverage = try c.decode(CatalogCoverage.self, forKey: .coverage)
        release = try c.decode(CatalogRelease.self, forKey: .release)
        licence = try c.decode(CatalogLicence.self, forKey: .licence)
        attributionRequired = try c.decodeIfPresent(Bool.self, forKey: .attributionRequired) ?? false
        columns = try c.decodeIfPresent([CatalogColumn].self, forKey: .columns) ?? []
        sampleRows = try c.decodeIfPresent([[String: JSONValue]].self, forKey: .sampleRows) ?? []
        elevation = try c.decodeIfPresent(CatalogElevationFacts.self, forKey: .elevation)
        detail = try c.decodeIfPresent(String.self, forKey: .detail)
        sourceLocation = try c.decode(String.self, forKey: .sourceLocation)
        network = try c.decode(CatalogNetworkDisclosure.self, forKey: .network)
        credential = try c.decodeIfPresent(CatalogCredentialNeed.self, forKey: .credential) ?? .none
        featureKey = try c.decodeIfPresent(CatalogFeatureKey.self, forKey: .featureKey)
        keywords = try c.decodeIfPresent([String].self, forKey: .keywords) ?? []
        estimateBasis = try c.decodeIfPresent(String.self, forKey: .estimateBasis) ?? ""
        pinnedAssets = try c.decodeIfPresent([CatalogResolvedAsset].self, forKey: .pinnedAssets) ?? []
        featureCount = try c.decodeIfPresent(UInt64.self, forKey: .featureCount)
        xyz = try c.decodeIfPresent(CatalogXyzTiles.self, forKey: .xyz)
        service = try? c.decodeIfPresent(CatalogServiceImagery.self, forKey: .service)
        unavailable = try c.decodeIfPresent(String.self, forKey: .unavailable)
    }
}

/// The ground size of one tile pixel at one zoom, at the equator.
struct CatalogXyzLevel: Codable, Equatable, Sendable {
    var zoom: UInt8
    var metresPerPixel: Double
}

/// A dataset served as `{z}/{x}/{y}` tiles (#352).
struct CatalogXyzTiles: Codable, Equatable, Sendable {
    var template: String
    var encoding: String
    var tileSize: UInt32
    var minZoom: UInt8
    var maxZoom: UInt8
    var defaultZoom: UInt8
    var crs: String
    var levels: [CatalogXyzLevel]
}

// MARK: Search

/// Search filters apply to the full catalog, before the engine pages results.
struct CatalogSearchFilters: Codable, Equatable, Sendable {
    var role: String?
    var provider: String?
    var datasetIds: [String] = []
    var intersectsArea = false
    var releasedSince: String?
    var releasedUntil: String?
    var rights: String?
    var availability: String?
}

struct CatalogSearchRequest: Codable, Equatable, Sendable {
    var text: String
    var area: CatalogAreaKind?
    var limit: UInt32 = 20
    var offset: UInt32 = 0
    var filters: CatalogSearchFilters?
    var cursor: String?
}

struct CatalogMatchReason: Codable, Equatable, Hashable, Sendable {
    var field: String
    var term: String
}

/// A number that may be unknown; `value == nil` always carries a reason.
struct CatalogEstimate: Codable, Equatable, Sendable {
    var value: UInt64?
    var reason: String?
}

struct CatalogEstimates: Codable, Equatable, Sendable {
    var features: CatalogEstimate
    var downloadBytes: CatalogEstimate
    var diskBytes: CatalogEstimate
    var requests: CatalogEstimate
    /// 1° cells or zoom tiles the job will request; only tiled sources
    /// (#353, #352) have it.
    /// Absent from the JSON for other sources (synthesized decoding reads
    /// an optional with `decodeIfPresent`).
    var tiles: CatalogEstimate?
    /// The requested area in km² (#778); a plan has it, a search hit not.
    var areaKm2: CatalogAreaEstimate?
}

struct CatalogSearchHit: Codable, Equatable, Identifiable, Sendable {
    var datasetId: String
    var title: String
    var providerName: String
    var geometry: CatalogGeometry
    var licenceStatus: CatalogLicenceStatus
    var licenceName: String?
    var credential: CatalogCredentialNeed
    var releaseId: String
    var estimates: CatalogEstimates
    var matched: [CatalogMatchReason]
    var score: UInt32
    var listing: String?
    var coverageMatch: String?
    /// Why this build cannot add the dataset. A supported dataset can
    /// still require a credential or approval in the acquisition plan.
    var unavailable: String?
    var id: String { datasetId }

    var retiredEditionNotice: String? {
        guard let old = matched.first(where: { $0.field == "retired_release" }) else { return nil }
        return "\(old.term) retired. Review the replacement \(releaseId) before Add."
    }

    private enum CodingKeys: String, CodingKey {
        case datasetId, title, providerName, geometry, licenceStatus, licenceName, credential, releaseId
        case estimates, matched, score, unavailable, listing, coverageMatch
    }
}

struct CatalogSearchPage: Codable, Equatable, Sendable {
    var text: String
    var cachedOn: String
    var total: UInt32
    var offset: UInt32
    var hits: [CatalogSearchHit]
    var nextCursor: String?
    var collectionTerms: [String: [String]]?
    var titleMatch: Bool?
}

// MARK: Plan

/// One stage of an acquisition job; unknown names are kept as they are.
struct CatalogStage: RawRepresentable, Codable, Equatable, Hashable, Sendable {
    var rawValue: String
    init(rawValue: String) { self.rawValue = rawValue }
    init(from decoder: any Decoder) throws { rawValue = try decoder.singleValueContainer().decode(String.self) }
    func encode(to encoder: any Encoder) throws { var c = encoder.singleValueContainer(); try c.encode(rawValue) }

    static let resolveRelease = CatalogStage(rawValue: "resolve_release")
    static let readFooters = CatalogStage(rawValue: "read_footers")
    static let listTiles = CatalogStage(rawValue: "list_tiles")
    static let download = CatalogStage(rawValue: "download")
    static let verify = CatalogStage(rawValue: "verify")
    static let clipWrite = CatalogStage(rawValue: "clip_write")
    static let addLayer = CatalogStage(rawValue: "add_layer")
}

/// A credential by opaque reference only: never a secret, a token or a URL.
enum CatalogCredentialRef: Codable, Equatable, Sendable {
    case none
    case required(providerProfile: String)
    case profile(profileId: String)
    case other(String)

    private enum Keys: String, CodingKey { case kind, providerProfile, profileId }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        let kind = try c.decode(String.self, forKey: .kind)
        switch kind {
        case "none": self = .none
        case "required":
            if let profile = try? c.decode(String.self, forKey: .providerProfile) { self = .required(providerProfile: profile) }
            else { self = .other(kind) }
        case "profile":
            if let id = try? c.decode(String.self, forKey: .profileId) { self = .profile(profileId: id) } else { self = .other(kind) }
        default: self = .other(kind)
        }
    }
    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .none: try c.encode("none", forKey: .kind)
        case .required(let profile):
            try c.encode("required", forKey: .kind); try c.encode(profile, forKey: .providerProfile)
        case .profile(let id):
            try c.encode("profile", forKey: .kind); try c.encode(id, forKey: .profileId)
        case .other(let kind): try c.encode(kind, forKey: .kind)
        }
    }
}

/// Why a plan cannot be acquired. No acknowledgement ever clears one.
enum CatalogBlocker: Codable, Equatable, Sendable {
    case licenceToCheck(note: String?)
    case licenceVaries(evidenceNeeded: String)
    case credentialMissing(providerProfile: String)
    case areaUnsupported(reason: String)
    case providerUnavailable(owner: String)
    /// A scene-only STAC dataset (the bundled Earth Search Sentinel-2,
    /// #835) whose plan names no scenes.
    case scenesNotChosen
    case other(kind: String)

    private enum Keys: String, CodingKey { case kind, note, evidenceNeeded, providerProfile, reason, owner }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        let kind = try c.decode(String.self, forKey: .kind)
        func text(_ key: Keys) -> String? { (try? c.decodeIfPresent(String.self, forKey: key)) ?? nil }
        switch kind {
        case "licence_to_check": self = .licenceToCheck(note: text(.note))
        case "licence_varies": self = text(.evidenceNeeded).map { .licenceVaries(evidenceNeeded: $0) } ?? .other(kind: kind)
        case "credential_missing":
            self = text(.providerProfile).map { .credentialMissing(providerProfile: $0) } ?? .other(kind: kind)
        case "area_unsupported": self = text(.reason).map { .areaUnsupported(reason: $0) } ?? .other(kind: kind)
        case "provider_unavailable": self = text(.owner).map { .providerUnavailable(owner: $0) } ?? .other(kind: kind)
        case "scenes_not_chosen": self = .scenesNotChosen
        default: self = .other(kind: kind)
        }
    }
    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .licenceToCheck(let note):
            try c.encode("licence_to_check", forKey: .kind); try c.encode(note, forKey: .note)
        case .licenceVaries(let evidence):
            try c.encode("licence_varies", forKey: .kind); try c.encode(evidence, forKey: .evidenceNeeded)
        case .credentialMissing(let profile):
            try c.encode("credential_missing", forKey: .kind); try c.encode(profile, forKey: .providerProfile)
        case .areaUnsupported(let reason):
            try c.encode("area_unsupported", forKey: .kind); try c.encode(reason, forKey: .reason)
        case .providerUnavailable(let owner):
            try c.encode("provider_unavailable", forKey: .kind); try c.encode(owner, forKey: .owner)
        case .scenesNotChosen: try c.encode("scenes_not_chosen", forKey: .kind)
        case .other(let kind): try c.encode(kind, forKey: .kind)
        }
    }

    /// The blocker as one line, exactly as the engine's `Blocker::reason()`
    /// and `carto catalog plan` word it.
    var reason: String {
        switch self {
        case .licenceToCheck(nil): "licence to check"
        case .licenceToCheck(let note?): "licence to check: \(note)"
        case .licenceVaries(let evidence): "licence varies: \(evidence)"
        case .credentialMissing(let profile): "credential missing: a \(profile) connection profile"
        case .areaUnsupported(let reason): "area unsupported: \(reason)"
        case .providerUnavailable(let owner): "provider unavailable in this build (\(owner))"
        case .scenesNotChosen: "scenes not chosen: find this area's scenes and choose at least one"
        case .other(let kind): "not acquirable: \(kind) (this build cannot describe it)"
        }
    }
}

struct CatalogPlanRequest: Codable, Equatable, Sendable {
    var datasetId: String
    var area: CatalogAreaKind
    var clip: Bool = true
    var layerName: String?
    var credential: CatalogCredentialRef = .none
    /// The tile zoom of a tiled dataset; `nil` uses its default (z13 for
    /// AWS Terrain Tiles) and is the only value for other datasets.
    var zoom: UInt8?
    /// Optional STAC imagery, federal elevation survey or Overture field request.
    var serviceOptions: CatalogServiceOptions?
    /// WMS/WMTS options (#348); `nil` for other datasets.
    var ogcImagery: CatalogOgcImageryRequest?
    /// With clip: keep intersecting features whole, or cut them (#778);
    /// `nil` sends nothing, the engine's default (intersect).
    var areaRule: CatalogAreaRule?
}

/// What adding a dataset would do, disclosed before anything is sent.
struct CatalogAcquisitionPlan: Codable, Equatable, Sendable {
    var water: CatalogWaterReview?
    var opentopography: CatalogOpenTopographyReview?
    var transfer: CatalogTransferPlan?
    var planId: String
    var datasetId: String
    var title: String
    var providerId: String
    var release: CatalogRelease
    var area: CatalogArea
    var clip: Bool
    var result: String
    var layerName: String
    var destination: CatalogNetworkDisclosure
    var credential: CatalogCredentialRef
    var estimates: CatalogEstimates
    var requestedDetail: String?
    var licence: CatalogLicence
    var attribution: String?
    var stages: [CatalogStage]
    var acquirable: Bool
    var blockers: [CatalogBlocker]
    var cachedOn: String
    /// The tile zoom of a tiled dataset's plan; part of its id.
    var zoom: UInt8?
    /// A STAC plan's imagery, normalized by the engine (#347).
    var serviceOptions: CatalogServiceOptions?
    /// A WMS/WMTS plan's resolved request (#348); part of its id.
    var ogcImagery: CatalogOgcImageryPlan?
    /// Absent from the JSON for intersect (#778).
    var areaRule: CatalogAreaRule?
    /// A corridor or polygon in the map CRS, for the coverage preview (#778).
    var areaOutline: CatalogAreaOutline?
    var rights: CatalogEditionRights?
    var connectionScope: CatalogConnectionScope?
}

// MARK: Source records (#57)

/// Whether an acquisition delivered all the plan asked for.
enum CatalogCompleteness: Codable, Equatable, Sendable {
    case complete
    case partial(missing: String)
    case unknown(reason: String)
    case other(String)

    private enum Keys: String, CodingKey { case kind, missing, reason }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        let kind = try c.decode(String.self, forKey: .kind)
        switch kind {
        case "complete": self = .complete
        case "partial":
            if let missing = try? c.decode(String.self, forKey: .missing) { self = .partial(missing: missing) }
            else { self = .other(kind) }
        case "unknown":
            if let reason = try? c.decode(String.self, forKey: .reason) { self = .unknown(reason: reason) }
            else { self = .other(kind) }
        default: self = .other(kind)
        }
    }
    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .complete: try c.encode("complete", forKey: .kind)
        case .partial(let missing): try c.encode("partial", forKey: .kind); try c.encode(missing, forKey: .missing)
        case .unknown(let reason): try c.encode("unknown", forKey: .kind); try c.encode(reason, forKey: .reason)
        case .other(let kind): try c.encode(kind, forKey: .kind)
        }
    }
}

/// What an acquisition delivered (`catalog.schema.json#/$defs/SourceSnapshot`),
/// stored with the layer it added.
struct CatalogSourceSnapshot: Codable, Equatable, Sendable {
    struct Display: Codable, Equatable, Sendable {
        var plan: CatalogOgcImageryPlan
        var missingTiles: [String]
    }
    var imagery: CatalogImageryDelivered?
    var ogcImagery: Display?
    var overture: CatalogOvertureSubset?
    var datasetId: String
    var providerId: String
    var release: CatalogRelease
    var planId: String
    var requestedArea: CatalogArea
    var deliveredArea: CatalogGeographicBounds?
    var requestedDetail: String?
    var deliveredDetail: String?
    var deliveredCount: UInt64?
    var completeness: CatalogCompleteness
    var resolvedAssets: [CatalogResolvedAsset]
    var transformations: [String]
    var featureKey: CatalogFeatureKey?
    var licence: CatalogLicence
    var attribution: String?
    var retrievedOn: String
    var credential: CatalogCredentialRef
}

/// `Engine.layerSource(layerId:)`'s reply: a layer's source record, with
/// the provider's name read now and the exact credit the engine composed.
struct CatalogLayerSourceReport: Codable, Equatable, Sendable {
    var layerId: String
    var layerName: String
    var providerName: String?
    var attributionText: String?
    var releaseReview: CatalogOvertureReleaseReview?
    var snapshot: CatalogSourceSnapshot
    var rights: CatalogEditionRights?
}

/// The engine owns transfer limits, observed counts and resume eligibility.
struct CatalogTransferPlan: Codable, Equatable, Sendable {
    struct Budget: Codable, Equatable, Sendable {
        var requests: UInt64
        var bodyBytes: UInt64
        var metadataBytes: UInt64
        var bufferBytes: UInt64
        var scratchBytes: UInt64
        var approvedChargeCents: UInt64
    }
    var unit: String
    var checkpointBudget: Budget?
    var maxDownloadBytes: UInt64?
}

struct CatalogTransferStatus: Decodable, Sendable {
    struct Usage: Decodable, Sendable {
        var requests: UInt64
        var observedBodyBytes: UInt64
        var observedWireBytes: UInt64?
        var processPeakBytes: UInt64?
        var reservedBodyBytes: UInt64
        var metadataBytes: UInt64
        var peakBufferBytes: UInt64
        var checkpointBytes: UInt64
        var reusedBytes: UInt64
        var stagedBytes: UInt64
        var finalDiskBytes: UInt64?
        var chargeCents: UInt64?
    }

    struct Attempt: Decodable, Sendable {
        var jobId: String
        var state: String
        var usage: Usage
        var retryAfterUnix: UInt64?
    }

    struct Delivery: Decodable, Sendable {
        var jobId: String
        var planId: String
        var datasetId: String
        var providerId: String
        var roleId: String
        var snapshotId: String
        var layerId: String
        var revision: UInt64
    }

    var planId: String
    var canResume: Bool
    var attempt: Attempt?
    var delivery: Delivery?

    /// Offline receipt check for a host waiting on a reviewed single-source
    /// Add. The caller owns the set of job IDs it has already accepted.
    func verifiedDelivery(plan: String, job: String, role: String, revision: UInt64,
                          acceptedJobs: Set<String>, reviewedTransfer: CatalogTransferPlan? = nil) -> Delivery? {
        guard planId == plan, !canResume,
              !acceptedJobs.contains(job), let delivery,
              delivery.planId == plan, delivery.jobId == job, delivery.roleId == role,
              delivery.datasetId == role, delivery.revision == revision,
              !delivery.layerId.isEmpty, !delivery.snapshotId.isEmpty else { return nil }
        // Only an explicit plan without checkpoint storage can rely on the
        // engine's completed-job receipt alone. Missing plan data stays strict.
        if let reviewedTransfer, reviewedTransfer.checkpointBudget == nil {
            guard attempt == nil else { return nil }
        } else {
            guard attempt?.jobId == job, attempt?.state == "committed" else { return nil }
        }
        return delivery
    }

    func restartJob(for plan: String?, at date: Date = .now) -> String? {
        guard planId == plan, let attempt, attempt.state == "paused" else { return nil }
        if let until = attempt.retryAfterUnix, Double(until) > date.timeIntervalSince1970 { return nil }
        return attempt.jobId
    }

    func pausedJob(for plan: String?) -> String? {
        canResume ? restartJob(for: plan) : nil
    }
}

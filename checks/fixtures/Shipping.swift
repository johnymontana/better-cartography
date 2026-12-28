// Better Cartography — proprietary, see app/LICENSE.

import Foundation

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

struct CatalogBbox: Codable, Equatable, Hashable, Sendable {
    var minX: Double
    var minY: Double
    var maxX: Double
    var maxY: Double
}

struct CatalogGeographicBounds: Codable, Equatable, Hashable, Sendable {
    var west: Double
    var south: Double
    var east: Double
    var north: Double
}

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

struct CatalogNetworkDisclosure: Codable, Equatable, Sendable {
    var destinationHost: String
    var sends: String
    var canRevealArea: Bool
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

struct CatalogAcquisitionPlan: Codable, Equatable, Sendable {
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

struct CatalogSourceSnapshot: Codable, Equatable, Sendable {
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

struct CatalogLayerSourceReport: Codable, Equatable, Sendable {
    var layerId: String
    var layerName: String
    var providerName: String?
    var attributionText: String?
    var releaseReview: CatalogOvertureReleaseReview?
    var snapshot: CatalogSourceSnapshot
    var rights: CatalogEditionRights?
}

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
                          acceptedJobs: Set<String>) -> Delivery? {
        guard planId == plan, attempt?.jobId == job, attempt?.state == "committed",
              !acceptedJobs.contains(job), let delivery,
              delivery.planId == plan, delivery.jobId == job, delivery.roleId == role,
              delivery.datasetId == role, delivery.revision == revision,
              !delivery.layerId.isEmpty, !delivery.snapshotId.isEmpty else { return nil }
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

struct CatalogServiceOptions: Codable, Equatable, Sendable {
    var imagery: CatalogImageryRequest?
}

struct CatalogFeatureBinding: Codable, Equatable, Hashable, Sendable {
    var layerId: String
    var featureId: Int64
    var layerRevision: UInt64?
}

enum CatalogAreaRule: String, Codable, Equatable, Hashable, Sendable, CaseIterable {
    case intersect, clip

    var title: String {
        switch self {
        case .intersect: "Intersect"
        case .clip: "Clip"
        }
    }
}

struct CatalogAreaFootprint: Codable, Equatable, Hashable, Sendable {
    var wkt: String
    var areaKm2: Double
}

struct CatalogAreaOutline: Codable, Equatable, Hashable, Sendable {
    var crs: String
    var extent: CatalogBbox
    var rings: [[[Double]]]
}

struct CatalogAreaEstimate: Codable, Equatable, Hashable, Sendable {
    var value: Double?
    var reason: String?
}

enum CatalogAreaChoices {
    static func metres(_ value: Double) -> String {
        if value >= 1000 {
            return "\((value / 1000).formatted(.number.precision(.fractionLength(0...2)))) km"
        }
        return "\(value.formatted(.number.precision(.fractionLength(0...1)))) m"
    }
}

struct CatalogImageryCrs: Codable, Equatable, Sendable {
    var identifier: String
    var code: String
    var axisOrder: String
    var unit: String
}

struct CatalogImageryStorage: Codable, Equatable, Sendable {
    var mode: String
    var basis: String
}

struct CatalogOgcImageryPlan: Codable, Equatable, Sendable {
    var kind: String
    var version: String
    var layer: String
    var style: String
    var crs: CatalogImageryCrs
    var format: String
    var transparent: Bool
    var time: String?
    var elevation: String?
    var requestedResolution: Double
    var tileMatrixSet: String?
    var tileMatrix: String?
    var pixelSize: Double
    var width: UInt32
    var height: UInt32
    var requests: UInt64
    var storage: CatalogImageryStorage
    var keepPartial: Bool
}

struct CatalogAssetItem: Codable, Equatable, Sendable {
    var id: String
    var title: String?
    var published: String?
    var updated: String?
    var metadataUrl: String?
}

enum CatalogText {
    static func count(_ value: UInt64) -> String {
        value.formatted(.number.grouping(.automatic))
    }
    static func bytes(_ value: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: value), countStyle: .file)
    }
    static func estimate(_ estimate: CatalogEstimate, unit: (UInt64) -> String = count, suffix: String = "") -> String {
        guard let value = estimate.value else {
            return "Unknown · \(nonEmpty(estimate.reason) ?? "not given")"
        }
        let known = "≈ \(unit(value))\(suffix)"
        return nonEmpty(estimate.reason).map { "\(known) · \($0)" } ?? known
    }
    private static func nonEmpty(_ text: String?) -> String? {
        guard let text, !text.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
        return text
    }
}

struct NetworkJobPresentation: Equatable {
    static let operationID = "catalog.acquisition.run"
    /// A suggested basemap's one job (#361).
    static let recipeOperationID = "catalog.recipe.run"
    /// The network jobs the pill and the job model follow: the acquisition,
    /// a catalog refresh preview (#360) and a basemap recipe (#361).
    static let operationIDs: Set<String> = ["catalog.acquisition.run", "catalog.refresh.preview", "catalog.recipe.run"]
    /// The jobs that add to the map when they complete.
    static let addingOperationIDs: Set<String> = ["catalog.acquisition.run", "catalog.recipe.run"]

    /// "Adding Places".
    let title: String
    /// "download · 23,552 of 38,912 bytes", or the terminal outcome.
    let detail: String
    let systemImage: String
    /// The download's fraction while its total is known; else nil.
    let progress: Double?
    let canCancel: Bool
    /// The index in `stages` of the stage the job is in; `stages.count` once
    /// it completed.
    let currentStageIndex: Int
    let state: JobState

    /// The job card's line for each engine stage name. A recipe role's
    /// stage (`places/download`) reads "Places · Downloading".
    static func stageTitle(_ stage: String) -> String {
        if let slash = stage.firstIndex(of: "/") {
            let role = stage[..<slash].replacingOccurrences(of: "_", with: " ")
            return role.prefix(1).uppercased() + role.dropFirst() + " · " + stageTitle(String(stage[stage.index(after: slash)...]))
        }
        return switch stage {
        case "resolve_release": "Resolving release"
        case "read_footers": "Reading GeoParquet footers"
        case "list_tiles": "Listing tiles"
        case "download": "Downloading"
        case "verify": "Verifying schema, CRS and feature counts"
        case "clip_write": "Keeping features in the area · writing working copy"
        case "add_layer": "Adding layer to the map"
        case "compare": "Comparing with your layer"
        case "add_group": "Adding group to the map"
        default: stage
        }
    }

    static func bytes(_ value: UInt64) -> String {
        value.formatted(.number) + " bytes"
    }

    /// `nil` for a job that is not a catalog acquisition.
    init?(record: JobRecord, stages: [String]) {
        guard let operation = record.operationId, Self.operationIDs.contains(operation) else { return nil }
        title = record.label
        state = record.state
        let stage = record.progress?.stage
        let index = stage.flatMap { stages.firstIndex(of: $0) } ?? 0
        currentStageIndex = record.state == .completed ? stages.count : index
        canCancel = (record.state == .queued || record.state == .running) && !record.cancelRequested
        switch record.state {
        case .queued:
            detail = "Waiting to start"
            systemImage = "arrow.down.circle"
            progress = nil
        case .running, .cancelling:
            let name = stage.map(Self.stageTitle) ?? "Starting"
            if record.state == .cancelling || record.cancelRequested {
                detail = "Cancelling · nothing is added"
            } else if stage.map(Self.isDownload) == true, let progress = record.progress {
                let total = progress.total.map(Self.bytes) ?? "an unknown size"
                detail = "\(name) · \(progress.done.formatted(.number)) of \(total)"
            } else if stage.map(Self.baseStage) == "list_tiles", let progress = record.progress, let total = progress.total {
                // #353: one HEAD per tile; board 14's job shows tiles, then MB.
                detail = "\(name) · \(progress.done.formatted(.number)) of \(total.formatted(.number)) tiles"
            } else {
                detail = name
            }
            systemImage = "arrow.down.circle"
            if stage.map({ Self.isDownload($0) || Self.baseStage($0) == "list_tiles" }) == true,
               let p = record.progress, let total = p.total, total > 0 {
                progress = min(1, Double(p.done) / Double(total))
            } else {
                progress = nil
            }
        case .completed:
            detail = Self.addingOperationIDs.contains(operation) ? "Added to the map" : "Preview ready · nothing changed yet"
            systemImage = "checkmark.circle"
            progress = nil
        case .cancelled:
            detail = "Cancelled · nothing was added"
            systemImage = "xmark.circle"
            progress = nil
        case .failed, .unknownEffect:
            detail = record.diagnostic ?? "Failed · nothing was added"
            systemImage = "exclamationmark.triangle"
            progress = nil
        }
    }

    /// A stage name without its recipe role (`places/download` → `download`).
    static func baseStage(_ stage: String) -> String {
        stage.split(separator: "/").last.map(String.init) ?? stage
    }

    static func isDownload(_ stage: String) -> Bool { baseStage(stage) == "download" }

    /// Whether the job is still running (the pill shows it).
    var isLive: Bool { state == .queued || state == .running || state == .cancelling }
}

enum CompletedResponse {
        struct Result: Decodable { var snapshot: CatalogSourceSnapshot }
}

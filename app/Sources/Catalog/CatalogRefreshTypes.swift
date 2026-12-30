// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation

/// Codable mirrors of the engine's refresh JSON (#360): `RefreshPreview`
/// (`Engine.catalogRefreshPreview`'s job result), `RefreshApplyRequest`
/// and `RefreshOutcome` (`Engine.catalogRefreshApply`). Decoded with
/// `CatalogJSON` (snake_case keys); the app composes nothing the engine
/// did not report.
struct CatalogRefreshCounts: Codable, Equatable, Sendable {
    var liveTotal: UInt64
    var candidateTotal: UInt64
    var added: UInt64
    var removed: UInt64
    var changed: UInt64
    var changedAttributes: UInt64
    var changedGeometry: UInt64
    var unchanged: UInt64
    var ambiguous: UInt64
    var unkeyedLive: UInt64
    var unkeyedCandidate: UInt64
}

struct CatalogRefreshAttributeChange: Codable, Equatable, Sendable {
    var column: String
    var live: JSONValue
    var candidate: JSONValue
}

struct CatalogRefreshChange: Codable, Equatable, Sendable {
    var key: String
    var geometryChanged: Bool
    var attributes: [CatalogRefreshAttributeChange]
}

struct CatalogRefreshEdits: Codable, Equatable, Sendable {
    /// `unknown` in this build: hand edits cannot be told from provider updates.
    var detection: String
    var reason: String
    var candidates: [String]
    var `default`: String
}

struct CatalogRefreshColumnMapping: Codable, Equatable, Sendable {
    var from: String
    var to: String?
    var dataTypeFrom: String
    var dataTypeTo: String?
    /// `same`, `renamed`, `type_changed` or `dropped`.
    var kind: String
    var evidence: String?
}

struct CatalogRefreshAddedColumn: Codable, Equatable, Sendable {
    var name: String
    var dataType: String
}

struct CatalogRefreshSchema: Codable, Equatable, Sendable {
    var geometryColumn: String
    var crsFrom: String
    var crsTo: String
    var mapping: [CatalogRefreshColumnMapping]
    var added: [CatalogRefreshAddedColumn]
}

struct CatalogRefreshReference: Codable, Equatable, Sendable {
    var column: String
    var `where`: String
    var expression: String
}

struct CatalogRefreshLabelOverrides: Codable, Equatable, Sendable {
    var kept: UInt64
    var lost: [String]
}

struct CatalogRefreshRepresentations: Codable, Equatable, Sendable {
    struct Edit: Codable, Equatable, Sendable {
        var key: String
        var scope: String
        var scopeTitle: String {
            scope.hasPrefix("frame:") ? "Map frame " + scope.dropFirst(6) : "Layer"
        }
    }
    // Earlier engine previews listed other override changes but omitted this array.
    var kept: [Edit]?
    var previouslyHeld: [Edit]?
    var geometryChanged: [Edit]?
    var orphaned: [Edit]?
    var ambiguous: [Edit]?
}

struct CatalogRefreshBlocker: Codable, Equatable, Sendable {
    var code: String
    var reason: String
}

/// The engine's `RefreshPreview`.
struct CatalogRefreshPreview: Codable, Equatable, Sendable {
    var refreshId: String
    var jobId: String
    var layerId: String
    var layerName: String
    var revision: UInt64
    var datasetId: String
    var providerId: String
    var fromRelease: CatalogRelease
    var toRelease: CatalogRelease
    var sameRelease: Bool
    var planId: String
    var area: CatalogArea
    var clip: Bool
    var destination: CatalogNetworkDisclosure
    var downloadBytes: UInt64?
    var featureKey: CatalogFeatureKey
    var counts: CatalogRefreshCounts
    var added: [String]
    var removed: [String]
    var ambiguous: [String]
    var changed: [CatalogRefreshChange]
    var edits: CatalogRefreshEdits
    var schema: CatalogRefreshSchema
    var references: [CatalogRefreshReference]
    var labelOverrides: CatalogRefreshLabelOverrides
    var overrides: CatalogRefreshRepresentations?
    var blockers: [CatalogRefreshBlocker]
    var applicable: Bool
}

/// `Engine.catalogRefreshApply`'s request.
struct CatalogRefreshApplyRequest: Codable, Equatable, Sendable {
    var refreshId: String
    /// `keep_mine` (the default) or `take_theirs`.
    var edits: String
    var mapping: [Choice]?

    struct Choice: Codable, Equatable, Sendable {
        var from: String
        var to: String
    }
}

/// The engine's `RefreshOutcome`.
struct CatalogRefreshOutcome: Codable, Equatable, Sendable {
    var jobId: String
    var layerId: String
    var table: String
    var snapshot: CatalogSourceSnapshot
    var previousRelease: CatalogRelease
    var counts: CatalogRefreshCounts
    var kept: [String]
    var labelOverrides: CatalogRefreshLabelOverrides
}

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
    /// `unknown` for a legacy layer without a retained baseline.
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
    var analysis: CatalogRefreshAnalysis? = nil

    /// Only the preview staged by the cancelled job may be discarded.
    /// A different job can replace it even on the same layer.
    static func cancellationTarget(in json: String, jobID: String, layerID: String) -> String? {
        struct Identity: Decodable {
            let refreshId, jobId, layerId: String
        }
        guard let staged = try? CatalogJSON.decode(Identity.self, from: json),
              staged.jobId == jobID, staged.layerId == layerID, !staged.refreshId.isEmpty else { return nil }
        return staged.refreshId
    }
}

/// `Engine.catalogRefreshApply`'s request.
struct CatalogRefreshApplyRequest: Codable, Equatable, Sendable {
    var refreshId: String
    /// `keep_mine` (the default) or `take_theirs`.
    var edits: String
    var mapping: [Choice]?
    var review: CatalogRefreshApproval? = nil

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

struct CatalogRefreshAnalysis: Codable, Equatable, Sendable {
    struct Field: Codable, Equatable, Sendable {
        var column: String
        var local: UInt64
        var upstream: UInt64
        var conflicts: UInt64
    }

    struct Conflict: Codable, Equatable, Sendable {
        var key: String
        var column: String
        var base: String?
        var live: String?
        var candidate: String?
    }

    var reviewId: String
    var hasBaseline: Bool
    var fields: [Field]
    var conflicts: [Conflict]
    var conflictCount: UInt64
    var splitKeys: [String]
    var warnings: [String]
    var fromLicence: CatalogLicence
    var toLicence: CatalogLicence
    var fromArea: CatalogGeographicBounds?
    var toArea: CatalogGeographicBounds?

    /// Missing decisions stay unresolved, including any truncated comparison.
    func approval(choices: [Int: String], acknowledged: Bool) -> CatalogRefreshApproval? {
        guard !reviewId.isEmpty, conflictCount == UInt64(conflicts.count),
              warnings.isEmpty || acknowledged, choices.count == conflicts.count else { return nil }
        var decisions = [CatalogRefreshApproval.Resolution]()
        for (index, conflict) in conflicts.enumerated() {
            guard let choice = choices[index], ["keep_mine", "take_theirs"].contains(choice) else { return nil }
            decisions.append(.init(key: conflict.key, column: conflict.column, choice: choice))
        }
        return CatalogRefreshApproval(reviewId: reviewId, decisions: decisions)
    }
}

struct CatalogRefreshApproval: Codable, Equatable, Sendable {
    struct Resolution: Codable, Equatable, Sendable {
        var key: String
        var column: String
        var choice: String
    }

    var reviewId: String
    var decisions: [Resolution]
}

struct CatalogRefreshInspection: Decodable, Equatable, Sendable {
    struct Grid: Decodable, Equatable, Sendable {
        var crs: String
        var width: UInt64
        var height: UInt64
        var pixelSize: [Double]
        var origin: [Double]
        var title: String { "\(crs) · \(width) × \(height) · pixel \(pixelSize) · origin \(origin)" }
    }
    struct Version: Decodable, Equatable, Sendable {
        var layerId: String
        var release: String
        var footprint: CatalogGeographicBounds?
        var grid: Grid?
        var footprintChanged: Bool?
        var gridChanged: Bool?
    }
    var layerId: String
    var revision: UInt64
    var savedRelease: String
    var catalogRelease: String?
    var destination: CatalogNetworkDisclosure?
    var savedTerms: String?
    var catalogTerms: String?
    var termsChanged: Bool?
    var savedArea: CatalogGeographicBounds?
    var catalogCoverage: CatalogGeographicBounds?
    var raster: Bool
    var grid: Grid?
    var versions: [Version]
    var hasBaseline: Bool
    var canCompare: Bool
    var advice: String
    struct Staged: Decodable, Equatable, Sendable { var reviewId: String }
    var staged: Staged?
}

struct CatalogRefreshHistory: Decodable, Equatable, Sendable {
    struct Record: Decodable, Equatable, Sendable {
        struct Override: Decodable, Equatable, Sendable {
            var text: String?
            var hidden: Bool?
            var position: [Double]?
            var rotationDeg: Double?
            var title: String {
                var parts = [String]()
                if let text { parts.append(text) }
                if hidden == true { parts.append("Hidden") }
                if let position { parts.append("\(position)") }
                if let rotationDeg { parts.append("\(rotationDeg)°") }
                return parts.joined(separator: " · ")
            }
        }
        var key: String
        var previousGeometry: String?
        var currentGeometry: String?
        var previousLabel: Override?
        var currentLabel: Override?
    }
    var records: [Record]
    var previousRelease: CatalogRelease
    var currentRelease: CatalogRelease
    var previousArea: CatalogGeographicBounds?
    var currentArea: CatalogGeographicBounds?
    var decisions: [CatalogRefreshApproval.Resolution]
    var labelOverrides: CatalogRefreshLabelOverrides
    var counts: CatalogRefreshCounts
}

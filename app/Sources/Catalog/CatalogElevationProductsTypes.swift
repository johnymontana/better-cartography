// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

// Codable mirrors of `catalog.schema.json#/$defs/ElevationProductSearch`
// (#354): what a search of The National Map found for a USGS 3DEP dataset.
// The engine owns every value; these only decode and present it.

/// The provider's record of one listed item (TNM sourceId, title, dates).
struct CatalogAssetItem: Codable, Equatable, Sendable {
    var id: String
    var title: String?
    var published: String?
    var updated: String?
    var metadataUrl: String?
}

/// One product The National Map listed for the area.
struct CatalogElevationCandidate: Codable, Equatable, Sendable, Identifiable {
    var sourceId: String
    var title: String
    var publicationDate: String?
    var lastUpdated: String?
    var downloadUrl: String
    var sizeBytes: UInt64?
    var bounds: CatalogGeographicBounds
    var format: String
    var metadataUrl: String?
    var cell: String?
    var horizontalCrs: String
    var nativeResolution: String
    var selected: Bool
    var supersededBy: String?
    var id: String { sourceId }
}

/// A listed product the search does not offer, with why.
struct CatalogExcludedProduct: Codable, Equatable, Sendable {
    var sourceId: String?
    var title: String
    var reason: String
}

/// Something the user decides before the selection is kept.
struct CatalogSelectionConflict: Codable, Equatable, Sendable, Identifiable {
    var code: String
    var blocking: Bool
    var accepted: Bool
    var reason: String
    var id: String { code }
    /// Codes the engine lets the user accept (`mixed_projects` is not one).
    static let acceptable: Set<String> = ["metadata_missing", "vertical_reference_outside_conus"]
    var acceptable: Bool { blocking && Self.acceptable.contains(code) }
}

/// The selection a search pinned.
struct CatalogTnmSelection: Codable, Equatable, Sendable {
    var datasetId: String
    var release: CatalogRelease
    var assets: [CatalogResolvedAsset]
    var accepted: [String]
}

/// `Engine.catalogQueryElevationProducts`' reply.
struct CatalogElevationProductSearch: Codable, Equatable, Sendable {
    var datasetId: String
    var tnmDataset: String
    var area: CatalogArea
    var requestUrl: String
    var total: UInt64
    var candidates: [CatalogElevationCandidate]
    var excluded: [CatalogExcludedProduct]
    var conflicts: [CatalogSelectionConflict]
    var selection: CatalogTnmSelection?
    var stored: Bool

    var acceptedCodes: Set<String> {
        Set(selection?.accepted ?? []).union(conflicts.filter(\.accepted).map(\.code))
    }
}

/// The request `Engine.catalogQueryElevationProducts` takes.
struct CatalogElevationProductQuery: Encodable, Equatable, Sendable {
    var datasetId: String
    var area: CatalogAreaKind
    var accept: [String]
}

/// The one search of The National Map the catalog makes before Add (#354):
/// a separate protocol so the offline client's fakes stay as they are.
protocol CatalogElevationProductsClient: Sendable {
    /// Search; `control.cancel()` stops it, and a cancelled search stores
    /// nothing.
    func catalogQueryElevationProducts(requestJson: String, control: ServiceDescribeControl) throws -> String
}

extension Engine: CatalogElevationProductsClient {
    func catalogQueryElevationProducts(requestJson: String, control: ServiceDescribeControl) throws -> String {
        try catalogQueryElevationProductsCancellable(requestJson: requestJson, control: control)
    }
}

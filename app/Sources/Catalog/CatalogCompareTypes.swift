// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

// Codable mirrors of `catalog.schema.json#/$defs/CompareRequest` and
// `#/$defs/Comparison` (#779): what `Engine.catalogCompare` takes and
// returns. The engine composes every value (descriptor facts, the plan of
// each dataset for one frozen area, what the add would keep); these types
// only decode and present it.

/// What `Engine.catalogCompare` takes: 2 to 3 distinct dataset ids, in
/// column order, and the one area every dataset is planned for.
struct CatalogCompareRequest: Codable, Equatable, Sendable {
    var datasetIds: [String]
    var area: CatalogAreaKind
}

/// A text value that may be unknown: `value: nil` always carries a reason.
struct CatalogTextEstimate: Codable, Equatable, Sendable {
    var value: String?
    var reason: String?
}

/// Datasets side by side, all planned for one frozen area.
struct CatalogComparison: Codable, Equatable, Sendable {
    var area: CatalogArea
    var cachedOn: String
    var entries: [CatalogComparisonEntry]
}

/// One column of a comparison.
struct CatalogComparisonEntry: Codable, Equatable, Sendable {
    var boundary: CatalogBoundaryEdition?
    var datasetId: String
    var title: String
    var providerName: String
    var geometry: CatalogGeometry
    /// "30 m", "1:10m", or unknown with the reason.
    var nativeResolution: CatalogTextEstimate
    var sourceDetail: String?
    var requestedDetail: String?
    /// What the add keeps, as the engine's runner states it before the add.
    var delivery: CatalogTextEstimate
    var observed: CatalogTextEstimate
    var release: CatalogRelease
    var licenceStatus: CatalogLicenceStatus
    var licenceName: String?
    var licenceUrl: String?
    var licenceCheckedOn: String?
    var attributionRequired: Bool
    var credential: CatalogCredentialRef
    var estimates: CatalogEstimates
    var zoom: UInt8?
    var acquirable: Bool
    var blockers: [CatalogBlocker]
}

extension CatalogText {
    /// `<value>`, `<value> · <qualifier>`, or `Unknown · <reason>`: the
    /// rule every catalog surface follows for an unknown.
    static func value(_ e: CatalogTextEstimate) -> String {
        func nonEmpty(_ text: String?) -> String? {
            guard let text, !text.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
            return text
        }
        guard let value = nonEmpty(e.value) else {
            return "Unknown · \(nonEmpty(e.reason) ?? "not given")"
        }
        return nonEmpty(e.reason).map { "\(value) · \($0)" } ?? value
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// The three offline catalog inspections (#51, ADR 0014), as JSON text, and
/// Connect a Service (#349). Search, describe and plan send nothing;
/// `catalogDescribeService` is the one call that reads the network, and only
/// when the user describes a service URL in `CatalogServiceSheet`.
protocol CatalogEngineClient: Sendable {
    func catalogSearch(requestJson: String) throws -> String
    func catalogDescribe(datasetId: String) throws -> String
    func catalogPlan(requestJson: String) throws -> String
    func catalogDescribeService(url: String) throws -> String
}

extension Engine: CatalogEngineClient {}

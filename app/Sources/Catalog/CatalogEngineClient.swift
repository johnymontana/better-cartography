// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// The three offline catalog inspections (#51, ADR 0014), as JSON text, and
/// Connect a Service (#349). Search, describe and plan send nothing;
/// `catalogDescribeService` is the one call that reads the network, and only
/// when the user describes a service URL in `CatalogServiceSheet`.
/// `catalogSetServiceLicence` records the licence the user entered in
/// `CatalogServiceLicenceSheet`; it sends nothing.
protocol CatalogEngineClient: Sendable {
    func catalogSearch(requestJson: String) throws -> String
    func catalogDescribe(datasetId: String) throws -> String
    func catalogPlan(requestJson: String) throws -> String
    /// Describe a service; `control.cancel()` stops it, and a cancelled
    /// describe adds nothing to the catalog.
    func catalogDescribeService(url: String, control: ServiceDescribeControl) throws -> String
    func catalogSetServiceLicence(requestJson: String) throws -> String
    /// Search a STAC dataset's scenes (#347), only when the user clicks
    /// Find Scenes…; `control.cancel()` stops it and keeps nothing.
    func catalogStacSearch(requestJson: String, control: ServiceDescribeControl) throws -> String
}

extension Engine: CatalogEngineClient {
    func catalogDescribeService(url: String, control: ServiceDescribeControl) throws -> String {
        try catalogDescribeServiceCancellable(url: url, control: control)
    }

    func catalogStacSearch(requestJson: String, control: ServiceDescribeControl) throws -> String {
        try catalogStacSearchCancellable(requestJson: requestJson, control: control)
    }
}

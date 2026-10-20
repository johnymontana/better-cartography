// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// The three offline catalog inspections (#51, ADR 0014), as JSON text. The
/// catalog workspace calls nothing else on the engine except the coverage
/// preview render: no catalog code sends a request.
protocol CatalogEngineClient: Sendable {
    func catalogSearch(requestJson: String) throws -> String
    func catalogDescribe(datasetId: String) throws -> String
    func catalogPlan(requestJson: String) throws -> String
}

extension Engine: CatalogEngineClient {}

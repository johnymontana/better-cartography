// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Whether this build can run an acquisition plan.
enum CatalogAcquisitionAvailability: Equatable, Sendable {
    case available
    case notInThisBuild(String)
}

/// The single place that may start an acquisition. Add to Map calls it with
/// the plan JSON exactly as `catalog_plan` returned it; the reply is the
/// job id (#336).
protocol CatalogAcquisitionLauncher: Sendable {
    var availability: CatalogAcquisitionAvailability { get }
    func run(planJson: String) throws -> String
}

/// The launcher the app uses. Until the acquisition job (#336) is in the
/// engine there is nothing to call: Add stays disabled with this reason, the
/// same words `carto catalog plan` prints, and `run` refuses.
struct EngineCatalogAcquisitionLauncher: CatalogAcquisitionLauncher {
    static let notInThisBuildReason = "Add to Map needs the acquisition job (#336), not in this build"
    let engine: Engine

    var availability: CatalogAcquisitionAvailability { .notInThisBuild(Self.notInThisBuildReason) }

    func run(planJson: String) throws -> String {
        throw EngineError.Failed(message: Self.notInThisBuildReason)
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Whether this build can run an acquisition plan.
enum CatalogAcquisitionAvailability: Equatable, Sendable {
    case available
    case notInThisBuild(String)
}

/// The single place that may start an acquisition. Add to Map calls it with
/// the plan JSON exactly as `catalog_plan` returned it and the plan's id;
/// the reply is the job id (#336).
protocol CatalogAcquisitionLauncher: Sendable {
    var availability: CatalogAcquisitionAvailability { get }
    func run(planJson: String, planId: String) throws -> String
    func runApproved(planJson: String, planId: String, awsPayer: String) throws -> String
    func resume(planJson: String, priorJobId: String) throws -> String
    func restart(planJson: String, priorJobId: String) throws -> String
}

extension CatalogAcquisitionLauncher {
    func runApproved(planJson: String, planId: String, awsPayer: String) throws -> String {
        throw EngineError.Failed(message: "This launcher cannot start a paid transfer.")
    }

    func restart(planJson: String, priorJobId: String) throws -> String {
        throw EngineError.Failed(message: "This launcher does not support Start Over.")
    }

    func resume(planJson: String, priorJobId: String) throws -> String {
        throw EngineError.Failed(message: "This launcher does not support Resume.")
    }
}

/// The launcher the app uses: the engine's acquisition job, keyed by the
/// plan's id, so a second click while the job runs (or after it completed)
/// returns that job, and Add after Cancel or a failure starts a new one
/// (the engine's `acquisition_retry_request`). Which providers run is the
/// engine's decision: Natural Earth (#339) and Overture (#340) run; a plan of
/// a provider without a runner yet (Copernicus #353, AWS Terrain Tiles #352)
/// is refused with the engine's reason ("not in this build (#353)") and
/// starts nothing.
struct EngineCatalogAcquisitionLauncher: CatalogAcquisitionLauncher {
    let engine: Engine

    var availability: CatalogAcquisitionAvailability { .available }

    func resume(planJson: String, priorJobId: String) throws -> String {
        try engine.catalogAcquisitionResume(planJson: planJson, priorJobId: priorJobId)
    }

    func restart(planJson: String, priorJobId: String) throws -> String {
        try engine.catalogAcquisitionRestart(planJson: planJson, priorJobId: priorJobId)
    }

    func runApproved(planJson: String, planId: String, awsPayer: String) throws -> String {
        try engine.catalogAcquisitionRunWithApproval(planJson: planJson, idempotencyKey: planId, awsPayer: awsPayer)
    }

    func run(planJson: String, planId: String) throws -> String {
        try engine.catalogAcquisitionRun(planJson: planJson, idempotencyKey: planId)
    }
}

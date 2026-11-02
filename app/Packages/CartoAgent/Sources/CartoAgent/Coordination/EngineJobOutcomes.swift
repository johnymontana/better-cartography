// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine

/// Actual registry/journal observations for both native and headless history.
/// Missing/evicted records remain unknown; no timestamp or completion is inferred.
public struct EngineJobOutcomeSource: JobOutcomeSource {
    private let engine: Engine
    public init(engine: Engine) { self.engine = engine }
    public func outcome(forJob id: String) -> JobOutcome? {
        engine.jobRecord(jobId: id).map(Self.observed)
    }

    static func observed(_ record: JobRecord) -> JobOutcome {
        let kind: String = switch record.kind {
        case .analysis: "analysis"
        case .export: "export"
        case .import: "import"
        case .terrainRender: "terrain_render"
        case .terrain: "terrain"
        case .model: "model"
        }
        let state: String = switch record.state {
        case .queued: "queued"
        case .running: "running"
        case .cancelling: "cancelling"
        case .completed: "completed"
        case .failed: "failed"
        case .cancelled: "cancelled"
        case .unknownEffect: "unknown_effect"
        }
        return JobOutcome(jobID: record.id, kind: kind, capabilityID: record.operationId ?? "", state: state,
                          outputs: record.outputs.filter(\.published).map(\.path))
    }
}

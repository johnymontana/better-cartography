// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// #336: the catalog acquisition job as the pill and the job card show it,
/// from engine records alone. Deterministic mapping evidence, not on-screen
/// or VoiceOver qualification.
@MainActor @Suite
struct CatalogJobPresentationTests {
    private let stages = ["resolve_release", "download", "verify", "clip_write", "add_layer"]

    private func record(_ state: JobState, stage: String?, done: UInt64 = 0, total: UInt64? = nil,
                        cancelRequested: Bool = false, diagnostic: String? = nil,
                        operation: String = "catalog.acquisition.run") -> JobRecord {
        JobRecord(id: "job-1", kind: .import, operationId: operation, idempotencyKey: nil,
                  label: "Adding Places", state: state, cancelRequested: cancelRequested,
                  progress: stage.map { JobProgress(stage: $0, done: done, total: total) },
                  outputs: [], resultJson: nil, diagnostic: diagnostic, recoveryDirectory: nil)
    }

    @Test func otherJobsAreNotNetworkJobs() {
        #expect(NetworkJobPresentation(record: record(.running, stage: "commit", operation: "export.raster.run"),
                                       stages: stages) == nil)
    }

    @Test func downloadShowsBytesAndAFractionOnlyWhenTheTotalIsKnown() throws {
        let known = try #require(NetworkJobPresentation(
            record: record(.running, stage: "download", done: 23_552, total: 38_912), stages: stages))
        #expect(known.title == "Adding Places")
        #expect(known.detail == "Downloading · \(UInt64(23_552).formatted(.number)) of \(NetworkJobPresentation.bytes(38_912))")
        #expect(known.systemImage == "arrow.down.circle")
        #expect(abs((known.progress ?? 0) - 23_552.0 / 38_912.0) < 1e-9)
        #expect(known.currentStageIndex == 1 && known.canCancel && known.isLive)
        let unknown = try #require(NetworkJobPresentation(
            record: record(.running, stage: "download", done: 4096), stages: stages))
        #expect(unknown.progress == nil)
        #expect(unknown.detail.hasSuffix("of an unknown size"))
    }

    @Test func stagesAdvanceAndTerminalStatesAreTruthful() throws {
        let verify = try #require(NetworkJobPresentation(record: record(.running, stage: "verify", done: 8, total: 8),
                                                         stages: stages))
        #expect(verify.currentStageIndex == 2 && verify.progress == nil)
        #expect(verify.detail == "Verifying schema, CRS and feature counts")
        let queued = try #require(NetworkJobPresentation(record: record(.queued, stage: nil), stages: stages))
        #expect(queued.currentStageIndex == 0 && queued.canCancel && queued.detail == "Waiting to start")
        let cancelling = try #require(NetworkJobPresentation(
            record: record(.cancelling, stage: "download", cancelRequested: true), stages: stages))
        #expect(!cancelling.canCancel && cancelling.detail == "Cancelling · nothing is added")
        let done = try #require(NetworkJobPresentation(record: record(.completed, stage: "add_layer"), stages: stages))
        #expect(done.currentStageIndex == stages.count && !done.canCancel && !done.isLive)
        #expect(done.detail == "Added to the map")
        let cancelled = try #require(NetworkJobPresentation(record: record(.cancelled, stage: "download"), stages: stages))
        #expect(cancelled.detail == "Cancelled · nothing was added" && !cancelled.canCancel)
        let failed = try #require(NetworkJobPresentation(
            record: record(.failed, stage: "add_layer",
                           diagnostic: "stale plan: document changed: plan frozen at 3, now 4; plan again"),
            stages: stages))
        #expect(failed.detail == "stale plan: document changed: plan frozen at 3, now 4; plan again")
        #expect(failed.systemImage == "exclamationmark.triangle")
    }

    @Test func everyEngineStageHasACardLine() {
        for stage in ["resolve_release", "read_footers", "list_tiles", "download", "verify", "clip_write", "add_layer"] {
            #expect(NetworkJobPresentation.stageTitle(stage) != stage, "\(stage)")
        }
    }
}

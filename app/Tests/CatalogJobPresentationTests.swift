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

    @Test func transferInspectionRejectsWrongPlanAndNeverStartsAdd() throws {
        let engine = Engine()
        let id = String(repeating: "a", count: 64)
        let status = try CatalogJSON.decode(CatalogTransferStatus.self, from: engine.catalogTransferStatus(planId: id))
        #expect(status.planId == id && !status.canResume)
        #expect(status.attempt == nil && status.delivery == nil)
        #expect(throws: (any Error).self) { try engine.catalogTransferStatus(planId: "../unsafe") }
        #expect(engine.jobList().isEmpty)
        let usage = CatalogTransferStatus.Usage(requests: 3, observedBodyBytes: 600, reservedBodyBytes: 800,
                                                 metadataBytes: 12, peakBufferBytes: 300, checkpointBytes: 600,
                                                 reusedBytes: 0, stagedBytes: 600)
        var paused = CatalogTransferStatus(planId: id, canResume: true,
                                           attempt: .init(jobId: "job-1", state: "paused", usage: usage))
        #expect(paused.pausedJob(for: id) == "job-1")
        #expect(paused.pausedJob(for: "other-plan") == nil)
        paused.canResume = false
        paused.attempt?.usage.checkpointBytes = 0
        #expect(paused.pausedJob(for: id) == nil)
        #expect(paused.restartJob(for: id) == "job-1")
        #expect(paused.restartJob(for: "other-plan") == nil)
        paused.attempt?.retryAfterUnix = 500
        #expect(paused.restartJob(for: id, at: Date(timeIntervalSince1970: 499)) == nil)
        #expect(paused.restartJob(for: id, at: Date(timeIntervalSince1970: 500)) == "job-1")
        paused.attempt?.state = "publishing"
        #expect(paused.restartJob(for: id) == nil)
    }

    @Test func transferEvidenceMatchesOnlyOneReviewedCommittedRole() {
        let usage = CatalogTransferStatus.Usage(requests: 2, observedBodyBytes: 120,
                                                observedWireBytes: 420, processPeakBytes: 64_000,
                                                reservedBodyBytes: 120, metadataBytes: 90,
                                                peakBufferBytes: 120, checkpointBytes: 0,
                                                reusedBytes: 0, stagedBytes: 120)
        var status = CatalogTransferStatus(planId: "p", canResume: false,
                                           attempt: .init(jobId: "j", state: "committed", usage: usage),
                                           delivery: .init(jobId: "j", planId: "p", datasetId: "places",
                                                           providerId: "fixture", roleId: "places",
                                                           snapshotId: "s", layerId: "l", revision: 7))
        func accept(_ seen: Set<String> = []) -> String? {
            status.verifiedDelivery(plan: "p", job: "j", role: "places", revision: 7,
                                    acceptedJobs: seen)?.layerId
        }
        #expect(accept() == "l")
        #expect(accept(["j"]) == nil)
        status.attempt?.state = "paused"
        #expect(accept() == nil)
        status.attempt?.state = "committed"
        status.delivery?.roleId = "roads"
        #expect(accept() == nil)
        status.delivery?.roleId = "places"
        status.delivery?.revision = 6
        #expect(accept() == nil)
        status.delivery?.revision = 7
        status.delivery?.jobId = "unrelated"
        #expect(accept() == nil)
        status.delivery = nil
        #expect(accept() == nil)
    }

    @Test func firstStopRefreshesTheSelectedPlansTransferStatus() {
        let document = MapDocument()
        defer { document.close() }
        let jobs = CatalogJobModel(document: document)
        let initial = jobs.transferKey(for: "p")
        jobs.observe(record(.running, stage: "download", done: 100))
        let running = jobs.transferKey(for: "p")
        #expect(running != initial)
        jobs.observe(record(.running, stage: "download", done: 200))
        #expect(jobs.transferKey(for: "p") == running)
        jobs.observe(record(.cancelled, stage: "download", done: 200))
        let stopped = jobs.transferKey(for: "p")
        #expect(stopped != running && stopped != initial)
        #expect(stopped.live == nil && stopped.last == running.live)
        #expect(stopped != jobs.transferKey(for: "another"))
    }

    @Test func otherJobsAreNotNetworkJobs() {
        #expect(NetworkJobPresentation(record: record(.running, stage: "commit", operation: "export.raster.run"),
                                       stages: stages) == nil)
    }

    @Test func localPBFProgressFollowsTheLaunchedJobAcrossSelectionChanges() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let path = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("testdata/osm/border-v1.osm.pbf").path
        _ = try engine.catalogOsmFiles(paths: [path], preset: "trails", confirmOdbl: true)
        let model = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: engine),
                                       launcher: RecordingLauncher())
        model.select("osm-local.trails")
        model.chooseArea(.typedBounds(bounds: .init(west: 9.5, south: 47.1, east: 9.55, north: 47.15)))
        await model.settle()
        let plan = try #require(model.plan)
        #expect(CatalogPlanForm.networkNote(plan).contains("no network requests"))
        let jobs = document.catalogJobs
        let running = record(.running, stage: "download", total: 0)
        jobs.rememberLaunch("another-job", plan: plan)
        #expect(jobs.presentation(for: running, stages: stages)?.sourceLabel == "Network")
        #expect(model.add() == running.id)
        model.select("osm.liechtenstein-trails")
        await model.settle()
        let local = try #require(jobs.presentation(for: running, stages: ["list_tiles", "download"]))
        #expect(local.sourceLabel == "Local files" && local.canCancel)
        #expect(local.detail == "Opening local files" && local.progress == nil)
        #expect(local.liveStages == stages && local.displayedStage("download") == local.detail)
        #expect(local.displayedStage("verify") == "Verifying files and extracting features")
        let recipe = record(.running, stage: "download", operation: NetworkJobPresentation.recipeOperationID)
        #expect(jobs.presentation(for: recipe, stages: stages)?.sourceLabel == "Network")
        let regional = try #require(model.plan)
        #expect(regional.providerId == "osm")
        model.confirmedOSMPlan = regional.planId
        #expect(model.add() == running.id)
        let remote = try #require(jobs.presentation(for: running, stages: stages))
        #expect(remote.sourceLabel == "Network" && remote.displayedStage("download") == "Downloading")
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
        #expect(done.title == "Places" && done.detail == "Added to the map")
        #expect(done.liveStages.isEmpty && done.systemImage == "checkmark.circle")
        let cancelled = try #require(NetworkJobPresentation(record: record(.cancelled, stage: "download"), stages: stages))
        #expect(cancelled.detail == "Cancelled · nothing was added" && !cancelled.canCancel)
        let failed = try #require(NetworkJobPresentation(
            record: record(.failed, stage: "add_layer",
                           diagnostic: "stale plan: document changed: plan frozen at 3, now 4; plan again"),
            stages: stages))
        #expect(failed.detail == "stale plan: document changed: plan frozen at 3, now 4; plan again")
        #expect(failed.systemImage == "exclamationmark.triangle")
        #expect(failed.liveStages.isEmpty && !failed.canCancel && cancelled.liveStages.isEmpty)
    }

    @Test func listTilesShowsTilesThenDownloadShowsBytes() throws {
        let tiled = ["resolve_release", "list_tiles", "download", "verify", "clip_write", "add_layer"]
        let listing = try #require(NetworkJobPresentation(
            record: record(.running, stage: "list_tiles", done: 1, total: 2), stages: tiled))
        #expect(listing.detail == "Listing tiles · 1 of 2 tiles")
        #expect(listing.currentStageIndex == 1 && listing.progress == 0.5)
        let download = try #require(NetworkJobPresentation(
            record: record(.running, stage: "download", done: 1_000, total: 41_776_750), stages: tiled))
        #expect(download.detail.hasSuffix("of \(NetworkJobPresentation.bytes(41_776_750))"))
        #expect(download.currentStageIndex == 2)
    }

    @Test func everyEngineStageHasACardLine() {
        for stage in ["resolve_release", "read_footers", "list_tiles", "download", "verify", "clip_write", "add_layer"] {
            #expect(NetworkJobPresentation.stageTitle(stage) != stage, "\(stage)")
        }
    }

    @Test func lateEventsDoNotReviveAnEndedJob() {
        let document = MapDocument(); defer { document.close() }
        let model = CatalogJobModel(document: document)
        model.observe(record(.running, stage: "download", done: 10), sequence: 4)
        #expect(model.live?.id == "job-1")
        model.observe(record(.completed, stage: "add_layer"), sequence: 9)
        // A running event created earlier, delivered after completion.
        model.observe(record(.running, stage: "verify"), sequence: 6)
        #expect(model.live == nil)
        #expect(model.last?.state == .completed)
        // A listed record read after the event is not newer than it.
        model.observe(record(.running, stage: "download"))
        #expect(model.live == nil)
    }

    @Test func olderEventsForALiveJobAreDropped() {
        let document = MapDocument(); defer { document.close() }
        let model = CatalogJobModel(document: document)
        model.observe(record(.running, stage: "verify"), sequence: 7)
        model.observe(record(.running, stage: "download", done: 1), sequence: 5)
        #expect(model.live?.progress?.stage == "verify")
        // A listed record does not override what an event reported.
        model.observe(record(.queued, stage: nil))
        #expect(model.live?.progress?.stage == "verify")
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
import Synchronization

private final class TransferLauncher: CatalogAcquisitionLauncher {
    let availability = CatalogAcquisitionAvailability.available
    private let ids = Mutex<[String]>([])
    var planIds: [String] { ids.withLock { $0 } }

    func run(planJson: String, planId: String) throws -> String {
        ids.withLock { values in
            values.append(planId)
            return "job-\(values.count)"
        }
    }
}

@MainActor @Suite(.serialized)
struct StudioTransferTests {
    @Test func receiptOutlivesRecentResultsAndCancellationOfADifferentRequest() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        try doc.engine.setCatalogFixtureBaseUrl(url: "http://127.0.0.1:1")
        let model = CatalogSearchModel(document: doc, client: doc.engine, launcher: TransferLauncher())
        model.select("fixture.places")
        await model.settle()
        let first = try #require(model.offer())
        let id = try #require(model.confirm(first))
        var report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: LayerSourceTextTests.reportJSON)
        report.snapshot.planId = first.plan.planId
        let layer = LayerSummary(attribution: nil, id: report.layerId, name: first.plan.layerName, kind: "vector",
                                 visible: true, depth: 0, parentId: nil, opacity: 1, blend: "normal", locked: false,
                                 assistantProtected: false, minScale: nil, maxScale: nil, source: nil)
        doc.state.layers = [layer]
        var done = JobRecord(id: id, kind: .import, operationId: "catalog.acquisition.run",
                             idempotencyKey: first.plan.planId, label: "Adding", state: .completed,
                             cancelRequested: false, progress: nil, outputs: [],
                             resultJson: try CatalogJSON.encodeText(report), diagnostic: nil, recoveryDirectory: nil)
        doc.catalogJobs.observe(done)
        #expect(doc.catalogJobs.transfers[id]?.layerID == layer.id)
        model.layerName = "Another copy"
        await model.settle()
        let second = try #require(model.offer())
        done.id = try #require(model.confirm(second))
        done.state = .cancelled
        done.resultJson = nil
        doc.catalogJobs.observe(done)
        doc.catalogJobs.forget(id)
        var replanned = first.plan
        replanned.planId = "new-revision"
        #expect(doc.catalogJobs.notice(for: replanned) != nil)
        doc.state.layers = []
        #expect(doc.catalogJobs.notice(for: replanned) == nil)

        report.snapshot.completeness = .partial(missing: "2 tiles")
        done.state = .completed
        done.resultJson = try CatalogJSON.encodeText(report)
        done.cancelRequested = true
        let job = try #require(NetworkJobPresentation(record: done, stages: []))
        #expect(job.partial && job.detail.contains("2 tiles") && job.detail.contains("too late"))
        replanned.result = "live_service_link"
        let live = StudioTransferOffer(plan: replanned, raster: true, attributionRequired: false, fees: "Metered")
        #expect(live.effects.contains("further image requests") && live.consent.contains("as you view"))
        let feature = CatalogFeatureBinding(layerId: "trails", featureId: 9, layerRevision: 3)
        var frozen = replanned.area
        frozen.kind = .routeCorridor(line: [[1, 2], [3, 4]], distanceM: 90, feature: feature)
        #expect(frozen.reviewArea == .routeCorridor(line: [], distanceM: 90, feature: feature))
    }

    @Test func changedAndSupersededOffersCannotStartTransfers() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let launcher = TransferLauncher()
        let model = CatalogSearchModel(document: doc, client: doc.engine, launcher: launcher)
        model.select("natural-earth.ne_110m_admin_0_countries")
        await model.settle()
        let original = try #require(model.offer())
        model.layerName = "New request"
        #expect(model.confirm(original) == nil)
        await model.settle()
        #expect(model.confirm(original) == nil)
        #expect(launcher.planIds.isEmpty)
        let offer = try #require(model.offer())
        #expect(model.confirm(offer) == "job-1")
        #expect(model.confirm(offer) == nil)
        #expect(model.offer() == nil)
        #expect(doc.catalogJobs.transfers["job-1"]?.plan == offer.plan)
        #expect(launcher.planIds == [offer.plan.planId])
        model.select("copernicus.glo-30")
        await model.settle()
        #expect(doc.catalogJobs.transfer(for: model.plan?.datasetId) == nil)
        let stop = JobRecord(id: "job-1", kind: .import, operationId: "catalog.acquisition.run",
                             idempotencyKey: offer.plan.planId, label: "Adding", state: .cancelled,
                             cancelRequested: true, progress: nil, outputs: [], resultJson: nil,
                             diagnostic: nil, recoveryDirectory: nil)
        doc.studioActivity.receive(stop, sequence: 1)
        guard case .dataset(let input) = doc.studioActivity.review(for: stop.id) else {
            Issue.record("Missing review inputs")
            return
        }
        model.review(input)
        await model.settle()
        model.restoreDraft()
        await model.settle()
        #expect(model.selectedDatasetId == "copernicus.glo-30")
        model.review(input)
        await model.settle()
        let retry = try #require(model.offer())
        #expect(retry.plan.layerName == "New request")
        #expect(retry.plan.area.bounds == offer.plan.area.bounds)
        #expect(retry.plan.planId == offer.plan.planId)
        let usage = CatalogTransferStatus.Usage(requests: 1, observedBodyBytes: 600, reservedBodyBytes: 800,
                                                metadataBytes: 12, peakBufferBytes: 300, checkpointBytes: 600,
                                                reusedBytes: 0, stagedBytes: 600)
        var paused = CatalogTransferStatus(planId: retry.plan.planId, canResume: true,
                                           attempt: .init(jobId: stop.id, state: "paused", usage: usage))
        #expect(!model.reviewingOlderAttempt(paused))
        paused.attempt?.jobId = "later-attempt"
        #expect(model.reviewingOlderAttempt(paused))
        #expect(model.resume(paused) == nil)
        #expect(model.restart(paused) == nil)
        #expect(model.addError == nil)
        #expect(launcher.planIds.count == 1)
        #expect(model.confirm(retry) == "job-2")
        #expect(doc.catalogJobs.transfer(for: retry.plan.datasetId)?.id == "job-2")
        doc.catalogJobs.detach()
        #expect(doc.catalogJobs.transfers.isEmpty)
    }

    @Test(arguments: [false, true])
    func activityRestoresTheExactStoppedTransfer(currentView: Bool) async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let engine = doc.engine
        try engine.setCatalogFixtureBaseUrl(url: "http://127.0.0.1:1")
        _ = try engine.setCrs(crs: "EPSG:4326")
        try engine.setViewExtent(extent: .init(minX: 10, minY: 50, maxX: 10.1, maxY: 50.08))
        doc.changed()
        let launcher = TransferLauncher()
        let model = CatalogSearchModel(document: doc, client: engine, launcher: launcher)
        if currentView { model.chooseCurrentView() }
        model.select("fixture.places")
        await model.settle()
        let first = try #require(model.offer())
        let id = try #require(model.confirm(first))
        var record = JobRecord(id: id, kind: .import, operationId: "catalog.acquisition.run",
                               idempotencyKey: first.plan.planId, label: "Adding", state: .cancelled,
                               cancelRequested: true, progress: nil, outputs: [], resultJson: nil,
                               diagnostic: nil, recoveryDirectory: nil)
        doc.studioActivity.receive(record, sequence: 1)
        guard case .dataset(let review) = doc.studioActivity.review(for: id) else {
            Issue.record("Missing stopped transfer")
            return
        }

        // A later attempt for the same dataset must never take over this card.
        model.chooseArea(.typedBounds(bounds: .init(west: 10, south: 50, east: 10.15, north: 50.09)))
        await model.settle()
        let next = try #require(model.offer())
        record.id = try #require(model.confirm(next))
        record.idempotencyKey = next.plan.planId
        record.state = .running
        record.cancelRequested = false
        doc.studioActivity.receive(record, sequence: 2)
        #expect(model.displayedTransfer?.id == record.id)
        model.review(review)
        await model.settle()
        #expect(model.plan?.planId == first.plan.planId)
        #expect(model.areaKind == first.plan.area.kind)
        #expect(!model.transferPlanChanged)
        let stopped = try #require(model.displayedTransfer?.record)
        #expect(stopped.id == id && stopped.state == .cancelled)
        #expect(doc.catalogJobs.cardRecord(for: first.plan.datasetId, transferRecord: stopped)?.id == id)
        #expect(doc.catalogJobs.live?.id == record.id)
        #expect(launcher.planIds.count == 2)

        try engine.setViewExtent(extent: .init(minX: 10, minY: 50, maxX: 10.12, maxY: 50.09))
        doc.changed()
        model.review(review)
        await model.settle()
        let changed = try #require(model.plan)
        #expect(changed.planId != first.plan.planId)
        #expect(changed.area.kind == .typedBounds(bounds: first.plan.area.bounds))
        #expect(model.transferPlanChanged && model.displayedTransfer == nil)
        #expect(launcher.planIds.count == 2)
        model.restoreDraft()
        await model.settle()
        #expect(!model.transferPlanChanged)
    }
}

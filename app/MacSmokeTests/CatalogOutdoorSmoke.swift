// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// The Rust outdoor tests resolve the pinned public item. This smoke starts
/// at its MapServer boundary, using the same trail fixture over loopback.
final class CatalogOutdoorSmoke: XCTestCase {
    @MainActor
    func testReviewAndAddOutdoorLayer() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let journey = Journey(root: root)
        let address = try String(contentsOf: root.appending(path: "ogc-address"), encoding: .utf8)
        let port = try XCTUnwrap(URL(string: address)?.port)
        let host = "127.0.0.1:\(port)"
        guard address == "http://\(host)/ogc" else { return XCTFail("Expected the loopback fixture") }
        let layerURL = "http://\(host)/outdoors/MapServer/0"
        let document = MapDocument()
        document.fileType = "com.bettercartography.bcarto.project"
        document.markDocumentNonUndoableChange()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        document.makeWindowControllers()
        document.showWindows()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 960))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        let engine = document.engine
        engine.setJobJournalDirectory(path: root.appending(path: "outdoor-jobs").path)
        document.catalogJobs.attach()
        let model = try XCTUnwrap(controller.catalogWorkspace?.model)
        model.interpreter = nil
        controller.showCatalog()
        model.chooseArea(.typedBounds(bounds: .init(west: 10, south: 50, east: 10.1, north: 50.08)))
        await model.settle()
        let revision = engine.revision()
        let review = model.outdoors
        model.showingOutdoors = true
        try await journey.wait("Compare trails") {
            window.attachedSheet?.isVisible == true && review.report != nil && review.control == nil
        }
        let report = try XCTUnwrap(review.report)
        let trails = try XCTUnwrap(report.listings.first { $0.source == "usfs" })
        XCTAssertNil(trails.reviewID)

        // Only substitute the presentation row. The production engine must
        // verify the query probes and issue the actual dataset and release.
        let text = try await Task.detached { try engine.catalogDescribeService(url: layerURL) }.value
        let service = try CatalogJSON.decode(CatalogArcGISReport.self, from: text)
        let dataset = try XCTUnwrap(service.datasets.first)
        let layer = dataset.service.arcgis
        guard service.serviceUrl == layerURL, layer.layerId == trails.layerId, layer.server == trails.server,
              dataset.columns.map(\.name) == trails.fields, dataset.service.numberMatched == 1,
              dataset.unavailable == nil else { return XCTFail("Unexpected outdoor service") }
        let descriptor = try CatalogJSON.decode(CatalogDatasetDescriptor.self, from: engine.catalogDescribe(datasetId: dataset.id))
        let verified = CatalogOutdoorComparison.Listing(
            source: trails.source, title: dataset.title, publisher: "USFS fixture", itemId: "Synthetic trail",
            itemDate: trails.itemDate, serviceHost: "127.0.0.1", server: layer.server, layerId: layer.layerId,
            fields: trails.fields, evidence: trails.evidence, disclaimer: trails.disclaimer, checkedOn: service.retrievedOn,
            status: .queryVerified, message: "Local test service · 1 feature", datasetId: dataset.id,
            releaseId: descriptor.release.id)
        review.report = .init(listings: report.listings.map { $0.id == trails.id ? verified : $0 },
                              access: report.access, overlap: report.overlap)
        let id = try XCTUnwrap(verified.reviewID)
        review.selected = "blm"
        model.reviewOutdoorLayers(verified)
        XCTAssertTrue(model.showingOutdoors, "A stale selection should not open a plan")
        review.selected = trails.id
        try await Task.sleep(for: .milliseconds(400))
        try journey.capture(XCTUnwrap(window.attachedSheet), "catalog-outdoors-review")
        model.reviewOutdoorLayers(verified)
        try await journey.wait("Dismiss outdoor comparison") { window.attachedSheet == nil }
        await model.settle()
        XCTAssertEqual(model.selectedDatasetId, id)
        XCTAssertEqual(model.plan?.release.id, verified.releaseId)
        XCTAssertTrue(model.canRecordServiceLicence)
        XCTAssertFalse(model.canAdd)
        XCTAssertNil(model.add())
        XCTAssertNil(document.catalogJobs.live)
        let grant = CatalogPublicationReview(releaseId: descriptor.release.id, printing: true)
        let credit = "Synthetic USFS trails. " + trails.disclaimer
        let error = await model.recordServiceLicence(name: "Fixture terms", attribution: credit, url: nil,
                                                      publication: grant, expectedDataset: id)
        XCTAssertNil(error)
        await model.settle()
        let plan = try XCTUnwrap(model.plan, model.planError ?? "Missing outdoor plan")
        guard plan.datasetId == id, plan.destination.destinationHost == host, plan.credential == .none,
              plan.licence.publication == grant, model.canAdd else {
            return XCTFail(model.addDisabledReason ?? "Expected the reviewed loopback plan")
        }
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertTrue(document.state.layers.isEmpty)
        let job = try XCTUnwrap(model.add(), model.addError ?? "Outdoor Add did not start")
        try await journey.wait("Add the local trail") { document.catalogJobs.last?.id == job }
        let record = try XCTUnwrap(document.catalogJobs.last)
        XCTAssertEqual(record.state, .completed, record.diagnostic ?? "")
        let status = await document.catalogJobs.completedTransfer(record)
        let delivery = try XCTUnwrap(status?.delivery)
        XCTAssertEqual(delivery.planId, plan.planId)
        XCTAssertEqual(delivery.jobId, job)
        XCTAssertEqual(delivery.datasetId, id)
        XCTAssertEqual(engine.revision(), revision + 1)
        try await journey.wait("Publish trail layer") { document.state.layers.first?.kind == "vector" }
        XCTAssertEqual(document.state.layers.count, 1)
        let added = try XCTUnwrap(document.state.layers.first?.id)
        XCTAssertEqual(added, delivery.layerId)
        let source = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: XCTUnwrap(engine.layerSource(layerId: added)))
        XCTAssertEqual(source.snapshot.planId, plan.planId)
        XCTAssertEqual(source.snapshot.release.id, verified.releaseId)
        XCTAssertEqual(source.snapshot.featureKey?.column, "globalid")
        XCTAssertEqual(source.snapshot.deliveredCount, 1)
        XCTAssertEqual(source.attributionText, credit)
        XCTAssertEqual(source.rights?.printing, .conditional)
        let condition = "trail_cn='000123' AND hiker_pedestrian_restricted='Winter closure' AND terra_motorized='N'"
        let page = try engine.queryTable(layerId: added, query: .init(offset: 0, limit: 1, sort: nil, filter: condition))
        XCTAssertEqual(page.total, 1)
    }
}

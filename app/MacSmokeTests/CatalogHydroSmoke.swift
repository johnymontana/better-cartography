// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// The smoke-only engine reads one pinned synthetic river archive from loopback.
/// Use a separate document so the real catalog and the Tetons journey stay intact.
final class CatalogHydroSmoke: XCTestCase {
    @MainActor
    func testAddClippedHydroRiversReach() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let portText = try String(contentsOf: root.appending(path: "fixture-port"), encoding: .utf8)
        let port = try XCTUnwrap(UInt16(portText.trimmingCharacters(in: .whitespacesAndNewlines)))
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        let engine = document.engine
        let revision = engine.revision()
        try engine.installHydroSmokeRiver(port: port)
        document.makeWindowControllers()
        document.showWindows()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 1040))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        engine.setJobJournalDirectory(path: root.appending(path: "hydro-jobs").path)
        document.catalogJobs.attach()
        controller.showCatalog()
        XCTAssertTrue(controller.isCatalogVisible)
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        let area = CatalogAreaKind.typedBounds(bounds: .init(west: -110.9, south: 43.6, east: -110.7, north: 43.8))
        catalog.chooseArea(area)
        catalog.clip = true
        catalog.areaRule = .clip
        catalog.browse(.hydrosheds)
        await catalog.settle()
        XCTAssertFalse(catalog.canAdd)
        catalog.chooseHydro(.na, level: "12")
        await catalog.settle()
        let id = "hydrosheds.rivers-na"
        XCTAssertEqual(catalog.visibleHits.map(\.datasetId), [id])
        XCTAssertEqual(catalog.selectedDatasetId, id)
        catalog.layerName = "HydroRIVERS · Synthetic reach"
        await catalog.settle()
        let plan = try XCTUnwrap(catalog.plan, catalog.planError ?? "Missing HydroRIVERS plan")
        guard plan.datasetId == id, plan.destination.destinationHost == "127.0.0.1:\(port)",
              plan.credential == .none, plan.clip, plan.areaRule == .clip, plan.area.kind == area else {
            return XCTFail("Expected a clipped, anonymous plan for the local river fixture")
        }
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertTrue(engine.listLayers().isEmpty)
        XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "Add is disabled")
        let job = try XCTUnwrap(catalog.add(), catalog.addError ?? "Add did not start")
        let deadline = ContinuousClock.now.advanced(by: .seconds(60))
        while document.catalogJobs.last?.id != job {
            guard ContinuousClock.now < deadline else { return XCTFail("HydroRIVERS Add did not finish") }
            try await Task.sleep(for: .milliseconds(100))
        }
        let record = try XCTUnwrap(document.catalogJobs.last)
        XCTAssertEqual(record.state, .completed, record.diagnostic ?? "")
        let status = await document.catalogJobs.completedTransfer(record)
        let delivery = try XCTUnwrap(status?.delivery)
        XCTAssertEqual(delivery.jobId, job)
        XCTAssertEqual(delivery.planId, plan.planId)
        XCTAssertEqual(engine.revision(), revision + 1)
        XCTAssertEqual(engine.listLayers().map(\.id), [delivery.layerId])
        let raw = try XCTUnwrap(engine.layerSource(layerId: delivery.layerId))
        let source = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: raw)
        XCTAssertEqual(source.snapshot.datasetId, id)
        XCTAssertEqual(source.snapshot.release, plan.release)
        XCTAssertEqual(source.snapshot.deliveredCount, 1)
        XCTAssertEqual(source.snapshot.featureKey?.column, "HYRIV_ID")
        XCTAssertEqual(source.snapshot.licence, plan.licence)
        XCTAssertTrue(source.attributionText?.contains("doi:10.1002/hyp.9740") == true)
        let reach = try engine.queryTable(layerId: delivery.layerId, query: .init(
            offset: 0, limit: 1, sort: nil, filter: "HYRIV_ID = 70000001 AND downstream_link = 'external'"))
        XCTAssertEqual(reach.total, 1)

        await catalog.settle()
        XCTAssertEqual(document.catalogJobs.cardRecord(for: catalog.selectedDatasetId)?.id, job)
        try await Task.sleep(for: .milliseconds(500))
        let view = try XCTUnwrap(window.contentView)
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try png.write(to: root.appending(path: "evidence/catalog-hydro-add.png"), options: .withoutOverwriting)
    }
}

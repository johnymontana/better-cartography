// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// The same two-page, co-located station sample as the Rust, CLI and UniFFI tests.
final class CatalogWaterSmoke: XCTestCase {
    @MainActor
    func testMonitoringDischargeAndClippedWatershed() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let portText = try String(contentsOf: root.appending(path: "fixture-port"), encoding: .utf8)
        let port = try XCTUnwrap(UInt16(portText.trimmingCharacters(in: .whitespacesAndNewlines)))
        let document = MapDocument()
        document.fileType = "com.bettercartography.bcarto.project"
        document.markDocumentNonUndoableChange()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        document.makeWindowControllers()
        document.showWindows()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 1040))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        document.engine.setJobJournalDirectory(path: root.appending(path: "water-jobs").path)
        try document.engine.setCatalogWaterBaseUrl(url: "http://127.0.0.1:\(port)")
        document.catalogJobs.attach()
        controller.showCatalog()
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil

        func add(_ id: String, rows: UInt64) async throws -> CatalogSourceSnapshot {
            let plan = try XCTUnwrap(catalog.plan, catalog.planError ?? "Missing water plan")
            XCTAssertEqual(plan.datasetId, id)
            guard plan.destination.destinationHost == "127.0.0.1:\(port)" else {
                XCTFail("Expected QA loopback plan")
                throw CancellationError()
            }
            let job = try XCTUnwrap(catalog.add(), catalog.addDisabledReason ?? "No water job")
            let deadline = ContinuousClock.now.advanced(by: .seconds(60))
            while document.catalogJobs.last?.id != job {
                guard ContinuousClock.now < deadline else {
                    XCTFail("The water job did not finish")
                    throw CancellationError()
                }
                try await Task.sleep(for: .milliseconds(100))
            }
            let completed = try XCTUnwrap(document.catalogJobs.last)
            XCTAssertEqual(completed.state, .completed, completed.diagnostic ?? "")
            struct Delivery: Decodable { var snapshot: CatalogSourceSnapshot }
            let result = try CatalogJSON.decode(Delivery.self, from: XCTUnwrap(completed.resultJson))
            XCTAssertEqual(result.snapshot.datasetId, id)
            XCTAssertEqual(result.snapshot.planId, plan.planId)
            XCTAssertEqual(result.snapshot.deliveredCount, rows)
            // Wait for the document mirror as well as the engine job.
            // Otherwise an older revision can supersede the next selection.
            while UInt64(clamping: document.state.revision) != document.engine.revision() {
                guard ContinuousClock.now < deadline else {
                    XCTFail("The document has not caught up with the completed water job")
                    throw CancellationError()
                }
                try await Task.sleep(for: .milliseconds(50))
            }
            catalog.replan()
            await catalog.settle()
            return result.snapshot
        }

        func capture(_ name: String) async throws {
            try await Task.sleep(for: .milliseconds(500))
            let view = try XCTUnwrap(window.contentView)
            view.layoutSubtreeIfNeeded()
            view.displayIfNeeded()
            let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: rep)
            let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
            try png.write(to: root.appending(path: "evidence/\(name).png"), options: .withoutOverwriting)
        }

        let revision = document.engine.revision()
        catalog.chooseArea(.typedBounds(bounds: .init(west: -105.18, south: 40.05, east: -105.17, north: 40.06)))
        catalog.browse(.water)
        await catalog.settle()
        XCTAssertEqual(catalog.plan?.datasetId, CatalogWater.stations)
        let review = try XCTUnwrap(catalog.plan?.water)
        XCTAssertEqual(review.collections.count, 40)
        XCTAssertEqual(review.collections.dropFirst(20).first, "coordinate-accuracy-codes")
        catalog.select(CatalogWater.observations)
        await catalog.settle()
        XCTAssertFalse(catalog.canAdd)
        XCTAssertNil(catalog.add())
        XCTAssertEqual(document.engine.revision(), revision)
        catalog.select(CatalogWater.stations)
        await catalog.settle()
        _ = try await add(CatalogWater.stations, rows: 2)
        let stationIds = try XCTUnwrap(catalog.plan?.water?.stationIds)
        XCTAssertEqual(stationIds, ["USGS-00000001", "USGS-00000002"])
        let selection = CatalogWaterSelection(stationIds: stationIds, parameterCode: "00060", start: "2024-05-01", end: "2024-05-03")
        catalog.chooseWater(selection)
        await catalog.settle()
        XCTAssertEqual(catalog.plan?.serviceOptions?.water, selection)
        // A finished Add belongs with its source. The next measurement
        // and the watershed options must be clear for review.
        let jobs = document.catalogJobs
        XCTAssertNotNil(jobs.cardRecord(for: CatalogWater.stations))
        XCTAssertNil(jobs.cardRecord(for: catalog.plan?.datasetId))
        try await capture("catalog-water")
        let observations = try await add(CatalogWater.observations, rows: 3)
        XCTAssertTrue(observations.deliveredDetail?.contains("1 provisional") == true)
        XCTAssertTrue(observations.deliveredDetail?.contains("1 explicit gaps") == true)
        catalog.reviewSavedSource(CatalogWater.watersheds)
        await catalog.settle()
        XCTAssertEqual(catalog.plan?.areaRule, .clip)
        XCTAssertNotNil(jobs.cardRecord(for: CatalogWater.observations))
        XCTAssertNil(jobs.cardRecord(for: catalog.plan?.datasetId))
        try await capture("catalog-watershed-review")
        let wbd = try await add(CatalogWater.watersheds, rows: 1)
        let b = try XCTUnwrap(wbd.deliveredArea)
        XCTAssertGreaterThanOrEqual(b.west, -105.180001)
        XCTAssertLessThanOrEqual(b.east, -105.169999)
        XCTAssertNotNil(jobs.cardRecord(for: CatalogWater.watersheds))
        try await capture("catalog-watershed")
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// A running-app board 14 capture. The same loopback Boulder records and
/// synthetic windows are used by the session, CLI and UniFFI tests.
final class CatalogSurveySmoke: XCTestCase {
    @MainActor
    func testChooseOneMetreBoulderSurveyAndAdd() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let portText = try String(contentsOf: root.appending(path: "fixture-port"), encoding: .utf8)
        let port = try XCTUnwrap(UInt16(portText.trimmingCharacters(in: .whitespacesAndNewlines)))
        let manager = NSDocumentController.shared
        let map = MapDocument()
        map.fileType = "com.bettercartography.bcarto.project"
        map.markDocumentNonUndoableChange()
        manager.addDocument(map)
        defer { if manager.documents.contains(map) { map.close() } }
        map.makeWindowControllers()
        map.showWindows()
        let controller = try XCTUnwrap(map.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 1040))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        map.engine.setJobJournalDirectory(path: root.appending(path: "survey-jobs").path)
        try map.engine.setCatalogUsgsBaseUrl(url: "http://127.0.0.1:\(port)")
        map.catalogJobs.attach()
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        controller.showCatalog()
        XCTAssertTrue(controller.isCatalogVisible)
        catalog.browse(.elevation)
        await catalog.settle()
        catalog.chooseArea(.typedBounds(bounds: .init(west: -105.342537, south: 39.993888,
                                                     east: -105.341055, north: 39.995027)))
        catalog.select(CatalogSurveyChoice.dataset)
        await catalog.settle()
        XCTAssertFalse(catalog.canAdd)
        let revision = map.engine.revision()
        catalog.findSurveys()
        await catalog.settle()
        let found = try XCTUnwrap(catalog.surveySearch, catalog.surveyError ?? "No surveys")
        let choices = try XCTUnwrap(found.surveys)
        XCTAssertEqual(choices.count, 2)
        XCTAssertFalse(catalog.canAdd)
        XCTAssertNil(catalog.add())
        let project = "CO_ArapahoRooseveltPikeNF_D23"
        let chosen = try XCTUnwrap(choices.first { $0.projectId == project })
        XCTAssertEqual(chosen.verticalReference, "NAVD88")
        XCTAssertEqual(chosen.horizontalCrs, "EPSG:26913")
        XCTAssertEqual(chosen.acquiredFrom, "2023-07-26")
        func capture(_ name: String) async throws {
            try await Task.sleep(for: .milliseconds(500))
            let view = try XCTUnwrap(window.contentView)
            view.layoutSubtreeIfNeeded()
            view.displayIfNeeded()
            let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: rep)
            let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
            try data.write(to: root.appending(path: "evidence/\(name).png"), options: .withoutOverwriting)
        }
        try await capture("catalog-3dep-surveys")
        catalog.findSurveys(choosing: chosen)
        await catalog.settle()
        let plan = try XCTUnwrap(catalog.plan)
        XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "Missing plan")
        XCTAssertEqual(plan.transfer?.unit, "cog_window")
        XCTAssertEqual(catalog.descriptor?.release.id, plan.release.id)
        var rechecked = try XCTUnwrap(catalog.surveySearch)
        rechecked.candidates.reverse()
        XCTAssertTrue(rechecked.confirms(chosen, from: found))
        let index = try XCTUnwrap(rechecked.candidates.firstIndex { chosen.sourceIds.contains($0.sourceId) })
        rechecked.candidates[index].survey?.metadataSha256 = String(repeating: "0", count: 64)
        XCTAssertFalse(rechecked.confirms(chosen, from: found))
        XCTAssertEqual(catalog.surveySearch?.selection?.assets.first?.item?.survey?.footprint.projectId, project)
        XCTAssertEqual(map.engine.revision(), revision)
        try await capture("catalog-3dep-review")

        let job = try XCTUnwrap(catalog.add(), catalog.addError ?? "Add did not start")
        let deadline = ContinuousClock.now.advanced(by: .seconds(60))
        while map.catalogJobs.last?.id != job {
            guard ContinuousClock.now < deadline else { return XCTFail("Survey Add timed out") }
            try await Task.sleep(for: .milliseconds(100))
        }
        let status = try CatalogJSON.decode(CatalogTransferStatus.self, from: map.engine.catalogTransferStatus(planId: plan.planId))
        let delivery = try XCTUnwrap(status.delivery)
        XCTAssertEqual(delivery.jobId, job)
        XCTAssertEqual(delivery.datasetId, CatalogSurveyChoice.dataset)
        XCTAssertGreaterThan(map.engine.revision(), revision)
        let receipt = try XCTUnwrap(map.catalogJobs.cardRecord(for: delivery.datasetId))
        XCTAssertEqual(receipt.id, job)
        let completed = await map.catalogJobs.completedTransfer(receipt)
        XCTAssertEqual(completed?.planId, plan.planId)
        let sourceJSON = try XCTUnwrap(map.engine.layerSource(layerId: delivery.layerId))
        let source = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: sourceJSON)
        let tile = try XCTUnwrap(source.snapshot.resolvedAssets.first?.item?.survey)
        XCTAssertEqual(tile.footprint.projectId, project)
        XCTAssertEqual(tile.acquiredThrough, "2023-10-30")
        XCTAssertTrue(source.snapshot.deliveredDetail?.contains("EPSG:26913") == true)

        // The adjacent product is a separate search. Its one-metre postings
        // span a seam, including measured source detail and coarser backfill.
        catalog.chooseArea(.typedBounds(bounds: .init(west: -80.89748, south: 25.96560,
                                                     east: -80.89726, north: 25.96577)))
        catalog.select(CatalogSeamlessTile.dataset)
        await catalog.settle()
        let afterBoulder = map.engine.revision()
        XCTAssertFalse(catalog.canAdd)
        XCTAssertNil(catalog.add())
        let wrong = CatalogElevationProductQuery(datasetId: CatalogSeamlessTile.dataset,
            area: catalog.areaKind, accept: [], projectId: chosen.projectId, utmZone: chosen.utmZone)
        let wrongJSON = try CatalogJSON.encodeText(wrong)
        XCTAssertThrowsError(try map.engine.catalogQueryElevationProducts(requestJson: wrongJSON))
        catalog.showSourceFootprints()
        await catalog.settle()
        let result = try XCTUnwrap(catalog.surveySearch?.selection, catalog.surveyError ?? "Missing S1M tiles")
        let tiles = result.assets.compactMap { $0.item?.seamless }
        XCTAssertEqual(tiles.count, 2)
        XCTAssertTrue(tiles.allSatisfy { $0.valid && $0.verifiedBytes == $0.listedBytes + 12 })
        for (x, kind) in [(1519995, CatalogSeamlessTile.Kind.survey), (1519997, .backfillBlend),
                          (1519999, .blend),
                          (1520000, .backfill), (1520004, .interpolated), (1520009, .unknown)] {
            let cell = CatalogSeamlessTile.Cell(x: x, y: 445000)
            let tile = try XCTUnwrap(tiles.first { cell.isInside($0.window) })
            XCTAssertEqual(tile.footprint(at: cell)?.kind, kind)
        }
        XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "Missing S1M plan")
        XCTAssertEqual(catalog.plan?.release.id, result.release.id)
        XCTAssertEqual(catalog.descriptor?.id, CatalogSeamlessTile.dataset)
        XCTAssertNil(map.catalogJobs.cardRecord(for: catalog.descriptor?.id))
        try await capture("catalog-s1m-footprints")
        catalog.select(CatalogSurveyChoice.dataset)
        await catalog.settle()
        XCTAssertEqual(map.catalogJobs.cardRecord(for: catalog.descriptor?.id)?.id, job)
        XCTAssertNil(catalog.surveySearch)
        XCTAssertFalse(catalog.canAdd)
        XCTAssertEqual(map.engine.revision(), afterBoulder)
    }
}

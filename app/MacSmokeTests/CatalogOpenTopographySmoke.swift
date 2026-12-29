// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

final class CatalogOpenTopographySmoke: XCTestCase {
    @MainActor
    func testReviewOpenTopographyBeforeConsideringUSGSSeparately() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        document.makeWindowControllers()
        document.showWindows()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 1040))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        controller.showCatalog()
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        let revision = document.engine.revision()
        catalog.chooseArea(.typedBounds(bounds: .init(west: -105.27, south: 40, east: -105.26, north: 40.01)))
        catalog.browse(.elevation)
        await catalog.settle()
        let source = try XCTUnwrap(catalog.visibleHits.first { $0.datasetId == CatalogOpenTopographyReview.dataset })
        catalog.select(source.datasetId)
        await catalog.settle()
        let review = try XCTUnwrap(catalog.plan?.opentopography)
        XCTAssertEqual(review.limitKm2, 250)
        XCTAssertEqual(review.withinLimit, true)
        XCTAssertFalse(review.eligible)
        XCTAssertFalse(catalog.canAdd)
        XCTAssertNil(catalog.add())
        XCTAssertNil(document.catalogJobs.live)
        XCTAssertTrue(review.quota.contains("Enterprise"))
        try await Task.sleep(for: .milliseconds(500))
        let view = try XCTUnwrap(window.contentView)
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try png.write(to: root.appending(path: "evidence/catalog-opentopography.png"), options: .withoutOverwriting)
        catalog.chooseArea(.typedBounds(bounds: .init(west: -105.27, south: 40, east: -105, north: 40.3)))
        await catalog.settle()
        XCTAssertEqual(catalog.plan?.opentopography?.withinLimit, false)
        XCTAssertNil(catalog.add())
        let area = catalog.areaKind
        catalog.reviewDirectUSGS()
        await catalog.settle()
        XCTAssertEqual(catalog.selectedDatasetId, "usgs.3dep-1m")
        XCTAssertTrue(catalog.visibleHits.contains { $0.datasetId == review.directDatasetId })
        XCTAssertNil(catalog.surveySearch)
        XCTAssertFalse(catalog.canAdd)
        XCTAssertEqual(catalog.areaKind, area)
        XCTAssertNil(catalog.plan?.opentopography)
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertNil(document.catalogJobs.live)
    }
}

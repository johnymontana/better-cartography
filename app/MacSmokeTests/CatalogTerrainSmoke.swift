// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

final class CatalogTerrainSmoke: XCTestCase {
    @MainActor
    func testCompareElevationAndReviewZoomOffline() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let manager = NSDocumentController.shared
        let document = MapDocument()
        manager.addDocument(document)
        defer { if manager.documents.contains(document) { document.close() } }
        document.makeWindowControllers()
        document.showWindows()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1536, height: 1050))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        let model = try XCTUnwrap(controller.catalogWorkspace?.model)
        model.interpreter = nil
        XCTAssertTrue(controller.showCatalog(query: "elevation"))
        await model.settleInterpretation()
        model.browse(.elevation)
        await model.settle()
        model.chooseTypedBounds(.init(west: 7.52, south: 46.10, east: 7.62, north: 46.22))
        model.terrainPreferences.zoom = 11
        let request = model.terrainRequest
        let options = try request.compare(using: document.engine)
        XCTAssertEqual(options.choices.count, 3)
        XCTAssertTrue(options.choices.allSatisfy { $0.eligible })
        model.reviewTerrain(options, request: request, datasetId: "aws.terrain-tiles")
        await model.settle()
        XCTAssertTrue(model.canAdd, model.addDisabledReason ?? "No reviewable terrain plan")
        XCTAssertEqual(model.plan?.transfer?.maxDownloadBytes, 33_554_432)
        XCTAssertEqual(model.plan?.zoom, 11)
        XCTAssertTrue(document.engine.jobList().isEmpty)
        try await Task.sleep(for: .milliseconds(700))
        let view = try XCTUnwrap(window.contentView)
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try png.write(to: root.appending(path: "evidence/catalog-terrain.png"), options: .withoutOverwriting)
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// Exercise the real sidebar, plan, job and receipt using the pinned Census
/// ZIP on the QA loopback origin. No document contains credentials.
final class CatalogCensusSmoke: XCTestCase {
    @MainActor
    func testCompareVintagesAndAddAutaugaCounty() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let portText = try String(contentsOf: root.appending(path: "fixture-port"), encoding: .utf8)
        let port = try XCTUnwrap(UInt16(portText.trimmingCharacters(in: .whitespacesAndNewlines)))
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
        try document.engine.setCatalogCensusBaseUrl(url: "http://127.0.0.1:\(port)")
        document.catalogJobs.attach()
        controller.showCatalog()
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        catalog.chooseArea(.typedBounds(bounds: .init(west: -86.70, south: 32.47, east: -86.65, north: 32.51)))
        let revision = document.engine.revision()
        catalog.browse(.census)
        await catalog.settle()
        catalog.reviewCensus(level: "county", year: 2026)
        await catalog.settle()
        XCTAssertEqual(catalog.censusReview?.choices.map(\.product), ["tiger"])
        catalog.reviewCensus(level: "county", year: 2025)
        await catalog.settle()
        let report = try XCTUnwrap(catalog.censusReview)
        XCTAssertEqual(report.choices.count, 4)
        let choice = try XCTUnwrap(report.choices.first { $0.product == "20m" })
        catalog.select(choice.datasetId)
        await catalog.settle()
        XCTAssertEqual(catalog.plan?.datasetId, choice.datasetId)
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "No plan")
        try await Task.sleep(for: .milliseconds(500))
        let view = try XCTUnwrap(window.contentView)
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try png.write(to: root.appending(path: "evidence/catalog-census.png"), options: .withoutOverwriting)
        let job = try XCTUnwrap(catalog.add(), catalog.addError ?? "Add did not start")
        let deadline = ContinuousClock.now.advanced(by: .seconds(60))
        while document.catalogJobs.last?.id != job {
            guard ContinuousClock.now < deadline else { return XCTFail("Census Add did not finish") }
            try await Task.sleep(for: .milliseconds(100))
        }
        let completed = try XCTUnwrap(document.catalogJobs.last)
        XCTAssertEqual(completed.state, .completed)
        struct Delivery: Decodable { var snapshot: CatalogSourceSnapshot }
        let result = try CatalogJSON.decode(Delivery.self, from: XCTUnwrap(completed.resultJson))
        XCTAssertEqual(result.snapshot.datasetId, choice.datasetId)
        XCTAssertEqual(result.snapshot.deliveredCount, 1)
        XCTAssertEqual(result.snapshot.featureKey?.column, "GEOID")
        XCTAssertTrue(result.snapshot.deliveredDetail?.contains("1:20,000,000") == true)
    }
}

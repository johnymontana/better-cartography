// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import MetalKit
import XCTest
@testable import BetterCartography

/// Exercise the real sidebar, plan, job and receipt using the pinned Census
/// ZIP on the QA loopback origin. No document contains credentials.
final class CatalogCensusSmoke: XCTestCase {
    private struct Delivery: Decodable {
        let layerId: String
        let snapshot: CatalogSourceSnapshot
    }

    @MainActor
    private func withCatalog(_ run: (MapDocument, NSWindow, CatalogSearchModel, URL) async throws -> Void) async throws {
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
        try await run(document, window, catalog, root)
    }

    @MainActor
    private func capture(_ window: NSWindow, root: URL, name: String) async throws {
        try await Task.sleep(for: .milliseconds(500))
        let view = try XCTUnwrap(window.contentView)
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        try write(rep, root: root, name: name)
    }

    @MainActor
    private func write(_ rep: NSBitmapImageRep, root: URL, name: String) throws {
        let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try png.write(to: root.appending(path: "evidence/\(name).png"), options: .withoutOverwriting)
    }

    /// AppKit snapshots can omit the Metal canvas. Capture the map itself
    /// after the joined layer has been fitted and the new scene is ready.
    @MainActor
    private func captureChoropleth(_ document: MapDocument, window: NSWindow,
                                   review: CatalogACSPreview, root: URL) async throws {
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        controller.showMap()
        document.state.selectedLayerIDs = [review.layerId]
        controller.zoomToFit(nil)
        let canvas = try XCTUnwrap(controller.canvas?.view as? MapCanvasView)
        let renderer = try XCTUnwrap(canvas.delegate as? MapCanvasRenderer)
        let extent = document.engine.viewExtent()
        // Outlines alone have many antialiased shades. Require the actual
        // preview ramp in the rendered county interiors.
        let fills = try Set(review.classes.map { entry in
            try XCTUnwrap(UInt32(entry.color.dropFirst(), radix: 16))
        })
        XCTAssertGreaterThan(fills.count, 1)
        var result: Result<NSBitmapImageRep, Error>?
        renderer.captureSettledTexture = { queue, texture in
            guard result == nil, renderer.extent == extent, !document.engine.lastFrameWasStale() else { return }
            result = Result { try SmokeCanvas.image(texture, on: queue, requiredFills: fills) }
        }
        defer { renderer.captureSettledTexture = nil }
        let deadline = ContinuousClock.now.advanced(by: .seconds(60))
        while result == nil {
            guard ContinuousClock.now < deadline else { return XCTFail("No settled ACS map frame") }
            canvas.needsDisplay = true
            try await Task.sleep(for: .milliseconds(150))
        }
        try write(XCTUnwrap(result).get(), root: root, name: "catalog-acs-applied")
    }

    @MainActor
    func testCompareVintagesAndAddAutaugaCounty() async throws {
        try await withCatalog { document, window, catalog, root in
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
            let plan = try XCTUnwrap(catalog.plan)
            XCTAssertEqual(plan.datasetId, choice.datasetId)
            XCTAssertEqual(document.engine.revision(), revision)
            XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "No plan")
            try await capture(window, root: root, name: "catalog-census")
            let job = try XCTUnwrap(catalog.add(), catalog.addError ?? "Add did not start")
            let deadline = ContinuousClock.now.advanced(by: .seconds(60))
            while document.catalogJobs.last?.id != job {
                guard ContinuousClock.now < deadline else { return XCTFail("Census Add did not finish") }
                try await Task.sleep(for: .milliseconds(100))
            }
            let completed = try XCTUnwrap(document.catalogJobs.last)
            XCTAssertEqual(completed.state, .completed)
            let result = try CatalogJSON.decode(Delivery.self, from: XCTUnwrap(completed.resultJson))
            XCTAssertEqual(result.snapshot.planId, plan.planId)
            XCTAssertEqual(result.snapshot.datasetId, choice.datasetId)
            XCTAssertEqual(result.snapshot.deliveredCount, 1)
            XCTAssertEqual(result.snapshot.featureKey?.column, "GEOID")
            XCTAssertTrue(result.snapshot.deliveredDetail?.contains("1:20,000,000") == true)
        }
    }

    @MainActor
    func testACSPreviewsAndAppliesSimulatedCountyValues() async throws {
        try await withCatalog { document, window, catalog, root in
            catalog.chooseArea(.typedBounds(bounds: .init(west: -88.6, south: 30, east: -84.7, north: 35.2)))
            catalog.browse(.acs)
            await catalog.settle()
            let plan = try XCTUnwrap(catalog.plan)
            XCTAssertEqual(plan.datasetId, "census.county-2024-20m")
            XCTAssertEqual(catalog.acs.status?.plan.variable.margin, "B01003_001M")
            let job = try XCTUnwrap(catalog.add(), catalog.addDisabledReason ?? "Boundary Add failed")
            let deadline = ContinuousClock.now.advanced(by: .seconds(60))
            while document.catalogJobs.last?.id != job {
                guard ContinuousClock.now < deadline else { return XCTFail("ACS boundaries did not arrive") }
                try await Task.sleep(for: .milliseconds(100))
            }
            let completed = try XCTUnwrap(document.catalogJobs.last)
            XCTAssertEqual(completed.state, .completed, completed.diagnostic ?? "")
            let result = try CatalogJSON.decode(Delivery.self, from: XCTUnwrap(completed.resultJson))
            XCTAssertEqual(result.snapshot.planId, plan.planId)
            XCTAssertEqual(result.snapshot.datasetId, plan.datasetId)
            // Job delivery can precede the workspace's revision change.
            // Wait for its inspection so that it cannot cancel the preview.
            let before = document.engine.revision()
            let refreshed = ContinuousClock.now.advanced(by: .seconds(30))
            while UInt64(clamping: document.state.revision) != before || catalog.acs.target.isEmpty {
                guard ContinuousClock.now < refreshed else { return XCTFail("ACS boundaries never became selectable") }
                try await Task.sleep(for: .milliseconds(100))
            }
            await catalog.settle()
            XCTAssertEqual(catalog.acs.target, result.layerId)
            await catalog.acs.previewJoin(document, example: true)
            let review = try XCTUnwrap(catalog.acs.preview, catalog.acs.error ?? "Missing preview")
            XCTAssertEqual(review.layerId, catalog.acs.target)
            XCTAssertEqual(review.layerId, result.layerId)
            XCTAssertEqual(review.source, "example")
            XCTAssertNil(review.blocked)
            XCTAssertEqual(review.counts.matched, 9)
            XCTAssertEqual(review.counts.duplicateBoundaries, 0)
            XCTAssertEqual(review.counts.duplicateEstimates, 0)
            XCTAssertGreaterThan(review.counts.unmatchedBoundaries, 0)
            XCTAssertEqual(review.counts.unmatchedEstimates, 1)
            XCTAssertEqual(review.counts.zero, 1)
            XCTAssertEqual(review.counts.suppressed, 1)
            XCTAssertEqual(review.counts.missing, 1)
            XCTAssertEqual(document.engine.revision(), before)
            try await capture(window, root: root, name: "catalog-acs-join")
            XCTAssertTrue(catalog.acs.apply(document), catalog.acs.error ?? "Apply failed")
            XCTAssertGreaterThan(document.engine.revision(), before)
            let report = try document.engine.thematicInspect(layerId: review.layerId)
            XCTAssertTrue(report.contains("DEMO24_B01003_001E"))
            let schema = try document.engine.describeLayer(layerId: review.layerId)
            let names = Set(schema.columns.map(\.name))
            for column in ["GEOID", "DEMO24_B01003_001E", "DEMO24_B01003_001M", "DEMO24_B01003_001EA",
                           "DEMO24_B01003_001MA", "DEMO24_STATUS", "DEMO24_SOURCE"] {
                XCTAssertTrue(names.contains(column), "Missing joined field \(column)")
            }
            try await captureChoropleth(document, window: window, review: review, root: root)
        }
    }
}

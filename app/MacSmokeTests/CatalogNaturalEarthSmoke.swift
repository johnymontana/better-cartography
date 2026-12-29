// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// The running app and production cache. The runner seeds one verified
/// public file in this test's private config root before application launch.
final class CatalogNaturalEarthSmoke: XCTestCase {
    @MainActor
    func testCompareChooseAddAndPrepareOffline() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        guard ProcessInfo.processInfo.environment["CARTO_CONFIG_DIR"] == path + "/source-test" else {
            return XCTFail("Expected the isolated Natural Earth cache")
        }
        let output = URL(fileURLWithPath: path, isDirectory: true).appendingPathComponent("evidence")
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        NSApp.activate()
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        // Resize after the first display so the compact inspector does not
        // cover the scale comparison on a small runner screen.
        window.setContentSize(NSSize(width: 1440, height: 960))
        XCTAssertGreaterThanOrEqual(window.frame.width, MapShellLayout.inspectorCollapseWidth)
        // This is a full-world sheet. The default Web Mercator projection
        // cannot include either pole and correctly refuses those bounds.
        guard document.performEngineEdit("Change Projection", onError: { XCTFail(String(describing: $0)) }, {
            try $0.setCrs(crs: "EPSG:4326")
        }) else { return XCTFail("Expected a new Web Mercator document") }
        document.catalogJobs.attach()
        controller.showCatalog()
        let model = try XCTUnwrap(controller.catalogWorkspace?.model)
        model.browse(.naturalEarth)
        await model.settle()
        model.select("natural-earth.ne_110m_admin_0_countries")
        model.chooseArea(.typedBounds(bounds: .init(west: -180, south: -90, east: 180, north: 90)))
        model.clip = false
        await model.settle()
        let countries = try XCTUnwrap(model.descriptor?.naturalEarth)
        model.earth.boundary = "united_kingdom"
        let comparison = try CatalogNaturalEarthComparison.read(document.engine, model.earth.request(for: countries))
        XCTAssertNil(comparison.selected?.datasetId)
        XCTAssertFalse(model.canAdd)
        model.earth.boundary = "de_facto"
        XCTAssertEqual(model.plan?.area.sourceCrs, "EPSG:4326")
        XCTAssertTrue(model.canAdd, model.addDisabledReason ?? "Missing world plan")
        XCTAssertTrue(document.engine.jobList().isEmpty)
        let world = try CatalogNaturalEarthComparison.read(document.engine, model.earth.request(for: countries))
        XCTAssertEqual(world.recommendedMillions, 110)
        try await capture(window, "natural-earth-scales", output)
        // The regional recommendation must not replace an explicit choice.
        model.earth.groundKm = 1500
        model.earth.paperMm = 150
        let inset = try CatalogNaturalEarthComparison.read(document.engine, model.earth.request(for: countries))
        XCTAssertEqual(inset.recommendedMillions, 10)
        XCTAssertNotEqual(inset.rationale, world.rationale)
        XCTAssertEqual(inset.selectedMillions, 110)
        XCTAssertEqual(model.plan?.datasetId, world.selected?.datasetId)
        XCTAssertTrue(document.engine.jobList().isEmpty)
        try await capture(window, "natural-earth-inset", output)
        model.earth.groundKm = 40_075
        model.earth.paperMm = 350
        model.earth.theme = "rivers"
        let rivers = try CatalogNaturalEarthComparison.read(document.engine, model.earth.request(for: countries))
        let riverID = try XCTUnwrap(rivers.selected?.datasetId)
        XCTAssertEqual(riverID, "natural-earth.ne_110m_rivers_lake_centerlines")
        model.select(riverID)
        await model.settle()
        let digest = try XCTUnwrap(model.descriptor?.pinnedAssets.first?.sha256)
        guard FileManager.default.fileExists(atPath: path + "/source-test/natural-earth-cache-v1/" + digest) else {
            return XCTFail("Seeded source is missing")
        }
        let job = try XCTUnwrap(model.add(), model.addError ?? model.addDisabledReason ?? "Add to Map did not start")
        let deadline = ContinuousClock.now.advanced(by: .seconds(75))
        while ContinuousClock.now < deadline {
            if let record = document.engine.jobRecord(jobId: job), record.state == .failed {
                return XCTFail(record.diagnostic ?? "Failed to add the verified layer")
            }
            if document.engine.jobRecord(jobId: job)?.state == .completed && document.state.layers.count == 1 { break }
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTAssertEqual(document.engine.jobRecord(jobId: job)?.state, .completed)
        let layer = try XCTUnwrap(document.state.layers.first?.id)
        let raw = try XCTUnwrap(document.engine.layerSource(layerId: layer))
        let source = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: raw)
        XCTAssertEqual(source.snapshot.datasetId, riverID)
        XCTAssertTrue(source.snapshot.deliveredDetail?.contains("1:110M · layer edition 5.0.0") == true)
        XCTAssertEqual(source.snapshot.resolvedAssets.first?.sha256, digest)
        XCTAssertEqual(source.snapshot.attribution, "Made with Natural Earth")
        controller.showMap()
        document.state.selectedLayerIDs = [layer]
        let offline = LayerOfflineModel(document: document, layerID: layer)
        offline.attach()
        defer { offline.detach() }
        offline.prepare()
        let finish = ContinuousClock.now.advanced(by: .seconds(45))
        while offline.last == nil, offline.refusal == nil, ContinuousClock.now < finish {
            try await Task.sleep(for: .milliseconds(100))
        }
        let json = try XCTUnwrap(offline.last?.resultJson, offline.refusal ?? offline.last?.diagnostic ?? "Prepare Offline timed out")
        let report = try CatalogJSON.decode(CatalogOfflineOutcome.self, from: json)
        XCTAssertEqual(report.layerId, layer)
        XCTAssertEqual(report.pinned.map(\.sha256), [digest])
        controller.zoomToFit(nil)
        try await capture(window, "natural-earth-offline", output)
        try await captureRivers(document, controller, output)
    }

    // Window snapshots omit Metal. Read the settled rivers layer after
    // fitting its extent, with the same non-blank check used for Tetons.
    @MainActor
    private func captureRivers(_ document: MapDocument, _ controller: MapWindowController,
                               _ directory: URL) async throws {
        let canvas = try XCTUnwrap(controller.canvas?.view as? MapCanvasView)
        let renderer = try XCTUnwrap(canvas.delegate as? MapCanvasRenderer)
        let extent = document.engine.viewExtent()
        var result: Result<NSBitmapImageRep, Error>?
        renderer.captureSettledTexture = { queue, texture in
            guard result == nil, renderer.extent == extent, !document.engine.lastFrameWasStale() else { return }
            result = Result { try SmokeCanvas.image(texture, on: queue) }
        }
        defer { renderer.captureSettledTexture = nil }
        let deadline = ContinuousClock.now.advanced(by: .seconds(60))
        while result == nil {
            guard ContinuousClock.now < deadline else { return XCTFail("No settled Natural Earth rivers frame") }
            canvas.needsDisplay = true
            try await Task.sleep(for: .milliseconds(150))
        }
        let image = try XCTUnwrap(result).get()
        let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
        try png.write(to: directory.appendingPathComponent("natural-earth-rivers.png"), options: .withoutOverwriting)
    }

    @MainActor
    private func capture(_ window: NSWindow, _ name: String, _ directory: URL) async throws {
        try await Task.sleep(for: .milliseconds(450))
        XCTAssertTrue(window.isVisible)
        let view = try XCTUnwrap(window.contentView)
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try png.write(to: directory.appendingPathComponent("\(name).png"), options: .withoutOverwriting)
    }
}

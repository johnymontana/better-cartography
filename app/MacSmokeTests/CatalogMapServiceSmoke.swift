// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// A loopback service with 205 layers. It serves an image only for the reviewed request.
final class CatalogMapServiceSmoke: XCTestCase {
    @MainActor
    func testInspectDisplayPreviewAndVerifyOffline() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let manager = NSDocumentController.shared
        let document = MapDocument()
        document.fileType = "com.bettercartography.bcarto.project"
        document.markDocumentNonUndoableChange()
        manager.addDocument(document)
        defer { if manager.documents.contains(document) { document.close() } }
        document.makeWindowControllers()
        document.showWindows()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 990))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)

        func capture(_ window: NSWindow, _ name: String) async throws {
            try await Task.sleep(for: .milliseconds(500))
            let view = try XCTUnwrap(window.contentView)
            view.layoutSubtreeIfNeeded()
            view.displayIfNeeded()
            let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: rep)
            let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
            try png.write(to: root.appending(path: "evidence/\(name).png"), options: .withoutOverwriting)
        }
        func wait(_ reason: String, until ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(60))
            while !ready() {
                guard ContinuousClock.now < deadline else {
                    XCTFail(reason)
                    throw CancellationError()
                }
                try await Task.sleep(for: .milliseconds(100))
            }
        }

        let address = try String(contentsOf: root.appending(path: "ogc-address"), encoding: .utf8)
        guard let port = URLComponents(string: address)?.port, (1...65535).contains(port),
              address == "http://127.0.0.1:\(port)/ogc" else {
            return XCTFail("Expected a test-owned loopback address")
        }
        let service = "http://127.0.0.1:\(port)/routes"
        let url = service + "?SERVICE=WMS&REQUEST=GetCapabilities&VERSION=1.3.0"
        let engine = document.engine
        engine.setJobJournalDirectory(path: root.appending(path: "display-jobs").path)
        document.catalogJobs.attach()
        let workspace = try XCTUnwrap(controller.catalogWorkspace)
        let catalog = workspace.model
        catalog.interpreter = nil
        XCTAssertTrue(controller.showCatalog(query: "trails"))
        await catalog.settleInterpretation()
        catalog.browse(.mySources)
        let revision = engine.revision()
        let review = catalog.sourceReview
        catalog.sourceCandidate = url
        catalog.addingSource = true
        try await wait("No source sheet") { window.attachedSheet != nil && review.url == url }
        review.inspect(engine: engine)
        try await wait("No layer list") { review.control == nil }
        let listing = try XCTUnwrap(review.report, review.error ?? "No listing")
        XCTAssertEqual(listing.description.serviceUrl, service)
        XCTAssertEqual(listing.description.kind, "wms")
        XCTAssertEqual(listing.description.version, "1.3.0")
        XCTAssertEqual(listing.uninspected.count, 205)
        let name = try XCTUnwrap(listing.uninspected.dropFirst(199).first?.name)
        XCTAssertEqual(name, "route-200")
        review.inspect(engine: engine, collection: "route-999")
        try await wait("Unknown layer was not refused") { review.control == nil }
        XCTAssertNotNil(review.error)
        XCTAssertTrue(review.selected.isEmpty)
        review.query = name
        let matches = listing.rows(matching: review.query)
        XCTAssertEqual(matches.uninspected.map(\.name), [name])
        review.inspect(engine: engine, collection: try XCTUnwrap(matches.uninspected.first).name)
        try await wait("Layer 200 inspection failed") { review.control == nil }
        let inspected = try XCTUnwrap(review.report, review.error ?? "No layer")
        let rows = inspected.rows(matching: review.query)
        XCTAssertEqual(rows.datasets.compactMap { $0.service?.collection }, [name])
        let record = try XCTUnwrap(rows.datasets.first)
        review.selected = [record.id]
        try await capture(XCTUnwrap(window.attachedSheet), "catalog-layer-200")
        let receipt = try XCTUnwrap(review.receipt)
        // Browse Selected is window-only. Keep the shared My Sources library untouched.
        _ = try engine.catalogAcceptInspection(inspection: receipt, datasetIds: [record.id], scope: nil, version: nil)
        catalog.addingSource = false
        try await wait("Source sheet is still open") { window.attachedSheet == nil }
        let previousRender = workspace.preview.renderCount
        catalog.chooseArea(.typedBounds(bounds: .init(west: 10, south: 50, east: 10.25, north: 50.25)))
        catalog.servicesDescribed(kind: inspected.description.kind, selected: record.id)
        await catalog.settle()
        XCTAssertEqual(catalog.visibleHits.map(\.datasetId), [record.id])
        XCTAssertEqual(catalog.selectedDatasetId, record.id)
        let error = await catalog.recordServiceLicence(name: "CC0-1.0", attribution: "Fixture trails",
                                                        url: nil, permitsStorage: true)
        XCTAssertNil(error)
        await catalog.settle()
        catalog.ogcImagery = .init(style: "grey", crs: "EPSG:4326", format: "image/png",
                                    time: "2025-01-01", resolution: 1.0 / 1024, transparent: true, storage: "materialize")
        XCTAssertFalse(catalog.canAdd)
        await catalog.settle()
        let plan = try XCTUnwrap(catalog.plan, catalog.planError ?? "Missing plan")
        let image = try XCTUnwrap(plan.ogcImagery)
        XCTAssertEqual(image.layer, name)
        XCTAssertEqual(image.crs.axisOrder, "north_east")
        XCTAssertEqual(image.style, "grey")
        XCTAssertEqual(image.time, "2025-01-01")
        XCTAssertEqual(image.width, 256)
        XCTAssertEqual(image.height, 256)
        XCTAssertEqual(image.storage.mode, "materialize")
        try await wait("No coverage preview for the selected area") { workspace.preview.renderCount > previousRender }
        await workspace.preview.settle()
        XCTAssertNotNil(workspace.preview.image, workspace.preview.error ?? "Missing local map preview")
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertNil(document.catalogJobs.live)
        try await capture(window, "catalog-display-plan")
        let offer = try XCTUnwrap(catalog.offer(), catalog.addDisabledReason ?? "Missing transfer offer")
        catalog.reviewingTransfer = offer
        try await wait("Review Transfer did not appear") {
            catalog.reviewingTransfer?.id == offer.id && window.attachedSheet?.isVisible == true
        }
        XCTAssertTrue(catalog.isCurrent(offer))
        XCTAssertEqual(offer.plan, plan)
        XCTAssertTrue(offer.plan.destination.canRevealArea)
        XCTAssertEqual(offer.plan.destination.destinationHost, "127.0.0.1:\(port)")
        XCTAssertFalse(offer.live)
        XCTAssertTrue(engine.jobList().isEmpty)
        let id = try XCTUnwrap(catalog.confirm(offer), catalog.addError ?? "Could not start Add")
        XCTAssertNil(catalog.confirm(offer))
        XCTAssertEqual(engine.jobList().map(\.id), [id])
        catalog.reviewingTransfer = nil
        try await wait("Review Transfer did not close") { window.attachedSheet == nil }
        try await wait("Image job timed out") { document.catalogJobs.last?.id == id }
        XCTAssertEqual(document.catalogJobs.last?.state, .completed, document.catalogJobs.last?.diagnostic ?? "")
        try await wait("No image layer") { document.state.layers.contains(where: { $0.kind == "raster" }) }
        let layer = try XCTUnwrap(document.state.layers.first(where: { $0.kind == "raster" })?.id)
        let source = try CatalogJSON.decode(CatalogLayerSourceReport.self,
            from: XCTUnwrap(engine.layerSource(layerId: layer)))
        XCTAssertEqual(source.snapshot.ogcImagery?.plan, image)
        XCTAssertEqual(source.snapshot.completeness, .complete)
        XCTAssertNil(source.snapshot.featureKey)
        // Compare Saved Versions reads the delivered image without a provider job.
        let beforeReview = engine.revision()
        let priorJobs = Set(engine.jobList().map(\.id))
        let reviewKind = document.state.layers.first { $0.id == layer }?.kind
        XCTAssertEqual(LayerSourceText.reviewTitle(kind: reviewKind, hasFeatureKey: false), "Compare Saved Versions…")
        let versions = StudioRefreshReview(document: document, report: source)
        await versions.inspect()
        guard case .request(let inspection) = versions.phase else {
            return XCTFail("Unable to inspect the saved display image")
        }
        XCTAssertTrue(inspection.raster)
        XCTAssertEqual(inspection.grid?.width, 256)
        XCTAssertEqual(inspection.grid?.height, 256)
        XCTAssertEqual(inspection.grid?.crs, image.crs.code)
        XCTAssertFalse(inspection.canCompare || versions.canCompare || versions.canApply)
        versions.close()
        XCTAssertEqual(engine.revision(), beforeReview)
        XCTAssertEqual(Set(engine.jobList().map(\.id)), priorJobs)
        let report = try CatalogJSON.decode(CatalogOfflineReport.self,
            from: engine.catalogOfflineReadiness(layerId: layer))
        XCTAssertTrue(report.ready)
        let row = try XCTUnwrap(report.layers.first)
        XCTAssertEqual(row.layerId, layer)
        XCTAssertEqual(row.state, .offline)
        XCTAssertEqual(row.mapDelivery, "Complete display image")
        XCTAssertNotNil(row.coveredArea)
        XCTAssertTrue(LayerOfflineText.canPrepare(row))
        let offline = LayerOfflineModel(document: document, layerID: layer)
        offline.attach()
        defer { offline.detach() }
        XCTAssertNil(offline.last)
        offline.prepare()
        XCTAssertNil(offline.refusal)
        try await wait("Offline verification timed out") { offline.last != nil }
        let verification = try XCTUnwrap(offline.last)
        XCTAssertEqual(verification.state, .completed, verification.diagnostic ?? "")
        XCTAssertEqual(LayerOfflineText.outcome(verification), "Local image verified · No new tiles downloaded")
        let json = try XCTUnwrap(verification.resultJson, verification.diagnostic ?? "No offline outcome")
        let outcome = try CatalogJSON.decode(CatalogOfflineOutcome.self, from: json)
        XCTAssertEqual(outcome.jobId, verification.id)
        XCTAssertEqual(outcome.layerId, layer)
        XCTAssertTrue(outcome.pinned.isEmpty)
        XCTAssertEqual(outcome.verifiedImageSha256?.count, 64)
        XCTAssertEqual(outcome.coveredArea, row.coveredArea)
    }
}

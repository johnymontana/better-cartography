// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CryptoKit
import SwiftUI
import XCTest
@testable import BetterCartography

/// A connected, synthetic STAC API. Only the bundled Sentinel Collection 1
/// dataset offers mask and preview reads, so this test makes neither.
final class ConnectedStacSmoke: XCTestCase {
    @MainActor
    func testConnectedStacSelectionAndOfflineExport() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let config = try XCTUnwrap(ProcessInfo.processInfo.environment["CARTO_CONFIG_DIR"])
        guard URL(fileURLWithPath: config).standardizedFileURL.path == root.appending(path: "source-test").standardizedFileURL.path
        else { return XCTFail("Expected isolated source library") }
        let journey = Journey(root: root)
        let port = try XCTUnwrap(UInt16(try String(contentsOf: root.appending(path: "stac-port"), encoding: .utf8)))
        let api = "http://127.0.0.1:\(port)/stac/api"
        let manager = NSDocumentController.shared
        let document = MapDocument()
        document.fileType = "com.bettercartography.bcarto.project"
        document.markDocumentNonUndoableChange()
        manager.addDocument(document)
        defer { if manager.documents.contains(document) { document.close() } }
        document.makeWindowControllers()
        document.showWindows()
        document.engine.setJobJournalDirectory(path: root.appending(path: "stac-jobs").path)
        document.catalogJobs.attach()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 960))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        let model = try XCTUnwrap(controller.catalogWorkspace?.model)
        model.interpreter = nil
        controller.showCatalog()
        model.chooseArea(.typedBounds(bounds: .init(west: 10, south: 50, east: 10.1, north: 50.08)))
        await model.settle()
        let original = document.engine.revision()

        // Browse an inspected collection in this window without saving it to My Sources.
        let address = api + "/collections/s2-fixture"
        let review = model.sourceReview
        model.sourceCandidate = address
        model.addingSource = true
        try await journey.wait("STAC Add Source") { window.attachedSheet?.isVisible == true && review.url == address }
        review.inspect(engine: document.engine)
        try await journey.wait("STAC collection inspection") { review.control == nil }
        let service = try XCTUnwrap(review.report?.description, "No connected STAC report")
        let dataset = try XCTUnwrap(service.datasets.first, "No connected STAC dataset")
        guard service.kind == "stac", service.serviceUrl == api, dataset.service?.collection == "s2-fixture"
        else { return XCTFail("Expected the connected loopback collection") }
        review.selected = [dataset.id]
        let receipt = try XCTUnwrap(review.receipt)
        _ = try document.engine.catalogAcceptInspection(inspection: receipt, datasetIds: [dataset.id], scope: nil, version: nil)
        model.servicesDescribed(kind: service.kind, selected: dataset.id)
        model.addingSource = false
        try await journey.wait("Dismiss STAC review") { window.attachedSheet == nil }
        await model.settle()
        guard model.selectedDatasetId == dataset.id, model.canRecordServiceLicence else {
            return XCTFail(model.addDisabledReason ?? "Missing fixture licence review")
        }
        let release = try XCTUnwrap(model.plan?.release.id)
        let publication = CatalogPublicationReview(releaseId: release, printing: true,
                                                   embedding: nil, redistribution: nil)
        let terms = ServiceLicenceRequest(datasetId: dataset.id, name: "CC0-1.0", attribution: "Fixture imagery",
                                          url: nil, permitsStorage: false, publication: publication)
        let refusal = await model.recordServiceLicence(name: terms.name, attribution: terms.attribution,
                                                       url: terms.url, permitsStorage: terms.permitsStorage,
                                                       publication: publication, expectedDataset: dataset.id)
        guard refusal == nil else { return XCTFail("Fixture licence refused") }
        await model.settle()
        guard model.selectedDatasetId == dataset.id else { return XCTFail("Lost connected collection") }
        model.findScenes()
        XCTAssertFalse(model.canAdd)
        await model.settle()
        let result = try XCTUnwrap(model.sceneSearch, "No connected STAC scenes")
        XCTAssertEqual(result.datasetId, dataset.id)
        XCTAssertEqual(result.requests, 2)
        XCTAssertNil(result.truncated)
        XCTAssertEqual(result.matched, 4)
        XCTAssertEqual(Set(result.candidates.map(\.itemId)), ["s2-32632", "s2-32633", "cloudy", "partial"])
        let scene = try XCTUnwrap(result.candidates.first { $0.itemId == "s2-32632" && $0.problem == nil })
        XCTAssertEqual(scene.datetime, "2026-08-01T10:00:00Z")

        model.toggleScene(scene.itemId)
        model.setStretch(.fixed(min: 0, max: 0.3))
        await model.settle()
        let plan = try XCTUnwrap(model.plan, model.planError ?? "Missing imagery plan")
        XCTAssertEqual(plan.serviceOptions?.imagery?.scenes, [scene.itemId])
        XCTAssertEqual(plan.licence.publication, publication)
        XCTAssertTrue(model.canAdd, model.addDisabledReason ?? "Cannot add fixture")
        XCTAssertEqual(document.engine.revision(), original)

        // A real connected-service search is insufficient authority for either
        // Collection 1 pixel operation. Exercise the native model and UniFFI,
        // including the session's refusal before attempting any pixel request.
        let searchId = try XCTUnwrap(result.searchId)
        XCTAssertFalse(searchId.isEmpty)
        for purpose in [CatalogScenePurpose.mask, .preview] {
            let request = CatalogSceneRead(searchId: searchId, itemId: scene.itemId, purpose: purpose, area: model.areaKind)
            model.readScene(request)
            XCTAssertEqual(model.sceneRead, request, "The request must reach the engine")
            XCTAssertFalse(model.canAdd)
            await model.settle()
            XCTAssertNil(model.sceneRead)
            XCTAssertTrue(model.canAdd)
            XCTAssertEqual(model.plan?.planId, plan.planId)
            XCTAssertTrue(model.sceneSearchError?.contains("Find Collection 1 scenes again") == true,
                          model.sceneSearchError ?? "Missing Collection 1 refusal")
            XCTAssertEqual(model.sceneSearch, result)
            XCTAssertTrue(model.scenePreviews.isEmpty)
            XCTAssertEqual(document.engine.revision(), original)
        }
        let job = try XCTUnwrap(model.add(), model.addError ?? "STAC Add did not start")
        try await journey.wait("STAC Add") { document.catalogJobs.last?.id == job }
        guard document.catalogJobs.last?.state == .completed else {
            return XCTFail("Connected STAC Add failed")
        }
        try await journey.wait("Publish STAC raster") { document.state.layers.first?.kind == "raster" }
        XCTAssertEqual(document.state.layers.count, 1)
        let layer = try XCTUnwrap(document.state.layers.first?.id)
        let package = root.appending(path: "Connected.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let rasters = try FileManager.default.contentsOfDirectory(at: package.appending(path: "assets/rasters"),
                                                                  includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "tif" }
        XCTAssertEqual(rasters.count, 1)
        let file = try XCTUnwrap(rasters.first)
        let hash = SHA256.hash(data: try Data(contentsOf: file)).map { String(format: "%02x", $0) }.joined()
        XCTAssertEqual(file.lastPathComponent, hash + ".tif")
        document.close()
        try await journey.wait("Close STAC map") { !manager.documents.contains(document) }
        try Data().write(to: root.appending(path: "stac-stop"), options: .withoutOverwriting)
        try await journey.wait("Stop STAC fixture", timeout: .seconds(10)) {
            FileManager.default.fileExists(atPath: root.appending(path: "stac-offline").path)
        }
        let (opened, alreadyOpen) = try await manager.openDocument(withContentsOf: package, display: true)
        let cold = try XCTUnwrap(opened as? MapDocument)
        defer { cold.close() }
        XCTAssertFalse(alreadyOpen)
        XCTAssertEqual(cold.state.layers.map(\.id), [layer])
        let readiness = try CatalogJSON.decode(CatalogOfflineReport.self, from: cold.engine.catalogOfflineReadiness(layerId: layer))
        XCTAssertTrue(readiness.ready)
        XCTAssertEqual(readiness.layers.first?.state, .offline)
        let source = try XCTUnwrap(cold.engine.layerSource(layerId: layer))
        let report = try CatalogJSON.decode(ConnectedSource.self, from: source)
        XCTAssertEqual(report.attributionText, "Fixture imagery")
        let snapshot = report.snapshot
        XCTAssertEqual(snapshot.datasetId, dataset.id)
        XCTAssertEqual(snapshot.licence.publication, publication)
        XCTAssertEqual(report.rights.printing, .unknown, "The saved snapshot cannot grant publication rights")
        XCTAssertEqual(snapshot.planId, plan.planId)
        XCTAssertEqual(snapshot.imagery.scenes.map(\.itemId), [scene.itemId])
        XCTAssertEqual(snapshot.imagery.scenes.first?.datetime, scene.datetime)
        XCTAssertEqual(snapshot.imagery.materialisation, "aoi_window")
        XCTAssertEqual(snapshot.imagery.grid.crs, "EPSG:32632")
        XCTAssertEqual(snapshot.imagery.grid.width, 8)
        XCTAssertEqual(snapshot.imagery.grid.height, 10)
        XCTAssertEqual(snapshot.imagery.stretchApplied, Array(repeating: [0, 0.3], count: 3))
        let bands = snapshot.resolvedAssets.filter { $0.location.hasSuffix(".tif") }
        XCTAssertEqual(bands.count, 3)
        XCTAssertTrue(bands.allSatisfy { $0.etag != nil && $0.bytes == 700 })
        XCTAssertEqual(Set(bands.map { ($0.location as NSString).lastPathComponent }), ["B04.tif", "B03.tif", "B02.tif"])

        // This service was never saved to My Sources. With the server stopped,
        // restore the same document's inspection and the host's reviewed terms.
        _ = try cold.engine.catalogAcceptInspection(inspection: receipt, datasetIds: [dataset.id],
                                                     scope: nil, version: nil)
        _ = try cold.engine.catalogSetServiceLicence(requestJson: CatalogJSON.encodeText(terms))
        let restored = try XCTUnwrap(cold.engine.layerSource(layerId: layer))
        let approved = try CatalogJSON.decode(ConnectedSource.self, from: restored)
        XCTAssertEqual(approved.rights.printing, .conditional)
        XCTAssertEqual(approved.rights.embedding, .unknown)
        XCTAssertEqual(approved.rights.redistribution, .unknown)
        try await refuseUncreditedMap(cold, journey: journey)
        try await exportConnectedPage(cold, journey: journey)
    }

    private struct ConnectedSource: Decodable {
        struct Grid: Decodable {
            let crs: String
            let width, height: Int
        }
        struct Imagery: Decodable {
            let scenes: [CatalogImageryDelivered.Scene]
            let grid: Grid
            let materialisation: String
            let stretchApplied: [[Double]]
        }
        struct Snapshot: Decodable {
            let datasetId: String
            let planId: String
            let licence: CatalogLicence
            let imagery: Imagery
            let resolvedAssets: [CatalogResolvedAsset]
        }
        let attributionText: String
        let rights: CatalogEditionRights
        let snapshot: Snapshot
    }

    @MainActor
    private func refuseUncreditedMap(_ document: MapDocument, journey: Journey) async throws {
        let window = try XCTUnwrap(document.windowForSheet)
        window.makeKeyAndOrderFront(nil)
        try journey.menu("File", "Export…")
        try await journey.wait("Connected map export sheet") { window.attachedSheet?.isVisible == true }
        let sheet = try XCTUnwrap(window.attachedSheet)
        let host = try XCTUnwrap(sheet.contentViewController as? NSHostingController<ExportSheet>)
        let runner = host.rootView.runner
        defer { runner.done() }
        runner.select(format: .png)
        runner.resetToDefaults()
        runner.options.pixelWidth = 400
        runner.options.pixelHeight = 500
        let url = journey.root.appending(path: "uncredited-stac.png")
        runner.destinationChosen(url)
        try await journey.wait("Refuse uncredited STAC export") { !runner.isRunning }
        guard case .editing(let message?) = runner.phase else {
            return XCTFail("Expected a credit refusal, got \(runner.phase)")
        }
        XCTAssertTrue(message.contains("printing is conditional") && message.contains("visible attribution block"), message)
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
    }

    @MainActor
    private func exportConnectedPage(_ document: MapDocument, journey: Journey) async throws {
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        try await journey.wait("Dismiss map export") { window.attachedSheet == nil }
        window.makeKeyAndOrderFront(nil)
        controller.showLayout()
        let layout = try XCTUnwrap(controller.layoutWorkspace?.model)
        // The default frame fits the document view inside the margins. Leave
        // room below it for the page's engine-generated attribution.
        let spec = LayoutPageSpec(sizePt: [400, 500], marginsPt: [20, 20, 46, 20])
        let page = try XCTUnwrap(layout.addPage(spec), layout.errorMessage ?? "Missing page")
        _ = try XCTUnwrap(layout.addMapFrame(), layout.errorMessage ?? "Missing fitted frame")
        var block = ""
        let added = document.performEngineEdit("Add STAC attribution", onError: { XCTFail($0.localizedDescription) }) { engine in
            let credit = #"{"at_pt":[20,480],"font":{"family":"Helvetica","size_pt":11}}"#
            block = try engine.pageAttributionAdd(pageId: page.id, specJson: credit)
            return true
        }
        guard added else { return XCTFail("Missing attribution block") }
        let record = try XCTUnwrap(try JSONSerialization.jsonObject(with: Data(block.utf8)) as? [String: Any])
        let node = try XCTUnwrap(record["node"] as? [String: Any])
        let kind = try XCTUnwrap(node["kind"] as? [String: Any])
        XCTAssertEqual(kind["credits"] as? [String], ["Fixture imagery"])

        try await journey.wait("Layout ready") { controller.canExportPages && window.attachedSheet == nil }
        try journey.menu("File", "Export…")
        try await journey.wait("STAC page export sheet") { window.attachedSheet?.isVisible == true }
        let sheet = try XCTUnwrap(window.attachedSheet)
        let host = try XCTUnwrap(sheet.contentViewController as? NSHostingController<PageExportSheet>)
        let runner = host.rootView.runner
        defer { runner.done() }
        runner.choices.format = .png
        runner.choices.dpi = 72
        let review = runner.review
        try await journey.wait("Preflight the credited STAC page") {
            !review.loading && (review.key == review.current(runner.choices) || review.error != nil)
        }
        let admission = try XCTUnwrap(runner.destinationAdmission, review.error ?? review.report?.gate ?? "Missing review")
        let url = journey.root.appending(path: "catalog-connected-stac-export.png")
        await runner.destinationChosen(url, admission: admission)
        try await journey.wait("Export offline STAC page") { !runner.isRunning }
        guard case .finished(let files, _) = runner.phase, files.contains(url) else {
            return XCTFail("STAC export failed \(runner.phase)")
        }
        let data = try Data(contentsOf: url)
        let image = try XCTUnwrap(NSBitmapImageRep(data: data))
        XCTAssertEqual(image.pixelsWide, 400)
        XCTAssertEqual(image.pixelsHigh, 500)
        // The fixture's blue band exceeds red by 600 DN (0.06 reflectance).
        // Require actual imagery across the export, even with page margins.
        var tinted = 0
        for y in stride(from: 10, to: image.pixelsHigh, by: 20) {
            for x in stride(from: 10, to: image.pixelsWide, by: 20) {
                if let rgb = image.colorAt(x: x, y: y)?.usingColorSpace(.sRGB),
                   rgb.alphaComponent > 0.9, rgb.blueComponent - rgb.redComponent > 0.08 { tinted += 1 }
            }
        }
        XCTAssertGreaterThan(tinted, 50, "Offline PNG lacks the selected fixture's blue raster")
        try data.write(to: journey.evidence.appending(path: url.lastPathComponent), options: .withoutOverwriting)
        try await Task.sleep(for: .milliseconds(350))
        try journey.capture(sheet, "catalog-connected-stac")
    }
}

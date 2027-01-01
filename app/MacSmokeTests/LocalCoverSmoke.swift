// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

/// Test-owned class codes through local import and a loopback Catalog acquisition.
final class LocalCoverSmoke: XCTestCase {
    @MainActor
    private func smokeJourney() throws -> Journey {
        let isolated = Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true
            && NSApp.delegate is AppDelegate
        _ = try XCTUnwrap(isolated ? Bundle.main : nil, "Expected isolated smoke host")
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        return Journey(root: URL(fileURLWithPath: path, isDirectory: true))
    }

    @MainActor
    func testSyntheticWorldCoverPage() async throws {
        let journey = try smokeJourney()
        try await reviewWorldCover(journey, catalog: false)
        try await reviewWorldCover(journey, catalog: true)
    }

    @MainActor
    private func reviewWorldCover(_ journey: Journey, catalog: Bool) async throws {
        let route = catalog ? "add" : "local"
        let manager = NSDocumentController.shared
        let document = MapDocument()
        document.fileType = "com.bettercartography.bcarto.project"
        document.markDocumentNonUndoableChange()
        manager.addDocument(document)
        defer { if manager.documents.contains(document) { document.close() } }
        document.makeWindowControllers()
        document.showWindows()

        let engine = document.engine
        _ = try engine.setCrs(crs: "EPSG:4326")
        document.changed()
        let edition = "worldcover.map-2021-v200"
        let json = try engine.catalogLandCover(datasetId: edition, compareWith: nil)
        let legend = try CatalogJSON.decode(CatalogCoverReview.self, from: json).legend
        XCTAssertEqual(legend.id, edition)
        XCTAssertEqual(legend.classes.count, 11)
        var layer = ""
        if catalog {
            layer = try await addWorldCover(document, journey: journey, legend: legend)
        } else {
            let file = journey.root.appending(path: "synthetic-v200.tif")
            let history = engine.documentLifecycleControl()
            let chip = try await Task.detached {
                try engine.prepareCoverChip(datasetId: edition, path: file.path, control: .init())
            }.value
            // Same staged file and one-file print confirmation as CatalogLocalCoverSheet.
            let added = document.performScopedEngineEdit("Add Land or Water Grid", changesSchema: true,
                expectedHistory: history, onError: { XCTFail(String(describing: $0)) }) { engine, admission in
                    layer = try engine.commitCoverChipNative(admission: admission, chip: chip, confirmPrintTerms: true)
                    return true
                }
            guard added else { return XCTFail("Local cover import failed") }
            try FileManager.default.removeItem(at: file)
        }
        document.state.selectedLayerIDs = [layer]
        XCTAssertEqual(document.state.layers.map(\.id), [layer])
        let before = try XCTUnwrap(engine.layerSource(layerId: layer))
        let saved = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: before)
        XCTAssertEqual(saved.attributionText, legend.credit)
        let package = journey.root.appending(path: "Synthetic-\(route).bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        document.close()
        try await journey.wait("Close WorldCover map") { !manager.documents.contains(document) }
        let (opened, alreadyOpen) = try await manager.openDocument(withContentsOf: package, display: true)
        let cold = try XCTUnwrap(opened as? MapDocument)
        defer { cold.close() }
        XCTAssertFalse(alreadyOpen)
        let source = try XCTUnwrap(cold.engine.layerSource(layerId: layer))
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: source)
        XCTAssertEqual(report.snapshot.datasetId, edition)
        XCTAssertEqual(report.attributionText, legend.credit)
        XCTAssertEqual(report.rights?.printing, .conditional)
        XCTAssertEqual(report.snapshot, saved.snapshot)
        try await exportPage(cold, journey: journey, route: route, longitude: catalog ? -105.5 : -105)
    }

    @MainActor
    private func addWorldCover(_ document: MapDocument, journey: Journey,
                               legend: CatalogCoverReview.Edition) async throws -> String {
        let engine = document.engine
        let text = try String(contentsOf: journey.root.appending(path: "fixture-port"), encoding: .utf8)
        let port = try XCTUnwrap(UInt16(text.trimmingCharacters(in: .whitespacesAndNewlines)))
        try engine.installWorldCoverSmoke(port: port)
        engine.setJobJournalDirectory(path: journey.root.appending(path: "worldcover-jobs").path)
        document.catalogJobs.attach()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let model = try XCTUnwrap(controller.catalogWorkspace?.model)
        model.interpreter = nil
        controller.showCatalog()
        XCTAssertTrue(controller.isCatalogVisible)
        model.chooseArea(.typedBounds(bounds: .init(west: -105.5005, south: 39.9995, east: -105.4995, north: 40.0005)))
        model.browse(.landCover)
        await model.settle()
        XCTAssertTrue(model.visibleHits.contains { $0.datasetId == legend.id })
        model.reviewAlternative(legend.id)
        await model.settle()
        let plan = try XCTUnwrap(model.plan, model.planError ?? "WorldCover review missing")
        XCTAssertEqual(plan.datasetId, legend.id)
        XCTAssertEqual(plan.release.id, "2021-v200")
        XCTAssertEqual(plan.licence.attribution, legend.credit)
        XCTAssertEqual(plan.credential, .none)
        XCTAssertEqual(plan.transfer?.unit, "cog_window")
        XCTAssertNotNil(plan.transfer?.checkpointBudget)
        XCTAssertTrue(engine.listLayers().isEmpty)
        XCTAssertTrue(model.canAdd, model.addDisabledReason ?? "WorldCover Add unavailable")
        let job = try XCTUnwrap(model.add(), model.addError ?? "WorldCover Add failed to start")
        try await journey.wait("WorldCover Add") { document.catalogJobs.last?.id == job }
        XCTAssertEqual(document.catalogJobs.last?.state, .completed, document.catalogJobs.last?.diagnostic ?? "")
        let status = try CatalogJSON.decode(CatalogTransferStatus.self, from: engine.catalogTransferStatus(planId: plan.planId))
        let receipt = try XCTUnwrap(status.verifiedDelivery(plan: plan.planId, job: job, role: legend.id,
            revision: engine.revision(), acceptedJobs: [], reviewedTransfer: plan.transfer))
        let source = try XCTUnwrap(engine.layerSource(layerId: receipt.layerId))
        let saved = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: source).snapshot
        XCTAssertEqual(saved.planId, plan.planId)
        XCTAssertEqual(saved.release, plan.release)
        XCTAssertEqual(saved.credential, .none)
        XCTAssertEqual(saved.completeness, .complete)
        XCTAssertEqual(saved.resolvedAssets.map(\.location),
            ["http://127.0.0.1:\(port)/v200/2021/map/ESA_WorldCover_10m_2021_v200_N39W108_Map.tif"])
        try await journey.wait("WorldCover in layer list") { document.state.layers.contains { $0.id == receipt.layerId } }
        let window = try XCTUnwrap(controller.window)
        try await journey.wait("WorldCover delivery window") { window.isVisible && window.attachedSheet == nil }
        window.displayIfNeeded()
        try journey.capture(window, "catalog-worldcover-add-delivery")
        return receipt.layerId
    }

    @MainActor
    private func exportPage(_ document: MapDocument, journey: Journey, route: String, longitude: Double) async throws {
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 960))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        controller.showLayout()
        let model = try XCTUnwrap(controller.layoutWorkspace?.model)
        let page = try XCTUnwrap(model.addPage(LayoutPageSpec(name: "Synthetic WorldCover", sizePt: [612, 348])))
        // The frame is centred on the chip. The engine builds both the legend and the printed credit.
        let frame = try document.engine.artAddFrame(pageId: page.id,
            specJson: #"{"at_pt":[24,24],"size_pt":[260,260],"center":[\#(longitude),40],"scale_denominator":1300}"#)
        let id = try JSONDecoder().decode(LayoutArtItem.self, from: Data(frame.utf8)).id
        _ = try document.engine.pageLegendAdd(pageId: page.id,
            specJson: #"{"at_pt":[308,28],"frame":"\#(id)","heading":"Synthetic WorldCover 2021 v200","font":{"family":"Helvetica","size_pt":12}}"#)
        _ = try document.engine.pageAttributionAdd(pageId: page.id,
            specJson: #"{"at_pt":[24,320],"font":{"family":"Helvetica","size_pt":8}}"#)
        document.changed()
        try await journey.wait("WorldCover layout ready") { controller.canExportPages && window.attachedSheet == nil }
        try await journey.openFileExport(.pages, in: window)
        try await journey.wait("WorldCover page export") { window.attachedSheet?.isVisible == true }
        let sheet = try XCTUnwrap(window.attachedSheet)
        let host = try XCTUnwrap(sheet.contentViewController as? NSHostingController<PageExportSheet>)
        let runner = host.rootView.runner
        defer { runner.done() }
        // Check the SVG's printed text in the collector and publish only the rendered PNG.
        for format in [PageExportFormat.svg, .png] {
            runner.choices.format = format
            runner.choices.dpi = 144
            try await journey.wait("WorldCover preflight") {
                !runner.review.loading && (runner.review.key == runner.review.current(runner.choices) || runner.review.error != nil)
            }
            let admission = try XCTUnwrap(runner.destinationAdmission,
                runner.review.error ?? runner.review.report?.gate ?? "Page export unavailable")
            let url = journey.root.appending(path: "catalog-worldcover-\(route)-page." + format.fileExtension)
            await runner.destinationChosen(url, admission: admission)
            try await journey.wait("Export WorldCover page") { !runner.isRunning }
            guard case .finished(let files, _) = runner.phase, files.contains(url) else {
                return XCTFail("WorldCover export failed \(runner.phase)")
            }
            if format == .svg { runner.exportAgain(); continue }
            let data = try Data(contentsOf: url)
            try checkMap(data)
            try data.write(to: journey.evidence.appending(path: url.lastPathComponent), options: .withoutOverwriting)
        }
        try await Task.sleep(for: .milliseconds(350))
        try journey.capture(sheet, "catalog-worldcover-\(route)")
    }

    @MainActor
    private func checkMap(_ data: Data) throws {
        let image = try XCTUnwrap(NSBitmapImageRep(data: data))
        guard image.pixelsWide == 1224, image.pixelsHigh == 696,
              image.bitsPerSample == 8, image.colorSpace.colorSpaceModel == .rgb,
              image.samplesPerPixel == (image.hasAlpha ? 4 : 3) else {
            return XCTFail("Expected a 1224 × 696, 8-bit RGB or RGBA page")
        }
        // The PNG is untagged. Converting via NSColor applies the runner's display
        // profile, so compare the exported class samples directly.
        var samples = [Int](repeating: 0, count: image.samplesPerPixel)
        let alphaFirst = image.hasAlpha && image.bitmapFormat.contains(.alphaFirst)
        // Inside each quadrant of the map, well away from the legend and frame edges.
        for (x, y, rgb) in [(230, 230, 0x006400), (386, 230, 0xffff4c),
                            (230, 386, 0xfa0000), (386, 386, 0x0064c8)] {
            image.getPixel(&samples, atX: x, y: y)
            var expected = [rgb >> 16, (rgb >> 8) & 255, rgb & 255]
            if image.hasAlpha { expected.insert(255, at: alphaFirst ? 0 : 3) }
            XCTAssertEqual(samples, expected, "Exported class at (\(x), \(y))")
        }
    }
}

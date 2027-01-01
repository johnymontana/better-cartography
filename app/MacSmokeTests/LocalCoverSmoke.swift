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

    // Report each pilot separately. A failed provider should leave the
    // independent imports and their offline export checks runnable.
    @MainActor
    func testRegionalQuebecBasin() async throws {
        try await reviewRegionalVector(journey: smokeJourney(), term: "hydrographie Québec", id: "qc.bassins",
            credit: "Ville de Québec", filter: "NOM = 'Étang du Moulin' AND NIVEAU = 2")
    }

    @MainActor
    func testRegionalSwissTerrain() async throws {
        try await reviewSwissSurvey(journey: smokeJourney())
    }

    @MainActor
    func testRegionalLinzRiver() async throws {
        try await reviewRegionalVector(journey: smokeJourney(), term: "awa", id: "linz.rivers-50327",
            credit: "Adapted to WGS84 GeoJSON.", filter: "t50_fid = 1")
    }

    @MainActor
    func testRegionalAustralianShoreline() async throws {
        try await reviewRegionalVector(journey: smokeJourney(), term: "Australian shorelines", id: "dea.shorelines",
            credit: "Geoscience Australia, doi:10.26186/116268",
            filter: #""year" = 1999 AND certainty = 'unstable data' AND tide_datum = '0.0 m AMSL'"#)
    }

    @MainActor
    func testRegionalAfricaObservations() async throws {
        try await reviewRegionalGrid(.africa, journey: smokeJourney())
    }

    @MainActor
    func testRegionalBrasilCover() async throws {
        try await reviewRegionalGrid(.brasil, journey: smokeJourney())
    }

    private enum RegionalGrid: String, CaseIterable {
        case brasil = "mapbiomas.cover-11"
        case africa = "deafrica.clear-2023"

        var file: String { self == .brasil ? "synthetic-mapbiomas.tif" : "synthetic-deafrica.tif" }
        var search: String { self == .brasil ? "Cobertura" : "eau Afrique" }
    }

    @MainActor
    private func saveRegionalGrid(_ grid: RegionalGrid, file: URL, package: URL) async throws
        -> (String, CatalogRegionSource, CatalogCoverReview.Edition) {
        let engine = Engine()
        _ = try engine.setCrs(crs: "EPSG:4326")
        let revision = engine.revision()
        let item = try CatalogRegionSource.lookup(grid.search, in: engine)
        XCTAssertEqual(item.datasetId, grid.rawValue)
        XCTAssertEqual(item.publisher, grid == .brasil ? "MapBiomas Brasil" : "Digital Earth Africa")
        let json = try engine.catalogLandCover(datasetId: item.datasetId, compareWith: nil)
        let legend = try CatalogJSON.decode(CatalogCoverReview.self, from: json).legend
        XCTAssertEqual(legend.id, item.datasetId)
        XCTAssertEqual(legend.method, item.edition)
        XCTAssertEqual(legend.credit, item.credit)
        XCTAssertEqual(item.terms, "CC BY 4.0")

        // The exact same local bytes must fail against the other distribution.
        let other: RegionalGrid = grid == .brasil ? .africa : .brasil
        XCTAssertThrowsError(try engine.prepareCoverChip(datasetId: other.rawValue, path: file.path, control: .init())) {
            let reason = tableErrorMessage($0)
            XCTAssertTrue(reason.contains(other == .africa ? "EPSG:6933 Int16 count_clear" : "one raw unsigned band"), reason)
        }
        let owner = engine.documentLifecycleControl()
        let chip = try await Task.detached {
            try engine.prepareCoverChip(datasetId: item.datasetId, path: file.path, control: .init())
        }.value
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertTrue(engine.listLayers().isEmpty)
        let layer: String
        do {
            let edit = try owner.beginNativeEdit()
            defer { edit.finish() }
            // Regional rights come from the reviewed edition, not the local confirmation switch.
            layer = try engine.commitCoverChipNative(admission: edit, chip: chip, confirmPrintTerms: false)
        }
        XCTAssertEqual(engine.listLayers().map(\.id), [layer])
        try engine.savePackage(path: package.path)
        try FileManager.default.removeItem(at: file)
        return (layer, item, legend)
    }

    @MainActor
    private func reviewRegionalGrid(_ grid: RegionalGrid, journey: Journey) async throws {
        let failures = testRun?.failureCount
        let root = journey.root
        try journey.log("Reviewing synthetic \(grid.rawValue)")
        let package = root.appending(path: "\(grid.rawValue).bcarto", directoryHint: .isDirectory)
        let (layer, item, legend) = try await saveRegionalGrid(grid, file: root.appending(path: grid.file), package: package)
        let engine = Engine()
        try engine.openPackage(path: package.path)
        XCTAssertEqual(engine.listLayers().map(\.id), [layer])
        let source = try XCTUnwrap(engine.layerSource(layerId: layer))
        XCTAssertFalse(source.contains(grid.file))
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: source)
        let snapshot = report.snapshot
        XCTAssertEqual(snapshot.datasetId, grid.rawValue)
        XCTAssertEqual(snapshot.release.id, item.edition)
        XCTAssertEqual(snapshot.requestedDetail, item.delivery)
        XCTAssertEqual(snapshot.requestedArea.sourceCrs, grid == .brasil ? "EPSG:4326" : "EPSG:6933")
        XCTAssertEqual(snapshot.licence.name, item.terms)
        XCTAssertEqual(report.attributionText, item.credit)
        XCTAssertEqual(report.rights?.printing, .conditional)
        let bounds = try XCTUnwrap(snapshot.deliveredArea)
        XCTAssertEqual(bounds, snapshot.requestedArea.bounds)
        XCTAssertTrue(bounds.west >= item.bounds.west && bounds.east <= item.bounds.east
                      && bounds.south >= item.bounds.south && bounds.north <= item.bounds.north)

        let info = try await Task.detached { try engine.layerRasterInfo(layerId: layer) }.value
        XCTAssertEqual([info.width, info.height], [2, 2])
        XCTAssertEqual(info.bands, 1)
        XCTAssertEqual(info.bandType, "UInt16")
        let style = try engine.rasterStyle(layerId: layer)
        XCTAssertEqual(style.resampling, .nearest)
        XCTAssertTrue(style.nodataTransparent)
        guard case let .singleBand(1, .stops(stops), _, _, interpolate) = style.bands else {
            return XCTFail("Missing single-band stops for \(grid.rawValue)")
        }
        XCTAssertEqual(interpolate, grid == .africa)
        XCTAssertEqual(stops.map(\.value), legend.classes.map { Double($0.id) })
        let colors = stops.map { stop -> UInt32 in
            let color = stop.color
            return UInt32(color.r) << 16 | UInt32(color.g) << 8 | UInt32(color.b)
        }
        XCTAssertEqual(colors, legend.classes.map(\.rgb))
        if grid == .brasil {
            XCTAssertEqual(item.edition, "Coleção 11 · 2024")
            XCTAssertEqual(legend.classes.first { $0.id == 3 }?.rgb, 0x1f8d49)
            XCTAssertEqual(legend.classes.first { $0.id == 33 }?.rgb, 0x2532e4)
        } else {
            XCTAssertEqual(item.edition, "WOfS annual summary · 2023")
            XCTAssertEqual(legend.classes.map(\.id), [0, 1, 50])
            XCTAssertEqual(legend.classes.first?.name, "No clear observations")
            XCTAssertTrue(snapshot.transformations.contains("Preserved 3 raw cells including 1 zero values. 1 NoData cells."))
        }
        try await exportRegionalGrid(engine, item: item, bounds: bounds, url: root.appending(path: "\(grid.rawValue).svg"))
        if failures == testRun?.failureCount {
            try journey.log("Reopened \(grid.rawValue) without its source, refused uncredited printing and exported its credited SVG.")
        }
    }

    @MainActor
    private func exportRegionalGrid(_ engine: Engine, item: CatalogRegionSource,
                                    bounds: CatalogGeographicBounds, url: URL) async throws {
        let page = try engine.pageAdd(specJson: #"{"size_pt":[960,1008]}"#)
        let pageID = try JSONDecoder().decode(LayoutPageSummary.self, from: Data(page.utf8)).id
        let frame = try engine.artAddFrame(pageId: pageID, specJson: #"{"at_pt":[24,24],"size_pt":[260,260]}"#)
        let frameID = try JSONDecoder().decode(LayoutArtItem.self, from: Data(frame.utf8)).id
        let fit = [bounds.west, bounds.south, bounds.east, bounds.north]
        _ = try engine.artFrameSet(artId: frameID, patchJson: #"{"fit_extent":\#(fit)}"#)
        _ = try engine.pageLegendAdd(pageId: pageID,
            specJson: #"{"at_pt":[308,28],"frame":"\#(frameID)","font":{"family":"Helvetica","size_pt":10}}"#)
        let labels = item.datasetId == RegionalGrid.brasil.rawValue
            ? ["3 · Formação Florestal", "33 · Rio, Lago e Oceano"] : ["Water Observations from Space · count_clear"]
        try await checkRegionalSVG(engine, page: pageID, id: item.datasetId, credit: item.credit, labels: labels, url: url)
    }

    /// Each pilot must fail preflight before attribution, then draw its
    /// own map content and the exact installed credit on the exported page.
    @MainActor
    func checkRegionalSVG(_ engine: Engine, page: String, id: String, credit: String,
                          labels: [String] = [], url: URL) async throws {
        XCTAssertThrowsError(try engine.preparePageExport(pageId: page, svg: true, dpi: 72,
                                                         includeBleed: false, svgUnit: .pt)) {
            let message = tableErrorMessage($0)
            XCTAssertTrue(message.contains(id) && message.contains("printing is conditional")
                          && message.contains("visible attribution block"), message)
        }
        _ = try engine.pageAttributionAdd(pageId: page,
            specJson: #"{"at_pt":[24,970],"font":{"family":"Helvetica","size_pt":8}}"#)
        let svg = try await Task.detached {
            let job = try engine.preparePageExport(pageId: page, svg: true, dpi: 72, includeBleed: false, svgUnit: .pt)
            _ = try job.run(path: url.path, listener: nil)
            return try String(contentsOf: url, encoding: .utf8)
        }.value
        let xml = try XMLDocument(xmlString: svg, options: [])
        let art = "//*[not(ancestor-or-self::*[local-name()='defs' or local-name()='clipPath' or local-name()='mask'"
            + " or local-name()='pattern' or @display='none' or @visibility='hidden' or @opacity='0'])]"
        let printed = Set(try xml.nodes(forXPath: art + "[local-name()='text']").compactMap(\.stringValue))
        for label in labels + [credit] {
            XCTAssertTrue(printed.contains(label), "Missing \(id) text: \(label)")
        }
        let mark: String
        switch id {
        case "qc.bassins", "dea.shorelines", "linz.rivers-50327":
            let paint = id == "qc.bassins" ? "@fill!='none'" : "@stroke!='none'"
            mark = "local-name()='path' and @data-id and contains(@d, 'L') and \(paint)"
        default:
            mark = "local-name()='image' and @*[starts-with(., 'data:image/png;base64,iVBORw0KGgo')]"
        }
        let marks = try xml.nodes(forXPath: art + "[\(mark)]")
        XCTAssertFalse(marks.isEmpty, "Missing printed map content for \(id)")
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

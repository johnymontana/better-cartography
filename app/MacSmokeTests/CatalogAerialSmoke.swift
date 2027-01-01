// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// Review both cached NAIP surveys without a payer, a download or a dependency
/// on the Tetons terrain and export journey.
final class CatalogAerialSmoke: XCTestCase {
    @MainActor
    func testReviewBoulderSeamInBothSurveys() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let journey = Journey(root: URL(fileURLWithPath: path, isDirectory: true))
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        let engine = document.engine
        _ = try engine.setCrs(crs: "EPSG:4326")
        try engine.setViewExtent(extent: .init(minX: -105.30, minY: 39.99, maxX: -105.28, maxY: 40.01))
        document.state.refresh(from: engine)
        let revision = engine.revision()
        document.makeWindowControllers()
        document.showWindows()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        let workspace = try XCTUnwrap(controller.catalogWorkspace)
        let catalog = workspace.model
        catalog.interpreter = nil
        // On activation render only the Boulder seam from the native-grid
        // mosaic tests. Both footprints intersect it in each survey.
        let seam = CatalogGeographicBounds(west: -105.29, south: 39.9965, east: -105.2895, north: 40.0035)
        catalog.chooseTypedBounds(seam)
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        window.setContentSize(NSSize(width: 1740, height: 1260))
        XCTAssertTrue(controller.showCatalog(query: "NAIP"))
        await catalog.settleInterpretation()
        catalog.browse(.aerial)
        await catalog.settle()
        XCTAssertEqual(Set(catalog.visibleHits.map(\.datasetId)), Set(CatalogAerialSurvey.editions))

        let host = workspace.center.view
        for (id, year, cm, name) in [(CatalogAerialSurvey.survey2021, 2021, 60, "catalog-naip-2021"),
                                     (CatalogAerialSurvey.survey2023, 2023, 30, "catalog-naip")] {
            // The source health control sits below the survey details. Wait
            // for the old control to leave before checking the mounted edition.
            catalog.select(nil)
            try await journey.wait("Dismiss previous survey", timeout: .seconds(15)) {
                !journey.hasHealthButton(in: host, window: window)
            }
            catalog.select(id)
            await catalog.settle()
            let survey = try CatalogAerialSurvey.read(engine, dataset: id)
            XCTAssertEqual(catalog.descriptor?.id, id)
            XCTAssertEqual(survey.datasetId, id)
            XCTAssertEqual(survey.year, year)
            XCTAssertEqual(survey.bands, ["red", "green", "blue", "nir"])
            XCTAssertEqual(survey.priority.count, 2)
            XCTAssertTrue(survey.priority.allSatisfy { $0.gsdCm == cm && $0.epsg == 26913 })
            let plan = try XCTUnwrap(catalog.plan, catalog.planError ?? "Missing NAIP plan")
            XCTAssertEqual(plan.datasetId, id)
            XCTAssertEqual(plan.area.bounds, seam)
            XCTAssertEqual(plan.estimates.tiles?.value, 2)
            let detail = try XCTUnwrap(plan.requestedDetail)
            let orderedTiles = survey.priority.map { "\($0.earthId) (\($0.date))" }.joined(separator: " then ")
            XCTAssertTrue(detail.contains("\(cm) cm native RGB + NIR · EPSG:26913 · \(orderedTiles)"))
            XCTAssertTrue(detail.contains("overlapping cells, 0 outside footprints"))
            XCTAssertTrue(plan.blockers.contains(.credentialMissing(providerProfile: "naip-aws")))
            XCTAssertFalse(catalog.canAdd)
            XCTAssertEqual(engine.revision(), revision)
            XCTAssertTrue(engine.jobList().isEmpty)

            workspace.preview.update(for: catalog.areaKind)
            await workspace.preview.settle()
            XCTAssertNotNil(workspace.preview.image, workspace.preview.error ?? "Missing Boulder coverage preview")
            try await journey.wait("Visible \(year) NAIP review and plan", timeout: .seconds(30)) {
                window.contentView?.layoutSubtreeIfNeeded()
                return controller.isCatalogVisible && host.visibleRect.width >= 840
                    && catalog.plan?.planId == plan.planId && !catalog.isPlanning
                    && journey.hasHealthButton(in: host, window: window)
            }
            try journey.capture(window, name)
        }
    }
}

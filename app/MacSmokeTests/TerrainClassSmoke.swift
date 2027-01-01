// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import XCTest
@testable import BetterCartography

extension Journey {
    func reviewClassPolygons() async throws {
        let document = MapDocument()
        defer { document.close() }
        let file = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-4269-1as.tif").standardized
        let intake = GuidedTerrainReview(document: document, file: file)
        await intake.inspect()?.value
        intake.processingCRS = "EPSG:26914"
        intake.resolution = "30"
        intake.confirmed = true
        await intake.prepare()?.value
        // AppKit can group all three edits in one event. Close each setup
        // edit explicitly so one Undo removes only the class polygons.
        try await nativeAsyncEdit(document) {
            let publication = try XCTUnwrap(intake.add(), intake.problem ?? "Could not add elevation")
            await publication.value
        }
        let source = try XCTUnwrap(document.state.selectedLayerID, intake.problem ?? "Missing elevation")
        let engine = document.engine
        try nativeEdit(document) {
            try engine.setViewExtent(extent: XCTUnwrap(engine.dataExtent()))
            document.registerEngineUndo(actionName: "Change View")
        }
        document.state.refresh(from: engine)
        let revision = engine.revision()
        let (chat, window, _) = try await prepareMapTool(document,
            goal: "Show which slopes face north and distinguish flat ground from missing elevation.", skill: "slope-aspect")
        let review = try XCTUnwrap(chat.classReview)
        let opened = await review.open(document: document, chat: chat)
        let model = try XCTUnwrap(opened, review.message ?? "Could not open class editor")
        XCTAssertTrue(model.draft.aspect)
        XCTAssertEqual(model.draft.boundaries, TerrainClassPlan.aspect.boundaries)
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        let workspace = try XCTUnwrap(controller.processingWorkspace)
        XCTAssertEqual(workspace.recipe, .classes)
        let initial = try XCTUnwrap(model.start())
        await initial.value
        XCTAssertTrue(model.canAdd, model.run.message ?? "No polygons")
        model.draft.boundaries += ", 350"
        XCTAssertFalse(model.canAdd)
        XCTAssertNotNil(model.problem)
        model.draft.boundaries = TerrainClassPlan.aspect.boundaries
        let task = try XCTUnwrap(model.start())
        await task.value
        let count = try XCTUnwrap(model.run.featureCount)
        XCTAssertGreaterThan(count, 0)
        XCTAssertEqual(engine.revision(), revision)
        workspace.onReview?()
        try await Task.sleep(for: .milliseconds(400))
        try capture(window, "aspect-classes")
        try nativeEdit(document) { XCTAssertTrue(model.add()) }
        let output = try XCTUnwrap(review.output)
        XCTAssertEqual(engine.revision(), revision + 1)
        try await wait("Check aspect key") { !review.checking }
        XCTAssertTrue(review.message?.contains("9 distinct swatches") == true, review.message ?? "")
        let lineage = try XCTUnwrap(engine.terrainVectorLineage(layerId: output))
        XCTAssertEqual(lineage.sourceLayerId, source)
        XCTAssertEqual(lineage.featureCount, count)
        workspace.onClose?()
        controller.showInspector(tab: .assistant)
        try await Task.sleep(for: .milliseconds(400))
        try capture(window, "aspect-key")
        document.undoManager?.undo()
        try await wait("Undo class polygons") { engine.revision() == revision + 2 }
        XCTAssertEqual(engine.listLayers().map(\.id), [source])
    }
}

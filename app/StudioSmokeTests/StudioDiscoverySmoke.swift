// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioDiscovery() async throws {
        let sample = try await StudioSample.open()
        let document = sample.document
        defer { document.close() }
        let host = sample.controller
        let workspace = try XCTUnwrap(host.catalogWorkspace)
        let model = workspace.model
        let basket = workspace.compare
        let revision = document.engine.revision()
        let existing = Set(document.engine.jobList().filter { $0.operationId?.hasPrefix("catalog.") == true }.map(\.id))
        try await sample.resize(1440, 860)
        host.showCatalog()
        await model.settle()
        model.submitQuery("Tetons")
        await model.settleInterpretation()
        await model.settle()
        let source = try XCTUnwrap(model.visibleHits.first(where: { $0.datasetId.contains("tetons") }))
        model.select(source.datasetId)
        await model.settle()
        XCTAssertTrue(basket.add(source.datasetId, source: model.descriptor))
        // Resizing the real map can rebuild relief. Wait for that work
        // and the separate offscreen render, including on a busy CI worker.
        let deadline = ContinuousClock.now.advanced(by: .seconds(120))
        while workspace.preview.image == nil && workspace.preview.error == nil && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(200))
        }
        XCTAssertNotNil(workspace.preview.image, workspace.preview.error
                        ?? "No image after \(workspace.preview.renderCount) renders")
        try await sample.settle()
        try await sample.capture("catalog")
        model.browse(.elevation)
        await model.settle()
        let other = try XCTUnwrap(model.visibleHits.first { $0.datasetId == "copernicus.glo-30" })
        model.select(other.datasetId)
        await model.settle()
        XCTAssertTrue(basket.add(other.datasetId, source: model.descriptor))
        basket.compare(area: model.areaKind)
        await basket.settle()
        try await sample.settle()
        XCTAssertEqual(basket.comparison?.entries.map(\.datasetId), basket.selection)
        let sheet = try XCTUnwrap(sample.window.attachedSheet)
        try await sample.settle()
        let image = try await StudioWindowCapture.capture(sheet)
        try XCTUnwrap(image.representation(using: .png, properties: [:])).write(
            to: sample.output.appending(path: "studio-comparison.png"), options: .withoutOverwriting)
        basket.isPresented = false
        try await sample.settle()
        model.chooseCurrentView()
        model.layerName = "Tetons terrain"
        await model.settle()
        let plan = try XCTUnwrap(model.planJSON)
        let selected = model.selectedDatasetId
        let area = model.areaKind
        model.query = "Tetons"
        try await sample.resize(800, 500)
        try await sample.settle()
        if host.overlay != nil { host.cancelOperation(nil) }
        try await sample.settle()
        try await sample.capture("catalog-compact")
        host.toggleCatalog(nil)
        try await sample.settle()
        XCTAssertFalse(host.isCatalogVisible)
        XCTAssertEqual(document.state.selectedLayerID, sample.rivers)
        host.showCatalog()
        await model.settle()
        XCTAssertEqual(model.selectedDatasetId, selected)
        XCTAssertEqual(model.query, "Tetons")
        XCTAssertEqual(model.areaKind, area)
        XCTAssertEqual(model.layerName, "Tetons terrain")
        XCTAssertEqual(model.planJSON, plan)
        XCTAssertEqual(basket.selection, [source.datasetId, other.datasetId])
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertEqual(Set(document.engine.jobList().filter { $0.operationId?.hasPrefix("catalog.") == true }.map(\.id)), existing)
    }
}

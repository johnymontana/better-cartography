// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioProducts() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        let host = sample.controller
        let w = try XCTUnwrap(host.catalogWorkspace)
        let revision = doc.engine.revision()
        let jobs = doc.engine.jobList().filter { $0.operationId?.hasPrefix("catalog.") == true }.map(\.id)
        try await sample.resize(1440, 860)
        host.showCatalog()
        await w.model.settle()
        await w.recipes.settle()
        await w.recipes.inventory.settle()
        try await sample.settle()
        let plan = try XCTUnwrap(w.recipes.plan)
        XCTAssertEqual(plan.roles.count, 5)
        w.recipes.reviewing = true
        try await sample.settle()
        let sheet = try XCTUnwrap(sample.window.attachedSheet)
        try await sample.settle()
        let image = try await StudioWindowCapture.capture(sheet)
        try XCTUnwrap(image.representation(using: .png, properties: [:])).write(
            to: sample.output.appending(path: "studio-basemap.png"), options: .withoutOverwriting)
        w.recipes.keepCompleted = true
        await w.recipes.settle()
        XCTAssertNotEqual(w.recipes.plan?.recipePlanId, plan.recipePlanId)
        w.recipes.reviewing = false
        try await sample.settle()
        let stac = "stac.sentinel-2-l2a-01fccd95"
        w.model.select(stac)
        await w.model.settle()
        w.model.setMaxCloud(10)
        w.model.layerName = "September"
        await w.model.settle()
        w.model.select("copernicus.glo-30")
        await w.model.settle()
        w.model.select(stac)
        await w.model.settle()
        XCTAssertEqual(w.model.imagery.maxCloud, 10)
        XCTAssertEqual(w.model.layerName, "September")
        let deadline = ContinuousClock.now.advanced(by: .seconds(120))
        while w.preview.image == nil && w.preview.error == nil && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(200))
        }
        try await sample.settle()
        try await sample.capture("imagery")
        w.model.chooseCurrentView()
        await w.model.settle()
        XCTAssertEqual(w.model.imagery.maxCloud, 10)
        XCTAssertEqual(doc.engine.revision(), revision)
        XCTAssertEqual(doc.engine.jobList().filter { $0.operationId?.hasPrefix("catalog.") == true }.map(\.id), jobs)
    }
}

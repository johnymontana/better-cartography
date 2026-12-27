// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import XCTest
@testable import BetterCartography

final class ProfileSmokeTests: XCTestCase {
    @MainActor func testSegmentedProfile() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        let route = try host.file("ridge-profile.geojson", #"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"ridge"},
         "geometry":{"type":"MultiLineString","coordinates":[[[10.015,50.075],[10.035,50.075]],
         [[10.045,50.075],[10.065,50.075]]]}}]}
        """#)
        let source = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let raster = host.journey.root.appendingPathComponent("ridge-profile.tif")
        try FileManager.default.copyItem(at: source, to: raster)
        try host.add(route, name: "Ridge trail")
        try host.add(raster, name: "Ridge elevations", raster: true)
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "route-review-\(UUID().uuidString)"))
        let layout = LayoutWorkspaceModel(document: host.document, defaults: defaults)
        let page = try XCTUnwrap(host.edit { layout.addPage(.a4, landscape: false) })
        let model = RouteProfileModel(layout: layout, pageID: page.id)
        model.request.source.keyColumn = "code"
        model.request.source.key = "ridge"
        model.request.chart.title = "Ridge trail"
        model.request.chart.showTotals = true
        let presenter = try XCTUnwrap(host.window.contentViewController)
        let review = NSHostingController(rootView: RouteProfileSheet(model: model))
        review.sizingOptions = .preferredContentSize
        presenter.presentAsSheet(review)
        _ = try await host.sheet()
        let revision = host.document.engine.revision()
        await model.preview()
        let sample = try XCTUnwrap(model.review, model.errorMessage ?? "No profile")
        XCTAssertEqual(sample.report.metrics.segments, 2)
        XCTAssertGreaterThan(sample.report.metrics.lengthM, 2800)
        XCTAssertLessThan(sample.report.metrics.lengthM, 2900)
        XCTAssertEqual(sample.positions.first?.elevationM, 101)
        XCTAssertEqual(host.document.engine.revision(), revision)
        try await host.capture("453-profile")
        let inserted = host.edit { model.apply() }
        XCTAssertTrue(inserted, model.errorMessage ?? "Profile admission failed")
        try await host.closeSheet()
        let group = try XCTUnwrap(layout.selection.items.first)
        XCTAssertEqual(group.kind, .group)
        let status = try host.document.engine.describeRouteProfile(artId: group.id)
        let saved = try CatalogJSON.decode(RouteProfileModel.Saved.self, from: status)
        XCTAssertEqual(saved.metrics.lengthM, sample.report.metrics.lengthM)
        XCTAssertEqual(host.undo.undoActionName, "Add Route Profile")
        host.undo.undo()
        XCTAssertThrowsError(try host.document.engine.describeRouteProfile(artId: group.id))
        host.undo.redo()
        XCTAssertNoThrow(try host.document.engine.describeRouteProfile(artId: group.id))
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioSpecialist() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        defer { doc.close() }
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: "", output: output)
        try await ui.resize(1340, 850)
        let m = try XCTUnwrap(host.layoutWorkspace?.model)
        let dem = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let route = output.appending(path: "Route.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"Lookout","gpx_id":"trk:1"},
        "geometry":{"type":"LineString","coordinates":[[10.015,50.075],[10.065,50.075]]}}]}
        """#.utf8).write(to: route)
        XCTAssertTrue(doc.performEngineEdit("Route", changesSchema: true) { engine in
            _ = try engine.importVector(path: route.path, name: "High Route")
            return true
        })
        XCTAssertTrue(doc.performEngineEdit("Elevation", changesSchema: true) { engine in
            _ = try engine.importRaster(path: dem.path, name: "Elevation")
            return true
        })
        let layer = try XCTUnwrap(doc.engine.listLayers().first { $0.name == "High Route" })
        doc.state.selectedLayerIDs = [layer.id]
        host.showLayout()
        let page = try XCTUnwrap(m.addPage(.a4, landscape: true))
        m.fitPage()
        m.unit = .points
        _ = try doc.engine.zoomToAll()
        let first = try XCTUnwrap(m.addMapFrame())
        let second = try XCTUnwrap(m.addMapFrame())
        let centre = [1_117_647.688, 6_459_274.665]
        for (id, x) in [(first, 36.0), (second, 441.0)] {
            XCTAssertTrue(m.setFrameBox(id, .init(origin: [x, 348], size: [364, 216]), actionName: "Position"))
            XCTAssertTrue(m.setFrame(id, .init(center: centre, scaleDenominator: 60_000, clip: true), actionName: "Set extent"))
        }
        m.setSelection([second])
        try await ui.settle()
        try doc.engine.savePackage(path: output.appending(path: "Lookout.bcarto").path)
        let original = try doc.engine.artFrameGet(artId: first)
        let freeze = try FreezeArtworkModel(layer: layer, layout: m)
        XCTAssertEqual(freeze.options.frame, second)
        freeze.options.hideOriginal = true
        await freeze.prepare()
        XCTAssertTrue(freeze.canApply, freeze.errorMessage ?? "No freeze review")
        XCTAssertTrue(freeze.apply())
        XCTAssertEqual(try doc.engine.artFrameGet(artId: first), original)
        try await ui.settle()
        try await ui.capture("frozen")
        let profile = RouteProfileModel(layout: m, pageID: page.id)
        profile.request.source.keyColumn = "code"
        profile.request.source.key = "Lookout"
        profile.request.source.missingUnit = "metres"
        profile.request.chart.units = "imperial"
        await profile.preview()
        XCTAssertTrue(profile.canApply, profile.errorMessage ?? "Profile was not ready")
        XCTAssertTrue(profile.apply())
        try await ui.settle()
        try await ui.capture("profile")
        host.insertFireFinder(nil)
        try await ui.settle()
        let dialog = try XCTUnwrap(m.artworkDialog)
        let preview = try await FireFinderPreview.prepare(.init(left: "490", top: "30", width: "215"),
                                                         unit: .points, page: page)
        XCTAssertTrue(m.insertFireFinder(preview, dialog: dialog))
        m.artworkDialog = nil
        try await ui.settle()
        try await ui.capture("finder")
        try doc.engine.savePackage(path: output.appending(path: "Plates.bcarto").path)
    }
}

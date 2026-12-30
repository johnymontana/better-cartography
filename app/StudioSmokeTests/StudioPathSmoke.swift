// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioPaths() async throws {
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
        host.showLayout()
        let page = try XCTUnwrap(m.addPage(.a4, landscape: true))
        m.fitPage()
        m.unit = .points
        try await ui.settle()
        XCTAssertTrue(m.chooseTool(.pen))
        let g = try XCTUnwrap(m.pageGeometry)
        func click(_ x: Double, _ y: Double, to end: CGPoint? = nil) {
            m.canvasMouseDown(at: g.viewPoint(CGPoint(x: x, y: y)), shift: false)
            if let end { m.canvasMouseDragged(to: g.viewPoint(end), shift: false) }
            m.canvasMouseUp()
        }
        click(148, 380)
        click(310, 202, to: CGPoint(x: 394, y: 168))
        click(585, 250)
        click(630, 395)
        XCTAssertTrue(m.finishPen())
        XCTAssertTrue(m.chooseTool(.anchor))
        let route = try XCTUnwrap(m.anchorPath)
        m.selectNodes([route.nodes[1].id])
        XCTAssertTrue(m.commitNodeCoordinate("418", vertical: false, part: .outHandle))
        try await ui.settle()
        try await ui.capture("curve")
        XCTAssertTrue(m.toggleSubpathClosed())
        XCTAssertTrue(m.chooseTool(.select))
        let spec = ##"{"name":"Inlet","at_pt":[456,136],"size_pt":[218,184],"fill":"#2A817C"}"##
        var inlet = ""
        XCTAssertTrue(doc.performEngineEdit("Place inlet") { engine in
            let record = try engine.artAddRect(pageId: page.id, specJson: spec)
            inlet = try JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8)).id
            return true
        })
        try await ui.settle()
        m.selectItems([route.artID, inlet])
        try await ui.settle()
        try await ui.capture("combine")
        try doc.engine.savePackage(path: output.appending(path: "Trail.bcarto").path)
        XCTAssertTrue(m.groupSelection())
        try await ui.settle()
        try doc.engine.savePackage(path: output.appending(path: "Group.bcarto").path)
        let scope = try XCTUnwrap(m.pathScope)
        XCTAssertTrue(m.applyPathAction(.clip(route.artID), scope: scope))
        try await ui.settle()
        try await ui.capture("clipped")
        let release = try XCTUnwrap(m.pathScope)
        XCTAssertTrue(m.applyPathAction(.releaseClip, scope: release))
        let cleared = try XCTUnwrap(m.pathScope)
        XCTAssertTrue(m.applyPathAction(.mask(inlet, kind: "luminance", invert: true, clip: false), scope: cleared))
        try await ui.settle()
        try await ui.capture("mask")
    }
}

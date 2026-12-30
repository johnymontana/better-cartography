// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioPrecision() async throws {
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
        let colors = ["#386B76", "#78AC9A", "#C99A5A"]
        var ids: [String] = []
        for (i, name) in ["Water", "Forest", "Dunes"].enumerated() {
            let spec: [String: Any] = [
                "name": name, "fill": colors[i], "at_pt": [[110, 172], [302, 195], [614, 166]][i], "size_pt": [120, 160]
            ]
            let json = String(decoding: try JSONSerialization.data(withJSONObject: spec), as: UTF8.self)
            XCTAssertTrue(doc.performEngineEdit("Place swatch") { engine in
                let record = try engine.artAddRect(pageId: page.id, specJson: json)
                let item = try JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8))
                ids.append(item.id)
                return true
            })
        }
        try await ui.settle()
        m.selectItems(ids)
        try await ui.settle()
        try await ui.capture("selection")
        try doc.engine.savePackage(path: output.appending(path: "Key.bcarto").path)
        func apply(_ distribute: Bool, _ edge: String) throws {
            m.presentArtworkDialog(forSelection: true)
            let dialog = try XCTUnwrap(m.artworkDialog)
            XCTAssertEqual(dialog.bounds, m.selectedArtworkScope?.bounds)
            XCTAssertTrue(m.placeArtwork(dialog, edge: edge, relativeTo: "selection", distribute: distribute))
            m.artworkDialog = nil
        }
        try apply(false, "top")
        try apply(true, "left")
        XCTAssertEqual(m.selection.items.map { $0.bounds.minX }, [110, 362, 614])
        XCTAssertEqual(m.selection.items.map { $0.bounds.minY }, [166, 166, 166])
        XCTAssertTrue(m.groupSelection())
        let group = try XCTUnwrap(m.selection.items.first)
        XCTAssertTrue(m.rename(group, to: "Land cover"))
        m.isolate(group.id)
        m.selectItems([ids[0], ids[1]])
        try await ui.settle()
        try await ui.capture("isolated")
        try doc.engine.savePackage(path: output.appending(path: "Nested.bcarto").path)
        m.selectItems([ids[0]])
        let revision = doc.engine.revision()
        let geometry = try XCTUnwrap(m.pageGeometry)
        m.snapping = true
        m.beginDrag(at: geometry.viewPoint(CGPoint(x: 170, y: 246)), extend: false)
        m.updateDrag(to: geometry.viewPoint(CGPoint(x: 300, y: 247)), constrained: false)
        XCTAssertNotNil(m.snapFeedback)
        XCTAssertNotNil(m.drag?.preview)
        XCTAssertEqual(m.selectedArtworkScope?.bounds, m.drag?.preview)
        try await ui.settle()
        try await ui.capture("smart-guide")
        XCTAssertTrue(m.cancelDrag())
        XCTAssertEqual(doc.engine.revision(), revision)
        XCTAssertNil(m.snapFeedback)
        XCTAssertEqual(m.selectedArtworkScope?.bounds, m.selection.bounds)
        XCTAssertTrue(host.switchStudio(to: .drawing))
        try await ui.resize(800, 500)
        if host.overlay != nil { host.dismissOverlay() }
        m.fitPage()
        try await ui.settle()
        try await ui.capture("precision-compact")
    }
}

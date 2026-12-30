// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioType() async throws {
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
        func add(_ spec: String) throws -> String {
            var id = ""
            XCTAssertTrue(doc.performEngineEdit("Add page type") { engine in
                let item = try engine.artAddText(pageId: page.id, specJson: spec)
                id = try JSONDecoder().decode(LayoutArtItem.self, from: Data(item.utf8)).id
                return true
            })
            return id
        }
        let title = try add(##"{"at_pt":[85,140],"name":"Map title","content":"Vallée des Lacs","font":{"family":"Georgia","size_pt":42},"fill":"#26534F"}"##)
        let body = try add(##"{"at_pt":[88,210],"name":"Field notes","content":"Le sentier du lac · 山の道 · Λίμνη\nFollow the valley east, past the upper cascade. The trail crosses the stream at the footbridge.","font":{"family":"Helvetica","size_pt":22},"frame":{"type":"area","w":334,"h":248,"inset":6},"fill":"#253842"}"##)
        try await ui.settle()
        m.selectItems([title])
        try await ui.settle()
        try await ui.capture("title")
        m.selectItems([body])
        try await ui.settle()
        try doc.engine.savePackage(path: output.appending(path: "Type.bcarto").path)
        func inspector() throws -> LayoutTypographyInspector {
            LayoutTypographyInspector(model: m, target: try XCTUnwrap(m.typographyTarget()), library: try XCTUnwrap(m.typeLibrary()))
        }
        XCTAssertTrue(try inspector().resizeBox("h", points: 65))
        try await ui.settle()
        XCTAssertTrue(try inspector().target.record.text.layout.overset)
        try await ui.capture("overset")
        try doc.engine.savePackage(path: output.appending(path: "Overset.bcarto").path)
        XCTAssertTrue(try inspector().fitBox())
        try await ui.settle()
        XCTAssertFalse(try inspector().target.record.text.layout.overset)
        try await ui.capture("fitted")
        let missing = try add(#"{"at_pt":[523,190],"name":"Missing face","content":"Haute vallée","font":{"family":"Studio Absent Family","size_pt":21}}"#)
        try await ui.settle()
        m.selectItems([missing])
        try await ui.settle()
        XCTAssertFalse(try inspector().target.record.text.selection.substitutions.isEmpty)
        try await ui.capture("substitution")
        try doc.engine.savePackage(path: output.appending(path: "Fonts.bcarto").path)
    }
}

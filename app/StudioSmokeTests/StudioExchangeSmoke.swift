// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioExchange() async throws {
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
        let source = ##"{"name":"Beacon","at_pt":[144,160],"size_pt":[114,104],"fill":"#326675"}"##
        var beacon = ""
        XCTAssertTrue(doc.performEngineEdit("Place Beacon") { engine in
            let json = try engine.artAddRect(pageId: page.id, specJson: source)
            beacon = try JSONDecoder().decode(LayoutArtItem.self, from: Data(json.utf8)).id
            return true
        })
        try await ui.settle()
        m.selectItems([beacon])
        let blank = try XCTUnwrap(m.artworkLibrary())
        XCTAssertTrue(m.applyLibraryEdit(["type": "new_symbol", "name": "Beacon", "art_ids": [beacon]], "New Symbol", snapshot: blank))
        let library = try XCTUnwrap(m.artworkLibrary())
        let definition = try XCTUnwrap(library.symbols.first)
        XCTAssertTrue(m.placeSymbol(library.drag(definition), on: page.id, at: CGPoint(x: 420, y: 160)))
        let second = try XCTUnwrap(m.selection.items.first)
        try await ui.settle()
        host.showSymbols(nil)
        try await ui.settle()
        try await ui.capture("symbols")
        try doc.engine.savePackage(path: output.appending(path: "Symbols.bcarto").path)
        let edit: [String: Any] = ["type": "override", "art_id": second.id, "overrides": ["fill": "#bb7b40"]]
        XCTAssertTrue(m.applyLibraryEdit(edit, "Override Symbol", snapshot: try XCTUnwrap(m.artworkLibrary())))
        let change: [String: Any] = ["type": "set_fill", "id": definition.id, "fill": "#426e56"]
        XCTAssertTrue(m.applyLibraryEdit(change, "Edit Definition", snapshot: try XCTUnwrap(m.artworkLibrary())))
        try await ui.settle()
        try await ui.capture("overrides")
        let input = """
        <svg xmlns="http://www.w3.org/2000/svg" width="3in" height="1in" viewBox="0 0 288 96">
          <defs><linearGradient id="sky"><stop stop-color="#426e56"/><stop offset="1" stop-color="#82a1bd"/></linearGradient></defs>
          <rect width="220" height="72" fill="url(#sky)"/>
          <text x="12" y="36" font-family="Helvetica">Bluewater</text>
          <image href="https://example.invalid/unresolved" width="20" height="16"/>
        </svg>
        """
        let url = output.appending(path: "Mixed.svg")
        try Data(input.utf8).write(to: url)
        let origin = try XCTUnwrap(m.gestureOrigin())
        var reviewed = false
        let task = try XCTUnwrap(m.importSVG(url, origin: origin) { report in
            XCTAssertEqual(report.externalRefs.count, 1)
            XCTAssertEqual(report.referenceSummary, "1 external reference left unresolved.")
            XCTAssertTrue(report.details.contains("external reference left unresolved"))
            reviewed = true
            return true
        })
        let imported = await task.value
        XCTAssertTrue(imported && reviewed)
        try await ui.settle()
        try await ui.capture("exchange")
        try doc.engine.savePackage(path: output.appending(path: "Exchange.bcarto").path)
    }
}

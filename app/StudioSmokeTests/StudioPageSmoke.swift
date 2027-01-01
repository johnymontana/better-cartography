// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioPages() async throws {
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
        try await ui.resize(1320, 854)
        let layout = try XCTUnwrap(host.layoutWorkspace?.model)
        let initial = doc.engine.revision()
        host.showLayout()
        try await ui.settle()
        XCTAssertTrue(layout.pages.isEmpty)
        XCTAssertTrue(host.switchStudio(to: .drawing))
        XCTAssertTrue(host.switchStudio(to: .workbench))
        XCTAssertEqual(doc.engine.revision(), initial)
        XCTAssertTrue(layout.pages.isEmpty)
        let first = try XCTUnwrap(layout.addPage(.a2, landscape: false))
        let mm = LayoutUnits.pointsPerMillimetre
        XCTAssertTrue(layout.apply(.margins(all: 12 * mm), to: first.id, actionName: "Margins"))
        XCTAssertTrue(layout.apply(.bleed(3 * mm), to: first.id, actionName: "Bleed"))
        let inset = try XCTUnwrap(layout.addPage(.letter, landscape: true))
        layout.select(first.id)
        try await ui.settle()
        try await ui.capture("page-setup")
        let revision = doc.engine.revision()
        layout.unit = .inches
        XCTAssertTrue(host.switchStudio(to: .drawing))
        host.toggleLayersSidebar(nil)
        try await ui.settle()
        XCTAssertEqual(host.studio.mode, .drawing)
        XCTAssertEqual(host.overlay, .layers)
        try await ui.capture("page-list")
        // Use the actual AppKit field editor. A partial name must survive
        // observation callbacks, panel dismissal and a width transition.
        layout.renamingPageID = first.id
        try await ui.settle()
        let editor = try XCTUnwrap(window.firstResponder as? NSTextView)
        let field = try XCTUnwrap(editor.delegate as? NSTextField)
        XCTAssertEqual(field.accessibilityLabel(), "Page name")
        editor.selectAll(nil)
        editor.insertText("S", replacementRange: editor.selectedRange())
        try await ui.settle()
        XCTAssertEqual(host.overlay, .layers)
        XCTAssertTrue(window.firstResponder === editor)
        editor.insertText("urvey", replacementRange: editor.selectedRange())
        host.dismissOverlay()
        try await ui.resize(800, 500)
        XCTAssertEqual(host.overlay, .layers)
        XCTAssertTrue(window.firstResponder === editor)
        XCTAssertEqual(editor.string, "Survey")
        XCTAssertEqual(doc.engine.revision(), revision)
        editor.doCommand(by: #selector(NSResponder.cancelOperation(_:)))
        try await ui.settle()
        XCTAssertEqual(layout.selectedPage?.name, first.name)
        XCTAssertEqual(doc.engine.revision(), revision)
        host.dismissOverlay()
        layout.focusPageCanvas?()
        let canvas = try XCTUnwrap(window.firstResponder)
        XCTAssertFalse(canvas === window)
        host.toggleInspector(nil)
        host.toggleInspector(nil)
        try await ui.settle()
        XCTAssertTrue(window.firstResponder === canvas)
        try await ui.resize(1320, 854)
        layout.zoom(in: true)
        layout.guidesVisible = false
        try await ui.settle()
        try await ui.capture("page-board")
        XCTAssertEqual(layout.selectedPage?.id, first.id)
        layout.fitPage()
        layout.guidesVisible = true
        XCTAssertTrue(host.switchStudio(to: .workbench))
        XCTAssertTrue(host.isLayoutVisible)
        XCTAssertEqual(doc.engine.revision(), revision)
        XCTAssertTrue(layout.movePage(layout.pageDrag(first.id), to: 1))
        XCTAssertEqual(layout.pages.map(\.id), [inset.id, first.id])
        try await ui.resize(800, 500)
        if host.overlay != nil { host.dismissOverlay() }
        try await ui.settle()
        try await ui.capture("page-compact")
        host.layoutPreferenceChanged(enabled: false)
        XCTAssertFalse(host.isLayoutVisible)
        XCTAssertEqual(layout.pages.count, 2)
        host.layoutPreferenceChanged(enabled: true)
        host.showLayout()
        XCTAssertEqual(layout.selectedPage?.id, first.id)
        let package = try fixtureDirectory(in: output).appending(path: "Atlas.bcarto")
        try doc.engine.savePackage(path: package.path)
        let other = MapDocument()
        defer { other.close() }
        try other.read(from: package, ofType: "com.bettercartography.bcarto.project")
        other.state.refresh(from: other.engine)
        let back = LayoutWorkspaceModel(document: other)
        back.isShown = true
        XCTAssertEqual(back.pages, layout.pages)
        XCTAssertEqual(back.selectedPage?.id, first.id)
        XCTAssertEqual(back.unit, .inches)
        XCTAssertEqual(back.selectedPage?.bleedPt, 3 * mm)
    }
}

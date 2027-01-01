// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func openRiversForAsk() async throws -> StudioSample {
        let screenshots = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let output = try fixtureDirectory(in: screenshots)
        let doc = MapDocument()
        addTeardownBlock { @MainActor in doc.close() }
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: "", output: screenshots)
        try await ui.resize(1340, 850)
        let waters = output.appending(path: "Water.geojson")
        try Data(#"""
        {"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[
        {"type":"Feature","properties":{"name":"West Fork"},"geometry":{"type":"LineString","coordinates":[[50,50],[250,165],[350,240],[478,201],[620,284],[816,460]]}}]}
        """#.utf8).write(to: waters)
        let lake = output.appending(path: "Basin.geojson")
        try Data(#"""
        {"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[
        {"type":"Feature","properties":{"name":"Basin"},"geometry":{"type":"Polygon","coordinates":[[[465,95],[546,102],[540,195],[410,224],[412,162],[465,95]]]}}]}
        """#.utf8).write(to: lake)
        XCTAssertTrue(doc.performEngineEdit("Import", changesSchema: true) { engine in
            _ = try engine.importVector(path: waters.path, name: "Rivers")
            _ = try engine.importVector(path: lake.path, name: "Lakes")
            _ = try engine.setCrs(crs: "EPSG:3857")
            try engine.setViewExtent(extent: ViewExtent(minX: -120, minY: -125, maxX: 970, maxY: 570))
            return true
        })
        let rivers = try XCTUnwrap(doc.state.layers.first { $0.name == "Rivers" })
        doc.state.selectedLayerIDs = [rivers.id]
        try doc.engine.savePackage(path: output.appending(path: "Rivers.bcarto").path)
        XCTAssertFalse(host.composerPresentation.isPresented)
        host.askAssistant(nil)
        try await ui.settle()
        XCTAssertEqual(host.composerPresentation.subject?.title, "Rivers")
        return ui
    }

    @MainActor
    func testStudioAsk() async throws {
        let ui = try await openRiversForAsk()
        let (doc, host, window, output) = (ui.document, ui.controller, ui.window, ui.output)
        let lakes = try XCTUnwrap(doc.state.layers.first { $0.name == "Lakes" })
        doc.chatModel.composer = "What is selected?"
        try await ui.settle()
        try await ui.capture("rivers")
        doc.state.selectedLayerIDs = [lakes.id]
        try await ui.settle()
        XCTAssertEqual(host.composerPresentation.subject?.matches(doc), false)
        try await ui.capture("changed")
        host.cancelOperation(nil)
        XCTAssertFalse(host.composerPresentation.isPresented)
        XCTAssertEqual(doc.chatModel.composer, "What is selected?")
        doc.chatModel.composer = ""
        let m = try XCTUnwrap(host.layoutWorkspace?.model)
        host.showLayout()
        let page = try XCTUnwrap(m.addPage(.a4, landscape: true))
        let frame = try XCTUnwrap(m.addMapFrame())
        XCTAssertTrue(m.setFrameBox(frame, .init(origin: [38, 90], size: [490, 344]), actionName: "Main"))
        XCTAssertTrue(m.setFrame(frame, .init(center: [400, 210], scaleDenominator: 6_000), actionName: "Scale"))
        let legend = try XCTUnwrap(m.addFurniture(.legend, to: m.furnitureTargets.first { $0.id == frame }))
        XCTAssertTrue(doc.performEngineEdit("Add title") { engine in
            _ = try engine.artAddText(pageId: page.id, specJson:
                ##"{"at_pt":[48,60],"name":"Title","content":"West Fork","font":{"family":"Georgia","size_pt":32},"fill":"#253842"}"##)
            return true
        })
        m.fitPage()
        try await ui.settle()
        m.selectItems([legend])
        try doc.engine.savePackage(path: output.appending(path: "Layout.bcarto").path)
        XCTAssertTrue(host.switchStudio(to: .drawing))
        try await ui.resize(800, 500)
        if host.overlay != nil { host.dismissOverlay() }
        host.askAssistant(nil)
        try await ui.settle()
        XCTAssertEqual(host.composerPresentation.subject?.targets, ["art:" + legend])
        XCTAssertTrue(host.composerPresentation.subject?.matches(doc) == true)
        try await ui.capture("legend-ask")
        host.cancelOperation(nil)
        XCTAssertEqual(m.selection.ids, [legend])
        XCTAssertFalse(host.composerPresentation.isPresented)
        let title = try XCTUnwrap(m.pageItems.first { $0.kind == .text })
        let point = try XCTUnwrap(m.pageGeometry).viewPoint(CGPoint(x: title.bounds.midX, y: title.bounds.midY))
        XCTAssertTrue(m.editText(at: point))
        try await ui.settle()
        let editor = try await ui.field("Page text")
        XCTAssertTrue(window.makeFirstResponder(editor))
        let range = NSRange(location: 0, length: 4)
        editor.setSelectedRange(range)
        try await ui.settle()
        host.askAssistant(nil)
        try await ui.settle()
        XCTAssertEqual(host.composerPresentation.subject?.payload.selectedTextRange?.end, 4)
        try await ui.capture("title-ask")
        host.cancelOperation(nil)
        XCTAssertTrue(window.firstResponder === editor)
        XCTAssertEqual(editor.selectedRange(), range)
        XCTAssertEqual(m.selection.ids, [title.id])
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioGeography() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        defer { doc.close() }
        let route = output.appending(path: "Pass.geojson")
        let raw = Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"route_id":"P-6","name":"Granite Pass"},"geometry":{"type":"LineString","coordinates":[[11,42],[12,43],[13,43]]}}]}"#.utf8)
        try raw.write(to: route)
        doc.importFile(at: route)
        let original = try XCTUnwrap(doc.state.layers.first?.id)
        doc.state.selectedLayerIDs = [original]
        try doc.engine.savePackage(path: output.appending(path: "Pass.bcarto").path)
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let controller = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.makeKeyAndOrderFront(nil)
        let sample = StudioSample(document: doc, window: window, controller: controller, rivers: original, output: output)
        try await sample.resize(1280, 840)
        XCTAssertTrue(controller.switchStudio(to: .drawing))
        try await sample.settle()
        let undo = try XCTUnwrap(doc.undoManager)
        while undo.groupingLevel > 0 { undo.endUndoGrouping() }
        undo.groupsByEvent = false
        defer { undo.groupsByEvent = true }
        func open() async throws -> GeographicEditModel {
            doc.showGeographicFeatures(nil)
            try await sample.settle()
            let sheet = try XCTUnwrap(window.attachedSheet)
            let panel = try XCTUnwrap(sheet.contentViewController as? NSHostingController<GeographicEditInspector>)
            let editor = panel.rootView.model
            for _ in 0..<40 where editor.request.isLoading { try await sample.settle() }
            XCTAssertFalse(editor.request.isLoading)
            return editor
        }
        func capture(_ name: String) async throws {
            try await sample.settle()
            let sheet = try XCTUnwrap(window.attachedSheet)
            XCTAssertTrue(sheet.screen?.visibleFrame.contains(sheet.frame) == true)
            let image = try await StudioWindowCapture.capture(sheet)
            let bytes = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try bytes.write(to: output.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
        }
        func commit(_ model: GeographicEditModel) async throws {
            undo.beginUndoGrouping()
            let ok = model.apply()
            undo.endUndoGrouping()
            XCTAssertTrue(ok, model.message ?? "No reviewed change")
            for _ in 0..<40 where model.request.isLoading { try await sample.settle() }
        }

        let board = try XCTUnwrap(controller.canvas?.board)
        controller.layoutPreferenceChanged(enabled: false)
        XCTAssertFalse(board.layoutAvailable)
        controller.layoutPreferenceChanged(enabled: true)
        XCTAssertTrue(board.layoutAvailable)
        let edit = try await open()
        XCTAssertTrue(edit.isFork)
        XCTAssertNotNil(edit.reviewBlock)
        edit.draft.key = "route_id"
        edit.draft.name = "Pass · Local"
        await edit.preview()?.value
        XCTAssertNotNil(edit.review)
        try await capture("geography-copy")
        try await commit(edit)
        XCTAssertNotEqual(edit.layerID, original)
        let first = try XCTUnwrap(edit.selected)
        let forkRevision = doc.engine.revision()
        XCTAssertTrue(edit.beginExtension())
        edit.draft.x = "15"
        edit.draft.y = "-"
        await edit.preview()?.value
        XCTAssertNil(edit.review)
        XCTAssertFalse(edit.apply())
        XCTAssertNotNil(edit.message)
        edit.draft.x = "13"
        edit.draft.y = "43"
        await edit.preview()?.value
        XCTAssertNil(edit.review)
        XCTAssertFalse(edit.apply())
        XCTAssertNotNil(edit.message)
        XCTAssertEqual(edit.draft.y, "43")
        XCTAssertEqual(doc.engine.revision(), forkRevision)
        try await capture("geography-invalid")
        edit.draft.x = "15"
        edit.draft.y = "44"
        await edit.preview()?.value
        XCTAssertNotNil(edit.review)
        try await capture("geography-extend")
        XCTAssertEqual(doc.engine.revision(), forkRevision)
        try await commit(edit)
        let second = try XCTUnwrap(edit.selected)
        XCTAssertEqual(second.id, first.id)
        XCTAssertEqual(second.attributes, first.attributes)
        XCTAssertEqual(second.geometry.vertices.count, 4)
        XCTAssertEqual(second.geometry.vertices.last?.position, .init(x: 15, y: 44))
        edit.cancel()
        try await sample.settle()
        XCTAssertNil(window.attachedSheet)
        undo.undo()
        try await sample.resize(800, 500)
        doc.state.selectedLayerIDs = [edit.layerID]
        XCTAssertTrue(controller.switchStudio(to: .workbench))
        if controller.overlay != .layers { controller.toggleLayersSidebar(nil) }
        XCTAssertEqual(controller.overlay, .layers)
        let command = NSMenuItem(title: "Geographic Features", action: #selector(MapDocument.showGeographicFeatures(_:)), keyEquivalent: "")
        XCTAssertTrue(doc.validateMenuItem(command))
        let compact = try await open()
        XCTAssertNil(controller.overlay)
        XCTAssertFalse(doc.validateMenuItem(command))
        XCTAssertEqual(compact.selected?.geometry, first.geometry)
        XCTAssertTrue(compact.beginExtension())
        compact.draft.x = "16"
        compact.draft.y = "45"
        await compact.preview()?.value
        XCTAssertNotNil(compact.review)
        try await capture("geography-compact")
        let revision = doc.engine.revision()
        compact.cancel()
        try await sample.settle()
        XCTAssertNil(window.attachedSheet)
        XCTAssertEqual(doc.engine.revision(), revision)
        XCTAssertEqual(try Data(contentsOf: route), raw)
    }
}

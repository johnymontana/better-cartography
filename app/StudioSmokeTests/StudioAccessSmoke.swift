// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioAccess() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = try await BundledSampleLoader.makeDocument()
        defer { doc.close() }
        let rivers = try XCTUnwrap(doc.state.layers.first { $0.name == "Rivers" })
        let relief = try XCTUnwrap(doc.state.layers.first { $0.kind == "terrain" })
        try doc.engine.setLayerVisibility(id: relief.id, visible: false)
        doc.changed()
        doc.state.selectedLayerIDs = [rivers.id]
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: rivers.id, output: output)
        let canvas = try XCTUnwrap(host.canvas)
        let editor = try XCTUnwrap(canvas.board.labels.editor)
        let map = try XCTUnwrap(canvas.view as? MapCanvasView)
        let revision = doc.engine.revision()
        func wait(_ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(75)
            while !ready(), ContinuousClock.now < deadline { try await ui.settle() }
            guard ready() else { throw CocoaError(.userCancelled) }
        }
        XCTAssertTrue(host.switchStudio(to: .drawing))
        canvas.board.choose(.labels)
        var previous: CanvasRegistration?
        for width: CGFloat in [800, 1100] {
            try await ui.resize(width, width == 800 ? 500 : 760)
            try await wait { editor.registration() != nil && !doc.engine.placedLabels().isEmpty }
            let frame = try XCTUnwrap(editor.registration())
            let labels = doc.engine.placedLabels()
            let reach = try XCTUnwrap(labels.first { $0.layerId == rivers.id })
            if let previous { XCTAssertFalse(editor.selectResult(reach, at: previous)) }
            previous = frame
            let name = try XCTUnwrap(labels.first { $0.text == "Moose" })
            XCTAssertTrue(editor.selectResult(reach, at: frame))
            XCTAssertEqual(doc.state.selectedLabel?.featureID, reach.featureId)
            XCTAssertTrue(editor.selectResult(name, at: frame))
            XCTAssertEqual(editor.panel.subject?.label, name)
            XCTAssertTrue(map.isAccessibilityElement())
            XCTAssertEqual(map.accessibilityRole(), .group)
            XCTAssertEqual(map.accessibilityLabel(), "Map canvas")
            editor.findLabel()
            try await wait { window.attachedSheet != nil }
            try await ui.settle()
            try await ui.capture("find-name-\(Int(width))")
            let alert = try XCTUnwrap(window.attachedSheet)
            window.endSheet(alert, returnCode: .alertSecondButtonReturn)
            try await wait { window.attachedSheet == nil && window.firstResponder === map }
            XCTAssertEqual(editor.panel.subject?.label, name)
            XCTAssertEqual(doc.engine.revision(), revision)
        }
    }
}

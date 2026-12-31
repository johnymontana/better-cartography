// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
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
            let appearance: NSAppearance.Name = width == 800 ? .accessibilityHighContrastDarkAqua : .aqua
            window.appearance = try XCTUnwrap(NSAppearance(named: appearance))
            try await ui.resize(width, width == 800 ? 500 : 760)
            try await ui.settle()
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
            func containsList(_ view: NSView) -> Bool {
                if view is NSHostingView<StudioLabelSearch> { return true }
                return view.subviews.contains { containsList($0) }
            }
            XCTAssertTrue(containsList(try XCTUnwrap(alert.contentView)))
            window.endSheet(alert, returnCode: .alertSecondButtonReturn)
            try await wait { window.attachedSheet == nil && window.firstResponder === map }
            // A contrast change may shift the drawable. Check the target
            // and its actual edit state independently of its screen quad.
            let restored = try XCTUnwrap(editor.panel.subject?.label)
            XCTAssertEqual(restored.layerId, name.layerId)
            XCTAssertEqual(restored.featureId, name.featureId)
            XCTAssertEqual(restored.rule, name.rule)
            XCTAssertEqual(restored.symbol, name.symbol)
            XCTAssertEqual(restored.rotationDeg, name.rotationDeg)
            XCTAssertEqual(restored.text, name.text)
            XCTAssertEqual(doc.engine.revision(), revision)
        }

        // An editor-local size and locale override leaves system preferences
        // alone. Long layer names must not force the list beyond its frame.
        let row = LabelSearchRow(index: 0, name: String(repeating: "Äußere Flussmündung ", count: 5),
                                 layer: String(repeating: "河川調査地区", count: 8), feature: 23001)
        let view = NSHostingView(rootView: StudioLabelSearch(rows: [row]) { _ in }
            .environment(\.locale, Locale(identifier: "de_DE")).dynamicTypeSize(.accessibility3))
        view.frame = CGRect(x: 0, y: 0, width: 364, height: 210)
        view.layoutSubtreeIfNeeded()
        XCTAssertLessThanOrEqual(view.fittingSize.width, 364)
        XCTAssertTrue(row.spokenTarget.hasSuffix("23001"))
        XCTAssertTrue(row.matches("河川調査地区"))
    }
}

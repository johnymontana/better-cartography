// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioFrameTests {
    @Test func contentsBreadcrumbFollowsOneFrameAndRejectsStaleScales() throws {
        let id = "StudioFrameTests." + UUID().uuidString
        let prefs = try #require(UserDefaults(suiteName: id))
        defer { prefs.removePersistentDomain(forName: id) }
        let doc = MapDocument()
        defer { doc.close() }
        let layout = LayoutWorkspaceModel(document: doc, defaults: prefs)
        layout.isShown = true
        layout.canvasSize = CGSize(width: 920, height: 1000)
        let undo = try #require(doc.undoManager)
        undo.groupsByEvent = false
        defer { undo.groupsByEvent = true }
        func step<T>(_ body: () -> T) -> T {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            return body()
        }
        func view() -> [Double] {
            let v = doc.engine.viewExtent()
            return [v.minX, v.minY, v.maxX, v.maxY]
        }
        let source = view()
        let page = try #require(step { layout.addPage(.a2, landscape: false) })
        let first = try #require(step { layout.addMapFrame() })
        let second = try #require(step { layout.addMapFrame() })
        let other = try #require(layout.frameRecord(second))
        layout.selectItems([first, second])
        #expect(layout.studioFramePath == nil)
        layout.selectItems([first])
        let moved = step {
            layout.setFrameBox(first, LayoutFrameBoxPatch(origin: [72, 100], size: [360, 240]),
                               actionName: "Move Map Frame")
        }
        #expect(moved)
        let original = try #require(layout.frameRecord(first))
        #expect(layout.studioFramePath?.titles == [page.name, original.name])
        #expect(layout.chooseTool(.rect))
        #expect(layout.toggleFrameContents())
        #expect(layout.tool == .select)
        #expect(layout.studioFramePath?.titles == [page.name, original.name, "Map Contents"])
        let geometry = try #require(layout.pageGeometry)
        layout.canvasMouseDown(at: geometry.viewPoint(CGPoint(x: 200, y: 200)), shift: false)
        layout.canvasMouseDragged(to: geometry.viewPoint(CGPoint(x: 230, y: 222)), shift: false)
        try #require(layout.activeFrameContents?.gesture != nil)
        #expect(layout.activeFrameContents?.readout?.contains(original.crs) == true)
        let revision = doc.engine.revision()
        #expect(!layout.commitContentsScale(first, text: "500000"))
        #expect(doc.engine.revision() == revision)
        step { layout.canvasMouseUp() }
        #expect(layout.pageItems.count == 2)
        let afterPan = doc.engine.revision()
        step { _ = layout.canvasDelete() }
        step { _ = layout.deleteSelection() }
        try #require(doc.engine.revision() == afterPan)
        layout.refreshFrameContents()
        #expect(!layout.commitContentsScale(first, text: "-"))
        let changed = step { layout.commitContentsScale(first, text: "1 : 250 000") }
        #expect(changed)
        let edited = try #require(layout.frameRecord(first))
        #expect(edited.center != original.center)
        #expect(edited.transform == original.transform)
        #expect(edited.scaleDenominator == 250_000)
        #expect(layout.activeFrameContents?.scaleDenominator == edited.scaleDenominator)
        #expect(layout.cancelFrameContents())
        #expect(layout.studioFramePath?.titles == [page.name, original.name])
        layout.selectItems([second])
        #expect(layout.canvasReturn())
        let before = doc.engine.revision()
        #expect(!layout.commitContentsScale(first, text: "19000"))
        #expect(doc.engine.revision() == before)
        #expect(layout.cancelFrameContents())
        let locator = try #require(step { layout.addLocatorFrame() })
        #expect(layout.studioFramePath?.id == locator)
        let overview = try #require(layout.frameRecord(locator))
        #expect(overview.scaleDenominator == edited.scaleDenominator * 10)
        #expect(overview.center == edited.center)
        let indicated = step { layout.setIndicators(overview, [.init(of: first)]) }
        #expect(indicated)
        #expect(layout.frameRecord(locator)?.indicators.first?.of == first)
        #expect(layout.frameRecord(second) == other)
        #expect(layout.frameRecord(first) == edited)
        #expect(view() == source)
    }

    @Test func invalidScaleKeepsTheEditorUntilCorrectionOrEscape() throws {
        let doc = MapDocument()
        defer { doc.close() }
        var leaves = 0
        let editor = LayoutCommitField(text: "1 000", accessibilityName: "Scale",
                                       commit: { LayoutFrameRecord.parseScale($0) != nil },
                                       onKeyboardExit: { leaves += 1 }, retainRejectedDraft: true)
        let field = NSTextField(string: "-")
        let coordinator = LayoutCommitField.Coordinator(parent: editor)
        coordinator.field = field
        coordinator.pendingEdits = doc.pendingEdits
        let view = NSTextView()
        func type(_ value: String) {
            field.stringValue = value
            coordinator.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: field))
        }
        let submit = #selector(NSResponder.insertNewline(_:))
        type("-")
        #expect(coordinator.control(field, textView: view, doCommandBy: submit))
        #expect(field.stringValue == "-")
        #expect(leaves == 0)
        #expect(!coordinator.control(field, textShouldEndEditing: view))
        doc.pendingEdits.flush()
        #expect(doc.pendingEdits.hasPendingEdits)
        #expect(coordinator.control(field, textView: view, doCommandBy: #selector(NSResponder.cancelOperation(_:))))
        #expect(leaves == 1)
        #expect(field.stringValue == "1 000")
        #expect(!doc.pendingEdits.hasPendingEdits)
        type("500")
        #expect(coordinator.control(field, textView: view, doCommandBy: submit))
        #expect(leaves == 2)
        #expect(!doc.pendingEdits.hasPendingEdits)
    }

    @Test func rotatedFrameHitPanAndPinchUseTheDrawnPaperBox() throws {
        let doc = MapDocument()
        defer { doc.close() }
        let id = "StudioTurn." + UUID().uuidString
        let prefs = try #require(UserDefaults(suiteName: id))
        defer { prefs.removePersistentDomain(forName: id) }
        let model = LayoutWorkspaceModel(document: doc, defaults: prefs)
        model.isShown = true
        model.canvasSize = CGSize(width: 900, height: 1000)
        let undo = try #require(doc.undoManager)
        undo.beginUndoGrouping()
        defer { undo.endUndoGrouping() }
        _ = try #require(model.addPage(.a4, landscape: false))
        let frame = try #require(model.addMapFrame())
        let turn = LayoutFrameBoxPatch(origin: [350, 100], size: [300, 160], linear: [0, 1, -1, 0])
        #expect(model.setFrameBox(frame, turn, actionName: "Rotate Frame"))
        #expect(model.enterFrameContents(frame))
        let g = try #require(model.pageGeometry)
        let center = CGPoint(x: 270, y: 250)
        let start = try #require(model.activeFrameContents)
        #expect(start.mapPoint(center) == start.center)
        let drawing = model.overlayDrawing(g)
        let outline = try #require(drawing.contentsEdge).applying(drawing.contentsTurn)
        let expected = g.viewRect(CGRect(x: 190, y: 100, width: 160, height: 300))
        #expect(abs(outline.minX - expected.minX) < 0.01)
        #expect(abs(outline.minY - expected.minY) < 0.01)
        #expect(abs(outline.width - expected.width) < 0.01)
        #expect(abs(outline.height - expected.height) < 0.01)
        #expect(!model.zoomContents(by: 0.1, at: g.viewPoint(CGPoint(x: 440, y: 160)), phase: []))
        #expect(model.beginContentsPan(at: g.viewPoint(center)))
        model.updateContentsPan(to: g.viewPoint(CGPoint(x: 290, y: 250)))
        #expect(model.commitContentsPan())
        let after = try #require(model.activeFrameContents)
        let tolerance = start.unitsPerPoint * 1e-8
        #expect(abs(after.center[0] - start.center[0]) <= tolerance)
        #expect(abs(after.center[1] - start.center[1] + 20 * start.unitsPerPoint) <= tolerance)
        #expect(model.zoomContents(by: 0.25, at: g.viewPoint(center), phase: []))
        let zoomed = try #require(model.activeFrameContents)
        #expect(abs(zoomed.center[1] - after.center[1]) <= tolerance)
        #expect(model.frameRecord(frame)?.linear == turn.linear)
    }
}

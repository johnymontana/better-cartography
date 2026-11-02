// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor @Suite(.serialized)
struct LayoutShapeToolTests {
    @MainActor private struct Fixture {
        let document: MapDocument
        let manager: UndoManager
        let model: LayoutWorkspaceModel
        let layout: LayoutPageGeometry
        func step<T>(_ body: () throws -> T) rethrows -> T {
            manager.beginUndoGrouping(); defer { manager.endUndoGrouping() }
            return try body()
        }
        func drag(_ a: CGPoint, _ b: CGPoint, shift: Bool = false, option: Bool = false) {
            model.canvasMouseDown(at: layout.viewPoint(a), shift: shift, option: option)
            model.canvasMouseDragged(to: layout.viewPoint(b), shift: shift, option: option)
        }
    }

    private func fixture(_ tool: LayoutTool) throws -> Fixture {
        let document = MapDocument(), model = LayoutWorkspaceModel(document: document)
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        _ = try #require(model.addPage(.a4, landscape: true))
        manager.endUndoGrouping()
        model.pasteboard = LayoutPasteboard(zoom: 1)
        #expect(model.chooseTool(tool))
        return try Fixture(document: document, manager: manager, model: model, layout: #require(model.pageGeometry))
    }

    @Test func circleDiameterAndExpansionPreserveTheSelectedDrawing() throws {
        let f = try fixture(.ellipse)
        defer { f.document.close() }
        let before = f.document.engine.revision()
        f.drag(CGPoint(x: 100, y: 100), CGPoint(x: 75, y: 115), shift: true, option: true)
        #expect(f.document.engine.revision() == before)
        f.step { f.model.canvasMouseUp() }
        let item = try #require(f.model.selectedShape)
        #expect(item.bounds == CGRect(x: 75, y: 75, width: 50, height: 50))
        let captured = try #require(f.model.shapeTarget(item.id))
        var circle = captured.geometry
        let diameter = 40.0 * 72.0 / 25.4
        circle.w = diameter; circle.h = diameter
        #expect(f.step { f.model.setShapeGeometry(captured, circle) })
        let revision = f.document.engine.revision()
        #expect(!f.step { f.model.expandShape(captured) })
        #expect(f.document.engine.revision() == revision)
        let updated = try #require(f.model.shapeTarget(item.id))
        #expect(f.step { f.model.expandShape(updated) })
        #expect(f.model.tool == .anchor)
        let expanded = try #require(f.model.selection.items.first)
        #expect(expanded.id == item.id && expanded.kind == .path)
        #expect(abs(expanded.bounds.width - diameter) < 0.01)
        f.manager.undo()
        f.document.consumeNativeHistory()
        #expect(f.model.selectedShape?.id == item.id)
        #expect(f.model.shapeTarget(item.id)?.geometry == circle)
    }

    @Test func escapedOrReplacedDocumentNeverReceivesDraftAndLineKeepsItsDirection() throws {
        let f = try fixture(.line)
        defer { f.document.close() }
        let original = try f.document.engine.projectJson()
        let a = CGPoint(x: 130, y: 80), b = CGPoint(x: 100, y: 81)
        f.drag(a,b,shift: true)
        #expect(f.model.canvasEscape()); f.model.canvasMouseUp()
        #expect(try f.document.engine.projectJson() == original)
        f.drag(a,b,shift: true)
        try f.document.engine.loadProjectJson(json: original)
        let replaced = try f.document.engine.projectJson()
        f.step { f.model.canvasMouseUp() }
        #expect(try f.document.engine.projectJson() == replaced)
        // The old paper is still on screen until the document state refreshes.
        f.drag(a, b, shift: true)
        #expect(f.model.shapeDraft == nil)
        f.step { f.model.canvasMouseUp() }
        #expect(try f.document.engine.projectJson() == replaced)
        f.document.changed()
        f.drag(a, b, shift: true)
        f.step { f.model.canvasMouseUp() }
        let id = try #require(f.model.selectedShape?.id), to = try #require(f.model.shapeTarget(id)?.geometry.to)
        #expect(to.count == 2 && to[1] == 0 && abs(to[0] + hypot(30.0, 1.0)) < 1e-9)
    }
}

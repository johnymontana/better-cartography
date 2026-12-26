// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

/// The pen tool (#858): a click places a corner, a drag a symmetric node,
/// a click on the first node closes and commits one `art.path.add` as one
/// undo step "Add Path"; Return finishes an open path; Escape, another tool
/// or another page drops the draft with no engine call.
@MainActor @Suite(.serialized)
struct LayoutPenToolTests {
    private struct Fixture {
        let document: MapDocument
        let model: LayoutWorkspaceModel
        let manager: UndoManager
        let page: LayoutPageSummary
        let geometry: LayoutPageGeometry
    }

    /// An A4 page at 100 % in a 900 × 1000 pt canvas, the pen chosen; each
    /// edit its own undo group, as each event is in the app.
    private func fixture(_ name: String) throws -> Fixture {
        let document = MapDocument()
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let defaults = try #require(UserDefaults(suiteName: "858-\(name)-\(UUID().uuidString)"))
        let model = LayoutWorkspaceModel(document: document, defaults: defaults)
        model.canvasSize = CGSize(width: 900, height: 1000)
        manager.beginUndoGrouping()
        let page = try #require(model.addPage(.a4, landscape: false))
        manager.endUndoGrouping()
        model.pasteboard = LayoutPasteboard(zoom: 1)
        let geometry = try #require(model.pageGeometry)
        #expect(model.chooseTool(.pen))
        return Fixture(document: document, model: model, manager: manager, page: page, geometry: geometry)
    }

    private func step<T>(_ f: Fixture, _ body: () throws -> T) rethrows -> T {
        f.manager.beginUndoGrouping()
        defer { f.manager.endUndoGrouping() }
        return try body()
    }

    /// A press and release at page point `at`, dragged to `to` when given;
    /// through the canvas's dispatch, as the pasteboard view sends them.
    /// The release is its own undo group unless `grouped` is false (an
    /// empty group would hide the undo name before it).
    private func press(_ f: Fixture, _ at: CGPoint, dragTo to: CGPoint? = nil, shift: Bool = false,
                       grouped: Bool = true) {
        f.model.canvasMouseDown(at: f.geometry.viewPoint(at), shift: shift)
        if let to {
            for t in [0.25, 0.5, 0.75, 1.0] {
                let p = CGPoint(x: at.x + (to.x - at.x) * t, y: at.y + (to.y - at.y) * t)
                f.model.canvasMouseDragged(to: f.geometry.viewPoint(p), shift: shift)
            }
        }
        if grouped { step(f) { f.model.canvasMouseUp() } } else { f.model.canvasMouseUp() }
    }

    private func object(_ json: String) throws -> [String: Any] {
        try #require(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
    }

    private func pathIDs(_ f: Fixture) throws -> [String] {
        let list = try #require(JSONSerialization.jsonObject(
            with: Data(try f.document.engine.artList(pageId: f.page.id).utf8)) as? [[String: Any]])
        return list.compactMap { record in
            let node = record["node"] as? [String: Any]
            let kind = node?["kind"] as? [String: Any]
            return kind?["type"] as? String == "path" ? node?["id"] as? String : nil
        }
    }

    @Test func shapesConstrainEditExpandAndUndoToTheOriginalParameters() throws {
        let f = try fixture("shapes")
        defer { f.document.close() }
        let model = f.model
        model.snapping = false
        #expect(LayoutTool.forKey("M") == .rect)
        #expect(LayoutTool.forKey("l") == .ellipse)
        #expect(model.chooseTool(.ellipse))
        model.shapeFromCenter = true
        press(f, CGPoint(x: 150, y: 150), dragTo: CGPoint(x: 190, y: 180), shift: true)
        let circle = try #require(model.selection.items.first)
        #expect(circle.kind == .ellipse)
        #expect(abs(circle.bounds.midX - 150) < 0.01)
        #expect(abs(circle.bounds.midY - 150) < 0.01)
        #expect(abs(circle.bounds.width - 80) < 0.01)
        #expect(circle.bounds.width == circle.bounds.height)
        let before = try #require(model.gestureOrigin())
        let mm40 = 40.0 * LayoutUnits.pointsPerMillimetre
        step(f) { #expect(model.editShape(circle.id, fields: ["size_pt": [mm40, 80.0]], origin: before)) }
        let origin = try #require(model.gestureOrigin())
        #expect(origin.revision == before.revision + 1)
        // A stale gesture must register no Undo. An empty group would itself
        // take a place in UndoManager's stack and mask the preceding edit.
        #expect(!model.expandShape(circle.id, origin: before))
        #expect(f.document.engine.revision() == origin.revision)
        #expect(f.manager.undoActionName == "Edit Shape")
        step(f) { #expect(model.expandShape(circle.id, origin: origin)) }
        #expect(model.tool == .anchor)
        #expect(model.anchorPath?.artID == circle.id)
        #expect(model.anchorPath?.nodes.count == 4)
        model.selectNodes([1])
        step(f) { #expect(model.commitNodeCoordinate("100pt", vertical: true)) }
        f.manager.undo()
        f.document.consumeNativeHistory()
        #expect(model.pageItems.first?.kind == .path)
        f.manager.undo()
        f.document.consumeNativeHistory()
        let restored = try #require(model.pageItems.first)
        #expect(restored.kind == .ellipse)
        #expect(abs(restored.bounds.width - mm40) < 0.01)
        f.manager.undo()
        f.document.consumeNativeHistory()
        let original = try #require(model.pageItems.first)
        #expect(original.kind == .ellipse)
        #expect(abs(original.bounds.width - 80) < 0.01)
        f.manager.undo()
        f.document.consumeNativeHistory()
        #expect(model.selectedPage?.id == f.page.id)
        #expect(model.pageItems.isEmpty)
    }

    @Test func pasteAndLibraryEditsWaitForShapeMouseUp() async throws {
        let f = try fixture("shape-interruption")
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally(); f.document.close() }
        let model = f.model
        #expect(model.chooseTool(.rect))
        press(f, CGPoint(x: 30, y: 30), dragTo: CGPoint(x: 70, y: 80))
        let id = try #require(model.selection.items.first?.id)
        let copy = try #require(model.copyArtwork(cut: false, to: board))
        let copied = await copy.value
        try #require(copied)
        let library = try #require(model.artworkLibrary())
        let make: [String: Any] = ["type": "new_symbol", "name": "Box", "art_ids": [id]]
        let before = f.document.engine.revision()
        #expect(model.chooseTool(.star))
        model.canvasMouseDown(at: f.geometry.viewPoint(CGPoint(x: 90, y: 90)), shift: false)
        model.canvasMouseDragged(to: f.geometry.viewPoint(CGPoint(x: 170, y: 160)), shift: false)
        #expect(!model.preflightCanChangeSelection)
        step(f) {
            #expect(!model.pasteArtwork(inPlace: true, from: board))
            #expect(!model.applyLibraryEdit(make, "New Symbol", snapshot: library))
        }
        #expect(f.document.engine.revision() == before)
        step(f) { model.canvasMouseUp() }
        #expect(f.document.engine.revision() == before + 1)
        #expect(model.selection.items.first?.shape?.points == 5)
        step(f) { #expect(model.pasteArtwork(inPlace: true, from: board)) }
    }

    @Test func shapeDraftCancelsAndLinesKeepTheirDirection() throws {
        let f = try fixture("shape-cancel")
        defer { f.document.close() }
        let model = f.model
        model.snapping = false
        let before = f.document.engine.revision()
        for tool in [LayoutTool.rect, .ellipse, .polygon, .star, .line] {
            #expect(model.chooseTool(tool))
            model.canvasMouseDown(at: f.geometry.viewPoint(CGPoint(x: 80, y: 80)), shift: false)
            model.canvasMouseDragged(to: f.geometry.viewPoint(CGPoint(x: 140, y: 110)), shift: false)
            #expect(model.canvasEscape())
            model.canvasMouseUp()
        }
        #expect(f.document.engine.revision() == before)
        press(f, CGPoint(x: 200, y: 200), dragTo: CGPoint(x: 100, y: 205), shift: true)
        let line = try #require(model.selection.items.first?.shape)
        #expect(abs(line.w + 100) < 0.01)
        #expect(line.h == 0)
        #expect(f.document.engine.revision() == before + 1)
    }

    // MARK: The draft (pure)

    @Test func theDraftsSpecHasCornersSymmetricHandlesAndClosure() throws {
        var draft = LayoutPenDraft(pageID: "p")
        draft.nodes = [LayoutPenNode(p: CGPoint(x: 10, y: 20)),
                       LayoutPenNode(p: CGPoint(x: 50, y: 20), out: CGPoint(x: 60, y: 30))]
        let open = try object(try #require(draft.specJSON(closed: false)))
        let subpaths = try #require(open["subpaths"] as? [[String: Any]])
        #expect(subpaths.count == 1)
        #expect(subpaths[0]["closed"] as? Bool == false)
        let nodes = try #require(subpaths[0]["nodes"] as? [[String: Any]])
        #expect(nodes.map { $0["id"] as? Int } == [1, 2])
        #expect(nodes[0]["mode"] as? String == "corner")
        #expect(nodes[0]["in"] == nil && nodes[0]["out"] == nil)
        #expect(nodes[0]["p"] as? [Double] == [10, 20])
        #expect(nodes[1]["mode"] as? String == "symmetric")
        #expect(nodes[1]["out"] as? [Double] == [60, 30])
        #expect(nodes[1]["in"] as? [Double] == [40, 10], "in = p − (out − p)")
        #expect(open["fill"] == nil, "an open path is stroked only")
        #expect(open["stroke"] as? String == "#000000")
        #expect(open["stroke_width_pt"] as? Double == 1)
        #expect(open["at_pt"] == nil, "the nodes are page points")
        #expect(open["svg_d"] == nil)

        let closed = try object(try #require(draft.specJSON(closed: true)))
        #expect((closed["subpaths"] as? [[String: Any]])?.first?["closed"] as? Bool == true)
        #expect(closed["fill"] as? String == "#8e8e93")
        #expect(closed["stroke"] as? String == "#000000")
    }

    @Test func stalePathKeepsItsAnchorsUntilTheyAreReviewedAgainstTheSamePage() throws {
        let f = try fixture("retained-anchors")
        defer { f.document.close() }
        press(f, CGPoint(x: 60, y: 70))
        press(f, CGPoint(x: 110, y: 135))
        let original = try #require(f.model.penDraft)
        func addGuide(_ position: Double) throws {
            let origin = try #require(f.model.gestureOrigin())
            let guide = LayoutGuide(axis: .horizontal, positionPt: position)
            #expect(step(f) { f.model.editGuide(guide, index: nil, remove: false, origin: origin) })
        }
        try addGuide(72)
        let firstRevision = f.document.engine.revision()
        #expect(!step(f) { f.model.commitPen(closed: true) })
        #expect(f.model.penDraft == original)
        #expect(f.model.penReview?.closed == true)
        #expect(f.model.errorMessage != nil)
        #expect(f.document.engine.revision() == firstRevision)
        // An edit after the review is displayed requires renewed review.
        try addGuide(90)
        #expect(!step(f) { f.model.addReviewedPenPath() })
        #expect(f.model.penDraft == original)
        let reviewedRevision = f.document.engine.revision()
        #expect(step(f) { f.model.addReviewedPenPath() })
        #expect(f.document.engine.revision() == reviewedRevision + 1)
        #expect(f.model.penDraft == nil)
        #expect(f.model.selectedPage?.itemCount == 1)
    }

    @Test func samePageIDAfterReloadCannotAdoptTheRetainedPenDraft() throws {
        let f = try fixture("replaced-anchors")
        defer { f.document.close() }
        press(f, CGPoint(x: 50, y: 65))
        press(f, CGPoint(x: 120, y: 130))
        let original = try #require(f.model.penDraft)
        let json = try f.document.engine.projectJson()
        try f.document.engine.loadProjectJson(json: json)
        f.document.changed()
        let revision = f.document.engine.revision()
        #expect(!step(f) { f.model.commitPen(closed: false) })
        #expect(f.model.penDraft == original)
        #expect(!f.model.ownsPenPage)
        #expect(!step(f) { f.model.addReviewedPenPath() })
        #expect(f.model.penDrawing(f.geometry).isEmpty)
        #expect(f.model.discardPen())
        #expect(f.model.penDraft == nil)
        #expect(f.document.engine.revision() == revision)
        #expect(f.model.selectedPage?.itemCount == 0)
    }

    @Test func shiftConstrainsTo45DegreeSteps() {
        let o = CGPoint(x: 100, y: 100)
        // Nearly horizontal: on the axis, the length along it kept.
        #expect(LayoutPenDraft.shiftConstrained(CGPoint(x: 150, y: 108), from: o) == CGPoint(x: 150, y: 100))
        // Nearly vertical, upwards (y down).
        #expect(LayoutPenDraft.shiftConstrained(CGPoint(x: 103, y: 40), from: o) == CGPoint(x: 100, y: 40))
        // Nearly diagonal: on the 45° ray.
        let d = LayoutPenDraft.shiftConstrained(CGPoint(x: 140, y: 136), from: o)
        #expect(abs(Double(d.x - o.x) - Double(d.y - o.y)) < 1e-9)
        #expect(abs(Double(d.x) - 138) < 1e-9, "the projection of (40, 36) onto (1, 1)/√2")
        let w = LayoutPenDraft.shiftConstrained(CGPoint(x: 60, y: 142), from: o)
        #expect(abs(Double(w.x - o.x) + Double(w.y - o.y)) < 1e-9, "down-left diagonal")
        #expect(LayoutPenDraft.shiftConstrained(o, from: o) == o)
    }

    @Test func aClickOnTheFirstNodeClosesOnlyFromTwoNodes() {
        var draft = LayoutPenDraft(pageID: "p")
        draft.nodes = [LayoutPenNode(p: CGPoint(x: 10, y: 10))]
        #expect(!draft.closesAt(CGPoint(x: 10, y: 10), tolerancePt: 4))
        draft.nodes.append(LayoutPenNode(p: CGPoint(x: 50, y: 10)))
        #expect(draft.closesAt(CGPoint(x: 13, y: 10), tolerancePt: 4))
        #expect(!draft.closesAt(CGPoint(x: 15, y: 10), tolerancePt: 4))
    }

    // MARK: Gestures to the engine

    @Test func clickDragAndClickOnTheFirstNodeAddsOneClosedFilledPath() throws {
        let f = try fixture("close")
        defer { f.document.close() }
        let revision = f.document.engine.revision()
        press(f, CGPoint(x: 100, y: 100))
        press(f, CGPoint(x: 200, y: 100), dragTo: CGPoint(x: 240, y: 140))
        press(f, CGPoint(x: 150, y: 200))
        #expect(f.document.engine.revision() == revision, "nothing is sent while drawing")
        let draft = try #require(f.model.penDraft)
        #expect(draft.nodes.count == 3)
        #expect(draft.nodes[1].out == CGPoint(x: 240, y: 140))
        #expect(draft.nodes[1].inHandle == CGPoint(x: 160, y: 60))
        // The overlay draws two corners, one diamond and its handles.
        let drawing = f.model.penDrawing(f.geometry)
        #expect(drawing.corners.count == 2 && drawing.diamonds.count == 1 && drawing.handleDots.count == 2)
        #expect(drawing.path != nil)

        press(f, CGPoint(x: 101, y: 101))
        #expect(f.model.penDraft == nil)
        #expect(f.document.engine.revision() == revision + 1, "one engine edit")
        #expect(f.manager.undoActionName == "Add Path")
        let ids = try pathIDs(f)
        #expect(ids.count == 1)
        let id = try #require(ids.first)
        #expect(f.document.state.selectedArtIDs == [id], "the new path is selected")
        let record = try object(try f.document.engine.artPathGet(artId: id))
        #expect(record["closed"] as? [Bool] == [true])
        #expect(record["node_count"] as? Int == 3)
        let appearance = try #require((record["node"] as? [String: Any])?["appearance"])
        let text = String(decoding: try JSONSerialization.data(withJSONObject: appearance), as: UTF8.self).lowercased()
        #expect(text.contains("fill") && text.contains("stroke"), "filled and stroked: \(text)")

        // ⌘Z removes the whole path.
        f.manager.undo(); f.document.consumeNativeHistory()
        #expect(try pathIDs(f).isEmpty)
        #expect(f.document.engine.revision() != revision + 1)
    }

    @Test func escapeMidPathLeavesTheHistoryUntouched() throws {
        let f = try fixture("escape")
        defer { f.document.close() }
        let revision = f.document.engine.revision()
        let undoName = f.manager.undoActionName
        let list = try f.document.engine.artList(pageId: f.page.id)
        press(f, CGPoint(x: 100, y: 100), grouped: false)
        press(f, CGPoint(x: 200, y: 150), dragTo: CGPoint(x: 220, y: 170), grouped: false)
        f.model.penMoved(to: f.geometry.viewPoint(CGPoint(x: 300, y: 300)), shift: false)
        #expect(f.model.penDrawing(f.geometry).rubberBand != nil, "the dashed segment follows the pointer")
        // Escape from the focused view: the view's onCancel, as wired in the app.
        let view = LayoutPasteboardView(frame: CGRect(x: 0, y: 0, width: 10, height: 10), device: nil)
        view.onCancel = { f.model.canvasEscape() }
        let escape = try #require(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0,
            context: nil, characters: "\u{1b}", charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53))
        view.keyDown(with: escape)
        #expect(f.model.penDraft == nil)
        #expect(f.model.penDrawing(f.geometry).isEmpty)
        #expect(f.document.engine.revision() == revision)
        #expect(f.manager.undoActionName == undoName)
        #expect(try f.document.engine.artList(pageId: f.page.id) == list)
        // Without a draft, Escape is #849's again: nothing to cancel.
        #expect(!f.model.canvasEscape())
        // The next undo is still Add Page.
        f.manager.undo(); f.document.consumeNativeHistory()
        #expect(f.model.pages.isEmpty)
    }

    @Test func returnFinishesAnOpenPathAndIsANoOpWithOneNode() throws {
        let f = try fixture("return")
        defer { f.document.close() }
        let revision = f.document.engine.revision()
        let view = LayoutPasteboardView(frame: CGRect(x: 0, y: 0, width: 10, height: 10), device: nil)
        view.onReturn = { f.model.finishPen() }
        let enter = try #require(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0,
            context: nil, characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36))

        press(f, CGPoint(x: 100, y: 100))
        step(f) { view.keyDown(with: enter) }
        #expect(f.model.penDraft == nil, "one node is dropped")
        #expect(f.document.engine.revision() == revision)
        #expect(try pathIDs(f).isEmpty)

        // Shift places the second node on the 45° ray from the first.
        press(f, CGPoint(x: 100, y: 100))
        press(f, CGPoint(x: 180, y: 106), shift: true)
        #expect(f.model.penDraft?.nodes.last?.p == CGPoint(x: 180, y: 100))
        step(f) { view.keyDown(with: enter) }
        #expect(f.document.engine.revision() == revision + 1)
        #expect(f.manager.undoActionName == "Add Path")
        let id = try #require(try pathIDs(f).first)
        let record = try object(try f.document.engine.artPathGet(artId: id))
        #expect(record["closed"] as? [Bool] == [false])
        #expect(record["node_count"] as? Int == 2)
        #expect(record["svg_d"] as? String == "M100 100 L180 100")
    }

    @Test func anotherPageOrToolDiscardsTheDraft() throws {
        let f = try fixture("switch")
        defer { f.document.close() }
        let other = try #require(step(f) { f.model.addPage(.a5, landscape: false) })
        f.model.select(f.page.id)
        let revision = f.document.engine.revision()
        press(f, CGPoint(x: 100, y: 100))
        press(f, CGPoint(x: 200, y: 100))
        #expect(f.model.penDraft?.pageID == f.page.id)
        // Another page drops it: nothing reaches either page (VEC-005).
        f.model.select(other.id)
        #expect(f.model.penDraft == nil)
        #expect(!f.model.finishPen())
        #expect(f.document.engine.revision() == revision)

        // Choosing Select drops it too; choosing the pen again keeps it.
        f.model.select(f.page.id)
        press(f, CGPoint(x: 100, y: 100))
        #expect(f.model.chooseTool(.pen))
        #expect(f.model.penDraft != nil)
        #expect(f.model.chooseTool(.select))
        #expect(f.model.penDraft == nil)
        #expect(f.document.engine.revision() == revision)
        #expect(f.model.chooseTool(.text))
        #expect(f.model.tool == .text)
    }

    @Test func pAndVChooseTheToolFromTheFocusedCanvas() throws {
        let f = try fixture("keys")
        defer { f.document.close() }
        f.model.chooseTool(.select)
        let view = LayoutPasteboardView(frame: CGRect(x: 0, y: 0, width: 10, height: 10), device: nil)
        view.onTool = { f.model.chooseTool($0) }
        func key(_ c: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) throws -> NSEvent {
            try #require(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0,
                                          windowNumber: 0, context: nil, characters: c,
                                          charactersIgnoringModifiers: c, isARepeat: false, keyCode: code))
        }
        view.keyDown(with: try key("p", 35))
        #expect(f.model.tool == .pen)
        view.keyDown(with: try key("v", 9))
        #expect(f.model.tool == .select)
        // ⌘P is Print, never the pen.
        view.keyDown(with: try key("p", 35, .command))
        #expect(f.model.tool == .select)
        #expect(LayoutTool.forKey("t") == .text)
    }

    @Test func aPressOnTheLastNodeAddsNoNodeAndTheSelectToolStillSelects() throws {
        let f = try fixture("last")
        defer { f.document.close() }
        press(f, CGPoint(x: 100, y: 100))
        press(f, CGPoint(x: 200, y: 100))
        press(f, CGPoint(x: 201, y: 100))
        #expect(f.model.penDraft?.nodes.count == 2, "a double-click places one node")
        // Delete takes back the last node, never the selection.
        press(f, CGPoint(x: 300, y: 300))
        let revision = f.document.engine.revision()
        #expect(f.model.canvasDelete())
        #expect(f.model.penDraft?.nodes.map(\.p) == [CGPoint(x: 100, y: 100), CGPoint(x: 200, y: 100)])
        #expect(f.document.engine.revision() == revision)
        #expect(!f.model.canvasDoubleClick(at: f.geometry.viewPoint(CGPoint(x: 200, y: 100))))
        step(f) { #expect(f.model.finishPen()) }
        let id = try #require(try pathIDs(f).first)
        // With Select, a press on the path selects it as #849 does.
        f.model.chooseTool(.select)
        f.document.state.selectedArtIDs = []
        press(f, CGPoint(x: 150, y: 100))
        #expect(f.document.state.selectedArtIDs == [id])
        #expect(f.model.penDraft == nil)
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

/// The anchor tool (#861): a drag of a node or a handle is previewed and
/// sent as one `art.path_node.move` (one undo step "Move Anchor" or "Move
/// Handle") when the button comes up; Escape, another tool or another page
/// mid-drag sends nothing; the path bar's mode buttons and x/y fields are
/// one step each and agree with `art_path_get`'s page nodes.
@MainActor @Suite(.serialized)
struct LayoutNodeToolTests {
    private struct Fixture {
        let document: MapDocument
        let model: LayoutWorkspaceModel
        let manager: UndoManager
        let page: LayoutPageSummary
        let geometry: LayoutPageGeometry
        let pathID: String
    }

    /// An A4 page at 100 % in a 900 × 1000 pt canvas holding the curve
    /// `M100 100 C130 90 150 130 180 100` (node 1 with an out handle, node 2
    /// with an in handle), selected, with the anchor tool chosen; each edit
    /// its own undo group, as each event is in the app.
    private func fixture(_ name: String) throws -> Fixture {
        let document = MapDocument()
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let defaults = try #require(UserDefaults(suiteName: "861-\(name)-\(UUID().uuidString)"))
        let model = LayoutWorkspaceModel(document: document, defaults: defaults)
        model.canvasSize = CGSize(width: 900, height: 1000)
        manager.beginUndoGrouping()
        let page = try #require(model.addPage(.a4, landscape: false))
        manager.endUndoGrouping()
        model.pasteboard = LayoutPasteboard(zoom: 1)
        let geometry = try #require(model.pageGeometry)
        var added = ""
        manager.beginUndoGrouping()
        #expect(document.performEngineEdit("Add Path") { engine in
            added = try engine.artAddPath(
                pageId: page.id, specJson: ##"{"svg_d": "M100 100 C130 90 150 130 180 100", "stroke": "#000000"}"##)
            return true
        })
        manager.endUndoGrouping()
        let record = try #require(JSONSerialization.jsonObject(with: Data(added.utf8)) as? [String: Any])
        let id = try #require((record["node"] as? [String: Any])?["id"] as? String)
        model.setSelection([id])
        #expect(model.chooseTool(.anchor))
        return Fixture(document: document, model: model, manager: manager, page: page, geometry: geometry, pathID: id)
    }

    private func step<T>(_ f: Fixture, _ body: () throws -> T) rethrows -> T {
        f.manager.beginUndoGrouping()
        defer { f.manager.endUndoGrouping() }
        return try body()
    }

    /// A press at page point `at`, dragged to `to` when given, and its
    /// release in its own undo group unless `release` is false.
    private func press(_ f: Fixture, _ at: CGPoint, dragTo to: CGPoint? = nil, shift: Bool = false,
                       release: Bool = true) {
        f.model.canvasMouseDown(at: f.geometry.viewPoint(at), shift: shift)
        if let to {
            for t in [0.25, 0.5, 0.75, 1.0] {
                let p = CGPoint(x: at.x + (to.x - at.x) * t, y: at.y + (to.y - at.y) * t)
                f.model.canvasMouseDragged(to: f.geometry.viewPoint(p), shift: shift)
            }
        }
        if release { step(f) { f.model.canvasMouseUp() } }
    }

    /// The engine's page nodes of the path, by id.
    private func pageNodes(_ f: Fixture) throws -> [UInt32: LayoutAnchorPath.Node] {
        let path = try #require(LayoutAnchorPath.decode(try f.document.engine.artPathGet(artId: f.pathID)))
        return Dictionary(uniqueKeysWithValues: path.nodes.map { ($0.id, $0) })
    }

    private func undo(_ f: Fixture) {
        f.manager.undo(); f.document.consumeNativeHistory()
    }

    @Test func aDetailedStrokeAppliesOnceAndRefusesAStaleSheet() throws {
        let f = try fixture("detailed-stroke")
        defer { f.document.close() }
        let engine = f.document.engine
        let before = try engine.artAppearanceGet(artId: f.pathID)
        let owner = engine.documentLifecycleControl()
        let revision = engine.revision()
        let spec = ##"{"kind":"stroke","paint":"#263641","width_profile":[[0,0],[0.5,6],[1,0]],"markers":{"end":{"shape":"triangle","size_pt":8}}}"##
        func apply() throws {
            try f.model.applyStrokeDetails(to: f.pathID, slotID: nil, json: spec, owner: owner, revision: revision)
        }
        try step(f) { try apply() }
        let changed = try engine.artAppearanceGet(artId: f.pathID)
        #expect(changed.contains("triangle") && changed.contains("width_profile"))
        #expect(f.manager.undoActionName == "Edit Stroke Details")
        // Opening an empty group for the refused edit would create an undo action in AppKit.
        #expect(throws: (any Error).self) { try apply() }
        #expect(f.manager.undoActionName == "Edit Stroke Details")
        #expect(engine.revision() == revision + 1)
        f.manager.undo()
        #expect(try engine.artAppearanceGet(artId: f.pathID) == before)
        f.manager.redo()
        #expect(try engine.artAppearanceGet(artId: f.pathID) == changed)
    }

    @Test func aDragOfAnAnchorOrAHandleIsOneUndoStep() throws {
        let f = try fixture("drag")
        defer { f.document.close() }
        let path = try #require(f.model.anchorPath)
        #expect(path.nodes.map(\.id) == [1, 2])
        let revision = f.document.engine.revision()

        // Node 1's anchor to (120, 140): nothing is sent until the release.
        press(f, CGPoint(x: 100, y: 100), dragTo: CGPoint(x: 120, y: 140), release: false)
        #expect(f.model.selectedNodeIDs == [1])
        #expect(f.document.engine.revision() == revision, "a drag previews locally")
        let preview = f.model.nodeDrawing(f.geometry)
        #expect(preview.selected == [f.geometry.viewPoint(CGPoint(x: 120, y: 140))])
        #expect(preview.handleDots == [f.geometry.viewPoint(CGPoint(x: 150, y: 130))], "the handle follows")
        step(f) { f.model.canvasMouseUp() }
        #expect(f.document.engine.revision() == revision + 1, "one engine edit")
        #expect(f.manager.undoActionName == "Move Anchor")
        var nodes = try pageNodes(f)
        #expect(nodes[1]?.p == CGPoint(x: 120, y: 140))
        #expect(nodes[1]?.outHandle == CGPoint(x: 150, y: 130))

        // Node 1's out handle, now at (150, 130), to (160, 150).
        press(f, CGPoint(x: 150, y: 130), dragTo: CGPoint(x: 160, y: 150))
        #expect(f.document.engine.revision() == revision + 2)
        #expect(f.manager.undoActionName == "Move Handle")
        nodes = try pageNodes(f)
        #expect(nodes[1]?.outHandle == CGPoint(x: 160, y: 150))
        #expect(nodes[1]?.p == CGPoint(x: 120, y: 140), "the anchor stays")

        // A click that does not move selects and sends nothing (released
        // outside an undo group: an empty group would take an undo).
        press(f, CGPoint(x: 180, y: 100), release: false)
        f.model.canvasMouseUp()
        #expect(f.model.selectedNodeIDs == [2])
        #expect(f.document.engine.revision() == revision + 2)

        // ⌘Z undoes each drag on its own.
        undo(f)
        #expect(try pageNodes(f)[1]?.outHandle == CGPoint(x: 150, y: 130))
        undo(f)
        #expect(try pageNodes(f)[1]?.p == CGPoint(x: 100, y: 100))
    }

    @Test func interveningEditRefusesTheObservedAnchorDrag() throws {
        let f = try fixture("stale-observed-ray")
        press(f, CGPoint(x: 100, y: 100), dragTo: CGPoint(x: 180, y: 150), release: false)
        let before = try f.document.engine.artPathGet(artId: f.pathID)
        #expect(step(f) { f.model.addRectangle() })
        let revision = f.document.engine.revision()
        #expect(!step(f) { f.model.commitNodeDrag() })
        #expect(f.document.engine.revision() == revision)
        #expect(try f.document.engine.artPathGet(artId: f.pathID) == before)
        #expect(f.model.errorMessage != nil)
    }

    @Test func staleDisplayedPageCannotStartAnAnchorDragOrOpenThePanelSheet() throws {
        let f = try fixture("old-paper")
        defer { f.document.close() }
        let original = try f.document.engine.projectJson()
        let displayed = try #require(f.model.gestureOrigin())
        var data = try #require(JSONSerialization.jsonObject(with: Data(original.utf8)) as? [String: Any])
        var pages = try #require(data["pages"] as? [[String: Any]])
        pages[0]["size_pt"] = [950, 325]
        data["pages"] = pages
        let updated = try JSONSerialization.data(withJSONObject: data)
        try f.document.engine.loadProjectJson(json: String(decoding: updated, as: UTF8.self))
        let replacement = try f.document.engine.projectJson()
        #expect(displayed.history.isClosed())
        #expect(f.model.gestureOrigin() == nil)
        press(f, CGPoint(x: 100, y: 100), dragTo: CGPoint(x: 155, y: 145), release: false)
        #expect(f.model.nodeDrag == nil)
        step(f) { f.model.canvasMouseUp() }
        f.model.presentArtworkDialog(forSelection: false)
        #expect(f.model.artworkDialog == nil)
        #expect(try f.document.engine.projectJson() == replacement)
        f.document.changed()
        let fresh = try #require(f.model.gestureOrigin())
        #expect(fresh.pageID == displayed.pageID && fresh.history.incarnationId() != displayed.history.incarnationId())
        f.model.presentArtworkDialog(forSelection: false)
        #expect(f.model.artworkDialog != nil)
    }

    @Test func fireFinderPreviewsInIsolationAndRejectsNewSelection() async throws {
        let f = try fixture("fire-review")
        f.model.unit = .points
        defer { f.document.close() }
        f.model.presentArtworkDialog(forSelection: false)
        let sheet = try #require(f.model.artworkDialog)
        let revision = f.document.engine.revision()
        let undo = f.manager.undoActionName
        let placement = FireFinderPlacementDraft(left: "10", top: "20", width: "70")
        let preview = try await FireFinderPreview.prepare(placement, unit: .points, page: f.page)
        #expect(preview.page.sizePt == f.page.sizePt && preview.page.name == f.page.name)
        #expect(try preview.engine.artList(pageId: preview.page.id).contains("Station A · bearing 045"))
        #expect(f.document.engine.revision() == revision)
        await #expect(throws: (any Error).self) {
            _ = try await FireFinderPreview.prepare(.init(left: "10", top: "", width: "30"), unit: .points, page: f.page)
        }
        await #expect(throws: (any Error).self) {
            _ = try await FireFinderPreview.prepare(.init(left: "", top: "", width: "5000"), unit: .points, page: f.page)
        }
        f.model.setSelection([])
        #expect(!sheet.canInsert(in: f.model))
        #expect(!f.model.insertFireFinder(preview, dialog: sheet))
        #expect(f.document.engine.revision() == revision && f.manager.undoActionName == undo)
    }

    @Test func insertPanelAndRotateThroughNativeHistory() async throws {
        let f = try fixture("osborne-plate")
        f.model.presentArtworkDialog(forSelection: false)
        let insertion = try #require(f.model.artworkDialog)
        f.model.artworkDialog = nil   // Cancel.
        let before = try f.document.engine.artList(pageId: f.page.id)
        let preview = try await FireFinderPreview.prepare(.init(left: "", top: "", width: insertion.unit.format(300)),
                                                          unit: insertion.unit, page: f.page)
        #expect(!f.model.insertFireFinder(preview, dialog: insertion))
        #expect(try f.document.engine.artList(pageId: f.page.id) == before)
        f.model.presentArtworkDialog(forSelection: false)
        let next = try #require(f.model.artworkDialog)
        #expect(step(f) { f.model.insertFireFinder(preview, dialog: next) })
        f.model.artworkDialog = nil
        let made = try f.document.engine.artList(pageId: f.page.id)
        #expect(made.contains("Station A · bearing 045"))
        f.model.presentArtworkDialog(forSelection: true)
        let edit = try #require(f.model.artworkDialog)
        #expect(edit.items.count == 1 && edit.items.first?.kind == .group)
        f.model.artworkDialog = nil
        #expect(step(f) { f.model.applyPrecisionEdit(["op": ["type": "rotate", "angle_deg": 12.0]],
                                                      dialog: edit, align: false, name: "Rotate Artwork") })
        #expect(try f.document.engine.artList(pageId: f.page.id) != made)
        let revision = f.document.engine.revision()
        let undoTitle = f.manager.undoActionName
        // The stale sheet returns before opening native History. An explicit
        // empty UndoManager group would itself occupy the next test Undo.
        #expect(!f.model.applyPrecisionEdit(["edge": "top", "to": "page"], dialog: edit,
                                            align: true, name: "Align Artwork"))
        #expect(f.document.engine.revision() == revision && f.manager.undoActionName == undoTitle)
        undo(f)
        #expect(try f.document.engine.artList(pageId: f.page.id) == made)
        undo(f)
        #expect(try f.document.engine.artList(pageId: f.page.id) == before)
    }

    @Test func escapeAnotherToolOrPageMidDragSendsNothing() throws {
        let f = try fixture("escape")
        defer { f.document.close() }
        let revision = f.document.engine.revision()
        let undoName = f.manager.undoActionName
        let before = try f.document.engine.artPathGet(artId: f.pathID)

        // Escape from the focused view, as wired in the app.
        press(f, CGPoint(x: 100, y: 100), dragTo: CGPoint(x: 200, y: 200), release: false)
        #expect(f.model.nodeDrag?.isActive == true)
        let view = LayoutPasteboardView(frame: CGRect(x: 0, y: 0, width: 10, height: 10), device: nil)
        view.onCancel = { f.model.canvasEscape() }
        let escape = try #require(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0,
            context: nil, characters: "\u{1b}", charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53))
        view.keyDown(with: escape)
        #expect(f.model.nodeDrag == nil)
        f.model.canvasMouseUp()
        #expect(f.document.engine.revision() == revision)
        #expect(f.manager.undoActionName == undoName)
        #expect(try f.document.engine.artPathGet(artId: f.pathID) == before)
        // A second Escape drops the node selection, a third the path's.
        #expect(f.model.selectedNodeIDs == [1])
        #expect(f.model.canvasEscape())
        #expect(f.model.selectedNodeIDs.isEmpty)

        // Another tool mid-drag.
        press(f, CGPoint(x: 100, y: 100), dragTo: CGPoint(x: 200, y: 200), release: false)
        #expect(f.model.chooseTool(.select))
        #expect(f.model.nodeDrag == nil)
        f.model.canvasMouseUp()
        #expect(f.document.engine.revision() == revision)

        // Another page mid-drag: the path is no longer the one edited.
        let other = try #require(step(f) { f.model.addPage(.a5, landscape: false) })
        let afterPage = f.document.engine.revision()
        f.model.select(f.page.id)
        f.model.pasteboard = LayoutPasteboard(zoom: 1)
        f.model.setSelection([f.pathID])
        #expect(f.model.chooseTool(.anchor))
        press(f, CGPoint(x: 100, y: 100), dragTo: CGPoint(x: 200, y: 200), release: false)
        f.model.select(other.id)
        #expect(f.model.nodeDrag == nil, "another page drops the drag")
        f.model.canvasMouseUp()
        #expect(f.document.engine.revision() == afterPage)
        #expect(try f.document.engine.artPathGet(artId: f.pathID) == before)
        #expect(f.model.nodeDrawing(f.geometry).isEmpty)
    }

    @Test func theModeButtonsConvertTheSelectedNodeOneStepEach() throws {
        let f = try fixture("modes")
        defer { f.document.close() }
        // Insert a node mid-curve: smooth, both handles; it is selected.
        #expect(step(f) { f.model.insertNode(after: 1, t: 0.5) })
        #expect(f.manager.undoActionName == "Add Anchor")
        #expect(f.model.selectedNodeIDs == [3])
        #expect(f.model.selectedNode?.mode == .smooth)
        let revision = f.document.engine.revision()
        // The issue's click path: Corner → Smooth → Symmetric, one step each.
        for mode in [LayoutNodeMode.corner, .smooth, .symmetric] {
            #expect(step(f) { f.model.setNodeMode(mode) })
            #expect(f.manager.undoActionName == "Convert to \(mode.title)")
            #expect(try pageNodes(f)[3]?.mode == mode)
            #expect(f.model.selectedNode?.mode == mode, "the bar shows the engine's mode")
        }
        #expect(f.document.engine.revision() == revision + 3)
        // Symmetric made the handles mirror each other through the anchor.
        let node = try #require(try pageNodes(f)[3])
        let i = try #require(node.inHandle), o = try #require(node.outHandle)
        #expect(abs(Double(i.x + o.x) - 2 * Double(node.p.x)) < 1e-9)
        #expect(abs(Double(i.y + o.y) - 2 * Double(node.p.y)) < 1e-9)
        // ⌘Z takes back the last conversion only.
        undo(f)
        #expect(try pageNodes(f)[3]?.mode == .smooth)
        #expect(step(f) { f.model.setNodeMode(.symmetric) })
        // Without a node selected the buttons do nothing.
        f.model.selectNodes([])
        #expect(!f.model.setNodeMode(.corner))
        // A drawn path shows its nodes' marks: two corners and a symmetric node.
        f.model.selectNodes([3])
        let drawing = f.model.nodeDrawing(f.geometry)
        #expect(drawing.corners.count == 2 && drawing.diamonds.count == 1 && drawing.handleDots.count == 2)
    }

    @Test func typingHandleUsesPageUnitsAcrossZoomAndRejectsObsoleteInput() throws {
        let f = try fixture("handle")
        defer { f.document.close() }
        let m = f.model
        m.unit = .points
        m.selectNodes([1])
        let origin = try #require(m.gestureOrigin())
        let original = try #require(try pageNodes(f)[1]?.outHandle)
        #expect(!m.commitNodeCoordinate("80", vertical: true, part: .inHandle))
        #expect(step(f) { m.commitNodeCoordinate("85", vertical: true, observed: origin, part: .outHandle) })
        #expect(f.manager.undoActionName == "Move Handle")
        m.pasteboard = LayoutPasteboard(zoom: 2)
        #expect(m.selectedNode?.outHandle == CGPoint(x: 130, y: 85))
        let revision = f.document.engine.revision()
        #expect(!m.commitNodeCoordinate("70", vertical: true, observed: origin, part: .outHandle))
        #expect(f.document.engine.revision() == revision)
        #expect(f.manager.undoActionName == "Move Handle")
        #expect(step(f) { m.commitNodeCoordinate("135", vertical: false, part: .outHandle) })
        #expect(m.selectedNode?.outHandle == CGPoint(x: 135, y: 85))
        undo(f)
        #expect(try pageNodes(f)[1]?.outHandle == CGPoint(x: 130, y: 85))
        undo(f)
        let restored = try #require(try pageNodes(f)[1]?.outHandle)
        #expect(restored == original)
        #expect(f.manager.undoActionName == "Add Path")
    }

    @Test func typingX50MillimetresRoundTripsToArtPathGet() throws {
        let f = try fixture("numeric")
        defer { f.document.close() }
        f.model.unit = .millimetres
        press(f, CGPoint(x: 180, y: 100))
        #expect(f.model.selectedNode?.id == 2)
        let revision = f.document.engine.revision()
        #expect(step(f) { f.model.commitNodeCoordinate("50", vertical: false) })
        #expect(f.document.engine.revision() == revision + 1)
        #expect(f.manager.undoActionName == "Move Anchor")
        let node = try #require(try pageNodes(f)[2])
        #expect(abs(Double(node.p.x) - 50 * 72 / 25.4) < 1e-9)
        #expect(node.p.y == 100, "y is kept")
        #expect(f.model.unit.format(Double(node.p.x)) == "50", "the field shows what was typed")
        // The engine's JSON says the same as the field.
        let json = try #require(JSONSerialization.jsonObject(
            with: Data(try f.document.engine.artPathGet(artId: f.pathID).utf8)) as? [String: Any])
        let pageNode = try #require((json["page_nodes"] as? [[String: Any]])?.last)
        #expect((pageNode["p"] as? [Double])?.first.map { abs($0 - 50 * 72 / 25.4) < 1e-9 } == true)
        // Not a length: refused before the engine, nothing changes.
        #expect(!f.model.commitNodeCoordinate("fifty", vertical: true))
        #expect(f.model.errorMessage != nil)
        #expect(f.document.engine.revision() == revision + 1)
    }

    @Test func aChoosesTheAnchorToolAndTheBarEditsTheSubpaths() throws {
        let f = try fixture("bar")
        defer { f.document.close() }
        f.model.chooseTool(.select)
        let view = LayoutPasteboardView(frame: CGRect(x: 0, y: 0, width: 10, height: 10), device: nil)
        view.onTool = { f.model.chooseTool($0) }
        let a = try #require(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0,
            context: nil, characters: "a", charactersIgnoringModifiers: "a", isARepeat: false, keyCode: 0))
        view.keyDown(with: a)
        #expect(f.model.tool == .anchor)
        #expect(f.model.overlayDrawing(f.geometry) == LayoutSelectionDrawing(), "nodes, not resize handles")

        // Close, then open the path; reverse it; each one step.
        press(f, CGPoint(x: 100, y: 100))
        #expect(step(f) { f.model.toggleSubpathClosed() })
        #expect(f.manager.undoActionName == "Close Path")
        #expect(f.model.anchorPath?.closed == [true])
        #expect(step(f) { f.model.toggleSubpathClosed() })
        #expect(f.manager.undoActionName == "Open Path")
        #expect(step(f) { f.model.reversePath() })
        #expect(f.manager.undoActionName == "Reverse Path Direction")
        #expect(f.model.anchorPath?.nodes.map(\.id) == [2, 1])
        // A double-click on the outline adds a node there.
        let mid = LayoutAnchorPath.cubic([CGPoint(x: 100, y: 100), CGPoint(x: 130, y: 90),
                                          CGPoint(x: 150, y: 130), CGPoint(x: 180, y: 100)], 0.5)
        #expect(step(f) { f.model.canvasDoubleClick(at: f.geometry.viewPoint(mid)) })
        #expect(f.model.anchorPath?.nodes.count == 3)
        // Split there, then join the two ends back.
        let added = try #require(f.model.selectedNode?.id)
        #expect(step(f) { f.model.splitAtNode() })
        #expect(f.model.anchorPath?.closed == [false, false])
        let copy = try #require(f.model.anchorPath?.nodes.map(\.id).max())
        f.model.selectNodes([added, copy])
        #expect(step(f) { f.model.joinNodes() })
        #expect(f.manager.undoActionName == "Join Path")
        #expect(f.model.anchorPath?.closed == [false])
        // Delete with two nodes selected (the Join set-up) refuses and
        // keeps the path; so does Delete during a node press.
        let ends = try #require(f.model.anchorPath?.nodes.map(\.id))
        f.model.selectNodes([try #require(ends.first), try #require(ends.last)])
        let revision = f.document.engine.revision()
        #expect(step(f) { f.model.canvasDelete() })
        #expect(f.model.errorMessage != nil)
        #expect(f.document.engine.revision() == revision)
        #expect(f.model.anchorPath?.nodes.count == 3)
        #expect(f.document.state.selectedArtIDs == [f.pathID])
        f.model.selectNodes([])
        f.model.clearError()
        press(f, try #require(f.model.anchorPath?.nodes.first?.p), release: false)
        #expect(f.model.nodeDrag != nil)
        #expect(step(f) { f.model.canvasDelete() })
        #expect(f.document.engine.revision() == revision)
        #expect(f.model.anchorPath?.nodes.count == 3)
        step(f) { f.model.canvasMouseUp() }
        // Delete removes the selected node, not the path.
        f.model.selectNodes([added])
        #expect(step(f) { f.model.canvasDelete() })
        #expect(f.manager.undoActionName == "Delete Anchor")
        #expect(f.model.anchorPath?.nodes.count == 2)
        #expect(f.document.state.selectedArtIDs == [f.pathID])
    }
}

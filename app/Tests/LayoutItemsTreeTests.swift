// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// Groups and the Items on This Page tree (#855): ⌘G and ⇧⌘G are one undo
/// step each, a locked group's drag on the page is refused with the
/// engine's reason, isolation scopes clicks, the marquee and Select All to
/// a group's children, and a drag in the list restacks through the engine.
@MainActor @Suite(.serialized)
struct LayoutItemsTreeTests {
    private struct Fixture {
        let document: MapDocument
        let model: LayoutWorkspaceModel
        let manager: UndoManager
        let page: LayoutPageSummary
        let geometry: LayoutPageGeometry
    }

    /// An A4 page at 100 % in a 900 × 1000 pt canvas with three
    /// rectangles, bottom first; each edit its own undo group.
    private func fixture(_ name: String) throws -> (Fixture, [String]) {
        let document = MapDocument()
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let defaults = try #require(UserDefaults(suiteName: "855-\(name)-\(UUID().uuidString)"))
        let model = LayoutWorkspaceModel(document: document, defaults: defaults)
        model.canvasSize = CGSize(width: 900, height: 1000)
        manager.beginUndoGrouping()
        let page = try #require(model.addPage(.a4, landscape: false))
        manager.endUndoGrouping()
        model.pasteboard = LayoutPasteboard(zoom: 1)
        let f = Fixture(document: document, model: model, manager: manager, page: page,
                        geometry: try #require(model.pageGeometry))
        let ids = try [[100.0, 100.0], [180.0, 120.0], [300.0, 300.0]].enumerated().map { i, at in
            try rect(f, "R\(i + 1)", at: at)
        }
        return (f, ids)
    }

    private func step<T>(_ f: Fixture, _ body: () throws -> T) rethrows -> T {
        f.manager.beginUndoGrouping()
        defer { f.manager.endUndoGrouping() }
        return try body()
    }

    private func rect(_ f: Fixture, _ name: String, at: [Double]) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: ["name": name, "at_pt": at, "size_pt": [60, 40],
                                                               "fill": "#8e8e93"])
        let spec = try #require(String(data: data, encoding: .utf8))
        var id: String?
        step(f) {
            #expect(f.document.performEngineEdit("Add Rectangle") { engine in
                let record = try engine.artAddRect(pageId: f.page.id, specJson: spec)
                id = (try JSONSerialization.jsonObject(with: Data(record.utf8)) as? [String: Any])
                    .flatMap { $0["node"] as? [String: Any] }?["id"] as? String
                return true
            })
        }
        return try #require(id)
    }

    private func pagesJSON(_ f: Fixture) throws -> String {
        let project = try JSONSerialization.jsonObject(with: Data(try f.document.engine.projectJson().utf8))
        let pages = try #require((project as? [String: Any])?["pages"])
        let data = try JSONSerialization.data(withJSONObject: pages, options: [.sortedKeys])
        return try #require(String(data: data, encoding: .utf8))
    }

    @Test func commandGAndShiftCommandGAreOneUndoStepEach() throws {
        let (f, ids) = try fixture("group")
        defer { f.document.close() }
        let flat = try pagesJSON(f)
        f.model.selectItems([ids[0], ids[1]])
        #expect(f.model.canGroup && !f.model.canUngroup)
        let revision = f.document.engine.revision()
        step(f) { #expect(f.model.groupSelection()) }
        #expect(f.document.engine.revision() == revision + 1, "one engine edit")
        #expect(f.manager.undoActionName == "Group")
        let group = try #require(f.model.selection.items.first)
        #expect(group.kind == .group && group.name == "Group 1")
        // The tree, top first: the group takes R2's place under R3, with
        // R2 over R1 inside it.
        let tree = LayoutItemNode.tree(f.model.pageItems)
        #expect(tree.map(\.item.name) == ["R3", "Group 1"])
        #expect(tree[1].children?.map(\.item.name) == ["R2", "R1"])
        let grouped = try pagesJSON(f)
        #expect(f.model.canUngroup)
        step(f) { #expect(f.model.ungroupSelection()) }
        #expect(f.manager.undoActionName == "Ungroup")
        #expect(Set(f.document.state.selectedArtIDs) == [ids[0], ids[1]])
        #expect(try pagesJSON(f) == flat, "an identity group ungroups to the same tree")
        // Undo the ungroup: the identical tree, then the group goes.
        f.manager.undo(); f.document.consumeNativeHistory()
        #expect(try pagesJSON(f) == grouped)
        f.manager.undo(); f.document.consumeNativeHistory()
        #expect(try pagesJSON(f) == flat)
    }

    @Test func aLockedGroupsDragIsRefusedWithTheReason() throws {
        let (f, ids) = try fixture("locked")
        defer { f.document.close() }
        f.model.selectItems([ids[0], ids[1]])
        step(f) { _ = f.model.groupSelection() }
        let group = try #require(f.model.selection.items.first)
        step(f) { #expect(f.model.setLocked(group, true)) }
        #expect(f.manager.undoActionName == "Lock Item")
        f.model.deselectAll()
        let before = try pagesJSON(f)
        let revision = f.document.engine.revision()
        // A press on R1, inside the locked group: it is hit (not a
        // marquee), and the move is refused with the engine's words.
        let start = CGPoint(x: 120, y: 120)
        f.model.beginDrag(at: f.geometry.viewPoint(start), extend: false)
        guard case .move = f.model.drag?.kind else {
            Issue.record("a press on a locked group did not start a move"); return
        }
        f.model.updateDrag(to: f.geometry.viewPoint(CGPoint(x: 160, y: 140)), constrained: false)
        step(f) { #expect(!f.model.commitDrag()) }
        #expect(f.model.errorMessage == "artwork “Group 1” is locked")
        #expect(f.document.engine.revision() == revision)
        #expect(try pagesJSON(f) == before)
    }

    @Test func isolationScopesClicksMarqueeAndSelectAllToTheGroup() throws {
        let (f, ids) = try fixture("isolate")
        defer { f.document.close() }
        f.model.selectItems([ids[0], ids[1]])
        step(f) { _ = f.model.groupSelection() }
        let group = try #require(f.model.selection.items.first).id
        // On the page a click inside R1 selects the group.
        f.model.select(at: CGPoint(x: 120, y: 120), extend: false)
        #expect(f.document.state.selectedArtIDs == [group])
        // A double-click on it isolates it: clicks then take its children.
        #expect(f.model.isolate(at: f.geometry.viewPoint(CGPoint(x: 120, y: 120))))
        #expect(f.model.isolatedGroupID == group)
        f.model.select(at: CGPoint(x: 120, y: 120), extend: false)
        #expect(f.document.state.selectedArtIDs == [ids[0]])
        f.model.selectAll()
        #expect(Set(f.document.state.selectedArtIDs) == [ids[0], ids[1]], "not R3")
        // A marquee over everything takes the children only.
        f.model.deselectAll()
        f.model.beginDrag(at: f.geometry.viewPoint(CGPoint(x: 20, y: 20)), extend: false)
        f.model.updateDrag(to: f.geometry.viewPoint(CGPoint(x: 500, y: 500)), constrained: false)
        step(f) { _ = f.model.commitDrag() }
        #expect(Set(f.document.state.selectedArtIDs) == [ids[0], ids[1]])
        // Escape leaves the group, selecting it.
        #expect(f.model.cancelSelectionOrDrag())
        #expect(f.model.isolatedGroupID == nil)
        #expect(f.document.state.selectedArtIDs == [group])
        // A double-click on a rectangle isolates nothing.
        #expect(!f.model.isolate(at: f.geometry.viewPoint(CGPoint(x: 320, y: 320))))
    }

    @Test func aDragInTheListMovesThroughTheEngine() throws {
        let (f, ids) = try fixture("drop")
        defer { f.document.close() }
        // R1 dropped above R3 (in front of it): on top of the page.
        step(f) { #expect(f.model.dropItem(ids[0], on: ids[2], placement: .before)) }
        #expect(f.manager.undoActionName == "Move Item")
        #expect(LayoutItemNode.tree(f.model.pageItems).map(\.item.name) == ["R1", "R3", "R2"])
        // R1 dropped below R2: at the bottom again.
        step(f) { #expect(f.model.dropItem(ids[0], on: ids[1], placement: .after)) }
        #expect(LayoutItemNode.tree(f.model.pageItems).map(\.item.name) == ["R3", "R2", "R1"])
        // Into a group, and out of it, keeping its place on the page.
        f.model.selectItems([ids[1]])
        step(f) { _ = f.model.groupSelection() }
        let group = try #require(f.model.selection.items.first).id
        let bounds = try #require(f.model.pageItems.first { $0.id == ids[2] }).boundsPt
        step(f) { #expect(f.model.dropItem(ids[2], on: group, placement: .into)) }
        let moved = try #require(f.model.pageItems.first { $0.id == ids[2] })
        #expect(moved.parentID == group && moved.boundsPt == bounds)
        // Into itself: refused before the engine; a node that is not a
        // group takes nothing into it.
        #expect(!f.model.dropItem(group, on: group, placement: .into))
        #expect(!f.model.dropItem(ids[0], on: ids[2], placement: .into))
        // Hide and rename from the row are one step each.
        let r1 = try #require(f.model.pageItems.first { $0.id == ids[0] })
        step(f) { #expect(f.model.setVisible(r1, false)) }
        #expect(f.manager.undoActionName == "Hide Item")
        step(f) { #expect(f.model.rename(r1, to: "Title block")) }
        #expect(f.model.pageItems.first { $0.id == ids[0] }?.name == "Title block")
    }
}

extension LayoutItemsTreeTests {
    @Test func precisionNamesSelectedArtworkAndDistributesAsOneStep() throws {
        let (f, ids) = try fixture("precision")
        defer { f.document.close() }
        let m = f.model
        m.selectItems(ids)
        let before = try pagesJSON(f)
        m.presentArtworkDialog(forSelection: true)
        let dialog = try #require(m.artworkDialog)
        #expect(dialog.selectionName == "3 items")
        #expect(dialog.itemNames == ["R1", "R2", "R3"])
        #expect(dialog.bounds == m.selection.bounds)
        #expect(step(f) { m.placeArtwork(dialog, edge: "left", relativeTo: "selection", distribute: true) })
        #expect(m.selection.items.map { $0.bounds.minX } == [100, 200, 300])
        m.artworkDialog = nil
        f.manager.undo()
        #expect(try pagesJSON(f) == before)
        m.selectItems(ids)
        m.presentArtworkDialog(forSelection: true)
        let stale = try #require(m.artworkDialog)
        let second = try #require(m.selection.items.first { $0.id == ids[1] })
        #expect(step(f) { m.setLocked(second, true) })
        let locked = try pagesJSON(f)
        #expect(!m.placeArtwork(stale, edge: "top", relativeTo: "page", distribute: false))
        #expect(try pagesJSON(f) == locked)
        m.artworkDialog = nil
        m.selectItems(ids)
        m.presentArtworkDialog(forSelection: true)
        #expect(m.artworkDialog == nil)
        #expect(m.errorMessage?.contains("R2") == true)
        #expect(try pagesJSON(f) == locked)
    }

    @Test func nestedPrecisionRefusesLockedAncestryAndMixedScope() throws {
        let (f, ids) = try fixture("nested-precision")
        defer { f.document.close() }
        let m = f.model
        m.selectItems(Array(ids.prefix(2)))
        #expect(step(f) { m.groupSelection() })
        let group = try #require(m.selection.items.first)
        m.selectItems([group.id, ids[0]])
        m.presentArtworkDialog(forSelection: true)
        #expect(m.artworkDialog == nil)
        #expect(!m.canUngroup)
        m.isolate(group.id)
        m.selectItems(Array(ids.prefix(2)))
        m.presentArtworkDialog(forSelection: true)
        let two = try #require(m.artworkDialog)
        #expect(two.itemNames == ["R1", "R2"])
        #expect(two.bounds == m.selection.bounds)
        #expect(step(f) { m.placeArtwork(two, edge: "top", relativeTo: "selection", distribute: false) })
        #expect(m.selection.items.map { $0.bounds.minY } == [100, 100])
        m.artworkDialog = nil
        f.manager.undo()
        #expect(step(f) { m.setLocked(group, true) })
        m.selectItems([ids[0]])
        m.presentArtworkDialog(forSelection: true)
        #expect(m.artworkDialog == nil)
        #expect(m.errorMessage?.contains(group.name) == true)
    }
}

extension LayoutItemsTreeTests {
    @Test func lockedMemberOrTextOnPathDoesNotMoveOtherItems() throws {
        let (f, ids) = try fixture("bound-art")
        defer { f.document.close() }
        let m = f.model
        var path = ""
        var text = ""
        step(f) {
            #expect(f.document.performEngineEdit("Path and title") { engine in
                let record = try engine.artAddPath(pageId: f.page.id,
                    specJson: ##"{"svg_d":"M40 32 C120 10 200 10 260 32","stroke":"#123456"}"##)
                path = try JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8)).id
                let title = try engine.artAddText(pageId: f.page.id,
                    specJson: #"{"name":"Summit","at_pt":[40,60],"content":"Summit","font":{"family":"Helvetica","size_pt":16}}"#)
                text = try JSONDecoder().decode(LayoutArtItem.self, from: Data(title.utf8)).id
                return try engine.artTextSetFrame(artId: text, frameJson: #"{"type":"on_path","path":"\#(path)"}"#)
            })
        }
        m.selectItems([text, ids[0], ids[1]])
        let before = try pagesJSON(f)
        m.presentArtworkDialog(forSelection: true)
        #expect(m.artworkDialog == nil)
        #expect(m.errorMessage?.contains("Summit") == true)
        #expect(!m.nudge(dx: 4, dy: 0))
        #expect(try pagesJSON(f) == before)
        m.selectItems([ids[0], ids[1]])
        #expect(step(f) { m.groupSelection() })
        let group = try #require(m.selection.items.first)
        let child = try #require(m.pageItems.first { $0.id == ids[0] })
        #expect(step(f) { m.setLocked(child, true) })
        m.selectItems([group.id, ids[2]])
        let locked = try pagesJSON(f)
        m.presentArtworkDialog(forSelection: true)
        #expect(m.artworkDialog == nil)
        #expect(m.errorMessage?.contains("R1") == true)
        #expect(!m.nudge(dx: 10, dy: 0))
        #expect(try pagesJSON(f) == locked)
        #expect(f.manager.undoActionName == "Lock Item")
    }
}

extension LayoutItemsTreeTests {
    @Test func pathConstructionScopesSelectionAndLeavesTheLayerListAlone() throws {
        let (f, ids) = try fixture("path-construction")
        defer { f.document.close() }
        let m = f.model
        let layers = f.document.state.layers.map(\.id)
        m.selectItems(Array(ids.prefix(2)))
        let start = try pagesJSON(f)
        let observed = try #require(m.pathScope)
        #expect(step(f) { m.applyPathAction(.boolean("union"), scope: observed) })
        #expect(m.selection.items.first?.kind == .path)
        #expect(m.selection.ids == [ids[1]])
        #expect(m.pageItems.count == 2)
        f.manager.undo()
        #expect(try pagesJSON(f) == start)
        m.selectItems(Array(ids.prefix(2)))
        #expect(!m.applyPathAction(.compound("evenodd"), scope: observed))
        #expect(try pagesJSON(f) == start)
        let pair = try #require(m.pathScope)
        #expect(step(f) { m.applyPathAction(.compound("evenodd"), scope: pair) })
        let compound = try #require(m.pathScope)
        #expect(step(f) { m.applyPathAction(.separate, scope: compound) })
        #expect(m.selection.items.count == 2)
        f.manager.undo()
        f.manager.undo()
        #expect(try pagesJSON(f) == start)
        m.selectItems(ids)
        #expect(step(f) { m.groupSelection() })
        let grouped = try pagesJSON(f)
        func apply(_ action: StudioPathAction) throws {
            let snapshot = try #require(m.pathScope)
            #expect(step(f) { m.applyPathAction(action, scope: snapshot) })
        }
        try apply(.clip(ids[0]))
        #expect(m.selection.items.first?.clipID == ids[0])
        try apply(.releaseClip)
        #expect(try pagesJSON(f) == grouped)
        try apply(.mask(ids[1], kind: "alpha", invert: true, clip: true))
        #expect(m.selection.items.first?.groupMask?.by == ids[1])
        #expect(m.selection.items.first?.groupMask?.invert == true)
        try apply(.mask(ids[1], kind: "luminance", invert: false, clip: false))
        #expect(m.selection.items.first?.groupMask?.kind == "luminance")
        #expect(m.selection.items.first?.groupMask?.clip == false)
        let child = try #require(m.pageItems.first { $0.id == ids[2] })
        let group = m.selection.ids
        #expect(step(f) { m.setLocked(child, true) })
        m.selectItems(group)
        try apply(.releaseMask)
        let locked = try #require(m.pageItems.first { $0.id == ids[2] })
        #expect(locked.locked)
        #expect(step(f) { m.setLocked(locked, false) })
        #expect(try pagesJSON(f) == grouped)
        #expect(f.document.state.layers.map(\.id) == layers)
    }
}

extension LayoutItemsTreeTests {
    @Test func inspectorUsesTheEngineOutlineForEveryShape() throws {
        for tool in [LayoutTool.ellipse, .star, .polygon, .line] {
            let (f, ids) = try fixture("outline-" + tool.rawValue)
            defer { f.document.close() }
            let m = f.model
            #expect(m.chooseTool(tool))
            m.beginShape(at: f.geometry.viewPoint(CGPoint(x: 120, y: 118)))
            m.dragShape(to: f.geometry.viewPoint(CGPoint(x: 180, y: 180)), shift: false)
            #expect(step(f) { m.finishShape() })
            let child = try #require(m.selection.items.first)
            #expect(child.canClip == (tool != .line))
            #expect(m.chooseTool(.select))
            m.selectItems([ids[0], child.id])
            let scope = try #require(m.pathScope)
            #expect(scope.operands)
            #expect(scope.closedOperands == (tool != .line))
            let operation: StudioPathAction = tool == .line ? .compound("nonzero") : .boolean("union")
            #expect(step(f) { m.applyPathAction(operation, scope: scope) })
            #expect(m.selection.items.first?.kind == .path)
        }
    }
}

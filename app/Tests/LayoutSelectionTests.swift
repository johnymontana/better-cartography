// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

/// Selecting, moving and resizing page items (#849): the engine's hit test
/// targets, a gesture previews and commits one `art_transform` when the
/// button comes up, Escape sends nothing, nudges and Delete are one undo
/// step each, and the selection reaches the engine as host context.
@MainActor @Suite(.serialized)
struct LayoutSelectionTests {
    private let mm = LayoutUnits.pointsPerMillimetre

    private struct Fixture {
        let document: MapDocument
        let model: LayoutWorkspaceModel
        let manager: UndoManager
        let page: LayoutPageSummary
        let geometry: LayoutPageGeometry
    }

    private func json(_ object: [String: Any]) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
        return try #require(String(data: data, encoding: .utf8))
    }

    /// An A4 page at 100 % in a 900 × 1000 pt canvas; each edit its own
    /// undo group, as each event is in the app.
    private func fixture(_ name: String) throws -> Fixture {
        let document = MapDocument()
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let defaults = try #require(UserDefaults(suiteName: "849-\(name)-\(UUID().uuidString)"))
        let model = LayoutWorkspaceModel(document: document, defaults: defaults)
        model.canvasSize = CGSize(width: 900, height: 1000)
        manager.beginUndoGrouping()
        let page = try #require(model.addPage(.a4, landscape: false))
        manager.endUndoGrouping()
        model.pasteboard = LayoutPasteboard(zoom: 1)
        let geometry = try #require(model.pageGeometry)
        return Fixture(document: document, model: model, manager: manager, page: page, geometry: geometry)
    }

    /// Run `body` as one undo group, as one event is in the app.
    private func step<T>(_ f: Fixture, _ body: () throws -> T) rethrows -> T {
        f.manager.beginUndoGrouping()
        defer { f.manager.endUndoGrouping() }
        return try body()
    }

    @Test func globalSpotTitleUpdatesOnceAndRejectsAnOutdatedEdit() throws {
        let f = try fixture("swatches")
        let engine = f.document.engine
        let spec = #"{"name":"Title","at_pt":[40,60],"content":"Larkspur Range","font":{"family":"Helvetica","size_pt":24}}"#
        var id: String?
        step(f) {
            #expect(f.document.performEngineEdit("Add Title") { engine in
                let record = try engine.artAddText(pageId: f.page.id, specJson: spec)
                let root = try JSONSerialization.jsonObject(with: Data(record.utf8)) as? [String: Any]
                id = (root?["node"] as? [String: Any])?["id"] as? String
                return true
            })
        }
        let title = try #require(id)
        f.model.setSelection([title])
        let sheet = LayoutColorModel(layout: f.model)
        sheet.select(nil)
        sheet.name = "Reflex Blue"
        sheet.ink.mode = "Spot"
        sheet.ink.hex = "#001489"
        step(f) { sheet.save() }
        let blue = try #require(sheet.current)
        #expect(blue.global && engine.swatchList().contains(blue.id))
        step(f) { sheet.apply() }
        #expect(sheet.error == nil)
        #expect(sheet.linked.count == 1)
        #expect(sheet.linked.first?.hasPrefix("Page 1 · ") == true)
        #expect(sheet.linked.first?.hasSuffix("Title · Fill (slot 1)") == true)
        let before = try engine.artAppearanceGet(artId: title)
        #expect(before.contains(blue.id))
        sheet.ink.hex = "#190d76"
        step(f) { sheet.save() }
        #expect(try engine.artAppearanceGet(artId: title).lowercased().contains("#190d76"))
        f.manager.undo()
        f.document.consumeNativeHistory()
        #expect(try engine.artAppearanceGet(artId: title) == before)
        sheet.name = "Old review"
        let revision = engine.revision()
        step(f) { sheet.save() }
        #expect(sheet.error != nil)
        #expect(engine.revision() == revision)
        #expect(!engine.swatchList().contains("Old review"))
    }

    /// A named rectangle at `at` (page points), `size` points large.
    @discardableResult
    private func rect(_ f: Fixture, _ name: String, at: [Double], size: [Double]) throws -> String {
        let spec = try json(["name": name, "at_pt": at, "size_pt": size, "fill": "#8e8e93"])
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

    private func item(_ f: Fixture, _ id: String) throws -> LayoutArtItem {
        try JSONDecoder().decode(LayoutArtItem.self, from: Data(try f.document.engine.artGet(artId: id).utf8))
    }

    private func view(_ f: Fixture, _ x: Double, _ y: Double) -> CGPoint {
        f.geometry.viewPoint(CGPoint(x: x, y: y))
    }

    /// A pointer gesture from page point `from` to `to`, in steps.
    private func drag(_ f: Fixture, from: CGPoint, to: CGPoint, shift: Bool = false, commit: Bool = true) {
        // Shift is held from the press, as a person holds it.
        f.model.beginDrag(at: f.geometry.viewPoint(from), extend: shift)
        for t in [0.25, 0.5, 0.75, 1.0] {
            let p = CGPoint(x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t)
            f.model.updateDrag(to: f.geometry.viewPoint(p), constrained: shift)
        }
        if commit { step(f) { _ = f.model.commitDrag() } }
    }

    @Test func reviewedSVGCanBeCancelledAndAppliedWithoutRereadingTheFile() async throws {
        let f = try fixture("svg-review")
        defer { f.document.close() }
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".svg")
        defer { try? FileManager.default.removeItem(at: file) }
        let svg = """
            <svg xmlns="http://www.w3.org/2000/svg" width="60" height="20">
              <text id="title" x="2" y="18" font-family="Helvetica">Atlas</text>
              <image href="https://example.invalid/map" width="10" height="10"/>
            </svg>
            """
        try Data(svg.utf8).write(to: file)
        let origin = try #require(f.model.gestureOrigin())
        let cancel = f.model.importSVG(file, origin: origin) { report in
            #expect(report.supported.contains { $0.tag == "text" })
            #expect(report.externalRefs.count == 1)
            return false
        }
        let declined = await cancel?.value
        #expect(declined == false)
        #expect(f.document.engine.revision() == origin.revision)
        #expect(f.model.pageItems.isEmpty)

        let apply = f.model.importSVG(file, origin: origin) { _ in
            try? Data("no longer an SVG".utf8).write(to: file)
            return true
        }
        f.manager.beginUndoGrouping()
        let applied = await apply?.value
        f.manager.endUndoGrouping()
        #expect(applied == true)
        #expect(f.model.selection.items.count == 1)
        let records = try f.document.engine.artList(pageId: f.page.id)
        #expect(records.contains("Atlas"))
        let ids = f.model.pageItems.map(\.id)
        // Apply the native history receipts before reading the workspace's
        // page-generation cache, just as the application does on its next turn.
        f.manager.undo()
        f.document.consumeNativeHistory()
        let undone = try f.document.engine.artList(pageId: f.page.id)
        #expect(LayoutArtItem.decodeList(undone).isEmpty)
        #expect(f.model.pageItems.isEmpty)
        f.manager.redo()
        f.document.consumeNativeHistory()
        #expect(f.model.pageItems.map(\.id) == ids)
        #expect(!ids.isEmpty)

        try Data(svg.utf8).write(to: file)
        let current = try #require(f.model.gestureOrigin())
        let count = f.model.pageItems.count
        let stale = f.model.importSVG(file, origin: current) { _ in
            _ = try? self.rect(f, "Added while reviewing", at: [40, 60], size: [20, 20])
            return true
        }
        let changed = await stale?.value
        #expect(changed == false)
        #expect(f.model.pageItems.count == count + 1)
    }

    // MARK: Selection

    @Test func aClickSelectsTheTopmostItemAndShiftTogglesIt() throws {
        let f = try fixture("click")
        defer { f.document.close() }
        let a = try rect(f, "Lower", at: [100, 100], size: [100, 60])
        let b = try rect(f, "Upper", at: [150, 120], size: [100, 60])
        let revision = f.document.engine.revision()

        // The overlap hits the upper item (the engine's topmost-first order).
        f.model.select(at: CGPoint(x: 160, y: 130), extend: false)
        #expect(f.document.state.selectedArtIDs == [b])
        f.model.select(at: CGPoint(x: 110, y: 110), extend: false)
        #expect(f.document.state.selectedArtIDs == [a])
        f.model.select(at: CGPoint(x: 240, y: 170), extend: true)
        #expect(f.document.state.selectedArtIDs == [a, b])
        // The union of the records' bounds: mixed-selection bounds.
        #expect(f.model.selection.bounds == CGRect(x: 100, y: 100, width: 150, height: 80))
        f.model.select(at: CGPoint(x: 110, y: 110), extend: true)
        #expect(f.document.state.selectedArtIDs == [b])
        // Shift over nothing keeps the selection; a plain click clears it.
        f.model.select(at: CGPoint(x: 500, y: 700), extend: true)
        #expect(f.document.state.selectedArtIDs == [b])
        f.model.select(at: CGPoint(x: 500, y: 700), extend: false)
        #expect(f.document.state.selectedArtIDs.isEmpty)
        #expect(f.document.engine.revision() == revision, "selection edits nothing")

        // Pressed and released without moving on an item of a multiple
        // selection: just it is selected, and nothing is sent.
        f.document.state.selectedArtIDs = [a, b]
        drag(f, from: CGPoint(x: 110, y: 110), to: CGPoint(x: 110.5, y: 110))
        #expect(f.document.state.selectedArtIDs == [a])
        #expect(f.document.engine.revision() == revision)
    }

    @Test func theMarqueeTakesTheShownUnlockedItemsItMeets() throws {
        let f = try fixture("marquee")
        defer { f.document.close() }
        let a = try rect(f, "A", at: [50, 50], size: [40, 40])
        let b = try rect(f, "B", at: [150, 50], size: [40, 40])
        let locked = try rect(f, "Locked", at: [100, 60], size: [20, 20])
        _ = try rect(f, "Far", at: [400, 600], size: [40, 40])
        step(f) { #expect(f.document.performEngineEdit("Lock") { try $0.artSetLocked(artId: locked, locked: true) }) }

        // From the paper left of A to inside B: A, B (touched), not the
        // locked one between them, nor the far one.
        drag(f, from: CGPoint(x: 20, y: 20), to: CGPoint(x: 155, y: 70))
        #expect(Set(f.document.state.selectedArtIDs) == [a, b])
        #expect(f.model.drag == nil)

        let rects = [LayoutArtItem(id: "x", name: "Rule", boundsPt: [0, 10, 100, 10])]
        #expect(LayoutPageSelection.marquee(CGRect(x: 40, y: 0, width: 5, height: 20), items: rects) == ["x"],
                "a box with no height is met at its edge")
    }

    @Test func selectAllSkipsHiddenAndLockedItems() throws {
        let f = try fixture("all")
        defer { f.document.close() }
        let shown = try rect(f, "Shown", at: [10, 10], size: [20, 20])
        let hidden = try rect(f, "Hidden", at: [40, 10], size: [20, 20])
        let locked = try rect(f, "Locked", at: [70, 10], size: [20, 20])
        step(f) { #expect(f.document.performEngineEdit("Hide") { try $0.artSet(artId: hidden, patchJson: #"{"visible":false}"#) }) }
        step(f) { #expect(f.document.performEngineEdit("Lock") { try $0.artSetLocked(artId: locked, locked: true) }) }
        f.model.selectAll()
        #expect(f.document.state.selectedArtIDs == [shown])
        // ⌘A on the focused page view does the same, through the menu's
        // `selectAll:` action and the responder chain.
        f.model.deselectAll()
        let view = LayoutPasteboardView(frame: CGRect(x: 0, y: 0, width: 10, height: 10), device: nil)
        view.onSelectAll = { f.model.selectAll() }
        #expect(NSApplication.shared.sendAction(#selector(NSResponder.selectAll(_:)), to: view, from: nil))
        #expect(f.document.state.selectedArtIDs == [shown])
    }

    // MARK: Move and resize

    @Test func aDragIsOneUndoStepSentOnlyWhenTheButtonComesUp() throws {
        let f = try fixture("drag")
        defer { f.document.close() }
        let id = try rect(f, "Box", at: [100, 100], size: [50, 30])
        let before = try item(f, id)
        let revision = f.document.engine.revision()

        // 10 mm across, in steps: nothing reaches the engine until mouse-up.
        f.model.beginDrag(at: view(f, 120, 110), extend: false)
        #expect(f.document.state.selectedArtIDs == [id], "pressing an item selects it")
        for x in stride(from: 121.0, through: 120 + 10 * mm, by: 3) {
            f.model.updateDrag(to: view(f, x, 110), constrained: false)
            #expect(f.document.engine.revision() == revision)
        }
        f.model.updateDrag(to: view(f, 120 + 10 * mm, 110), constrained: false)
        let preview = try #require(f.model.selectionDrawing(f.geometry).preview)
        #expect(abs(Double(preview.minX) - Double(f.geometry.viewPoint(CGPoint(x: 100 + 10 * mm, y: 0)).x)) < 1e-6)
        #expect(try item(f, id) == before, "the preview is the overlay's only")
        step(f) { #expect(f.model.commitDrag()) }
        #expect(f.document.engine.revision() == revision + 1, "one engine edit")
        #expect(f.manager.undoActionName == "Move Artwork")
        let moved = try item(f, id)
        #expect(abs(moved.transform[4] - (before.transform[4] + 10 * mm)) < 1e-9)
        #expect(moved.transform[5] == before.transform[5])

        // One undo puts it back.
        f.manager.undo()
        f.document.consumeNativeHistory()
        #expect(try item(f, id) == before)

        // The same move as `carto art move <id> --by 10mm,0` sends gives
        // the same transform.
        let request = try json(["art_ids": [id], "op": ["type": "move", "dx_pt": 10 * mm, "dy_pt": 0]])
        step(f) { #expect(f.document.performEngineEdit("Move") { _ = try $0.artTransform(requestJson: request); return true }) }
        let again = try item(f, id).transform
        #expect(zip(again, moved.transform).allSatisfy { abs($0 - $1) < 1e-9 }, "\(again) vs \(moved.transform)")
    }

    @Test func escapeMidDragSendsNothingAndLeavesNoUndoStep() throws {
        let f = try fixture("escape")
        defer { f.document.close() }
        let id = try rect(f, "Box", at: [100, 100], size: [50, 30])
        f.document.state.selectedArtIDs = [id]
        let before = try f.document.engine.artGet(artId: id)
        let revision = f.document.engine.revision()
        let undoName = f.manager.undoActionName

        // Mid-move.
        drag(f, from: CGPoint(x: 110, y: 110), to: CGPoint(x: 200, y: 160), commit: false)
        #expect(f.model.selectionDrawing(f.geometry).preview != nil)
        #expect(f.model.cancelSelectionOrDrag())
        #expect(f.model.drag == nil && f.model.selectionDrawing(f.geometry).preview == nil)
        #expect(f.document.state.selectedArtIDs == [id], "Escape mid-drag keeps the selection")
        // Mid-resize, on the bottom-right handle.
        drag(f, from: CGPoint(x: 150, y: 130), to: CGPoint(x: 260, y: 200), shift: true, commit: false)
        guard case .resize(.bottomRight) = f.model.drag?.kind else {
            Issue.record("the handle press did not start a resize"); return
        }
        // Escape reaches the model from the focused view.
        let view = LayoutPasteboardView(frame: CGRect(x: 0, y: 0, width: 10, height: 10), device: nil)
        view.onCancel = { f.model.cancelSelectionOrDrag() }
        view.cancelOperation(nil)
        #expect(f.model.drag == nil)
        // The button coming up after Escape sends nothing. (No undo group
        // is open: an engine edit here would raise, as an undo registration
        // outside a group does with `groupsByEvent` off.)
        #expect(f.model.commitDrag())
        #expect(try f.document.engine.artGet(artId: id) == before)
        #expect(f.document.engine.revision() == revision)
        #expect(f.manager.undoActionName == undoName)

        // Escape when idle deselects.
        view.cancelOperation(nil)
        #expect(f.document.state.selectedArtIDs.isEmpty)
    }

    @Test func shiftDraggingAHandleKeepsTheAspectRatio() throws {
        let f = try fixture("aspect")
        defer { f.document.close() }
        let id = try rect(f, "Box", at: [100, 100], size: [80, 30])
        f.document.state.selectedArtIDs = [id]
        let revision = f.document.engine.revision()
        // The bottom-right handle, pulled further across than down.
        drag(f, from: CGPoint(x: 180, y: 130), to: CGPoint(x: 260, y: 140), shift: true)
        #expect(f.document.engine.revision() == revision + 1)
        #expect(f.manager.undoActionName == "Resize Artwork")
        let b = try item(f, id).boundsPt
        let (w, h) = (b[2] - b[0], b[3] - b[1])
        #expect(abs(w - 160) < 0.01 && abs(h - 60) < 0.01, "\(w) × \(h)")
        #expect(abs(w / h - 80.0 / 30.0) * h < 0.01)
        // The opposite handle stayed where it was.
        #expect(abs(b[0] - 100) < 0.01 && abs(b[1] - 100) < 0.01)

        // Without Shift an edge handle scales its own axis; pulled past
        // the opposite edge, the factor is clamped, never 0 or negative.
        f.manager.undo(); f.document.consumeNativeHistory()
        drag(f, from: CGPoint(x: 180, y: 115), to: CGPoint(x: 20, y: 115))
        let clamped = try item(f, id).boundsPt
        #expect(abs(clamped[0] - 100) < 0.01 && clamped[2] - clamped[0] >= LayoutDrag.minimumSizePt - 1e-9)
        #expect(abs((clamped[3] - clamped[1]) - 30) < 0.01, "the other axis is untouched")
        let t = try item(f, id).transform
        #expect(t[0] > 0 && t[3] > 0)
    }

    // MARK: Keyboard

    @Test func nudgesAreOneStepEachAndTotalAsTheCLIMoves() throws {
        let f = try fixture("nudge")
        defer { f.document.close() }
        let id = try rect(f, "Box", at: [100, 100], size: [50, 30])
        let before = try item(f, id)
        #expect(!f.model.nudge(dx: 1, dy: 0), "nothing selected")
        f.document.state.selectedArtIDs = [id]
        let revision = f.document.engine.revision()
        // Ten Shift-→ from the focused view: 100 pt (`art move --by 100pt,0`).
        let view = LayoutPasteboardView(frame: CGRect(x: 0, y: 0, width: 10, height: 10), device: nil)
        view.onNudge = { dx, dy in f.model.nudge(dx: dx, dy: dy) }
        let shiftRight = try #require(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: .shift, timestamp: 0, windowNumber: 0,
            context: nil, characters: "\u{F703}", charactersIgnoringModifiers: "\u{F703}", isARepeat: false, keyCode: 124))
        for _ in 0..<10 { step(f) { view.keyDown(with: shiftRight) } }
        #expect(f.document.engine.revision() == revision + 10, "one step per nudge")
        #expect(abs(try item(f, id).transform[4] - (before.transform[4] + 100)) < 1e-9)
        // ↑ by 1 pt moves up the page (y down).
        step(f) { #expect(f.model.nudge(dx: 0, dy: -1)) }
        #expect(abs(try item(f, id).transform[5] - (before.transform[5] - 1)) < 1e-9)
        f.manager.undo(); f.document.consumeNativeHistory()
        #expect(abs(try item(f, id).transform[5] - before.transform[5]) < 1e-9)
        #expect(abs(try item(f, id).transform[4] - (before.transform[4] + 100)) < 1e-9, "one undo is one nudge")
    }

    @Test func deleteRemovesTheSelectionAsOneStep() throws {
        let f = try fixture("delete")
        defer { f.document.close() }
        let a = try rect(f, "A", at: [10, 10], size: [20, 20])
        let b = try rect(f, "B", at: [40, 10], size: [20, 20])
        let c = try rect(f, "C", at: [70, 10], size: [20, 20])
        f.document.state.selectedArtIDs = [a, b]
        let revision = f.document.engine.revision()
        step(f) { #expect(f.model.deleteSelection()) }
        #expect(f.document.engine.revision() == revision + 1)
        #expect(f.manager.undoActionName == "Delete Artwork")
        #expect(f.model.pageItems.map(\.id) == [c])
        #expect(f.document.state.selectedArtIDs.isEmpty)
        f.manager.undo(); f.document.consumeNativeHistory()
        #expect(f.model.pageItems.map(\.id) == [a, b, c])
        // A redo removes them again and the document prunes a selection
        // that named them.
        f.document.state.selectedArtIDs = [a, c]
        f.manager.redo(); f.document.consumeNativeHistory()
        #expect(f.document.state.selectedArtIDs == [c])
    }

    @Test func editableClipboardCarriesAGroupBetweenPagesAndPublishesBothImageTypes() async throws {
        let f = try fixture("clipboard")
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally(); f.document.close() }
        let a = try rect(f, "Left", at: [10, 20], size: [30, 20])
        let b = try rect(f, "Right", at: [50, 20], size: [30, 20])
        step(f) { #expect(f.model.group([a, b])) }
        let source = try #require(f.model.selection.items.first)
        let task = try #require(f.model.copyArtwork(cut: false, to: board))
        let copied = await task.value
        #expect(copied)
        let vector = try #require(board.data(forType: LayoutClipboard.svg))
        #expect(String(decoding: vector, as: UTF8.self).hasPrefix("<svg"))
        let png = try #require(board.data(forType: .png))
        #expect(NSImage(data: png) != nil)
        #expect(board.data(forType: LayoutClipboard.artwork) != nil)
        step(f) { _ = f.model.addPage(.a4, landscape: true) }
        step(f) { #expect(f.model.pasteArtwork(inPlace: true, from: board)) }
        let placed = try #require(f.model.selection.items.first)
        #expect(placed.kind == .group)
        #expect(placed.id != source.id)
        #expect(placed.boundsPt == source.boundsPt)
        #expect(f.model.pageItems.filter { $0.parentID == placed.id }.count == 2)
        #expect(f.manager.undoActionName == "Paste in Place")
        f.manager.undo(); f.document.consumeNativeHistory()
        #expect(f.model.pageItems.isEmpty)
        step(f) { #expect(f.model.pasteArtwork(inPlace: false, from: board)) }
        #expect(f.model.selection.bounds == source.bounds.offsetBy(dx: 12, dy: 12))
    }

    @Test func externalSVGClipboardReviewsBeforePasteAndRejectsAlteredNativeData() async throws {
        let f = try fixture("external-svg")
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally(); f.document.close() }
        let svg = """
            <svg xmlns="http://www.w3.org/2000/svg" width="60" height="20">
              <rect width="60" height="20" fill="blue"/>
              <image href="https://example.invalid/map" width="10" height="10"/>
            </svg>
            """
        board.clearContents()
        #expect(board.setData(Data(svg.utf8), forType: LayoutClipboard.svg))
        let revision = f.document.engine.revision()
        let partial = try LayoutSVGReport.read("""
        {"size_pt":[72,72],"unit":"in","art_nodes":2002,
         "supported":[{"tag":"svg","status":"partial","code":"truncated","message":"1 more entry omitted"}],
         "unsupported":[],"external_refs":[{"tag":"svg","attribute":"truncated","href":"1 more reference omitted"}]}
        """)
        #expect(partial.counts.contains("0 changed") && partial.counts.contains("Partial"))
        #expect(!partial.details.contains("external reference left unresolved"))
        #expect(partial.details.contains("1 more reference omitted"))
        #expect(partial.referenceSummary.hasPrefix("At least"))
        let started = f.model.pasteArtwork(inPlace: true, from: board) { report in
            #expect(report.externalRefs.count == 1)
            #expect(report.artNodes == 2)
            #expect(report.sizePt.count == 2 && report.sizePt.allSatisfy { $0 > 0 })
            #expect(report.counts.contains("editable") && report.counts.contains("skipped"))
            #expect(report.details.contains("external reference left unresolved"))
            #expect(!report.details.contains("https://example.invalid"))
            return false
        }
        #expect(started)
        let declined = await f.model.svgImportTask?.value
        #expect(declined == false)
        #expect(f.document.engine.revision() == revision)
        #expect(f.model.pageItems.isEmpty)

        f.manager.beginUndoGrouping()
        let pasteStarted = f.model.pasteArtwork(inPlace: false, from: board) { _ in true }
        #expect(pasteStarted)
        let accepted = await f.model.svgImportTask?.value
        f.manager.endUndoGrouping()
        #expect(accepted == true)
        let group = try #require(f.model.selection.items.first)
        #expect(group.kind == .group)
        #expect(group.bounds.origin == CGPoint(x: 12, y: 12))
        f.manager.undo()
        f.document.consumeNativeHistory()
        #expect(f.model.pageItems.isEmpty)

        #expect(LayoutClipboard.publish("{}", svgData: Data(svg.utf8), png: Data([0]), to: board))
        let before = f.document.engine.revision()
        let alteredPasteStarted = f.model.pasteArtwork(inPlace: true, from: board) { _ in true }
        #expect(!alteredPasteStarted)
        #expect(f.model.svgImportTask == nil)
        #expect(f.document.engine.revision() == before)
    }

    @Test func lockedOrFailedCutKeepsTheOriginalAndSuccessfulCutUndoesOnce() async throws {
        let f = try fixture("cut")
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally(); f.document.close() }
        let id = try rect(f, "Original", at: [10, 10], size: [20, 20])
        f.model.selectItems([id])
        let original = try item(f, id)
        step(f) { #expect(f.model.setLocked(original, true)) }
        f.model.selectItems([id])
        let previous = board.changeCount
        #expect(f.model.copyArtwork(cut: true, to: board) == nil)
        #expect(board.changeCount == previous)
        let locked = try item(f, id)
        step(f) { #expect(f.model.setLocked(locked, false)) }
        f.model.selectItems([id])
        let interrupted = try #require(f.model.copyArtwork(cut: true, to: board))
        board.clearContents()
        board.setString("Newer copy", forType: .string)
        let interruptedResult = await interrupted.value
        #expect(!interruptedResult)
        #expect(board.string(forType: .string) == "Newer copy")
        #expect(f.model.pageItems.map(\.id) == [id])
        f.manager.beginUndoGrouping()
        let cut = f.model.copyArtwork(cut: true, to: board)
        let cutResult = await cut?.value
        f.manager.endUndoGrouping()
        #expect(cutResult == true)
        #expect(f.model.pageItems.isEmpty)
        #expect(f.manager.undoActionName == "Cut Artwork")
        f.manager.undo(); f.document.consumeNativeHistory()
        #expect(f.model.pageItems.map(\.id) == [id])
    }

    @Test func sharedSymbolPlacementEditAndUndoKeepTwoPagesAndInstanceOverridesInSync() throws {
        let f = try fixture("symbols")
        defer { f.document.close() }
        let hut = try rect(f, "Cabin", at: [15, 20], size: [22, 14])
        f.model.selectItems([hut])
        let empty = try #require(f.model.artworkLibrary())
        let make: [String: Any] = ["type": "new_symbol", "name": "Hut", "art_ids": [hut]]
        step(f) { #expect(f.model.applyLibraryEdit(make, "New Symbol", snapshot: empty)) }
        let first = try #require(f.model.selection.items.first)
        let id = try #require(first.symbolID)
        #expect(first.kind == .symbolInstance)
        let newPage = try #require(step(f) { f.model.addPage(.a4, landscape: false) })
        let catalog = try #require(f.model.artworkLibrary())
        let entry = try #require(catalog.symbols.first)
        let drag = catalog.drag(entry)
        let point = CGPoint(x: 40, y: 60)
        step(f) { #expect(f.model.placeSymbol(drag, on: newPage.id, at: point)) }
        let second = try #require(f.model.selection.items.first)
        #expect(second.symbolID == id)
        #expect(second.bounds.origin == point)
        #expect(second.id != first.id)
        #expect(!f.model.placeSymbol(drag, on: newPage.id, at: point))
        let live = try #require(f.model.artworkLibrary())
        let edit: [String: Any] = ["type": "set_fill", "id": id, "fill": "#b04329"]
        let review = try #require(f.model.previewLibraryEdit(edit, snapshot: live))
        #expect(review.affectedPages == [f.page.id, newPage.id])
        step(f) { #expect(f.model.applyLibraryEdit(edit, "Edit Definition", snapshot: live)) }
        let revised = try #require(f.model.artworkLibrary())
        #expect(revised.symbols.first?.version == 2)
        let custom: [String: Any] = ["type": "override", "art_id": second.id, "overrides": ["fill": "#28475e"]]
        step(f) { #expect(f.model.applyLibraryEdit(custom, "Override Symbol", snapshot: revised)) }
        let json = try f.document.engine.artGet(artId: second.id)
        #expect(json.lowercased().contains("#28475e"))
        #expect(f.manager.undoActionName == "Override Symbol")
        f.manager.undo(); f.document.consumeNativeHistory()
        let restored = try f.document.engine.artGet(artId: second.id)
        #expect(!restored.lowercased().contains("#28475e"))
        f.manager.undo(); f.document.consumeNativeHistory()
        #expect(f.model.artworkLibrary()?.symbols.first?.version == 1)
    }

    @Test func graphicStyleApplicationMakesLinkingExplicit() throws {
        let f = try fixture("graphic-style")
        defer { f.document.close() }
        let card = try rect(f, "Card", at: [20, 20], size: [10, 15])
        let panel = try rect(f, "Panel", at: [50, 60], size: [10, 20])
        let empty = try #require(f.model.artworkLibrary())
        let make: [String: Any] = ["type": "new_style", "name": "Ink", "art_id": card]
        step(f) { #expect(f.model.applyLibraryEdit(make, "New Graphic Style", snapshot: empty)) }
        let library = try #require(f.model.artworkLibrary())
        let id = try #require(library.graphicStyles.first?.id)
        let link: [String: Any] = ["type": "apply_style", "id": id, "art_ids": [panel], "linked": true]
        step(f) { #expect(f.model.applyLibraryEdit(link, "Apply Graphic Style", snapshot: library)) }
        let linked = try item(f, panel)
        #expect(linked.graphicStyle == id)
        let fresh = try #require(f.model.artworkLibrary())
        let copy: [String: Any] = ["type": "apply_style", "id": id, "art_ids": [panel], "linked": false]
        step(f) { #expect(f.model.applyLibraryEdit(copy, "Copy Graphic Style", snapshot: fresh)) }
        let copied = try item(f, panel)
        #expect(copied.graphicStyle == nil)
        #expect(f.model.artworkLibrary()?.graphicStyles.first?.users == [card])
    }

    // MARK: Release availability (D-7)

    @Test func releaseBuildsOfferTheLayoutUnlessTurnedOff() throws {
        let defaults = try #require(UserDefaults(suiteName: "849-d7-\(UUID().uuidString)"))
        #expect(LayoutWorkspacePreference.storedValue(defaults), "an absent key is on")
        defaults.set(false, forKey: LayoutWorkspacePreference.key)
        #expect(!LayoutWorkspacePreference.storedValue(defaults), "the Settings switch still turns it off")
        defaults.set(true, forKey: LayoutWorkspacePreference.key)
        #expect(LayoutWorkspacePreference.storedValue(defaults))
    }

    // MARK: Host context and accessibility

    @Test func thePushedPayloadCarriesSelectedArtIDs() async throws {
        let f = try fixture("context")
        defer { f.document.close() }
        let a = try rect(f, "Panel", at: [10, 10], size: [20, 20])
        let state = f.document.state
        state.selectedArtIDs = [a]
        let engine = f.document.engine
        let payload = HostContextSync.payload(state: state, engine: engine)
        #expect(payload.selectedArtIDs == [a])
        let object = try #require(JSONSerialization.jsonObject(with: Data(try payload.json().utf8)) as? [String: Any])
        #expect(object["selected_art_ids"] as? [String] == [a])
        #expect(payload.withoutSelection().selectedArtIDs.isEmpty)

        let sync = HostContextSync(state: state, engine: engine)
        #expect(try await sync.push(payload))
        let stored = try #require(engine.hostContextJson())
        #expect(try JSONDecoder().decode(HostContextPayload.self, from: Data(stored.utf8)) == payload)
        let card = try #require(JSONSerialization.jsonObject(with: Data(engine.projectCardJson(maxChars: 4000).utf8)) as? [String: Any])
        #expect((card["text"] as? String)?.contains("art: Panel (\(a))") == true)

        // An empty selection is not written, and reads back as none.
        state.selectedArtIDs = []
        let none = HostContextSync.payload(state: state, engine: engine)
        #expect(try await sync.push(none))
        let back = try JSONDecoder().decode(HostContextPayload.self, from: Data(try #require(engine.hostContextJson()).utf8))
        #expect(back.selectedArtIDs.isEmpty && back == none)
    }

    @Test func theSelectionIsSpokenInTheDisplayUnitAndPrunedOnPageSwitch() throws {
        let f = try fixture("spoken")
        defer { f.document.close() }
        let a = try rect(f, "Title block", at: [20 * mm, 30 * mm], size: [50 * mm, 30 * mm])
        f.document.state.selectedArtIDs = [a]
        #expect(f.model.selection.spokenSummary(unit: .millimetres) == "Title block selected, x 20, y 30, 50 × 30 mm")
        let handles = f.model.selectionDrawing(f.geometry).handles
        #expect(handles.count == 8)
        #expect(LayoutHandle.allCases.map(\.title).first == "top left")

        // Another page: the selection was of the first one.
        step(f) { _ = f.model.addPage(.a5, landscape: false) }
        #expect(f.document.state.selectedArtIDs.isEmpty)
        #expect(f.model.selection.isEmpty)
    }

    @Test func layoutMenuUsesCommandSemicolonForSnapping() throws {
        _ = NSApplication.shared
        let menu = MainMenu.build()
        let layout = try #require(menu.items.first { $0.submenu?.title == "Layout" }?.submenu)
        let snap = try #require(layout.items.first { $0.action == #selector(MapWindowController.toggleLayoutSnapping(_:)) })
        #expect(snap.keyEquivalent == ";")
        #expect(snap.keyEquivalentModifierMask == .command)
    }

    @Test func rulerGuideSnapsTheMovingEdgeAtThreeZoomsAndControlSuppressesIt() throws {
        let f = try fixture("guides")
        defer { f.document.close() }
        let y = f.model.unit.points(30)
        #expect(!f.model.beginGuide(at: CGPoint(x: 100, y: -1)))
        #expect(!f.model.beginGuide(at: CGPoint(x: -1, y: 100)))
        #expect(f.model.guideDrag == nil)
        let start = CGPoint(x: f.geometry.trim.midX, y: 5)
        f.model.canvasMouseDown(at: start, shift: false)
        let drop = f.geometry.viewPoint(CGPoint(x: 70, y: y))
        f.model.canvasMouseDragged(to: drop, shift: false)
        #expect(f.model.selectedPage?.guides.isEmpty == true)
        step(f) { f.model.canvasMouseUp() }
        let guide = try #require(f.model.selectedPage?.guides.first)
        #expect(guide.axis == .horizontal)
        #expect(abs(guide.positionPt-y)<0.000001)
        let id = try rect(f, "Observation tower", at: [170,120], size: [40,40])
        for zoom in [0.25, 1.0, 4.0] {
            let center = CGSize(width: (f.page.width/2-190)*zoom, height: (f.page.height/2-140)*zoom)
            f.model.pasteboard = LayoutPasteboard(zoom: zoom, pan: center)
            let g = try #require(f.model.pageGeometry)
            let probe = CGPoint(x: 190, y: y+20+5/zoom)
            f.model.beginDrag(at: g.viewPoint(CGPoint(x: 190,y:140)), extend: false)
            f.model.updateDrag(to: g.viewPoint(probe), constrained: false)
            #expect(f.model.snapFeedback?.y?.source.type == "guide")
            let preview = try #require(f.model.drag?.preview)
            #expect(abs(preview.minY-y)<0.000001)
            f.model.controlSuppressesSnap = true
            f.model.updateDrag(to: g.viewPoint(probe), constrained: false)
            #expect(f.model.snapFeedback == nil)
            let suppressed = try #require(f.model.drag?.preview)
            #expect(abs(suppressed.minY-y-5/zoom)<0.000001)
            f.model.controlSuppressesSnap = false
            #expect(f.model.cancelDrag())
            #expect(f.document.state.selectedArtIDs == [id])
        }
    }

    @Test func movingAnInspectedGuideAfterAnotherEditRefusesTheStaleIndex() throws {
        let f = try fixture("stale-guide")
        defer { f.document.close() }
        let origin = try #require(f.model.gestureOrigin())
        let guide = LayoutGuide(axis: .vertical, positionPt: 20)
        #expect(step(f) { f.model.editGuide(guide,index:nil,remove:false,origin:origin) })
        let stale = try #require(f.model.gestureOrigin())
        #expect(step(f) { f.model.editGuide(guide,index:0,remove:true,origin:stale) })
        let replacement = LayoutGuide(axis: .horizontal, positionPt: 90)
        let fresh = try #require(f.model.gestureOrigin())
        #expect(step(f) { f.model.editGuide(replacement,index:nil,remove:false,origin:fresh) })
        let prior = f.document.engine.revision()
        #expect(!step(f) { f.model.editGuide(guide,index:0,remove:true,origin:stale) })
        #expect(f.document.engine.revision() == prior)
        #expect(f.model.selectedPage?.guides == [replacement])
    }

    @Test func resizeAndPenUseGuideTargetsAndCommitOnceOnMouseUpOrFinish() throws {
        let f = try fixture("resize-and-pen-guide")
        defer { f.document.close() }
        let orig = try #require(f.model.gestureOrigin())
        let guide = LayoutGuide(axis: .vertical, positionPt: 170)
        #expect(step(f) { f.model.editGuide(guide, index: nil, remove: false, origin: orig) })
        let id = try rect(f, "Inset", at: [100,120], size:[40,40])
        f.model.setSelection([id])
        let revision = f.document.engine.revision()
        f.model.canvasMouseDown(at: f.geometry.viewPoint(CGPoint(x:140,y:140)), shift:false)
        f.model.canvasMouseDragged(to: f.geometry.viewPoint(CGPoint(x:167,y:140)), shift:false)
        #expect(f.model.snapFeedback?.x?.source.type == "guide")
        let preview = try #require(f.model.drag?.preview)
        #expect(abs(preview.maxX-170)<1e-8)
        #expect(f.document.engine.revision() == revision)
        step(f) { f.model.canvasMouseUp() }
        #expect(f.document.engine.revision() == revision+1)
        #expect(f.model.selection.bounds?.maxX == 170)

        #expect(f.model.chooseTool(.pen))
        let initial = f.document.engine.revision()
        f.model.canvasMouseDown(at: f.geometry.viewPoint(CGPoint(x:167,y:244)), shift:false)
        #expect(f.model.penDraft?.nodes.first?.p.x == 170)
        f.model.canvasMouseUp()
        f.model.canvasMouseDown(at: f.geometry.viewPoint(CGPoint(x:190,y:261)), shift:false)
        f.model.canvasMouseUp()
        #expect(f.document.engine.revision() == initial)
        #expect(step(f) { f.model.finishPen() })
        #expect(f.document.engine.revision() == initial+1)
        #expect(f.model.selectedPage?.itemCount == 2)
    }

}

extension LayoutSelectionTests {
    @Test func twoLinkedFillsPreserveThePlateWhenEditingOneSlot() throws {
        let f = try fixture("marine-ink")
        defer { f.document.close() }
        let a = try rect(f, "Bay", at: [45, 100], size: [80, 70])
        let b = try rect(f, "Shoal", at: [185, 100], size: [80, 70])
        let engine = f.document.engine
        f.model.selectItems([a])
        let first = LayoutColorModel(layout: f.model)
        first.select(nil)
        first.name = "Soundings"
        first.ink.mode = "Spot"
        first.ink.ink = "Marine"
        first.ink.hex = "#46829B"
        first.ink.tint = 70
        step(f) { first.save() }
        let inkID = try #require(first.current?.id)
        step(f) { first.apply() }
        f.model.selectItems([b])
        let colors = LayoutColorModel(layout: f.model)
        #expect(colors.targetName == "Shoal")
        step(f) { colors.apply() }
        #expect(colors.linked.count == 2)
        #expect(colors.linked.first?.contains("Bay · Fill (slot 1)") == true)
        #expect(colors.linked.last?.contains("Shoal · Fill (slot 1)") == true)
        let slot = try #require(colors.slot)
        var edit = ArtworkSlotDraft(slot: slot)
        #expect(edit.supportsInkOverprint(in: slot))
        var otherPaint = edit
        otherPaint.color = "#abcdef"
        #expect(!otherPaint.supportsInkOverprint(in: slot))
        otherPaint.type = "linear"
        #expect(!otherPaint.supportsInkOverprint(in: slot))
        edit.overprint = true
        edit.opacity = "0.75"
        let patch = try edit.patch(stroke: false)
        #expect(patch["paint"] == nil)
        #expect(patch["overprint"] as? Bool == true)
        #expect(step(f) {
            f.document.applyArtworkAppearanceEdit(["action": "set", "slot_id": slot.id, "patch": patch],
                label: "Edit Appearance Slot", artID: b, revision: engine.revision(),
                owner: engine.documentLifecycleControl(), onError: { Issue.record($0) })
        })
        func change(_ edit: [String: Any]) -> Bool {
            step(f) {
                f.document.applyArtworkAppearanceEdit(edit, label: "Change Appearance", artID: b,
                    revision: engine.revision(), owner: engine.documentLifecycleControl(), onError: { Issue.record($0) })
            }
        }
        let strokeSpec: [String: Any] = ["kind": "stroke", "width_pt": 2, "paint": "#1A232D"]
        #expect(change(["action": "add", "spec": strokeSpec]))
        let beforeStroke = LayoutColorModel(layout: f.model)
        let stroke = try #require(beforeStroke.slots.first { $0.kind.type == "stroke" })
        var line = ArtworkSlotDraft(slot: stroke)
        line.width = "4"
        let linePatch = try line.patch(stroke: true)
        #expect(change(["action": "set", "slot_id": stroke.id, "patch": linePatch]))
        let shared = LayoutColorModel(layout: f.model)
        #expect(shared.slot?.overprint == true)
        #expect(shared.slot?.paint.swatch == inkID)
        #expect(shared.ink.mode == "Spot")
        shared.ink.mode = "RGB"
        #expect(shared.replacesSpot)
        let revision = engine.revision()
        shared.save()
        #expect(engine.revision() == revision)
        shared.ink.mode = "Spot"
        shared.ink.tint = 55
        step(f) { shared.save() }
        #expect(shared.error == nil)
        #expect(shared.slots.first { $0.id == stroke.id }?.kind.width_pt == 4)
        let saved = try engine.artGet(artId: b)
        line.type = "linear"
        let gradient = try line.patch(stroke: true)
        #expect(change(["action": "set", "slot_id": stroke.id, "patch": gradient]))
        let effectRevision = engine.revision()
        let added = step(f) {
            f.document.performScopedEngineEdit("Add Glow", expectedHistory: engine.documentLifecycleControl()) { engine, admission in
                let edit = ##"{"op":"add","spec":{"kind":"inner_glow","size_pt":12,"opacity":0.6,"color":"#e5f1ee"}}"##
                return try EffectsTarget.artwork(b).apply(edit, engine: engine, revision: effectRevision, admission: admission)
            }
        }
        #expect(added)
        #expect(try engine.artGet(artId: b).contains("inner_glow"))
        f.manager.undo()
        f.document.consumeNativeHistory()
        let afterEffect = LayoutColorModel(layout: f.model)
        #expect(afterEffect.slots.first { $0.id == stroke.id }?.paint.type == "gradient")
        f.manager.undo()
        f.document.consumeNativeHistory()
        #expect(try engine.artGet(artId: b) == saved)
        let replace = LayoutColorModel(layout: f.model)
        replace.select(nil)
        replace.name = "Process"
        step(f) { replace.save() }
        let processID = try #require(replace.current?.id)
        #expect(replace.replacesSlotSpot)
        let beforeConversion = engine.revision()
        replace.apply()
        #expect(replace.error != nil && engine.revision() == beforeConversion)
        replace.select(replace.swatches.first { $0.id == inkID })
        replace.remove(replaceWith: processID)
        #expect(replace.error != nil && engine.revision() == beforeConversion)
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let url = root.appendingPathComponent("Marine.bcarto")
        try engine.savePackage(path: url.path)
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: url, ofType: "com.bettercartography.bcarto.project")
        for id in [a, b] {
            let json = try reopened.engine.artAppearanceGet(artId: id)
            let item = try JSONDecoder().decode(ArtworkAppearanceRecord.self, from: Data(json.utf8))
            let fill = try #require(item.slots.first)
            #expect(fill.paint.swatch == inkID)
            #expect((fill.overprint ?? false) == (id == b))
            let color = LayoutInk(try #require(fill.paint.color))
            #expect(color.mode == "Spot" && color.ink == "Marine" && color.tint == 55)
            #expect(color.alternate == "RGB" && color.hex.lowercased() == "#46829b")
            let local = item.slots.first { $0.kind.type == "stroke" }
            #expect(local?.kind.width_pt == (id == b ? 4 : nil))
        }
    }
}

extension LayoutSelectionTests {
    @Test func svgOnlyAndNativeExchangeKeepSeparateIdentityContracts() async throws {
        let source = try fixture("source")
        let destination = try fixture("destination")
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally(); source.document.close(); destination.document.close() }
        let item = try rect(source, "Sounding", at: [84, 145], size: [68, 40])
        source.model.selectItems([item])
        let svgOnly = try #require(source.model.copyArtwork(cut: false, to: board, svgOnly: true))
        let rendered = await svgOnly.value
        #expect(rendered)
        let vector = try #require(board.string(forType: .string))
        #expect(vector.hasPrefix("<svg"))
        #expect(board.data(forType: LayoutClipboard.svg) == Data(vector.utf8))
        #expect(board.data(forType: LayoutClipboard.artwork) == nil)
        let native = try #require(source.model.copyArtwork(cut: false, to: board))
        let copied = await native.value
        #expect(copied)
        let original = try #require(source.model.selection.items.first)
        #expect(step(destination) { destination.model.pasteArtwork(inPlace: true, from: board) })
        let placed = try #require(destination.model.selection.items.first)
        #expect(original.id != placed.id && original.boundsPt == placed.boundsPt)
        destination.manager.undo()
        destination.document.consumeNativeHistory()
        #expect(destination.model.pageItems.isEmpty)
        // A different symbol of the same name must keep its own geometry.
        let other = try rect(destination, "Inland", at: [16, 20], size: [5, 10])
        func define(_ model: LayoutWorkspaceModel, _ art: String) throws {
            model.selectItems([art])
            let empty = try #require(model.artworkLibrary())
            let spec: [String: Any] = ["type": "new_symbol", "name": "Beacon", "art_ids": [art]]
            #expect(model.applyLibraryEdit(spec, "Create Beacon", snapshot: empty))
        }
        try step(source) { try define(source.model, item) }
        try step(destination) { try define(destination.model, other) }
        let copySymbol = try #require(source.model.copyArtwork(cut: false, to: board))
        let didCopy = await copySymbol.value
        #expect(didCopy)
        let library = try #require(destination.model.artworkLibrary())
        #expect(step(destination) { destination.model.pasteArtwork(inPlace: false, from: board) })
        let firstPaste = try #require(destination.model.artworkLibrary())
        #expect(firstPaste.symbols.map(\.name).sorted() == ["Beacon", "Beacon 2"])
        #expect(firstPaste.symbols.first { $0.name == "Beacon" }?.id == library.symbols.first?.id)
        #expect(destination.model.selection.items.first?.symbolID == firstPaste.symbols.first { $0.name == "Beacon 2" }?.id)
        #expect(step(destination) { destination.model.pasteArtwork(inPlace: true, from: board) })
        #expect(destination.model.artworkLibrary()?.symbols.count == 2)
        destination.manager.undo()
        destination.document.consumeNativeHistory()
        destination.manager.undo()
        destination.document.consumeNativeHistory()
        #expect(destination.model.artworkLibrary()?.symbols.count == 1)
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreGraphics
import Foundation

/// Selecting, moving and resizing page items with the pointer and the
/// keyboard (#849). The selection is the document's
/// (`DocumentState.selectedArtIDs`, pushed to the engine as host context so
/// the assistant sees it); targeting is the engine's hit test
/// (`Engine.art_hit`, `art.hit.query`); every edit is one
/// `Engine.art_transform` (`art.transform.apply`) or `art_remove`
/// (`art.tree.remove`) as one undo step. A drag sends nothing until the
/// button comes up, and Escape drops it with no engine call.
extension LayoutWorkspaceModel {
    /// The pointer tolerance in view points; a hit test passes it over the
    /// zoom.
    static let hitToleranceView = 4.0
    /// How far the pointer moves before a press is a drag, in view points.
    static let dragThresholdView = 3.0
    /// Shift-arrow nudges this far; an arrow 1 pt.
    static let largeNudgePt = 10.0

    /// The selected page's artwork, read again on each page change
    /// (`DocumentState.pageGeneration`); empty without a page.
    var pageItems: [LayoutArtItem] {
        guard let page = selectedPage else { return [] }
        let key = "\(page.id)#\(document.state.pageGeneration)"
        if let cached = cachedItems, cached.key == key { return cached.items }
        let items = (try? document.engine.artInspectorListNative(pageId: page.id)).map(LayoutArtItem.decodeList) ?? []
        cachedItems = (key, items)
        return items
    }

    /// The selection on the selected page: the document's ids that are
    /// still its items. An undo, the CLI or the assistant can remove a node
    /// at any time; such ids are pruned here (`pruneSelection`) and by the
    /// engine's own host context.
    var selection: LayoutPageSelection {
        LayoutPageSelection(ids: document.state.selectedArtIDs, page: pageItems)
    }

    /// Drop selected ids that are no longer items of the selected page.
    /// The canvas calls it on every page change and page switch.
    func pruneSelection() {
        let ids = document.state.selectedArtIDs
        guard !ids.isEmpty else { return }
        let present = Set(pageItems.map(\.id))
        let kept = ids.filter { present.contains($0) }
        if kept != ids { document.state.selectedArtIDs = kept }
        pruneIsolation()
        if let drag, drag.bounds != nil, selection.isEmpty { self.drag = nil }
    }

    /// What the overlay draws on a page placed by `geometry`.
    func selectionDrawing(_ geometry: LayoutPageGeometry) -> LayoutSelectionDrawing {
        LayoutSelectionDrawing.make(selection: selection, drag: drag, geometry: geometry)
    }

    /// The selected page placed in the canvas now.
    var pageGeometry: LayoutPageGeometry? {
        guard let page = selectedPage else { return nil }
        return pasteboard.geometry(page, in: canvasSize)
    }

    func setSelection(_ ids: [String]) {
        if ids != document.state.selectedArtIDs { document.state.selectedArtIDs = ids }
    }

    // MARK: Selection

    /// The topmost shown item at `point` (page points) among the items the
    /// canvas targets (`scopeItems`: the isolated group's children, #855),
    /// as the engine's hit test reports it; `nil` over the paper or the
    /// pasteboard. A locked item is hit too, so a press on it is refused
    /// by the engine with its reason instead of starting a marquee.
    func hitItem(at point: CGPoint, tolerancePt: Double) -> String? {
        guard let page = selectedPage,
              let json = try? document.engine.artHitScoped(
                pageId: page.id, xPt: Double(point.x), yPt: Double(point.y),
                tolerancePt: max(0, tolerancePt), within: isolatedGroupID, includeLocked: true),
              let hits = LayoutArtHits.decode(json) else { return nil }
        return hits.hits.first?.artId
    }

    /// A click at `point` (page points): selects the item under it, or
    /// with `extend` (Shift) adds or removes it. A click on nothing clears
    /// the selection unless extending. Returns the item hit.
    @discardableResult
    func select(at point: CGPoint, extend: Bool, tolerancePt: Double = 1) -> String? {
        let hit = hitItem(at: point, tolerancePt: tolerancePt)
        var ids = selection.items.map(\.id)
        switch (hit, extend) {
        case let (id?, true):
            if let at = ids.firstIndex(of: id) { ids.remove(at: at) } else { ids.append(id) }
        case let (id?, false):
            ids = [id]
        case (nil, true):
            break
        case (nil, false):
            ids = []
        }
        setSelection(ids)
        return hit
    }

    /// ⌘A: every shown, unlocked item of the page (of the isolated group).
    func selectAll() {
        setSelection(scopeItems.filter(\.isSelectable).map(\.id))
    }

    func deselectAll() { setSelection([]) }

    // MARK: Pointer gestures

    /// A press at view point `viewPoint`: on a handle of the selection it
    /// starts a resize (Shift or not); on an item a move (selecting it
    /// first unless it is already selected, or toggling it with Shift);
    /// elsewhere a marquee, which Shift adds to the selection.
    /// Nothing reaches the engine until `commitDrag`.
    func beginDrag(at viewPoint: CGPoint, extend: Bool) {
        guard let geometry = pageGeometry else { drag = nil; return }
        dragOrigin = gestureOrigin()
        defer { draggedIDs = selection.items.map(\.id) }
        let point = geometry.pagePoint(viewPoint)
        let threshold = Self.dragThresholdView / geometry.scale
        pressedItemID = nil
        // A handle wins over Shift: Shift held from the press keeps the
        // aspect ratio of the resize it starts.
        if let handle = handle(at: viewPoint, geometry: geometry), let bounds = selection.bounds {
            drag = LayoutDrag(kind: .resize(handle), start: point, bounds: bounds, threshold: threshold)
            return
        }
        let tolerance = Self.hitToleranceView / geometry.scale
        let hit = hitItem(at: point, tolerancePt: tolerance)
        if let hit {
            let selected = selection.items.contains { $0.id == hit }
            if extend {
                _ = select(at: point, extend: true, tolerancePt: tolerance)
                // A Shift-click toggles; it drags what stays selected.
                guard !selected else { drag = nil; return }
            } else if !selected {
                setSelection([hit])
            } else {
                pressedItemID = hit
            }
            drag = LayoutDrag(kind: .move, start: point, bounds: selection.bounds, threshold: threshold)
        } else {
            let base = extend ? selection.items.map(\.id) : []
            drag = LayoutDrag(kind: .marquee(base: base), start: point, bounds: nil, threshold: threshold)
        }
    }

    /// The pointer moved to `viewPoint`; `constrained` is Shift. Only the
    /// overlay's preview changes.
    func updateDrag(to viewPoint: CGPoint, constrained: Bool) {
        guard var current = drag, let geometry = pageGeometry else { return }
        let raw = geometry.pagePoint(viewPoint)
        current.update(to: raw, constrained: constrained)
        if current.isActive, let preview = current.preview {
            let probe: CGPoint
            let moving: CGRect?
            switch current.kind {
            case .marquee: drag = current; return
            case .move: probe = raw; moving = preview
            case .resize(let handle): probe = handle.point(in: preview); moving = nil
            }
            let corrected = snapPoint(probe, movingBounds: moving, exclude: draggedIDs)
            var snapped = CGPoint(x: raw.x + (corrected.x-probe.x), y: raw.y + (corrected.y-probe.y))
            if constrained, case .move = current.kind {
                // Preserve the axis chosen by the unsnapped Shift gesture.
                // A small correction near the diagonal cannot turn the move by 90°.
                if abs(raw.x-current.start.x) >= abs(raw.y-current.start.y) { snapped.y = current.start.y }
                else { snapped.x = current.start.x }
            }
            current.update(to: snapped, constrained: constrained)
            if let final = current.preview {
                switch current.kind {
                case .move: retainSnapLines(x: [final.minX,final.midX,final.maxX], y: [final.minY,final.midY,final.maxY])
                case .resize(let handle):
                    let p = handle.point(in: final)
                    retainSnapLines(x: handle.scalesX ? [p.x] : [], y: handle.scalesY ? [p.y] : [])
                case .marquee: break
                }
            }
        }
        drag = current
    }

    /// The button came up: a move or resize sends one `art_transform` (one
    /// undo step), a marquee sets the selection, and a press that did not
    /// move selects what it pressed. `false` when the engine refused the
    /// edit (`errorMessage` says why); nothing changed then.
    @discardableResult
    func commitDrag() -> Bool {
        guard let gesture = drag else { return true }
        drag = nil
        snapFeedback = nil
        defer { pressedItemID = nil; dragOrigin = nil }
        guard selectedPage?.id == dragOrigin?.pageID, draggedIDs == selection.items.map(\.id) else {
            refuse("The selection changed during this gesture. Select the artwork again.")
            return false
        }
        guard gesture.isActive else {
            switch gesture.kind {
            case .marquee(let base): setSelection(base)
            case .move: if let pressed = pressedItemID { setSelection([pressed]) }
            case .resize: break
            }
            return true
        }
        switch gesture.kind {
        case .marquee(let base):
            let rect = gesture.marquee ?? .zero
            let taken = LayoutPageSelection.marquee(rect, items: scopeItems)
            setSelection(base + taken.filter { !base.contains($0) })
            return true
        case .move:
            let d = gesture.moveDelta
            guard d.width != 0 || d.height != 0 else { return true }
            return transform(["type": "move", "dx_pt": Double(d.width), "dy_pt": Double(d.height)],
                             origin: nil, actionName: "Move Artwork", gesture: dragOrigin)
        case .resize:
            guard let (sx, sy, origin) = gesture.scale, sx != 1 || sy != 1 else { return true }
            return transform(["type": "scale", "sx": sx, "sy": sy, "keep_stroke_width": false],
                             origin: origin, actionName: "Resize Artwork", gesture: dragOrigin)
        }
    }

    /// Escape during a drag: the preview goes and nothing was sent. `true`
    /// when there was a gesture to drop.
    @discardableResult
    func cancelDrag() -> Bool {
        guard drag != nil else { return false }
        drag = nil
        dragOrigin = nil
        snapFeedback = nil
        pressedItemID = nil
        return true
    }

    /// Escape: drops a running gesture, else leaves the isolated group
    /// (#855), else clears the selection. `true` when it did one.
    @discardableResult
    func cancelSelectionOrDrag() -> Bool {
        if cancelDrag() { return true }
        if exitIsolation() { return true }
        guard !selection.isEmpty else { return false }
        deselectAll()
        return true
    }

    /// The handle of the selection under `viewPoint`, within a little more
    /// than its drawn square. A selection of locked or hidden items has none.
    func handle(at viewPoint: CGPoint, geometry: LayoutPageGeometry) -> LayoutHandle? {
        guard let bounds = selection.bounds, selection.items.allSatisfy(\.isSelectable) else { return nil }
        let view = geometry.viewRect(bounds)
        let reach = LayoutSelectionDrawing.handleSize / 2 + 2
        // Corners first: on a small selection they overlap the edge handles.
        let order: [LayoutHandle] = [.topLeft, .topRight, .bottomRight, .bottomLeft, .top, .right, .bottom, .left]
        return order.first { handle in
            let p = handle.point(in: view)
            return abs(Double(p.x - viewPoint.x)) <= reach && abs(Double(p.y - viewPoint.y)) <= reach
        }
    }

    // MARK: Keyboard edits

    /// An arrow key: the selection moves by `dx`, `dy` page points as one
    /// undo step. `false` when nothing is selected or the engine refused.
    @discardableResult
    func nudge(dx: Double, dy: Double) -> Bool {
        guard drag == nil, !selection.isEmpty, dx != 0 || dy != 0 else { return false }
        return transform(["type": "move", "dx_pt": dx, "dy_pt": dy], origin: nil, actionName: "Move Artwork")
    }

    /// Delete: the selected items go as one undo step.
    @discardableResult
    func deleteSelection() -> Bool {
        guard activeFrameContents == nil else { return false }
        let ids = selection.items.map(\.id)
        guard drag == nil, !ids.isEmpty else { return false }
        let changed = document.performEngineEdit("Delete Artwork", onError: { [weak self] in self?.fail($0) }) { engine in
            try engine.artRemove(artIds: ids) > 0
        }
        if changed { clearError(); setSelection([]) }
        return changed
    }

    /// Use the same admitted, revision-checked transform as a pointer gesture.
    /// Set is in page space. The engine converts it back through parent groups.
    func fitImage(_ image: LayoutImageRecord, origin: LayoutGestureOrigin) -> Bool {
        guard let current = gestureOrigin(), current.pageID == origin.pageID,
              current.revision == origin.revision, !origin.history.isClosed(),
              current.history.incarnationId() == origin.history.incarnationId(),
              document.state.selectedArtIDs == [image.id], imageRecord(image.id) == image,
              !image.locked, !document.isLocked, canSwitchSheet, crop == nil,
              activeFrameContents == nil, let page = selectedPage,
              let matrix = LayoutImageBoxPatch.fitTransform(image, on: page.sizePt) else {
            refuse("Select the current image and finish any active edits before fitting it.")
            return false
        }
        return transform(["type": "set", "transform": matrix], origin: nil,
                         actionName: "Fit Image to Page", gesture: origin)
    }

    /// One `art_transform` of the selection; one undo step named
    /// `actionName`, none when the engine changed nothing.
    private func transform(_ op: [String: Any], origin: CGPoint?, actionName: String, gesture: LayoutGestureOrigin? = nil) -> Bool {
        let ids = selection.items.map(\.id)
        guard !ids.isEmpty else { return false }
        if let reason = StudioArtworkScope.indirectRefusal(for: selection.items, on: pageItems) {
            refuse(reason)
            return false
        }
        var request: [String: Any] = ["art_ids": ids, "op": op]
        if let origin { request["origin_pt"] = [Double(origin.x), Double(origin.y)] }
        guard let data = try? JSONSerialization.data(withJSONObject: request, options: [.sortedKeys]),
              let json = String(data: data, encoding: .utf8) else { return false }
        var refused = false
        guard let captured = gesture ?? gestureOrigin() else { return false }
        document.performScopedEngineEdit(actionName, expectedHistory: captured.history, onError: { [weak self] error in
            refused = true; self?.fail(error)
        }) { engine, admission in
            try engine.artTransformNative(admission: admission, expectedRevision: captured.revision, requestJson: json)
        }
        if !refused { clearError() }
        return !refused
    }
}

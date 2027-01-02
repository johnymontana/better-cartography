// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreGraphics
import Foundation

/// One node of a pen draft, in page points (ADR 0015, y down). A corner has
/// no handles; a node dragged out at its press is symmetric, its `in`
/// handle the reflection of `out` through the anchor.
struct LayoutPenNode: Equatable {
    var p: CGPoint
    /// The handle towards the next node; `nil` for a corner.
    var out: CGPoint?

    var isSymmetric: Bool { out != nil }
    /// The handle towards the previous node: `2p − out`.
    var inHandle: CGPoint? { out.map { CGPoint(x: 2 * p.x - $0.x, y: 2 * p.y - $0.y) } }
}

/// The path the pen is drawing (#858): its nodes, the pointer's rubber band
/// and the press that is placing a node. Pure Swift, presentation only:
/// nothing reaches the engine until it is committed, as one `art.path.add`
/// (`Engine.art_add_path`) on the page it was started on (VEC-005).
struct LayoutPenDraft: Equatable {
    /// The press placing a node: where its anchor is, how far the pointer
    /// moves before it is a drag (page points), and whether it is on the
    /// first node and so closes the path.
    struct Press: Equatable {
        var anchor: CGPoint
        var thresholdPt: Double
        var closes: Bool
        var dragging = false
    }

    let pageID: String
    var nodes: [LayoutPenNode] = []
    /// The pointer between presses, for the dashed segment from the last
    /// node; `nil` while a press runs or the pointer has not moved.
    var rubberBand: CGPoint?
    var press: Press?

    /// Whether a press at `point` closes the path: within `tolerancePt` of
    /// the first node once there are at least two.
    func closesAt(_ point: CGPoint, tolerancePt: Double) -> Bool {
        guard nodes.count >= 2, let first = nodes.first else { return false }
        return hypot(Double(point.x - first.p.x), Double(point.y - first.p.y)) <= tolerancePt
    }

    /// `point` moved onto the nearest 45° ray from `origin` (Shift): the
    /// closest point of that ray, so the length along it is kept.
    static func shiftConstrained(_ point: CGPoint, from origin: CGPoint) -> CGPoint {
        let dx = Double(point.x - origin.x), dy = Double(point.y - origin.y)
        guard dx != 0 || dy != 0 else { return point }
        let s = 0.5.squareRoot()
        // Exact unit vectors, so the axes come out exact.
        let rays: [(Double, Double)] = [(1, 0), (s, s), (0, 1), (-s, s), (-1, 0), (-s, -s), (0, -1), (s, -s)]
        let step = Int((atan2(dy, dx) / (Double.pi / 4)).rounded())
        let (ux, uy) = rays[((step % 8) + 8) % 8]
        let length = dx * ux + dy * uy
        return CGPoint(x: Double(origin.x) + length * ux, y: Double(origin.y) + length * uy)
    }

    /// The draft as the engine's `PathSpec` JSON (`art.path.add`): one
    /// subpath, node ids from 1, absolute handles in page points (no
    /// `at_pt`, so the nodes are page points). A closed path is filled as
    /// Add Rectangle fills, and both are stroked 1 pt black.
    func specJSON(closed: Bool) -> String? {
        let nodes: [[String: Any]] = nodes.enumerated().map { index, node in
            var object: [String: Any] = ["id": index + 1, "p": [Double(node.p.x), Double(node.p.y)]]
            if let out = node.out, let inHandle = node.inHandle {
                object["in"] = [Double(inHandle.x), Double(inHandle.y)]
                object["out"] = [Double(out.x), Double(out.y)]
                object["mode"] = "symmetric"
            } else {
                object["mode"] = "corner"
            }
            return object
        }
        var spec: [String: Any] = [
            "subpaths": [["closed": closed, "nodes": nodes]],
            "stroke": Self.strokeColour,
            "stroke_width_pt": Self.strokeWidthPt,
        ]
        if closed { spec["fill"] = Self.fillColour }
        guard let data = try? JSONSerialization.data(withJSONObject: spec, options: [.sortedKeys]) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static let fillColour = "#8e8e93"
    static let strokeColour = "#000000"
    static let strokeWidthPt = 1.0
}

/// The refused path's intended closure and the page revision now shown.
struct LayoutPenReview {
    let closed: Bool
    let origin: LayoutGestureOrigin?
}

/// The pen tool's side of the workspace model (#858). Presses, drags and
/// keys build the draft shown by LayoutPenOverlay. A successful finish is
/// one "Add Path" undo step. Escape, another page or another tool discards it.
extension LayoutWorkspaceModel {
    /// Commit pending text before switching tools. A refused edit keeps
    /// the text available to repair or discard.
    @discardableResult
    func chooseTool(_ tool: LayoutTool) -> Bool {
        guard finishTextEditing() else { return false }
        if terrainPlacement != nil { terrainPlacement = nil; shapeDrag = nil }
        self.tool = tool
        return true
    }

    /// Called when `tool` changes.
    func toolChanged(from old: LayoutTool) {
        guard tool != old else { return }
        shapeDrag = nil
        textPress = nil
        snapFeedback = nil; guideDrag = nil
        penDraft = nil
        cancelDrag()
        exitCrop()
        nodeDrag = nil; nodeSelection = LayoutNodeSelection()
        exitFrameContents()
    }

    // MARK: Canvas dispatch

    /// The canvas's press: the pen's when the pen is chosen, else crop
    /// mode's (#874) or a selection gesture.
    func canvasMouseDown(at viewPoint: CGPoint, shift: Bool) {
        guard finishTextEditing() else { return }
        if terrainPlacement != nil { beginShape(at: viewPoint); return }
        if frameAnchorDown(at: viewPoint) { return }
        if beginGuide(at: viewPoint) { return }
        if tool.isShape { beginShape(at: viewPoint); return }
        if tool == .text { textDown(at: viewPoint); return }
        if tool == .anchor { anchorDown(at: viewPoint, shift: shift); return }
        if tool == .pen { penDown(at: viewPoint, shift: shift) } else { pointerDown(at: viewPoint, extend: shift) }
    }

    func canvasMouseDragged(to viewPoint: CGPoint, shift: Bool) {
        if terrainPlacement != nil { dragShape(to: viewPoint, shift: shift); return }
        if guideDrag != nil { dragGuide(to: viewPoint); return }
        if frameAnchorEditor != nil {
            guard let editor = activeFrameAnchorEditor, let geometry = pageGeometry else { exitFrameContents(); return }
            editor.drag(to: geometry.pagePoint(viewPoint))
            return
        }
        if tool.isShape { dragShape(to: viewPoint, shift: shift); return }
        if tool == .text { textDragged(to: viewPoint); return }
        if tool == .anchor { anchorDragged(to: viewPoint, shift: shift); return }
        if tool == .pen { penDragged(to: viewPoint, shift: shift) } else { pointerDragged(to: viewPoint, constrained: shift) }
    }

    func canvasMouseUp(at viewPoint: CGPoint? = nil) {
        defer { snapFeedback = nil }
        if terrainPlacement != nil { finishShape(); return }
        if guideDrag != nil { finishGuide(); return }
        if frameAnchorEditor != nil {
            guard let editor = activeFrameAnchorEditor, let geometry = pageGeometry else { exitFrameContents(); return }
            editor.up(at: viewPoint.map(geometry.pagePoint))
            return
        }
        if tool.isShape { finishShape(); return }
        if tool == .text { textUp(); return }
        if tool == .anchor { anchorUp(); return }
        if tool == .pen { penUp() } else { pointerUp() }
    }

    /// A double-click crops an image (#874), edits a map frame's contents
    /// (#852) or isolates a group (#855); the pen places nodes and does
    /// none of them, and the anchor tool inserts a node (#861).
    func canvasDoubleClick(at viewPoint: CGPoint) -> Bool {
        if terrainPlacement != nil { return false }
        if frameAnchorEditor != nil { return frameAnchorDown(at: viewPoint) }
        if tool.isShape { return false }
        if (tool == .select || tool == .text), editText(at: viewPoint) { return true }
        if tool == .anchor { return insertNode(atView: viewPoint) }
        return tool == .pen
            ? false : (enterCrop(atView: viewPoint) || enterFrameContents(atView: viewPoint) || isolate(at: viewPoint))
    }

    /// Escape: drops the pen's draft, else ends crop mode (#874) or
    /// contents mode (#852), else does what #849 does.
    func canvasEscape() -> Bool {
        if terrainPlacement != nil { terrainPlacement = nil; shapeDrag = nil; snapFeedback = nil; return true }
        if shapeDrag != nil { shapeDrag = nil; snapFeedback = nil; return true }
        if textDraft != nil { _ = finishTextEditing(); return true }
        if textPress != nil { textPress = nil; return true }
        snapFeedback = nil
        if guideDrag != nil { guideDrag = nil; return true }
        return anchorEscape() || discardPen() || escape()
    }

    /// Delete: takes back the draft's last node, so a misplaced click never
    /// deletes the selection under the draft; with no draft, deletes the
    /// selection (#849).
    func canvasDelete() -> Bool {
        if terrainPlacement != nil { return canvasEscape() }
        if shapeDrag != nil { return canvasEscape() }
        if activeFrameContents != nil || frameAnchorEditor != nil { return true }
        if deleteNode() { return true }
        if penReview != nil { return true }
        guard var draft = penDraft else { return deleteSelection() }
        _ = draft.nodes.popLast()
        draft.press = nil
        penDraft = draft.nodes.isEmpty ? nil : draft
        return true
    }

    // MARK: Pen gestures

    /// A press at `viewPoint`: on the first node (two or more placed) it
    /// closes the path when the button comes up; elsewhere it places a
    /// corner node, on a 45° ray from the last one with Shift. A press on
    /// the last node places nothing, so a double-click adds one node.
    func penDown(at viewPoint: CGPoint, shift: Bool) {
        guard penReview == nil else { return }
        guard let page = selectedPage, let geometry = pageGeometry else { return }
        if let draft = penDraft, draft.pageID != page.id { penDraft = nil }
        if penDraft == nil { penOrigin = gestureOrigin() }
        var draft = penDraft ?? LayoutPenDraft(pageID: page.id)
        let point = geometry.pagePoint(viewPoint)
        let tolerance = Self.hitToleranceView / geometry.scale
        let threshold = Self.dragThresholdView / geometry.scale
        draft.rubberBand = nil
        if draft.closesAt(point, tolerancePt: tolerance) {
            draft.press = .init(anchor: draft.nodes[0].p, thresholdPt: threshold, closes: true)
        } else if let last = draft.nodes.last,
                  hypot(Double(point.x - last.p.x), Double(point.y - last.p.y)) <= tolerance {
            draft.press = nil
        } else {
            let snapped = snapPoint(point)
            let anchor = shift ? draft.nodes.last.map { LayoutPenDraft.shiftConstrained(snapped, from: $0.p) } ?? snapped : snapped
            retainSnapLines(x: [anchor.x], y: [anchor.y])
            draft.nodes.append(LayoutPenNode(p: anchor))
            draft.press = .init(anchor: anchor, thresholdPt: threshold, closes: false)
        }
        penDraft = draft
    }

    /// The pointer moved with the button down: past the drag threshold the
    /// node being placed becomes symmetric, its out handle under the
    /// pointer (on a 45° ray with Shift) and its in handle mirrored.
    func penDragged(to viewPoint: CGPoint, shift: Bool) {
        guard var draft = penDraft, var press = draft.press, !press.closes,
              let geometry = pageGeometry, let index = draft.nodes.indices.last else { return }
        let point = geometry.pagePoint(viewPoint)
        let distance = hypot(Double(point.x - press.anchor.x), Double(point.y - press.anchor.y))
        if !press.dragging {
            guard distance >= press.thresholdPt else { return }
            press.dragging = true
        }
        let snapped = snapPoint(point)
        let out = shift ? LayoutPenDraft.shiftConstrained(snapped, from: press.anchor) : snapped
        retainSnapLines(x: [out.x], y: [out.y])
        // Back on the anchor: a corner again.
        draft.nodes[index].out = out == press.anchor ? nil : out
        draft.press = press
        penDraft = draft
    }

    /// The button came up: a press on the first node commits the closed
    /// path; any other press leaves its node placed.
    func penUp() {
        guard var draft = penDraft, let press = draft.press else { return }
        draft.press = nil
        penDraft = draft
        if press.closes { commitPen(closed: true) }
    }

    /// The pointer moved with the button up: the rubber band follows it
    /// (on a 45° ray from the last node with Shift).
    func penMoved(to viewPoint: CGPoint, shift: Bool) {
        guard penReview == nil else { return }
        guard tool == .pen, var draft = penDraft, draft.press == nil, let geometry = pageGeometry else { return }
        let point = geometry.pagePoint(viewPoint)
        let snapped = snapPoint(point)
        let band = shift ? draft.nodes.last.map { LayoutPenDraft.shiftConstrained(snapped, from: $0.p) } ?? snapped : snapped
        retainSnapLines(x: [band.x], y: [band.y])
        draft.rubberBand = band
        if draft != penDraft { penDraft = draft }
    }

    /// Return: commits the open path, or discards a draft of one node.
    /// `false` when there was no draft, so the key goes on.
    @discardableResult
    func finishPen() -> Bool {
        guard let draft = penDraft else { return false }
        if draft.nodes.count >= 2 { commitPen(closed: false) } else { penDraft = nil }
        return true
    }

    /// Escape: the draft goes and nothing is sent. `true` when there was one.
    @discardableResult
    func discardPen() -> Bool {
        guard penDraft != nil else { return false }
        penDraft = nil
        return true
    }

    /// Send the draft as one `art.path.add` on its own page, one undo step
    /// named "Add Path" and select the new path. Refusal retains the anchors
    /// for explicit review against the current page, or Escape to discard.
    @discardableResult
    func commitPen(closed: Bool) -> Bool {
        guard let draft = penDraft, penReview == nil else { return false }
        guard draft.nodes.count >= 2, let json = draft.specJSON(closed: closed) else { return false }
        var added: String?
        guard let origin = penOrigin, ownsPenPage else {
            penReview = LayoutPenReview(closed: closed, origin: nil)
            refuse("This path belongs to another page or document. Discard it to start a new path.")
            return false
        }
        let changed = document.performScopedEngineEdit("Add Path", expectedHistory: origin.history,
            onError: { [weak self] in self?.fail($0) }) { engine, admission in
            let record = try engine.artAddPathNative(admission: admission, expectedRevision: origin.revision,
                                                     pageId: draft.pageID, specJson: json)
            added = (try? JSONSerialization.jsonObject(with: Data(record.utf8)) as? [String: Any])
                .flatMap { $0["node"] as? [String: Any] }?["id"] as? String
            return true
        }
        guard changed else {
            let current = gestureOrigin()
            let samePage = current?.pageID == origin.pageID
                && current?.history.incarnationId() == origin.history.incarnationId()
            penReview = LayoutPenReview(closed: closed, origin: samePage ? current : nil)
            return false
        }
        penDraft = nil
        clearError()
        if let added, selectedPage?.id == draft.pageID { setSelection([added]) }
        return true
    }

    var ownsPenPage: Bool {
        guard let draft = penDraft, let origin = penOrigin, draft.pageID == origin.pageID,
              draft.pageID == selectedPage?.id, !origin.history.isClosed() else { return false }
        return origin.history.incarnationId() == document.engine.documentLifecycleControl().incarnationId()
    }

    /// An explicit choice to use the shown anchor positions on the page
    /// the user reviewed. If it changes again, the retry retains the draft.
    @discardableResult
    func addReviewedPenPath() -> Bool {
        guard ownsPenPage, let review = penReview, let reviewed = review.origin,
              reviewed.history.incarnationId() == penOrigin?.history.incarnationId() else { return false }
        penOrigin = reviewed
        penReview = nil
        return commitPen(closed: review.closed)
    }

    /// What the pen overlay draws on a page placed by `geometry`.
    func penDrawing(_ geometry: LayoutPageGeometry) -> LayoutPenDrawing {
        guard let draft = penDraft, ownsPenPage else { return LayoutPenDrawing() }
        return LayoutPenDrawing.make(draft: draft, geometry: geometry,
                                     tolerancePt: Self.hitToleranceView / geometry.scale)
    }
}

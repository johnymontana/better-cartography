// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// A shape drag is a temporary sizing guide. Only mouse-up creates artwork.
@MainActor
struct LayoutShapeDraft {
    let tool: LayoutTool
    let pageID: String
    let owner: DocumentLifecycleControl
    let revision: UInt64
    let geometry: LayoutPageGeometry
    let start: CGPoint
    var pointer: CGPoint
    var shift = false
    var option = false

    var ends: (CGPoint, CGPoint) {
        var dx = pointer.x - start.x, dy = pointer.y - start.y
        if shift && tool == .line {
            let length = hypot(dx, dy), angle = (atan2(dy, dx) / (.pi / 4)).rounded() * (.pi / 4)
            dx = length * cos(angle); dy = length * sin(angle)
            // Preserve exact horizontal and vertical lines after angle snapping.
            if abs(dx) < length * 1e-12 { dx = 0 }
            if abs(dy) < length * 1e-12 { dy = 0 }
        } else if shift {
            let side = max(abs(dx), abs(dy))
            dx = dx < 0 ? -side : side; dy = dy < 0 ? -side : side
        }
        let first = option ? CGPoint(x: start.x - dx, y: start.y - dy) : start
        return (first, CGPoint(x: start.x + dx, y: start.y + dy))
    }

    var box: CGRect {
        let (a,b) = ends
        return CGRect(x: min(a.x,b.x), y: min(a.y,b.y), width: abs(b.x-a.x), height: abs(b.y-a.y))
    }

    func specification(requireDrag: Bool) -> [String: Any]? {
        let (a,b) = ends, r = box
        let distance = hypot(pointer.x - start.x, pointer.y - start.y)
        guard !requireDrag || distance * geometry.scale >= LayoutWorkspaceModel.dragThresholdView else { return nil }
        if tool == .line {
            return ["at_pt": [a.x,a.y], "geometry": ["type": "line", "to": [b.x-a.x,b.y-a.y]],
                    "stroke": "#24292f", "stroke_width_pt": 1.0]
        }
        guard r.width > 0, r.height > 0 else { return nil }
        var shape: [String: Any] = ["type": tool == .rectangle ? "rect" : tool.rawValue,
                                    "w": r.width, "h": r.height]
        if tool == .star { shape["points"] = 5; shape["inner"] = 0.45 }
        if tool == .polygon { shape["sides"] = 6 }
        return ["at_pt": [r.minX, r.minY], "geometry": shape, "fill": "#8e8e93"]
    }
}

@MainActor
struct LayoutShapeDraftOverlay: View {
    let draft: LayoutShapeDraft
    let geometry: LayoutPageGeometry
    let unit: LayoutLengthUnit

    var body: some View {
        Canvas { context, _ in
            guard draft.geometry == geometry else { return }
            let (a,b) = draft.ends
            let first = geometry.viewPoint(a), last = geometry.viewPoint(b)
            var path = Path()
            let rect = CGRect(x: min(first.x,last.x), y: min(first.y,last.y),
                              width: abs(last.x-first.x), height: abs(last.y-first.y))
            if draft.tool == .line { path.move(to: first); path.addLine(to: last) }
            else { path.addRect(rect) }
            context.stroke(path, with: .color(.accentColor), style: StrokeStyle(lineWidth: 1, dash: [4,3]))
            let dimensions = "\(unit.label(draft.box.width)) × \(unit.label(draft.box.height))"
            context.draw(Text(dimensions).font(.caption.monospacedDigit()), at: CGPoint(x: rect.midX, y: rect.maxY + 12))
        }
    }
}

extension LayoutWorkspaceModel {
    func beginShape(at viewPoint: CGPoint) {
        shapeDraft = nil
        guard tool.drawsShape, let layout = pageGeometry,
              layout.trim.contains(viewPoint) else { return }
        guard !document.isLocked else { refuse("Unlock the document to draw a shape."); return }
        guard isolatedGroupID == nil else { refuse("Leave the isolated group before drawing a new page item."); return }
        guard let origin = gestureOrigin() else {
            shapeDraft = nil
            refuse("The page changed. Draw again after the layout refreshes.")
            return
        }
        let point = layout.pagePoint(viewPoint)
        shapeDraft = LayoutShapeDraft(tool: tool, pageID: origin.pageID, owner: origin.history,
                                      revision: origin.revision, geometry: layout, start: point, pointer: point)
    }

    func updateShape(to viewPoint: CGPoint, shift: Bool, option: Bool) {
        guard var d = shapeDraft else { return }
        guard d.geometry == pageGeometry else { shapeDraft = nil; return }
        d.pointer = d.geometry.pagePoint(viewPoint); d.shift = shift; d.option = option
        shapeDraft = d
    }

    func commitShape(requireDrag: Bool = true) {
        guard let draft = shapeDraft else { return }
        shapeDraft = nil
        guard draft.pageID == selectedPage?.id, draft.geometry == pageGeometry, draft.tool == tool,
              let spec = draft.specification(requireDrag: requireDrag) else { return }
        var added: String?
        let changed = document.performScopedEngineEdit("Draw \(tool.title)", expectedHistory: draft.owner,
                                                       onError: { self.fail($0) }) { engine, admission in
            let data = try JSONSerialization.data(withJSONObject: spec)
            let json = try engine.artShapeAddNative(admission: admission, pageId: draft.pageID,
                                                    expectedRevision: draft.revision, specJson: String(decoding: data, as: UTF8.self))
            added = (try? JSONDecoder().decode(LayoutArtItem.self, from: Data(json.utf8)))?.id
            return true
        }
        if changed, let added { clearError(); setSelection([added]) }
    }

    /// The same creation command for keyboard and assistive input.
    func placeShapeAtCentre() -> Bool {
        guard tool.drawsShape, let p = selectedPage, let g = pageGeometry else { return false }
        let side = min(40 * LayoutUnits.pointsPerMillimetre, min(p.width, p.height) * 0.6)
        let a = CGPoint(x: (p.width-side)/2, y: (p.height-side)/2)
        beginShape(at: g.viewPoint(a))
        updateShape(to: g.viewPoint(CGPoint(x: a.x + side, y: a.y + side)), shift: false, option: false)
        commitShape(requireDrag: false)
        return true
    }
}

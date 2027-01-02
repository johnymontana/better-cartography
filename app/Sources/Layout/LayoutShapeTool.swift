// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Geometry in the node’s local coordinates. The page-aligned selection box
/// can have different dimensions on a rotated or scaled node.
struct LayoutShape: Decodable, Equatable, Sendable {
    let w: Double
    let h: Double
    let corner: Double?
    let sides: Int?
    let points: Int?
    let inner: Double?
}

/// Only a preview lives in Swift. The engine builds and validates the actual
/// parametric node and owns the Bézier geometry used by drawing and expansion.
struct LayoutShapeDrag {
    let tool: LayoutTool
    let origin: LayoutGestureOrigin
    let press: CGPoint
    let pressInView: CGPoint
    var start: CGPoint
    var end: CGPoint
    var moved = false

    mutating func update(to point: CGPoint, shift: Bool, fromCenter: Bool) {
        end = point
        if shift {
            if tool == .line {
                end = LayoutPenDraft.shiftConstrained(point, from: press)
            } else {
                let side = max(abs(point.x - press.x), abs(point.y - press.y))
                end.x = press.x + (point.x < press.x ? -side : side)
                end.y = press.y + (point.y < press.y ? -side : side)
            }
        }
        start = fromCenter ? CGPoint(x: 2 * press.x - end.x, y: 2 * press.y - end.y) : press
    }

    var bounds: CGRect {
        CGRect(x: min(start.x, end.x), y: min(start.y, end.y),
               width: abs(end.x - start.x), height: abs(end.y - start.y))
    }

    func preview(in geometry: LayoutPageGeometry) -> Path {
        let box = geometry.viewRect(bounds)
        switch tool {
        case .ellipse: return Path(ellipseIn: box)
        case .line:
            var path = Path()
            path.move(to: geometry.viewPoint(start))
            path.addLine(to: geometry.viewPoint(end))
            return path
        case .polygon, .star:
            var path = Path()
            let count = tool == .star ? 10 : 6
            for index in 0..<count {
                let angle = Double(index) * 2 * Double.pi / Double(count)
                let radius = tool == .star && index % 2 != 0 ? 0.5 : 1.0
                let p = CGPoint(x: radius * sin(angle), y: -radius * cos(angle))
                if index == 0 { path.move(to: p) } else { path.addLine(to: p) }
            }
            path.closeSubpath()
            let unit = path.boundingRect
            return path.applying(CGAffineTransform(translationX: box.minX, y: box.minY)
                .scaledBy(x: box.width / unit.width, y: box.height / unit.height)
                .translatedBy(x: -unit.minX, y: -unit.minY))
        default: return Path(box)
        }
    }

    func specification() throws -> String? {
        let box = bounds
        let line = tool == .line
        guard (line ? (box.width > 0 || box.height > 0) : (box.width > 0 && box.height > 0)) else { return nil }
        let position = line ? start : box.origin
        let w = line ? end.x - start.x : box.width
        let h = line ? end.y - start.y : box.height
        let spec: [String: Any] = ["kind": tool.rawValue, "at_pt": [position.x, position.y], "size_pt": [w, h]]
        return String(decoding: try JSONSerialization.data(withJSONObject: spec), as: UTF8.self)
    }
}

extension LayoutWorkspaceModel {
    func beginShape(at point: CGPoint) {
        shapeDrag = nil
        guard let origin = gestureOrigin(), tool.isShape || terrainPlacement != nil, !document.isLocked,
              let geometry = pageGeometry, isolatedGroupID == nil else {
            refuse("Choose an unlocked page outside group isolation to draw a shape.")
            return
        }
        let press = snapPoint(geometry.pagePoint(point))
        shapeDrag = LayoutShapeDrag(tool: terrainPlacement == nil ? tool : .rect,
                                    origin: origin, press: press, pressInView: point, start: press, end: press)
    }

    func dragShape(to point: CGPoint, shift: Bool) {
        guard var draft = shapeDrag, let geometry = pageGeometry else { return }
        // Measure the pointer before snapping, so clicking with Shift near
        // a guide cannot count as dragging away from the snapped origin.
        draft.moved = hypot(point.x - draft.pressInView.x, point.y - draft.pressInView.y) >= 2
        let raw = geometry.pagePoint(point)
        if shift { snapFeedback = nil }
        draft.update(to: shift ? raw : snapPoint(raw), shift: shift, fromCenter: shapeFromCenter)
        shapeDrag = draft
    }

    @discardableResult
    func finishShape() -> Bool {
        guard let draft = shapeDrag else { return false }
        shapeDrag = nil
        if let placement = terrainPlacement {
            guard draft.moved, !draft.bounds.isEmpty else { refuse("Drag out a rectangle or press Escape."); return false }
            terrainPlacement = nil
            return addTerrainFrame(placement, rect: draft.bounds) != nil
        }
        guard draft.moved, draft.tool == tool, selectedPage?.id == draft.origin.pageID,
              !document.isLocked else { return false }
        var added: String?
        do {
            guard let spec = try draft.specification() else { return false }
            let changed = document.performScopedEngineEdit("Add \(draft.tool.title)",
                expectedHistory: draft.origin.history, onError: fail) { engine, admission in
                let record = try engine.artAddShape(admission: admission, expectedRevision: draft.origin.revision,
                    pageId: draft.origin.pageID, specJson: spec)
                added = (try? JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8)))?.id
                return true
            }
            if changed {
                clearError()
                if let added { setSelection([added]) }
            }
            return changed
        } catch { fail(error); return false }
    }

    @discardableResult
    func editShape(_ id: String, fields: [String: Any], origin: LayoutGestureOrigin) -> Bool {
        guard selectedPage?.id == origin.pageID, selection.items.map(\.id) == [id], !document.isLocked else { return false }
        do {
            let json = String(decoding: try JSONSerialization.data(withJSONObject: fields), as: UTF8.self)
            var refused = false
            document.performScopedEngineEdit("Edit Shape", expectedHistory: origin.history,
                onError: { error in refused = true; self.fail(error) }) { engine, admission in
                try engine.artSetShape(admission: admission, expectedRevision: origin.revision, artId: id, patchJson: json)
            }
            if !refused { clearError() }
            return !refused
        } catch { fail(error); return false }
    }

    @discardableResult
    func expandShape(_ id: String, origin: LayoutGestureOrigin) -> Bool {
        guard selectedPage?.id == origin.pageID, selection.items.map(\.id) == [id], !document.isLocked else { return false }
        let changed = document.performScopedEngineEdit("Expand to Path", expectedHistory: origin.history,
            onError: fail) { engine, admission in
            _ = try engine.artExpandShape(admission: admission, expectedRevision: origin.revision, artId: id)
            return true
        }
        if changed {
            clearError()
            _ = chooseTool(.anchor)
            setSelection([id])
            focusPageCanvas?()
        }
        return changed
    }
}

@MainActor
struct LayoutShapeInspector: View {
    let model: LayoutWorkspaceModel
    let item: LayoutArtItem
    let shape: LayoutShape
    let origin: LayoutGestureOrigin

    var body: some View {
        Section(item.kind.noun.capitalized) {
            length(item.kind == .line ? "ΔX" : "Width", shape.w) { ["size_pt": [$0, shape.h]] }
            length(item.kind == .line ? "ΔY" : "Height", shape.h) { ["size_pt": [shape.w, $0]] }
            if item.kind == .rect {
                length("Corner radius", shape.corner ?? 0) { ["corner_pt": $0] }
            }
            if let sides = shape.sides { count("Sides", sides, field: "sides") }
            if let points = shape.points { count("Points", points, field: "points") }
            if let inner = shape.inner {
                LabeledContent("Inner radius (%)") {
                    LayoutCommitField(text: String(inner * 100), accessibilityName: "Inner radius in percent",
                        commit: { text in
                            guard let percent = Double(text), percent > 0, percent < 100 else {
                                model.refuse("Enter a percentage greater than 0 and less than 100.")
                                return false
                            }
                            return model.editShape(item.id, fields: ["inner": percent / 100], origin: origin)
                        }, session: signature).frame(maxWidth: 110)
                }
            }
            Button("Expand to Path", systemImage: "point.topleft.down.to.point.bottomright.curvepath") {
                model.expandShape(item.id, origin: origin)
            }
            .help("Replace the shape parameters with editable Bézier nodes. Undo restores the shape.")
        }
        .disabled(item.locked || model.document.isLocked)
    }

    private func signature() -> String? {
        guard let current = model.gestureOrigin() else { return nil }
        return "\(current.history.incarnationId())/\(current.revision)/\(item.id)"
    }

    private func length(_ title: String, _ points: Double, patch: @escaping (Double) -> [String: Any]) -> some View {
        LayoutLengthField(title: title, points: points, unit: model.unit,
            commit: { model.editShape(item.id, fields: patch($0), origin: origin) },
            session: signature, invalid: { _ in model.refuse("Enter a length, for example 40 mm.") })
    }

    private func count(_ label: String, _ value: Int, field: String) -> some View {
        LabeledContent(label) {
            LayoutCommitField(text: String(value), accessibilityName: label,
                commit: { text in
                    guard let n = Int(text), (3...256).contains(n) else {
                        model.refuse("Enter a whole number from 3 to 256.")
                        return false
                    }
                    return model.editShape(item.id, fields: [field: n], origin: origin)
                }, session: signature).frame(maxWidth: 110)
        }
    }
}

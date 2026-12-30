// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import SwiftUI

/// Identity and revision from the start of a pointer gesture.
struct LayoutGestureOrigin {
    let history: DocumentLifecycleControl
    let revision: UInt64
    let pageID: String
}

struct LayoutGuideDrag {
    let origin: LayoutGestureOrigin
    let index: Int?
    let press: CGPoint
    let grabOffsetPt: Double
    var moved = false
    var guide: LayoutGuide
    var onPage: Bool
}

struct LayoutSnapFeedback: Decodable, Equatable {
    struct Target: Decodable, Equatable {
        struct Source: Decodable, Equatable { let type: String }
        let positionPt: Double
        let source: Source
        enum CodingKeys: String, CodingKey {
            case positionPt = "position_pt"
            case source
        }
    }
    let pointPt: [Double]
    var x: Target?
    var y: Target?
    enum CodingKeys: String, CodingKey {
        case pointPt = "point_pt"
        case x, y
    }
    func status(unit: LayoutLengthUnit) -> String {
        [("x", x), ("y", y)].compactMap { axis, target -> String? in
            guard let target else { return nil }
            let name: String
            switch target.source.type {
            case "edge": name = "Item edge"
            case "center": name = "Item centre"
            case "node": name = "Path node"
            case "guide": name = "Guide"
            case "grid": name = "Grid"
            default: return nil
            }
            return "\(name) · \(axis) \(unit.label(target.positionPt))"
        }.joined(separator: "    ")
    }

    var lines: [LayoutGuide] {
        [
            x.map { LayoutGuide(axis: .vertical, positionPt: $0.positionPt) },
            y.map { LayoutGuide(axis: .horizontal, positionPt: $0.positionPt) },
        ].compactMap { $0 }
    }
}

extension LayoutWorkspaceModel {
    static let rulerWidth = 22.0

    func gestureOrigin() -> LayoutGestureOrigin? {
        let engine = document.engine
        guard let page = selectedPage, let history = pageSnapshotOwner, !history.isClosed(),
              history.incarnationId() == engine.documentLifecycleControl().incarnationId(),
              pageSnapshotRevision == engine.revision() else { return nil }
        return LayoutGestureOrigin(history: history, revision: pageSnapshotRevision, pageID: page.id)
    }

    /// The exact coordinate corrected by Session::snap. Lines are cleared on every miss.
    func snapPoint(_ point: CGPoint, movingBounds: CGRect? = nil, exclude: [String] = []) -> CGPoint {
        snapFeedback = nil
        guard snapping, !controlSuppressesSnap, let page = selectedPage, let g = pageGeometry else { return point }
        var settings: [String: Any] = ["zoom": g.scale, "guides": guidesVisible]
        if guidesVisible && gridEnabled { settings["grid_spacing_pt"] = gridSpacingPt }
        var request: [String: Any] = ["point_pt": [point.x, point.y], "exclude": exclude, "settings": settings]
        if let b = movingBounds { request["moving_bounds_pt"] = [b.minX, b.minY, b.maxX, b.maxY] }
        do {
            let query = try JSONSerialization.data(withJSONObject: request)
            let json = try document.engine.artSnap(pageId: page.id, requestJson: String(decoding: query, as: UTF8.self))
            let result = try JSONDecoder().decode(LayoutSnapFeedback.self, from: Data(json.utf8))
            guard result.pointPt.count == 2 else { return point }
            if result.x != nil || result.y != nil { snapFeedback = result }
            return CGPoint(x: result.pointPt[0], y: result.pointPt[1])
        } catch {
            fail(error)
            return point
        }
    }

    /// Keep only targets actually reached after a Shift constraint or minimum resize.
    func retainSnapLines(x: [Double], y: [Double]) {
        if let target = snapFeedback?.x, !x.contains(where: { abs($0 - target.positionPt) < 1e-7 }) {
            snapFeedback?.x = nil
        }
        if let target = snapFeedback?.y, !y.contains(where: { abs($0 - target.positionPt) < 1e-7 }) {
            snapFeedback?.y = nil
        }
    }

    func beginGuide(at p: CGPoint) -> Bool {
        // A captured gesture can report points beyond the view. Rulers
        // occupy only their visible strips, including when zoom crops the page.
        guard guidesVisible, CGRect(origin: .zero, size: canvasSize).contains(p),
              let g = pageGeometry, let page = selectedPage, let origin = gestureOrigin() else { return false }
        let onTop = p.y <= Self.rulerWidth
        let onLeft = p.x <= Self.rulerWidth
        let local = g.pagePoint(p)
        var axis: LayoutGuide.Axis
        var index: Int?
        if onTop || onLeft {
            guard onTop != onLeft else { return false }
            axis = onTop ? .horizontal : .vertical
        } else {
            guard !page.guides.isEmpty, tool == .select, g.trim.contains(p), handle(at: p, geometry: g) == nil,
                hitItem(at: local, tolerancePt: Self.hitToleranceView / g.scale) == nil
            else { return false }
            let closest = page.guides.enumerated().map { entry in
                let at = entry.element.axis == .horizontal ? local.y : local.x
                return (entry.offset, abs(at - entry.element.positionPt) * g.scale)
            }.min(by: { $0.1 < $1.1 })
            guard let (i, d) = closest, d <= Self.hitToleranceView else { return false }
            // The displayed page list is cached by the shell. A background
            // edit may already have shifted a guide index. Only capture an
            // index from that list if this revision still has the same guides.
            guard
                let live = LayoutPageSummary.decodeList(document.engine.pageList()).pages.first(where: {
                    $0.id == page.id
                }),
                live.guides == page.guides
            else {
                refuse("The guides changed. Select the guide again.")
                return true
            }
            axis = page.guides[i].axis
            index = i
        }
        let pointerPosition = axis == .horizontal ? local.y : local.x
        let position = index.map { page.guides[$0].positionPt } ?? pointerPosition
        guideDrag = LayoutGuideDrag(
            origin: origin, index: index, press: p, grabOffsetPt: position - pointerPosition,
            guide: LayoutGuide(axis: axis, positionPt: position), onPage: index != nil && g.trim.contains(p))
        snapFeedback = nil
        return true
    }

    func dragGuide(to p: CGPoint) {
        guard var drag = guideDrag, let g = pageGeometry else { return }
        if !drag.moved {
            guard hypot(p.x - drag.press.x, p.y - drag.press.y) >= Self.dragThresholdView else { return }
            drag.moved = true
        }
        let local = g.pagePoint(p)
        drag.guide.positionPt = (drag.guide.axis == .horizontal ? local.y : local.x) + drag.grabOffsetPt
        drag.onPage = g.trim.contains(p) && p.x > Self.rulerWidth && p.y > Self.rulerWidth
        guideDrag = drag
    }

    func finishGuide() {
        guard let drag = guideDrag else { return }
        guideDrag = nil
        guard drag.moved, drag.onPage || drag.index != nil else { return }
        editGuide(drag.guide, index: drag.index, remove: !drag.onPage, origin: drag.origin)
    }

    @discardableResult
    func editGuide(_ guide: LayoutGuide, index: Int?, remove: Bool, origin: LayoutGestureOrigin) -> Bool {
        guard selectedPage?.id == origin.pageID else {
            refuse("Select this page again to edit its guides.")
            return false
        }
        let edit: [String: Any]
        let action: String
        if let index {
            action = remove ? "Remove Guide" : "Move Guide"
            edit =
                remove
                ? ["type": "remove", "index": index]
                : ["type": "move", "index": index, "position_pt": guide.positionPt]
        } else {
            action = "Add Guide"
            edit = [
                "type": "add",
                "guide": ["axis": guide.axis.rawValue, "position_pt": guide.positionPt] as [String: Any],
            ]
        }
        do {
            let data = try JSONSerialization.data(withJSONObject: edit)
            clearError()
            return document.performScopedEngineEdit(action, expectedHistory: origin.history, onError: fail) {
                engine, admission in
                try engine.editPageGuide(
                    admission: admission, expectedRevision: origin.revision, pageId: origin.pageID,
                    editJson: String(decoding: data, as: UTF8.self))
            }
        } catch {
            fail(error)
            return false
        }
    }
}

/// Both rulers use the document's selected unit, with a bounded number of
/// ticks at any pan and zoom. Their origin is always the page trim origin.
struct LayoutRulers: View {
    let geometry: LayoutPageGeometry
    let unit: LayoutLengthUnit
    let feedback: LayoutSnapFeedback?
    let gridSpacingPt: Double?
    let drag: LayoutGuideDrag?

    static func majorStep(pointsPerUnit: Double, scale: Double) -> Double {
        let required = 58 / (pointsPerUnit * scale)
        let magnitude = pow(10.0, floor(log10(required)))
        let factor = [1.0, 2.0, 5.0, 10.0].first { $0 * magnitude >= required } ?? 10
        return magnitude * factor
    }

    var body: some View {
        Canvas { ctx, size in
            let w = LayoutWorkspaceModel.rulerWidth
            if let gridSpacingPt {
                let trim = geometry.trim
                let visible = trim.intersection(CGRect(origin: .zero, size: size))
                let nativeSpacing = gridSpacingPt * geometry.scale
                // At small scales show every nth true grid line, keeping the
                // configured grid's origin and spacing for pointer targeting.
                let pitch = nativeSpacing * max(1, ceil(12 / nativeSpacing))
                if !visible.isNull, pitch.isFinite, pitch >= 1 {
                    var lines = Path()
                    for vertical in [false, true] {
                        let zero = vertical ? trim.minX : trim.minY
                        let minVisible = vertical ? visible.minX : visible.minY
                        let maxVisible = vertical ? visible.maxX : visible.maxY
                        let first = zero + ceil((minVisible - zero) / pitch) * pitch
                        for i in 0..<(Int((maxVisible - minVisible) / pitch) + 2) {
                            let p = first + Double(i) * pitch
                            guard p >= minVisible, p <= maxVisible else { continue }
                            lines.move(to: vertical ? CGPoint(x: p, y: visible.minY) : CGPoint(x: visible.minX, y: p))
                            lines.addLine(
                                to: vertical ? CGPoint(x: p, y: visible.maxY) : CGPoint(x: visible.maxX, y: p))
                        }
                    }
                    ctx.stroke(lines, with: .color(.secondary.opacity(0.25)), lineWidth: 0.5)
                }
            }
            let major = Self.majorStep(pointsPerUnit: unit.pointsPerUnit, scale: geometry.scale)
            let spacing = unit.points(major / 5) * geometry.scale
            for vertical in [false, true] {
                let limit = vertical ? size.height : size.width
                let origin = vertical ? geometry.trim.minY : geometry.trim.minX
                let rect = CGRect(x: 0, y: 0, width: vertical ? w : limit, height: vertical ? limit : w)
                ctx.fill(Path(rect), with: .color(Color(nsColor: .controlBackgroundColor)))
                guard spacing.isFinite, spacing >= 1, origin.isFinite else { continue }
                // Use floating-point indices: a pan may take the zero tick far offscreen.
                let first = ceil((w - origin) / spacing)
                for offset in 0..<(Int(limit / spacing) + 2) {
                    let tick = first + Double(offset)
                    let pos = origin + tick * spacing
                    guard pos >= w, pos <= limit else { continue }
                    let full = tick.truncatingRemainder(dividingBy: 5) == 0
                    var path = Path()
                    let length = full ? 8.0 : 4.0
                    path.move(to: vertical ? CGPoint(x: w - length, y: pos) : CGPoint(x: pos, y: w - length))
                    path.addLine(to: vertical ? CGPoint(x: w, y: pos) : CGPoint(x: pos, y: w))
                    ctx.stroke(path, with: .color(.secondary), lineWidth: 0.8)
                    if full {
                        let value = unit.format(unit.points(tick * major / 5))
                        var label = ctx
                        if vertical {
                            label.translateBy(x: 3, y: pos - 2)
                            label.rotate(by: .degrees(-90))
                            label.draw(
                                Text(value).font(.system(size: 9)).monospacedDigit(), at: .zero, anchor: .topLeading)
                        } else {
                            label.draw(
                                Text(value).font(.system(size: 9)).monospacedDigit(), at: CGPoint(x: pos + 2, y: 1),
                                anchor: .topLeading)
                        }
                    }
                }
            }
            ctx.draw(Text(unit.symbol).font(.system(size: 9, weight: .semibold)), at: CGPoint(x: w / 2, y: w / 2))
            let guides = (feedback?.lines ?? []) + (drag?.onPage == true ? [drag?.guide].compactMap { $0 } : [])
            for guide in guides {
                let (a, b) = geometry.line(guide)
                var path = Path()
                path.move(to: a)
                path.addLine(to: b)
                ctx.stroke(path, with: .color(Color(nsColor: .magenta)), lineWidth: 1.3)
            }
            if let drag {
                let text =
                    drag.onPage
                    ? unit.label(drag.guide.positionPt) : (drag.index == nil ? "Drag onto page" : "Remove guide")
                ctx.draw(
                    Text(text).font(.caption.bold()), at: CGPoint(x: size.width - 10, y: w + 4), anchor: .topTrailing)
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// Keyboard-accessible counterparts to pulling a guide out of a ruler and
/// dragging it back off the page. An open row always owns the snapshot it shows.
@MainActor
struct LayoutGuideControls: View {
    @Bindable var model: LayoutWorkspaceModel
    @State private var guides: [LayoutGuide] = []
    @State private var origin: LayoutGestureOrigin?
    @State private var selected = -1
    @State private var axis = LayoutGuide.Axis.horizontal
    @State private var position = ""
    @State private var grid = ""

    private func reload() {
        guard let captured = model.gestureOrigin(),
            let page = LayoutPageSummary.decodeList(model.document.engine.pageList()).pages.first(where: {
                $0.id == captured.pageID
            })
        else {
            origin = nil
            guides = []
            return
        }
        origin = captured
        guides = page.guides
        selected = -1
        position = ""
        grid = model.unit.format(model.gridSpacingPt)
    }

    var body: some View {
        Form {
            Section("Page guides") {
                Picker("Guide", selection: $selected) {
                    Text("New guide").tag(-1)
                    ForEach(guides.indices, id: \.self) { i in
                        let guide = guides[i]
                        Text("\(i + 1) · \(guide.axis.rawValue.capitalized) · \(model.unit.label(guide.positionPt))")
                            .tag(i)
                    }
                }
                .onChange(of: selected) { _, i in
                    guard guides.indices.contains(i) else {
                        position = ""
                        return
                    }
                    axis = guides[i].axis
                    position = model.unit.format(guides[i].positionPt)
                }
                Picker("Direction", selection: $axis) {
                    Text("Horizontal").tag(LayoutGuide.Axis.horizontal)
                    Text("Vertical").tag(LayoutGuide.Axis.vertical)
                }.disabled(selected >= 0)
                TextField("Position (\(model.unit.symbol))", text: $position)
                HStack {
                    Button(selected < 0 ? "Add Guide" : "Move Guide") {
                        guard let origin, let value = model.length(position, title: "Guide position") else { return }
                        if model.editGuide(
                            LayoutGuide(axis: axis, positionPt: value), index: selected < 0 ? nil : selected,
                            remove: false, origin: origin)
                        {
                            reload()
                        }
                    }.disabled(origin == nil || position.isEmpty)
                    if guides.indices.contains(selected) {
                        Button("Remove Guide") {
                            guard let origin else { return }
                            if model.editGuide(guides[selected], index: selected, remove: true, origin: origin) {
                                reload()
                            }
                        }
                    }
                }
            }
            Section("Snapping") {
                Toggle("Snap to guides and artwork", isOn: $model.snapping)
                Toggle("Include grid", isOn: $model.gridEnabled)
                HStack {
                    TextField("Grid spacing (\(model.unit.symbol))", text: $grid)
                    Button("Set") {
                        guard let value = model.length(grid, title: "Grid spacing") else { return }
                        guard value > 0 else {
                            model.refuse("Grid spacing must be greater than zero.")
                            return
                        }
                        model.gridSpacingPt = value
                        model.clearError()
                    }
                }.disabled(!model.gridEnabled)
            }
            if let message = model.errorMessage {
                Text(message).foregroundStyle(.red)
                Button("Reload Guides") {
                    model.clearError()
                    reload()
                }
            }
        }
        .formStyle(.grouped).frame(width: 360).fixedSize(horizontal: false, vertical: true)
        .onAppear { reload() }
        .onChange(of: model.selectedPage?.id) { _, _ in reload() }
    }
}

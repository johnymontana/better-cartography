import SwiftUI

struct PageLayout {
    let page: CGRect
    let frame: CGRect
    let scale: Double

    init(size: CGSize, zoom: Double, trailingInset: Double = 0, pan: CGSize = .zero) {
        let pad = 64.0, bottom = 120.0
        let avail = CGSize(width: max(size.width - pad * 2, 100), height: max(size.height - pad - bottom, 100))
        let fit = min(avail.width / 792, avail.height / 612) * zoom
        let w = 792 * fit, h = 612 * fit
        let free = size.width - pad * 2 - w
        let x = trailingInset > 0 ? pad + max(0, (free - trailingInset) / 2) : (size.width - w) / 2
        page = CGRect(x: x + pan.width, y: pad + (avail.height - h) / 2 + pan.height, width: w, height: h)
        scale = fit
        frame = page.insetBy(dx: 32 * fit, dy: 32 * fit)
    }

    func toView(_ p: CGPoint) -> CGPoint {
        CGPoint(x: frame.minX + p.x * frame.width, y: frame.minY + p.y * frame.height)
    }

    func toUnit(_ p: CGPoint) -> CGPoint {
        CGPoint(x: (p.x - frame.minX) / frame.width, y: (p.y - frame.minY) / frame.height)
    }

    var transform: CGAffineTransform {
        CGAffineTransform(translationX: frame.minX, y: frame.minY).scaledBy(x: frame.width, y: frame.height)
    }
}

/// Rasters and route classifications produced by geoprocessing.
struct Derived {
    var images: [LayerID: CGImage] = [:]
    var segments: [LayerID: [RouteSegment]] = [:]
}

/// Editing overlays that are not part of the printed map.
struct Overlay {
    var selection: LayerID?
    var editingNodes = false
    var selectedNode: Int?
    var showSource = false
    var snapPoint: CGPoint?
    var ghost: RoutePath?
    var glow: Set<LayerID> = []
}

struct MapCanvasView: View {
    @Bindable var model: ConceptModel

    private enum DragTarget: Equatable { case anchor(Int), handle(Int, incoming: Bool), pan, none }
    @State private var target: DragTarget?
    @State private var panStart: CGSize = .zero

    var body: some View {
        GeometryReader { geo in
            let cardShown: Bool = { if case .idle = model.phase { return false }; return !model.cardHidden }()
            let layout = PageLayout(size: geo.size, zoom: model.zoom, trailingInset: cardShown ? 340 : 0, pan: model.pan)
            let state = model.displayed
            let hidden = model.hidden
            let terrain = model.terrain
            let overlay = makeOverlay()
            let derived = Derived(images: model.derivedImages, segments: model.derivedSegments)

            Canvas { ctx, _ in
                MapRenderer.draw(&ctx, layout: layout, terrain: terrain, state: state, hidden: hidden, overlay: overlay, derived: derived)
            }
            .contentShape(Rectangle())
            .gesture(drag(layout))
            .onContinuousHover { phase in
                if case .active = phase {
                    switch model.tool {
                    case .pan: NSCursor.openHand.set()
                    case .pen: NSCursor.crosshair.set()
                    default: NSCursor.arrow.set()
                    }
                }
            }
        }
    }

    private func makeOverlay() -> Overlay {
        var o = Overlay()
        let geometryPreview = model.isPreviewing && (model.proposal?.changesGeometry ?? false)
        o.glow = model.isPreviewing ? (model.proposal?.touches ?? []) : []
        o.selection = o.glow.isEmpty || model.isEditingNodes ? model.selection : nil
        o.editingNodes = model.isEditingNodes && !geometryPreview
        o.selectedNode = model.selectedNode
        o.showSource = model.showSource
        o.snapPoint = model.snapPoint
        if geometryPreview, let p = model.proposal { o.ghost = p.base.route }
        return o
    }

    // MARK: Gestures

    private func drag(_ layout: PageLayout) -> some Gesture {
        DragGesture(minimumDistance: 0)
            .onChanged { v in
                if target == nil { begin(at: v.startLocation, layout) }
                guard hypot(v.translation.width, v.translation.height) > 3 else { return }
                switch target {
                case .anchor(let k):
                    var p = layout.toUnit(v.location)
                    model.snapPoint = nil
                    if model.snapToSource {
                        let s = SourceLine.nearest(to: p)
                        let sv = layout.toView(s)
                        if hypot(sv.x - v.location.x, sv.y - v.location.y) < 10 { p = s; model.snapPoint = s }
                    }
                    model.updateGesture { $0.moveAnchor(k, to: p) }
                case .handle(let k, let incoming):
                    model.updateGesture { $0.moveHandle(k, incoming: incoming, to: layout.toUnit(v.location)) }
                case .pan:
                    model.pan = CGSize(width: panStart.width + v.translation.width, height: panStart.height + v.translation.height)
                default:
                    break
                }
            }
            .onEnded { v in
                let moved = hypot(v.translation.width, v.translation.height) > 3
                switch target {
                case .anchor, .handle:
                    model.endGesture()
                    if !moved { tap(v.location, layout) }
                case .pan:
                    break
                default:
                    if !moved { tap(v.location, layout) }
                }
                target = nil
            }
    }

    private func begin(at p: CGPoint, _ layout: PageLayout) {
        if model.tool == .pan {
            target = .pan; panStart = model.pan; return
        }
        target = DragTarget.none
        guard model.tool == .direct, model.selection == .trail, !model.isPreviewing else { return }
        let route = model.state.route
        func near(_ q: CGPoint?, _ tol: Double) -> Bool {
            guard let q else { return false }
            let v = layout.toView(q)
            return hypot(v.x - p.x, v.y - p.y) < tol
        }
        if let n = model.selectedNode, n < route.nodeCount {
            if near(route.inHandle(n), 7) { target = .handle(n, incoming: true); model.beginGesture("Adjust Handle"); return }
            if near(route.outHandle(n), 7) { target = .handle(n, incoming: false); model.beginGesture("Adjust Handle"); return }
        }
        if let k = (0..<route.nodeCount).first(where: { near(route.anchor($0), 8) }) {
            model.selectedNode = k
            target = .anchor(k)
            model.beginGesture("Move Anchor")
        }
    }

    private func tap(_ p: CGPoint, _ layout: PageLayout) {
        let route = model.displayed.route
        let nearest = route.nearest(to: p, toView: layout.toView)
        switch model.tool {
        case .pen:
            if nearest.distance < 10 && !model.isPreviewing {
                model.selection = .trail
                model.routeCommand("Add Anchor") { $0.insertNode(segment: nearest.segment, t: nearest.t) }
                model.selectedNode = nearest.segment + 1
            } else {
                model.flash("Click on the High Route to add an anchor")
            }
        case .direct:
            if let k = (0..<route.nodeCount).first(where: { let v = layout.toView(route.anchor($0)); return hypot(v.x - p.x, v.y - p.y) < 8 }) {
                model.selection = .trail; model.selectedNode = k
            } else if nearest.distance < 9 {
                model.selection = .trail; model.selectedNode = nil
            } else {
                withAnimation(.snappy) { model.selection = hit(p, layout) }
                model.selectedNode = nil
            }
        case .pan:
            break
        default:
            withAnimation(.snappy) { model.selection = hit(p, layout) }
            model.selectedNode = nil
        }
    }

    private func hit(_ p: CGPoint, _ layout: PageLayout) -> LayerID? {
        guard layout.page.contains(p) else { return nil }
        let shown = { (id: LayerID) in !model.hidden.contains(id) && (!id.isImported || model.state.imported.contains(id)) }
        func near(_ pts: [CGPoint], _ tol: Double) -> Bool {
            pts.contains { q in
                let v = layout.toView(q)
                return hypot(v.x - p.x, v.y - p.y) < tol
            }
        }
        if shown(.overturePlaces) && near(Overture.places.map(\.point), 9) { return .overturePlaces }
        if shown(.trail) && model.displayed.route.nearest(to: p, toView: layout.toView).distance < 9 { return .trail }
        if shown(.huts) && near([Features.hut], 12) { return .huts }
        if shown(.overtureBuildings) && Overture.buildings.contains(where: { $0.applying(layout.transform).boundingRect.insetBy(dx: -3, dy: -3).contains(p) }) { return .overtureBuildings }
        if shown(.overtureRoads) && Overture.segments.contains(where: { s in near(Features.densify(s.points), 6) }) { return .overtureRoads }
        if near(Terrain.peaks.map { CGPoint(x: $0.point.x, y: $0.point.y + 0.035) }, 22) { return .peakLabels }
        if Features.lake().applying(layout.transform).contains(p) { return .lakes }
        if Features.rivers.contains(where: { near(Features.samples($0), 7) }) { return .rivers }
        if !layout.frame.contains(p) { return .title }
        return .contours
    }
}

extension Features {
    static func densify(_ pts: [CGPoint]) -> [CGPoint] {
        zip(pts, pts.dropFirst()).flatMap { a, b in
            (0..<10).map { k in
                let t = Double(k) / 10
                return CGPoint(x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t)
            }
        }
    }
}

// MARK: - Rendering

enum MapRenderer {
    static let paper = Color(red: 0.985, green: 0.978, blue: 0.962)
    static let ink = Color(red: 0.16, green: 0.17, blue: 0.18)
    static let contourInk = Color(red: 0.52, green: 0.40, blue: 0.29)
    static let waterInk = Color(red: 0.20, green: 0.42, blue: 0.62)
    static let sourceInk = Color(red: 0.86, green: 0.16, blue: 0.55)

    static func draw(_ ctx: inout GraphicsContext, layout: PageLayout, terrain: Terrain, state: MapState,
                     hidden: Set<LayerID>, overlay: Overlay, derived: Derived = Derived()) {
        let s = layout.scale
        let t = layout.transform
        let imported = Set(state.imported).subtracting(hidden)

        ctx.drawLayer { l in
            l.addFilter(.shadow(color: .black.opacity(0.22), radius: 18 * s, y: 6 * s))
            l.fill(Path(layout.page), with: .color(paper))
        }

        ctx.drawLayer { m in
            m.clip(to: Path(layout.frame))

            m.draw(Image(decorative: terrain.tint, scale: 1), in: layout.frame)
            if imported.contains(.reliefV2), let relief = derived.images[.reliefV2] {
                var h = m
                h.blendMode = .multiply
                h.opacity = state.hillshade
                h.draw(Image(decorative: relief, scale: 1), in: layout.frame)
            } else if !hidden.contains(.hillshade) {
                var h = m
                h.blendMode = .multiply
                h.opacity = state.hillshade
                h.draw(Image(decorative: terrain.shade, scale: 1), in: layout.frame)
            }

            if !hidden.contains(.contours) {
                let minor = terrain.minorContours.applying(t)
                let major = terrain.majorContours.applying(t)
                m.stroke(minor, with: .color(contourInk.opacity(state.contourOpacity * 0.8)), lineWidth: 0.45 * s)
                m.stroke(major, with: .color(contourInk.opacity(state.contourOpacity)),
                         lineWidth: (state.indexContours ? 1.0 : 0.45) * s)
                if overlay.glow.contains(.contours) {
                    m.stroke(major, with: .color(.accentColor.opacity(0.16)), lineWidth: 1.6 * s)
                }
            }

            for id in [LayerID.slopeClasses, .viewshed] where imported.contains(id) {
                if let img = derived.images[id] { m.draw(Image(decorative: img, scale: 1), in: layout.frame) }
            }

            if !hidden.contains(.lakes) {
                let lake = Features.lake().applying(t)
                m.fill(lake, with: .color(state.waterColor))
                m.stroke(lake, with: .color(waterInk.opacity(0.7)), lineWidth: 0.8 * s)
            }
            if !hidden.contains(.rivers) {
                for r in Features.rivers {
                    m.stroke(Features.path(r).applying(t), with: .color(waterInk.opacity(0.85)),
                             style: StrokeStyle(lineWidth: 1.2 * s, lineCap: .round))
                }
            }
            if imported.contains(.overtureBuildings) { OvertureRenderer.drawBuildings(&m, transform: t, scale: s) }
            if imported.contains(.overtureRoads) { OvertureRenderer.drawRoads(&m, transform: t, scale: s) }

            if let ghost = overlay.ghost {
                m.stroke(ghost.path().applying(t), with: .color(ink.opacity(0.55)),
                         style: StrokeStyle(lineWidth: 1.2 * s, lineCap: .round, dash: [4 * s, 3 * s]))
            }

            if !hidden.contains(.trail) {
                let trail = state.route.path().applying(t)
                if overlay.glow.contains(.trail) {
                    m.drawLayer { g in
                        g.addFilter(.blur(radius: 6 * s))
                        g.stroke(trail, with: .color(.accentColor.opacity(0.55)),
                                 style: StrokeStyle(lineWidth: (state.trailWidth + 8) * s, lineCap: .round))
                    }
                }
                m.drawLayer { l in
                    l.opacity = state.trailOpacity
                    if state.trailCasing {
                        l.stroke(trail, with: .color(paper),
                                 style: StrokeStyle(lineWidth: (state.trailWidth + state.casingWidth * 2) * s,
                                                    lineCap: .round, lineJoin: .round))
                    }
                    l.stroke(trail, with: .color(state.trailColor),
                             style: StrokeStyle(lineWidth: state.trailWidth * s, lineCap: .round, lineJoin: .round,
                                                dash: state.trailDashed ? [state.trailWidth * 2.5 * s, state.trailWidth * 1.6 * s] : []))
                }
            }

            for id in [LayerID.facilityCounts, .steepness] where imported.contains(id) {
                for seg in derived.segments[id] ?? [] {
                    var p = Path(); p.addLines(seg.points)
                    m.stroke(p.applying(t), with: .color(paper), style: StrokeStyle(lineWidth: (state.trailWidth + 3) * s, lineCap: .round, lineJoin: .round))
                    m.stroke(p.applying(t), with: .color(seg.color), style: StrokeStyle(lineWidth: (state.trailWidth + 0.5) * s, lineCap: .round, lineJoin: .round))
                }
            }

            if overlay.showSource {
                m.stroke(SourceLine.path().applying(t), with: .color(sourceInk), lineWidth: 0.9)
                for p in SourceLine.points {
                    let v = layout.toView(p)
                    m.fill(Path(ellipseIn: CGRect(x: v.x - 1.6, y: v.y - 1.6, width: 3.2, height: 3.2)), with: .color(sourceInk))
                }
                let start = layout.toView(SourceLine.points[0])
                m.draw(Text("trails.gpkg · fid 112 (source)").font(.system(size: 9, weight: .semibold)).foregroundStyle(sourceInk),
                       at: CGPoint(x: start.x + 4, y: start.y + 14), anchor: .leading)
            }

            if !hidden.contains(.huts) {
                let c = layout.toView(Features.hut)
                let r = 5.5 * s
                let box = CGRect(x: c.x - r, y: c.y - r, width: r * 2, height: r * 2)
                m.fill(Path(roundedRect: box, cornerRadius: 1.5 * s), with: .color(paper))
                m.stroke(Path(roundedRect: box, cornerRadius: 1.5 * s), with: .color(ink), lineWidth: 1.1 * s)
                var roof = Path()
                roof.move(to: CGPoint(x: c.x - r * 0.6, y: c.y + r * 0.3))
                roof.addLine(to: CGPoint(x: c.x, y: c.y - r * 0.45))
                roof.addLine(to: CGPoint(x: c.x + r * 0.6, y: c.y + r * 0.3))
                m.stroke(roof, with: .color(ink), lineWidth: 1.1 * s)
                label(&m, "Corvid Hut", at: CGPoint(x: c.x + 9 * s, y: c.y - 8 * s), size: 7.5 * s,
                      weight: .medium, color: ink, halo: state.labelHalo, anchor: .leading)
            }

            for peak in Terrain.peaks {
                let c = layout.toView(peak.point)
                var tri = Path()
                let r = 3.6 * s
                tri.move(to: CGPoint(x: c.x, y: c.y - r))
                tri.addLine(to: CGPoint(x: c.x + r, y: c.y + r * 0.8))
                tri.addLine(to: CGPoint(x: c.x - r, y: c.y + r * 0.8))
                tri.closeSubpath()
                m.fill(tri, with: .color(ink))
                if !hidden.contains(.peakLabels) {
                    let sz = state.labelSize * s
                    if overlay.glow.contains(.peakLabels) {
                        m.fill(Path(roundedRect: CGRect(x: c.x - 48 * s, y: c.y + 4 * s, width: 96 * s, height: sz * 2.6),
                                    cornerRadius: 4 * s), with: .color(.accentColor.opacity(0.16)))
                    }
                    label(&m, peak.name.uppercased(), at: CGPoint(x: c.x, y: c.y + 6 * s + sz * 0.6), size: sz,
                          weight: .semibold, color: ink, halo: state.labelHalo, tracking: 1.2 * s)
                    label(&m, peak.elevation, at: CGPoint(x: c.x, y: c.y + 8 * s + sz * 1.6), size: sz * 0.8,
                          weight: .regular, color: ink.opacity(0.8), halo: state.labelHalo)
                }
            }

            if !hidden.contains(.waterLabels) {
                let c = layout.toView(CGPoint(x: 0.17, y: 0.73))
                label(&m, "Lake Wren", at: c, size: state.labelSize * 0.95 * s, weight: .regular,
                      color: waterInk, halo: false, italic: true, serif: true)
                label(&m, "Larkspur Creek", at: layout.toView(CGPoint(x: 0.36, y: 0.86)),
                      size: 7.5 * s, weight: .regular, color: waterInk, halo: state.labelHalo, italic: true, serif: true)
            }

            if imported.contains(.overturePlaces) {
                OvertureRenderer.drawPlaces(&m, toView: layout.toView, scale: s, style: state.placeSymbols,
                                            labels: state.placeLabels, halo: state.labelHalo)
            }
        }

        ctx.stroke(Path(layout.frame), with: .color(ink), lineWidth: 0.8 * s)
        drawMarginalia(&ctx, layout, state, hidden)
        drawSelection(&ctx, layout, state, overlay)
    }

    private static func drawMarginalia(_ ctx: inout GraphicsContext, _ layout: PageLayout, _ state: MapState, _ hidden: Set<LayerID>) {
        let s = layout.scale
        let f = layout.frame

        if !hidden.contains(.title) {
            let box = titleRect(layout)
            ctx.fill(Path(roundedRect: box, cornerRadius: 2 * s), with: .color(paper.opacity(0.94)))
            ctx.draw(Text("Larkspur Range").font(.system(size: 22 * s, weight: .semibold, design: .serif)).foregroundStyle(ink),
                     at: CGPoint(x: box.minX + 14 * s, y: box.minY + 26 * s), anchor: .leading)
            ctx.draw(Text("SUMMER TRAILS · 1:25 000").font(.system(size: 7.5 * s, weight: .medium)).tracking(1.6 * s)
                        .foregroundStyle(ink.opacity(0.7)),
                     at: CGPoint(x: box.minX + 14 * s, y: box.minY + 50 * s), anchor: .leading)
        }

        if !hidden.contains(.legend) {
            let shown = { (id: LayerID) in state.imported.contains(id) && !hidden.contains(id) }
            let classRows: [(String, Color)] =
                (shown(.steepness) ? [("Easy", Color(red: 0.30, green: 0.62, blue: 0.36)), ("Moderate", Color(red: 0.93, green: 0.62, blue: 0.15)), ("Steep", Color(red: 0.80, green: 0.18, blue: 0.16))] : []) +
                (shown(.viewshed) ? [("Visible from hut", Color(red: 1.0, green: 0.80, blue: 0.15))] : []) +
                (shown(.slopeClasses) ? [("Slope 30–45°", SlopeClass.color(2)), ("Slope ≥ 45°", SlopeClass.color(3))] : [])
            let extra = (shown(.overturePlaces) ? 2 : 0) + classRows.count
            let box = legendRect(layout, rows: 3 + extra)
            ctx.fill(Path(roundedRect: box, cornerRadius: 2 * s), with: .color(paper.opacity(0.94)))
            var y = box.minY + 16 * s
            func row(_ text: String, _ swatch: (inout GraphicsContext, CGRect) -> Void) {
                swatch(&ctx, CGRect(x: box.minX + 12 * s, y: y - 5 * s, width: 22 * s, height: 10 * s))
                ctx.draw(Text(text).font(.system(size: 7.5 * s)).foregroundStyle(ink),
                         at: CGPoint(x: box.minX + 42 * s, y: y), anchor: .leading)
                y += 19 * s
            }
            row("High Route") { c, r in
                var p = Path(); p.move(to: CGPoint(x: r.minX, y: r.midY)); p.addLine(to: CGPoint(x: r.maxX, y: r.midY))
                c.opacity = state.trailOpacity
                c.stroke(p, with: .color(state.trailColor), lineWidth: state.trailWidth * s)
                c.opacity = 1
            }
            row("Mountain hut") { c, r in
                let b = CGRect(x: r.midX - 4 * s, y: r.midY - 4 * s, width: 8 * s, height: 8 * s)
                c.stroke(Path(roundedRect: b, cornerRadius: 1 * s), with: .color(ink), lineWidth: 1 * s)
            }
            row("Contour, 50 m") { c, r in
                var p = Path(); p.move(to: CGPoint(x: r.minX, y: r.midY + 2 * s))
                p.addQuadCurve(to: CGPoint(x: r.maxX, y: r.midY + 2 * s), control: CGPoint(x: r.midX, y: r.minY - 2 * s))
                c.stroke(p, with: .color(contourInk), lineWidth: 0.8 * s)
            }
            for (name, color) in classRows {
                row(name) { c, r in
                    c.fill(Path(roundedRect: r.insetBy(dx: 2, dy: 1), cornerRadius: 2 * s), with: .color(color.opacity(0.8)))
                }
            }
            if shown(.overturePlaces) {
                for (name, id) in [("Viewpoint", "scenic_viewpoint"), ("Drinking water", "drinking_water")] {
                    row(name) { c, r in
                        let cat = Overture.category(id)
                        let rr = 4.5 * s
                        let disc = Path(ellipseIn: CGRect(x: r.midX - rr, y: r.midY - rr, width: rr * 2, height: rr * 2))
                        c.fill(disc, with: .color(cat.color))
                        var img = c.resolve(Image(systemName: cat.symbol))
                        img.shading = .color(.white)
                        c.draw(img, in: CGRect(x: r.midX - rr * 0.6, y: r.midY - rr * 0.6, width: rr * 1.2, height: rr * 1.2))
                    }
                }
            }
        }

        if !hidden.contains(.scaleBar) {
            let x0 = f.midX - 60 * s, y0 = f.maxY - 24 * s
            for k in 0..<4 {
                let seg = CGRect(x: x0 + Double(k) * 30 * s, y: y0, width: 30 * s, height: 4 * s)
                ctx.fill(Path(seg), with: .color(k % 2 == 0 ? ink : paper))
                ctx.stroke(Path(seg), with: .color(ink), lineWidth: 0.6 * s)
            }
            for (k, t) in ["0", "1", "2 km"].enumerated() {
                ctx.draw(Text(t).font(.system(size: 6.5 * s)).foregroundStyle(ink),
                         at: CGPoint(x: x0 + Double(k) * 60 * s, y: y0 - 7 * s))
            }
        }

        let n = CGPoint(x: f.maxX - 26 * s, y: f.minY + 34 * s)
        var arrow = Path()
        arrow.move(to: CGPoint(x: n.x, y: n.y - 14 * s))
        arrow.addLine(to: CGPoint(x: n.x + 6 * s, y: n.y + 8 * s))
        arrow.addLine(to: CGPoint(x: n.x, y: n.y + 4 * s))
        arrow.addLine(to: CGPoint(x: n.x - 6 * s, y: n.y + 8 * s))
        arrow.closeSubpath()
        ctx.fill(arrow, with: .color(ink))
        ctx.draw(Text("N").font(.system(size: 8 * s, weight: .semibold)).foregroundStyle(ink),
                 at: CGPoint(x: n.x, y: n.y - 22 * s))
    }

    static func titleRect(_ layout: PageLayout) -> CGRect {
        let s = layout.scale, f = layout.frame
        return CGRect(x: f.minX + 16 * s, y: f.minY + 16 * s, width: 210 * s, height: 70 * s)
    }

    static func legendRect(_ layout: PageLayout, rows: Int) -> CGRect {
        let s = layout.scale, f = layout.frame
        let h = (Double(rows) * 19 + 13) * s
        return CGRect(x: f.maxX - 150 * s, y: f.maxY - 16 * s - h, width: 134 * s, height: h)
    }

    private static func drawSelection(_ ctx: inout GraphicsContext, _ layout: PageLayout, _ state: MapState, _ o: Overlay) {
        let s = layout.scale
        let accent = Color.accentColor

        if let snap = o.snapPoint {
            let v = layout.toView(snap)
            ctx.stroke(Path(ellipseIn: CGRect(x: v.x - 9, y: v.y - 9, width: 18, height: 18)), with: .color(sourceInk), lineWidth: 1.5)
            ctx.draw(Text("source vertex").font(.system(size: 9, weight: .semibold)).foregroundStyle(sourceInk),
                     at: CGPoint(x: v.x + 13, y: v.y + 12), anchor: .leading)
        }

        if let ghost = o.ghost {
            for k in 0..<ghost.nodeCount {
                let v = layout.toView(ghost.anchor(k))
                ctx.stroke(Path(ellipseIn: CGRect(x: v.x - 3, y: v.y - 3, width: 6, height: 6)), with: .color(ink.opacity(0.6)), lineWidth: 1)
            }
            for k in 0..<state.route.nodeCount {
                let v = layout.toView(state.route.anchor(k))
                ctx.fill(Path(ellipseIn: CGRect(x: v.x - 3, y: v.y - 3, width: 6, height: 6)), with: .color(accent))
            }
        }

        guard let selection = o.selection else { return }
        switch selection {
        case .trail:
            let route = state.route
            ctx.stroke(route.path().applying(layout.transform), with: .color(accent), lineWidth: 1)
            if o.editingNodes, let n = o.selectedNode, n < route.nodeCount {
                let a = layout.toView(route.anchor(n))
                for h in [route.inHandle(n), route.outHandle(n)].compactMap({ $0 }) {
                    let hv = layout.toView(h)
                    var line = Path(); line.move(to: a); line.addLine(to: hv)
                    ctx.stroke(line, with: .color(accent), lineWidth: 1)
                    ctx.fill(Path(ellipseIn: CGRect(x: hv.x - 3.5, y: hv.y - 3.5, width: 7, height: 7)), with: .color(accent))
                    ctx.stroke(Path(ellipseIn: CGRect(x: hv.x - 3.5, y: hv.y - 3.5, width: 7, height: 7)), with: .color(.white), lineWidth: 1)
                }
            }
            for k in 0..<route.nodeCount {
                let v = layout.toView(route.anchor(k))
                let selected = o.editingNodes && o.selectedNode == k
                let shape: Path
                if !o.editingNodes {
                    shape = Path(CGRect(x: v.x - 3, y: v.y - 3, width: 6, height: 6))
                } else {
                    switch route.kinds[k] {
                    case .corner: shape = Path(CGRect(x: v.x - 4, y: v.y - 4, width: 8, height: 8))
                    case .smooth: shape = Path(ellipseIn: CGRect(x: v.x - 4.5, y: v.y - 4.5, width: 9, height: 9))
                    case .symmetric:
                        var d = Path()
                        d.move(to: CGPoint(x: v.x, y: v.y - 5.5)); d.addLine(to: CGPoint(x: v.x + 5.5, y: v.y))
                        d.addLine(to: CGPoint(x: v.x, y: v.y + 5.5)); d.addLine(to: CGPoint(x: v.x - 5.5, y: v.y))
                        d.closeSubpath()
                        shape = d
                    }
                }
                ctx.fill(shape, with: .color(selected ? accent : .white))
                ctx.stroke(shape, with: .color(accent), lineWidth: 1.3)
            }
        case .lakes:
            ctx.stroke(Features.lake().applying(layout.transform), with: .color(accent), lineWidth: 1.2)
        case .title:
            ctx.stroke(Path(titleRect(layout).insetBy(dx: -2, dy: -2)), with: .color(accent), lineWidth: 1.2)
        case .legend:
            ctx.stroke(Path(legendRect(layout, rows: 3).insetBy(dx: -2, dy: -2)), with: .color(accent), lineWidth: 1.2)
        case .scaleBar:
            let f = layout.frame
            ctx.stroke(Path(CGRect(x: f.midX - 64 * s, y: f.maxY - 36 * s, width: 128 * s, height: 18 * s)), with: .color(accent), lineWidth: 1.2)
        case .peakLabels:
            for peak in Terrain.peaks {
                let c = layout.toView(peak.point)
                let r = CGRect(x: c.x - 46 * s, y: c.y + 4 * s, width: 92 * s, height: 26 * s)
                ctx.stroke(Path(roundedRect: r, cornerRadius: 2), with: .color(accent), style: StrokeStyle(lineWidth: 1, dash: [3, 2]))
            }
        case .overturePlaces:
            for place in Overture.places {
                let c = layout.toView(place.point)
                ctx.stroke(Path(ellipseIn: CGRect(x: c.x - 9 * s, y: c.y - 9 * s, width: 18 * s, height: 18 * s)), with: .color(accent), lineWidth: 1.2)
            }
        case .overtureBuildings:
            for b in Overture.buildings { ctx.stroke(b.applying(layout.transform), with: .color(accent), lineWidth: 1) }
        case .overtureRoads:
            for seg in Overture.segments { ctx.stroke(Overture.segmentPath(seg).applying(layout.transform), with: .color(accent), lineWidth: 1) }
        default:
            break
        }
    }

    static func label(_ ctx: inout GraphicsContext, _ text: String, at p: CGPoint, size: Double,
                      weight: Font.Weight, color: Color, halo: Bool, tracking: Double = 0,
                      italic: Bool = false, serif: Bool = false, anchor: UnitPoint = .center) {
        var font = Font.system(size: size, weight: weight, design: serif ? .serif : .default)
        if italic { font = font.italic() }
        let t = Text(text).font(font).tracking(tracking)
        if halo {
            ctx.drawLayer { h in
                h.addFilter(.shadow(color: paper, radius: 1.2))
                h.addFilter(.shadow(color: paper, radius: 1.2))
                h.draw(t.foregroundStyle(color), at: p, anchor: anchor)
            }
        } else {
            ctx.draw(t.foregroundStyle(color), at: p, anchor: anchor)
        }
    }
}

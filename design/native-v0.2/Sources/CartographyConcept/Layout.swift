import SwiftUI

// MARK: - Layout domain (mock of M5 #59/#61)

enum PagePreset: String, CaseIterable, Identifiable {
    case a2 = "A2", a3 = "A3", a4 = "A4", letter = "Letter"
    var id: String { rawValue }
    /// Portrait dimensions in millimetres.
    var portraitMM: CGSize {
        switch self {
        case .a2: CGSize(width: 420, height: 594)
        case .a3: CGSize(width: 297, height: 420)
        case .a4: CGSize(width: 210, height: 297)
        case .letter: CGSize(width: 215.9, height: 279.4)
        }
    }
    func sizeMM(landscape: Bool) -> CGSize {
        landscape ? CGSize(width: portraitMM.height, height: portraitMM.width) : portraitMM
    }
}

enum ScalePolicy: String, CaseIterable, Identifiable {
    case fixed = "Fixed scale", fit = "Fit extent"
    var id: String { rawValue }
}

/// One item on a layout page. Rects are page-unit (0…1) coordinates, top-left origin.
struct LayoutItem: Equatable, Identifiable {
    enum Kind: String {
        case frame, locator, title, legend, scaleBar, northArrow, note, attribution
    }
    var id: String
    var kind: Kind
    var name: String
    var rect: CGRect
    // Frame fields (#59)
    var scaleDenominator = 25_000.0
    var scalePolicy = ScalePolicy.fixed
    var crs = "WGS 84 / UTM 32N"
    var rotation = 0.0
    var extentOffset = CGPoint.zero
    var clip = true
    var graticule = false
    /// How much of the shared content the frame shows; >1 zooms in, <1 zooms out.
    var contentZoom = 1.0
    /// Explicit frame-local overrides on top of scale-range visibility (#59).
    var hiddenGroups: [String] = []
    /// Furniture linkage: this frame draws the referenced frame's footprint (#378).
    var extentIndicatorFor: String?
    // Furniture linkage (#377/#378)
    var linkedFrame: String?
    // North arrow
    var gridNorth = false
    // Text blocks
    var overset = false

    var isFrame: Bool { kind == .frame || kind == .locator }
    /// Groups a frame can hide as a local override; scale ranges handle the rest.
    static let frameGroups = ["Peak labels", "Contours", "Route artwork", "Graticule"]
    var symbol: String {
        switch kind {
        case .frame: "map"
        case .locator: "map.fill"
        case .title: "textformat.size.larger"
        case .legend: "list.bullet.rectangle"
        case .scaleBar: "ruler"
        case .northArrow: "location.north"
        case .note: "text.alignleft"
        case .attribution: "c.circle"
        }
    }
}

struct LayoutPage: Equatable, Identifiable {
    var id: String
    var name: String
    var preset: PagePreset
    var landscape = true
    var marginsMM = 12.0
    var bleedMM = 0.0
    var items: [LayoutItem]
    var sizeMM: CGSize { preset.sizeMM(landscape: landscape) }
    /// Physical points (1 pt = 1/72 in), the layout coordinate contract (#59).
    var sizePt: CGSize {
        let s = sizeMM
        return CGSize(width: s.width * 72 / 25.4, height: s.height * 72 / 25.4)
    }
}

struct LayoutState: Equatable {
    var pages: [LayoutPage]
    var selectedPage = 0
    /// Manual legend entry text, keyed by stable entry ID (#60).
    var legendOverrides: [String: String] = [:]
    /// Scripted reconciliation results.
    var fontFixed = false
    var spotMappedToProcess = false

    var page: LayoutPage { pages[selectedPage] }

    static let poster: LayoutState = {
        let posterItems: [LayoutItem] = [
            LayoutItem(id: "main", kind: .frame, name: "Main Map · 1:25 000",
                       rect: CGRect(x: 0.04, y: 0.04, width: 0.92, height: 0.68),
                       scaleDenominator: 25_000, graticule: true, contentZoom: 1.35),
            LayoutItem(id: "locator", kind: .locator, name: "Locator · 1:250 000",
                       rect: CGRect(x: 0.68, y: 0.055, width: 0.24, height: 0.155),
                       scaleDenominator: 250_000, crs: "WGS 84 / Web Mercator",
                       contentZoom: 0.62,
                       hiddenGroups: ["Peak labels", "Contours", "Route artwork"],
                       extentIndicatorFor: "main"),
            LayoutItem(id: "title", kind: .title, name: "Title",
                       rect: CGRect(x: 0.07, y: 0.06, width: 0.34, height: 0.075)),
            LayoutItem(id: "legend", kind: .legend, name: "Legend",
                       rect: CGRect(x: 0.07, y: 0.50, width: 0.20, height: 0.19),
                       linkedFrame: "main"),
            LayoutItem(id: "scalebar", kind: .scaleBar, name: "Scale Bar",
                       rect: CGRect(x: 0.42, y: 0.665, width: 0.20, height: 0.045),
                       linkedFrame: "main"),
            LayoutItem(id: "north", kind: .northArrow, name: "North Arrow",
                       rect: CGRect(x: 0.615, y: 0.06, width: 0.045, height: 0.07),
                       linkedFrame: "main"),
            LayoutItem(id: "note", kind: .note, name: "About This Map",
                       rect: CGRect(x: 0.04, y: 0.755, width: 0.45, height: 0.085),
                       overset: true),
            LayoutItem(id: "credit", kind: .attribution, name: "Attribution",
                       rect: CGRect(x: 0.04, y: 0.90, width: 0.92, height: 0.05)),
        ]
        let insetItems: [LayoutItem] = [
            LayoutItem(id: "inset", kind: .frame, name: "Trailhead Inset · 1:10 000",
                       rect: CGRect(x: 0.08, y: 0.08, width: 0.84, height: 0.60),
                       scaleDenominator: 10_000),
            LayoutItem(id: "inset-title", kind: .title, name: "Title",
                       rect: CGRect(x: 0.08, y: 0.70, width: 0.5, height: 0.07)),
            LayoutItem(id: "inset-scale", kind: .scaleBar, name: "Scale Bar",
                       rect: CGRect(x: 0.08, y: 0.80, width: 0.22, height: 0.045),
                       linkedFrame: "inset"),
        ]
        return LayoutState(pages: [
            LayoutPage(id: "p1", name: "A2 Poster", preset: .a2, bleedMM: 0, items: posterItems),
            LayoutPage(id: "p2", name: "Trailhead Inset", preset: .a4, landscape: false, items: insetItems),
        ])
    }()
}

/// Soft-proof presentation choices (#380). Persisted, never undoable content.
struct ProofState: Equatable {
    var on = false
    var profile = "FOGRA39 · Coated"
    var intent = "Relative colorimetric"
    var simulatePaper = true
    var simulateBlack = true
    var overprintPreview = true
    var hiddenPlates: Set<String> = []
    static let plates = ["Cyan", "Magenta", "Yellow", "Black", "Reflex Blue (spot)"]
}

// MARK: - Frame-linked derived values

enum LayoutMath {
    /// Physical width of a 1 km ground segment on the page, in points (#377).
    static func pointsPerKM(scaleDenominator: Double) -> Double {
        (1_000_000 / scaleDenominator) * 72 / 25.4  // 1 km in mm × pt/mm
    }
    static func gridConvergence(_ crs: String) -> Double { crs.contains("UTM") ? -0.4 : 0.0 }

    /// The visible content region of a frame, in unit content coordinates (#378).
    static func footprint(extentOffset: CGPoint, contentZoom: Double) -> CGRect {
        let w = 1 / contentZoom
        return CGRect(x: 0.5 + extentOffset.x - w / 2, y: 0.5 + extentOffset.y - w / 2,
                      width: w, height: w)
    }

    /// Attribution text for the current content, deduplicated across layers (#379).
    static func attribution(imported: [LayerID]) -> String {
        var parts: [String] = []
        let overture = imported.filter(\.isImported)
        if !overture.isEmpty {
            parts.append("© Overture Maps Foundation · © OpenStreetMap contributors (CDLA-Permissive 2.0 / ODbL 1.0)")
        }
        parts.append("Terrain: project DEM larkspur_dem_10m.tif (EGM2008)")
        return parts.joined(separator: " · ")
    }
}

// MARK: - Layout canvas

struct LayoutView: View {
    @Bindable var model: ConceptModel
    @State private var dragItem: String?
    @State private var dragStartRect: CGRect = .zero
    @State private var dragStartOffset: CGPoint = .zero

    private var page: LayoutPage { model.layoutState.page }

    var body: some View {
        GeometryReader { geo in
            let pad = 48.0
            let pagePt = page.sizePt
            let s = min((geo.size.width - pad * 2) / pagePt.width, (geo.size.height - pad * 2) / pagePt.height)
            let pageRect = CGRect(x: (geo.size.width - pagePt.width * s) / 2,
                                  y: (geo.size.height - pagePt.height * s) / 2,
                                  width: pagePt.width * s, height: pagePt.height * s)
            ZStack {
                Color(nsColor: .underPageBackgroundColor).ignoresSafeArea()
                Canvas { ctx, _ in
                    LayoutRenderer.draw(&ctx, page: page, pageRect: pageRect, scale: s,
                                        state: model.displayed, layoutState: model.layoutState,
                                        selection: model.layoutSelection, proof: model.proof,
                                        contentsMode: model.frameContents)
                }
                .contentShape(Rectangle())
                .gesture(drag(pageRect: pageRect))
                .simultaneousGesture(TapGesture(count: 2).onEnded {
                    if let sel = model.layoutSelection,
                       page.items.first(where: { $0.id == sel })?.isFrame == true {
                        model.frameContents = sel
                    }
                })
                .onTapGesture(count: 1) { p in model.layoutSelection = hit(p, pageRect: pageRect)?.id }
            }
            .overlay(alignment: .topLeading) { badges.padding(16) }
            .overlay(alignment: .bottomTrailing) {
                LayoutZoomStrip(model: model).padding(16)
            }
        }
    }

    @ViewBuilder private var badges: some View {
        VStack(alignment: .leading, spacing: 8) {
            if model.proof.on {
                Label("Proofing \(model.proof.profile) — color values unchanged", systemImage: "eye.trianglebadge.exclamationmark")
                    .font(.callout.weight(.medium))
                    .padding(.horizontal, 12).padding(.vertical, 7)
                    .glassEffect(.regular, in: .capsule)
            }
            if let frameID = model.frameContents, let f = page.items.first(where: { $0.id == frameID }) {
                HStack(spacing: 8) {
                    Image(systemName: "map")
                    Text("Editing contents of \(f.name) — drag pans the map, Escape returns to the frame")
                }
                .font(.callout)
                .padding(.horizontal, 12).padding(.vertical, 7)
                .glassEffect(.regular.tint(.accentColor.opacity(0.25)), in: .capsule)
            }
        }
    }

    private func hit(_ p: CGPoint, pageRect: CGRect) -> LayoutItem? {
        // Topmost (last-drawn furniture) wins; frames are below furniture.
        for item in page.items.reversed() where !item.isFrame {
            if itemRect(item, pageRect: pageRect).contains(p) { return item }
        }
        for item in page.items.reversed() where item.isFrame {
            if itemRect(item, pageRect: pageRect).contains(p) { return item }
        }
        return nil
    }

    private func itemRect(_ item: LayoutItem, pageRect: CGRect) -> CGRect {
        CGRect(x: pageRect.minX + item.rect.minX * pageRect.width,
               y: pageRect.minY + item.rect.minY * pageRect.height,
               width: item.rect.width * pageRect.width,
               height: item.rect.height * pageRect.height)
    }

    private func drag(pageRect: CGRect) -> some Gesture {
        DragGesture(minimumDistance: 0)
            .onChanged { v in
                if dragItem == nil {
                    let h = hit(v.startLocation, pageRect: pageRect)
                    dragItem = h?.id
                    if let h {
                        dragStartRect = h.rect
                        dragStartOffset = h.extentOffset
                        model.beginLayoutGesture(model.frameContents == h.id ? "Pan Map Contents" : "Move \(h.name)")
                    }
                }
                guard let id = dragItem else { return }
                if model.frameContents == id {
                    // Contents mode: drag pans the map inside the frame (#61 distinct modes).
                    model.updateLayoutGesture { page in
                        guard let i = page.items.firstIndex(where: { $0.id == id }) else { return }
                        page.items[i].extentOffset = CGPoint(
                            x: max(-0.2, min(0.2, dragStartOffset.x - v.translation.width / pageRect.width)),
                            y: max(-0.2, min(0.2, dragStartOffset.y - v.translation.height / pageRect.height)))
                    }
                } else {
                    model.updateLayoutGesture { page in
                        guard let i = page.items.firstIndex(where: { $0.id == id }) else { return }
                        page.items[i].rect.origin = CGPoint(
                            x: max(0, min(1 - page.items[i].rect.width,
                                          dragStartRect.minX + v.translation.width / pageRect.width)),
                            y: max(0, min(1 - page.items[i].rect.height,
                                          dragStartRect.minY + v.translation.height / pageRect.height)))
                    }
                }
            }
            .onEnded { _ in
                model.endLayoutGesture()
                dragItem = nil
            }
    }
}

// MARK: - Renderer

enum LayoutRenderer {
    static let ink = MapRenderer.ink
    static let paper = MapRenderer.paper

    static func draw(_ ctx: inout GraphicsContext, page: LayoutPage, pageRect: CGRect, scale s: Double,
                     state: MapState, layoutState: LayoutState, selection: String?,
                     proof: ProofState, contentsMode: String?) {
        ctx.drawLayer { l in
            l.addFilter(.shadow(color: .black.opacity(0.22), radius: 16, y: 5))
            l.fill(Path(pageRect), with: .color(proof.on && proof.simulatePaper ? Color(red: 0.96, green: 0.95, blue: 0.92) : paper))
        }
        // Bleed and margin guides (#61).
        if page.bleedMM > 0 {
            let b = page.bleedMM * 72 / 25.4 * s
            ctx.stroke(Path(pageRect.insetBy(dx: -b, dy: -b)),
                       with: .color(.red.opacity(0.55)), style: StrokeStyle(lineWidth: 0.8, dash: [5, 4]))
        }
        let m = page.marginsMM * 72 / 25.4 * s
        ctx.stroke(Path(pageRect.insetBy(dx: m, dy: m)), with: .color(.blue.opacity(0.18)),
                   style: StrokeStyle(lineWidth: 0.6, dash: [3, 3]))

        let kHidden = proof.on && proof.hiddenPlates.contains("Black")
        let spotHidden = proof.on && proof.hiddenPlates.contains("Reflex Blue (spot)")
        func rect(_ item: LayoutItem) -> CGRect {
            CGRect(x: pageRect.minX + item.rect.minX * pageRect.width,
                   y: pageRect.minY + item.rect.minY * pageRect.height,
                   width: item.rect.width * pageRect.width,
                   height: item.rect.height * pageRect.height)
        }
        func inkColor(_ base: Color = ink) -> Color { kHidden ? base.opacity(0.35) : base }

        for item in page.items {
            let r = rect(item)
            switch item.kind {
            case .frame, .locator:
                drawFrame(&ctx, item: item, rect: r, state: state, page: page, s: s,
                          kHidden: kHidden, isContentsMode: contentsMode == item.id)
            case .title:
                ctx.fill(Path(roundedRect: r, cornerRadius: 3 * s), with: .color(paper.opacity(0.94)))
                ctx.draw(Text(page.id == "p1" ? "Larkspur Range" : "Trailhead")
                            .font(.system(size: 20 * s * 2.2, weight: .semibold, design: .serif))
                            .foregroundStyle(inkColor()),
                         at: CGPoint(x: r.minX + 10 * s * 2.2, y: r.midY - 4 * s), anchor: .leading)
                if page.id == "p1" {
                    ctx.draw(Text("SUMMER TRAILS · 1:25 000 · UTM 32N").font(.system(size: 7 * s * 3.0, weight: .medium))
                                .tracking(1.4).foregroundStyle(inkColor(ink.opacity(0.7))),
                             at: CGPoint(x: r.minX + 10 * s * 2.2, y: r.maxY - 9 * s), anchor: .leading)
                }
            case .legend:
                drawLegend(&ctx, rect: r, s: s, state: state, layoutState: layoutState,
                           kHidden: kHidden, spotHidden: spotHidden)
            case .scaleBar:
                drawScaleBar(&ctx, item: item, rect: r, s: s, kHidden: kHidden)
            case .northArrow:
                drawNorthArrow(&ctx, item: item, rect: r, s: s, kHidden: kHidden)
            case .note:
                ctx.draw(Text("ABOUT THIS MAP").font(.system(size: 6.4 * s * 3.0, weight: .semibold)).tracking(1.2)
                            .foregroundStyle(inkColor(ink.opacity(0.65))),
                         at: CGPoint(x: r.minX, y: r.minY + 7 * s), anchor: .leading)
                ctx.draw(Text("Surveyed June 2026 by the Wren Valley club. The High Route artwork is displaced from the surveyed line for legibility at 1:25 000; the source line is available in trails.gpkg. Contours derive from the project DEM.")
                            .font(.system(size: 5.4 * s * 3.0)).foregroundStyle(inkColor(ink.opacity(0.8))),
                         at: CGPoint(x: r.minX, y: r.minY + 22 * s), anchor: .leading)
                if item.overset {
                    let badge = CGRect(x: r.maxX - 7 * s, y: r.maxY - 7 * s, width: 14 * s, height: 14 * s)
                    ctx.fill(Path(roundedRect: badge, cornerRadius: 2), with: .color(.red))
                    ctx.draw(Text("+").font(.system(size: 10 * s, weight: .bold)).foregroundStyle(.white),
                             at: CGPoint(x: badge.midX, y: badge.midY))
                }
            case .attribution:
                ctx.draw(Text(LayoutMath.attribution(imported: state.imported))
                            .font(.system(size: 5.2 * s * 3.0)).foregroundStyle(inkColor(ink.opacity(0.65))),
                         at: CGPoint(x: r.minX, y: r.midY), anchor: .leading)
            }
            if selection == item.id, contentsMode != item.id {
                ctx.stroke(Path(r.insetBy(dx: -3, dy: -3)), with: .color(.accentColor), lineWidth: 1.2)
                for corner in [r.origin, CGPoint(x: r.maxX, y: r.minY), CGPoint(x: r.minX, y: r.maxY), CGPoint(x: r.maxX, y: r.maxY)] {
                    ctx.fill(Path(CGRect(x: corner.x - 3.5, y: corner.y - 3.5, width: 7, height: 7)), with: .color(.white))
                    ctx.stroke(Path(CGRect(x: corner.x - 3.5, y: corner.y - 3.5, width: 7, height: 7)), with: .color(.accentColor), lineWidth: 1.2)
                }
            }
        }

        // Soft-proof simulation: presentation only, source colors untouched (#380).
        if proof.on {
            var p = ctx
            p.blendMode = .saturation
            p.opacity = 0.75
            p.fill(Path(pageRect), with: .color(Color(white: 0.55)))
            var w = ctx
            w.blendMode = .multiply
            w.opacity = proof.simulateBlack ? 0.10 : 0.06
            w.fill(Path(pageRect), with: .color(Color(red: 0.98, green: 0.96, blue: 0.90)))
        }
    }

    private static func drawFrame(_ ctx: inout GraphicsContext, item: LayoutItem, rect r: CGRect,
                                  state: MapState, page: LayoutPage, s: Double,
                                  kHidden: Bool, isContentsMode: Bool) {
        ctx.drawLayer { m in
            if item.clip { m.clip(to: Path(r)) }
            let zoom = item.contentZoom
            let content = CGRect(x: r.minX - (zoom - 1) * r.width / 2 - item.extentOffset.x * r.width,
                                 y: r.minY - (zoom - 1) * r.height / 2 - item.extentOffset.y * r.height,
                                 width: r.width * zoom, height: r.height * zoom)
            m.fill(Path(r), with: .color(Color(red: 0.88, green: 0.89, blue: 0.84)))
            if item.kind == .locator {
                // Same source snapshot, smaller scale: the region reads first, detail
                // groups are hidden by explicit frame overrides (#59).
                m.opacity = 0.8
                m.draw(Image(decorative: TerrainHolder.shared.tint, scale: 1), in: content)
                m.opacity = 1
                var boundary = Path()
                let b = content
                boundary.addEllipse(in: CGRect(x: b.minX + b.width * 0.06, y: b.minY + b.height * 0.04,
                                               width: b.width * 0.88, height: b.height * 0.92))
                m.stroke(boundary, with: .color(Color(red: 0.35, green: 0.45, blue: 0.35).opacity(0.7)),
                         style: StrokeStyle(lineWidth: 1.2, dash: [6 * s, 3 * s]))
                m.draw(Text("LARKSPUR REGION").font(.system(size: 4.2 * s * 3.0, weight: .semibold)).tracking(1.1)
                        .foregroundStyle(Color(red: 0.35, green: 0.45, blue: 0.35).opacity(0.8)),
                       at: CGPoint(x: b.midX, y: b.minY + b.height * 0.12))
                // Extent indicator: the referenced frame's footprint in this frame's CRS (#378).
                if let refID = item.extentIndicatorFor,
                   let ref = page.items.first(where: { $0.id == refID }) {
                    let fp = LayoutMath.footprint(extentOffset: ref.extentOffset, contentZoom: ref.contentZoom)
                    let fr = CGRect(x: content.minX + fp.minX * content.width,
                                    y: content.minY + fp.minY * content.height,
                                    width: fp.width * content.width, height: fp.height * content.height)
                    m.fill(Path(fr), with: .color(.accentColor.opacity(0.10)))
                    m.stroke(Path(fr), with: .color(.accentColor.opacity(0.85)), lineWidth: 1.4)
                    m.draw(Text("\(ref.name) extent").font(.system(size: 5.4 * s * 3.0, weight: .medium))
                            .foregroundStyle(Color.accentColor),
                           at: CGPoint(x: fr.minX + 3, y: fr.maxY + 8 * s), anchor: .leading)
                }
            } else {
                m.draw(Image(decorative: TerrainHolder.shared.tint, scale: 1), in: content)
                var h = m
                h.blendMode = .multiply
                h.opacity = state.hillshade
                h.draw(Image(decorative: TerrainHolder.shared.shade, scale: 1), in: content)
                let t = CGAffineTransform(translationX: content.minX, y: content.minY)
                    .scaledBy(x: content.width, y: content.height)
                if !item.hiddenGroups.contains("Contours") {
                    m.stroke(TerrainHolder.shared.majorContours.applying(t),
                             with: .color(MapRenderer.contourInk.opacity(state.contourOpacity * (kHidden ? 0.5 : 1))),
                             lineWidth: 0.8 * s * 2)
                }
                if !item.hiddenGroups.contains("Route artwork") {
                    let trail = state.route.path().applying(t)
                    m.stroke(trail, with: .color(paper), style: StrokeStyle(lineWidth: (state.trailWidth + state.casingWidth * 2) * s * 2, lineCap: .round, lineJoin: .round))
                    m.stroke(trail, with: .color(state.trailColor.opacity(kHidden ? 0.75 : 1)),
                             style: StrokeStyle(lineWidth: state.trailWidth * s * 2, lineCap: .round, lineJoin: .round))
                }
                if !item.hiddenGroups.contains("Peak labels") {
                    for peak in Terrain.peaks {
                        let c = CGPoint(x: content.minX + peak.point.x * content.width,
                                        y: content.minY + peak.point.y * content.height)
                        m.draw(Text(peak.name.uppercased()).font(.system(size: 4.6 * s * 3.0, weight: .semibold))
                                .tracking(0.8).foregroundStyle(ink.opacity(kHidden ? 0.35 : 1)),
                               at: CGPoint(x: c.x, y: c.y + 5 * s))
                    }
                }
                if item.graticule && !item.hiddenGroups.contains("Graticule") { drawGraticule(&m, rect: r, s: s) }
            }
            m.stroke(Path(r), with: .color(ink.opacity(0.8)), lineWidth: isContentsMode ? 2.2 : 0.9)
        }
    }

    private static func drawGraticule(_ ctx: inout GraphicsContext, rect r: CGRect, s: Double) {
        // Projected grid: UTM eastings/northings at bounded automatic intervals (#378).
        for k in 1..<8 {
            let f = Double(k) / 8
            var v = Path(); v.move(to: CGPoint(x: r.minX + f * r.width, y: r.minY)); v.addLine(to: CGPoint(x: r.minX + f * r.width, y: r.maxY))
            ctx.stroke(v, with: .color(.black.opacity(0.10)), lineWidth: 0.5)
            var h = Path(); h.move(to: CGPoint(x: r.minX, y: r.minY + f * r.height)); h.addLine(to: CGPoint(x: r.maxX, y: r.minY + f * r.height))
            ctx.stroke(h, with: .color(.black.opacity(0.10)), lineWidth: 0.5)
        }
        for k in 1..<8 {
            let f = Double(k) / 8
            let e = Int(Ground.originE + f * Ground.width)
            ctx.draw(Text("\(e)").font(.system(size: 4.2 * s * 3.0)).foregroundStyle(ink.opacity(0.55)),
                     at: CGPoint(x: r.minX + f * r.width, y: r.minY - 5 * s))
        }
    }

    private static func drawScaleBar(_ ctx: inout GraphicsContext, item: LayoutItem, rect r: CGRect, s: Double, kHidden: Bool) {
        let color = ink.opacity(kHidden ? 0.35 : 1)
        // Physical ground length from the linked frame's scale (#377).
        let ptPerKM = LayoutMath.pointsPerKM(scaleDenominator: item.scaleDenominator)
        let segKM = 0.5
        let segW = min(ptPerKM * segKM * s * 2.2 / 2.2, r.width / 4)
        let y = r.minY + 8 * s * 2.2
        for k in 0..<4 {
            let seg = CGRect(x: r.minX + Double(k) * segW, y: y, width: segW, height: 3.4 * s * 2.2)
            ctx.fill(Path(seg), with: .color(k % 2 == 0 ? color : paper))
            ctx.stroke(Path(seg), with: .color(color), lineWidth: 0.6)
        }
        for (k, t) in ["0", "0.5", "1", "1.5", "2 km"].enumerated() {
            ctx.draw(Text(t).font(.system(size: 4.6 * s * 3.0)).foregroundStyle(color),
                     at: CGPoint(x: r.minX + Double(k) * segW, y: y - 5 * s))
        }
        ctx.draw(Text("at frame centre").font(.system(size: 3.8 * s * 3.0)).foregroundStyle(color.opacity(0.7)),
                 at: CGPoint(x: r.minX, y: y + 12 * s * 2.2), anchor: .leading)
    }

    private static func drawNorthArrow(_ ctx: inout GraphicsContext, item: LayoutItem, rect r: CGRect, s: Double, kHidden: Bool) {
        let c = CGPoint(x: r.midX, y: r.midY)
        let angle = (item.gridNorth ? LayoutMath.gridConvergence("WGS 84 / UTM 32N") : 0) * .pi / 180
        var arrow = Path()
        let hgt = r.height * 0.42, wdt = r.width * 0.20
        arrow.move(to: CGPoint(x: 0, y: -hgt)); arrow.addLine(to: CGPoint(x: wdt, y: hgt))
        arrow.addLine(to: CGPoint(x: 0, y: hgt * 0.55)); arrow.addLine(to: CGPoint(x: -wdt, y: hgt))
        arrow.closeSubpath()
        let t = CGAffineTransform(translationX: c.x, y: c.y).rotated(by: angle)
        ctx.fill(arrow.applying(t), with: .color(ink.opacity(kHidden ? 0.35 : 1)))
        ctx.draw(Text(item.gridNorth ? "GN" : "N").font(.system(size: 6 * s * 3.0, weight: .semibold))
                    .foregroundStyle(ink.opacity(kHidden ? 0.35 : 1)),
                 at: CGPoint(x: c.x, y: r.minY + 4 * s))
    }

    private static func drawLegend(_ ctx: inout GraphicsContext, rect r: CGRect, s: Double,
                                   state: MapState, layoutState: LayoutState,
                                   kHidden: Bool, spotHidden: Bool) {
        ctx.fill(Path(roundedRect: r, cornerRadius: 3 * s), with: .color(paper.opacity(0.94)))
        ctx.stroke(Path(roundedRect: r, cornerRadius: 3 * s), with: .color(ink.opacity(0.25)), lineWidth: 0.5)
        ctx.draw(Text("LEGEND").font(.system(size: 5.2 * s * 3.0, weight: .semibold)).tracking(1.4)
                    .foregroundStyle(ink.opacity(kHidden ? 0.35 : 0.7)),
                 at: CGPoint(x: r.minX + 8 * s * 2.2, y: r.minY + 9 * s * 2.2), anchor: .leading)
        var y = r.minY + 20 * s * 2.2
        let entries = LegendModel.entries(state: state, layoutState: layoutState)
        for e in entries {
            let swatch = CGRect(x: r.minX + 8 * s * 2.2, y: y - 4 * s * 2.2, width: 16 * s * 2.2, height: 8 * s * 2.2)
            switch e.swatch {
            case .line(let c):
                var p = Path(); p.move(to: CGPoint(x: swatch.minX, y: swatch.midY)); p.addLine(to: CGPoint(x: swatch.maxX, y: swatch.midY))
                ctx.stroke(p, with: .color(spotHidden && e.isSpot ? c.opacity(0.2) : c), lineWidth: 2 * s * 2.2)
            case .patch(let c):
                ctx.fill(Path(roundedRect: swatch.insetBy(dx: 1, dy: 0.5), cornerRadius: 1.5), with: .color(spotHidden && e.isSpot ? c.opacity(0.2) : c.opacity(0.8)))
            }
            let labelColor = e.orphaned ? Color.orange : ink.opacity(kHidden ? 0.35 : 1)
            ctx.draw(Text(e.label).font(.system(size: 5.4 * s * 3.0)).foregroundStyle(labelColor),
                     at: CGPoint(x: swatch.maxX + 7 * s * 3.0, y: y), anchor: .leading)
            if e.overridden {
                ctx.draw(Text("edited").font(.system(size: 3.6 * s * 3.0).italic()).foregroundStyle(.secondary),
                         at: CGPoint(x: r.maxX - 6 * s * 2.2, y: y), anchor: .trailing)
            }
            y += 11.5 * s * 2.2
        }
    }
}

/// Terrain images are expensive to rebuild; share one instance.
enum TerrainHolder {
    static let shared = Terrain.make()
}

// MARK: - Dynamic legend model (#60)

struct LegendEntry: Identifiable {
    enum Swatch { case line(Color), patch(Color) }
    let id: String
    let generatedLabel: String
    let label: String
    let swatch: Swatch
    let overridden: Bool
    let orphaned: Bool
    let isSpot: Bool
}

enum LegendModel {
    static func entries(state: MapState, layoutState: LayoutState) -> [LegendEntry] {
        var base: [(String, String, LegendEntry.Swatch, Bool)] = [
            ("trail", "High Route", .line(state.trailColor), false),
            ("hut", "Mountain hut", .patch(MapRenderer.ink), false),
            ("contour", "Contour, 50 m", .line(MapRenderer.contourInk), false),
        ]
        if state.imported.contains(.overturePlaces) {
            base.append(("viewpoint", "Viewpoint", .patch(Overture.category("scenic_viewpoint").color), false))
            base.append(("water", "Drinking water", .patch(Overture.category("drinking_water").color), false))
        }
        if state.imported.contains(.steepness) {
            base.append(("steep", "Steep sections", .patch(Color(red: 0.80, green: 0.18, blue: 0.16)), true))
        }
        var out = base.map { id, generated, swatch, spot in
            let override = layoutState.legendOverrides[id]
            return LegendEntry(id: id, generatedLabel: generated, label: override ?? generated,
                               swatch: swatch, overridden: override != nil, orphaned: false, isSpot: spot)
        }
        // Overrides whose rule no longer exists are explicit, never silently dropped (#60).
        for (id, label) in layoutState.legendOverrides where !base.contains(where: { $0.0 == id }) {
            out.append(LegendEntry(id: id, generatedLabel: "(rule removed)", label: label,
                                   swatch: .patch(.gray.opacity(0.4)), overridden: true, orphaned: true, isSpot: false))
        }
        return out
    }
}

// MARK: - Layout zoom strip (physical units, not canvas zoom)

struct LayoutZoomStrip: View {
    @Bindable var model: ConceptModel

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "ruler")
            Text("\(model.layoutState.page.preset.rawValue) \(model.layoutState.page.landscape ? "landscape" : "portrait")")
            Text("·")
            Text("\(Int(model.layoutState.page.sizeMM.width))×\(Int(model.layoutState.page.sizeMM.height)) mm")
            if model.layoutState.page.bleedMM > 0 {
                Text("·")
                Text("bleed \(Int(model.layoutState.page.bleedMM)) mm")
            }
        }
        .font(.caption)
        .foregroundStyle(.secondary)
        .padding(.horizontal, 10).padding(.vertical, 6)
        .glassEffect(.regular, in: .capsule)
    }
}

// MARK: - Layout sidebar (#61 pages)

struct LayoutSidebar: View {
    @Bindable var model: ConceptModel

    var body: some View {
        List(selection: Binding(get: { model.layoutState.selectedPage },
                                set: { if let i = $0 { model.layoutEdit("Select Page") { $0.selectedPage = i } } })) {
            Section("Pages") {
                ForEach(Array(model.layoutState.pages.enumerated()), id: \.element.id) { i, p in
                    Label {
                        VStack(alignment: .leading, spacing: 1) {
                            Text(p.name)
                            Text("\(p.preset.rawValue) \(p.landscape ? "landscape" : "portrait") · \(p.items.count) items")
                                .font(.caption2).foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: "doc.richtext")
                    }
                    .tag(i)
                    .contextMenu {
                        Button("Duplicate Page") { model.layoutEdit("Duplicate Page") { s in
                            var copy = s.pages[i]; copy.id = "p\(s.pages.count + 1)-copy"; copy.name += " Copy"
                            s.pages.insert(copy, at: i + 1)
                        } }
                    }
                }
            }
            Section("Items on This Page") {
                ForEach(model.layoutState.page.items) { item in
                    Label(item.name, systemImage: item.symbol)
                        .foregroundStyle(model.layoutSelection == item.id ? Color.accentColor : .primary)
                        .onTapGesture { model.layoutSelection = item.id }
                }
            }
            Section {
                Button { model.addLocatorFrame() } label: {
                    Label("Add Locator Frame", systemImage: "plus.rectangle.on.rectangle")
                }
                .help("New frame on the shared snapshot: suggested 10× smaller scale, detail hidden by override, extent indicator linked. #59/#378")
            }
            Section("Library") {
                Label("Symbols · 3 shared definitions", systemImage: "square.on.square")
                    .foregroundStyle(.secondary).selectionDisabled()
                Label("Graphic & text styles · 5", systemImage: "paintbrush")
                    .foregroundStyle(.secondary).selectionDisabled()
            }
            Section("Not in This Concept") {
                Label("Production templates (#385)", systemImage: "doc.on.doc").foregroundStyle(.tertiary).selectionDisabled()
                Label("Atlas generation (#386)", systemImage: "map").foregroundStyle(.tertiary).selectionDisabled()
                Label("Studio batch jobs (#387)", systemImage: "shippingbox").foregroundStyle(.tertiary).selectionDisabled()
            }
        }
    }
}

// MARK: - Layout inspector (#61 controls)

struct LayoutInspector: View {
    @Bindable var model: ConceptModel

    var body: some View {
        VStack(spacing: 0) {
            Picker("", selection: $model.inspectorTab) {
                Text("Layout").tag(0)
                Text("Preflight").tag(1)
                Text("Proof").tag(2)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(.horizontal, 12)
            .padding(.vertical, 10)

            switch model.inspectorTab {
            case 0: layoutTab
            case 1: PreflightView(model: model)
            default: ProofView(model: model)
            }
        }
    }

    @ViewBuilder private var layoutTab: some View {
        Form {
            pageSection(model: model)
            if let sel = model.layoutSelection,
               let item = model.layoutState.page.items.first(where: { $0.id == sel }) {
                itemSections(item)
            } else {
                Section {
                    Text("Select a page item — a map frame, legend, scale bar or text block — to edit it.")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }
        }
        .formStyle(.grouped)
    }

    private func pageSection(model: ConceptModel) -> some View {
        Section("Page · \(model.layoutState.page.name)") {
            Picker("Size", selection: Binding(
                get: { model.layoutState.page.preset },
                set: { v in model.layoutEdit("Change Page Size") { $0.pages[$0.selectedPage].preset = v } })) {
                ForEach(PagePreset.allCases) { Text($0.rawValue).tag($0) }
            }
            Picker("Orientation", selection: Binding(
                get: { model.layoutState.page.landscape },
                set: { v in model.layoutEdit("Change Orientation") { $0.pages[$0.selectedPage].landscape = v } })) {
                Text("Landscape").tag(true); Text("Portrait").tag(false)
            }
            LabeledContent("Margins", value: "\(Int(model.layoutState.page.marginsMM)) mm")
            Stepper(value: Binding(
                get: { model.layoutState.page.bleedMM },
                set: { v in model.layoutEdit("Change Bleed") { $0.pages[$0.selectedPage].bleedMM = v } }),
                    in: 0...10, step: 3) {
                LabeledContent("Bleed", value: "\(Int(model.layoutState.page.bleedMM)) mm")
            }
            LabeledContent("Units", value: "mm · stored as physical points")
        }
    }

    @ViewBuilder private func itemSections(_ item: LayoutItem) -> some View {
        Section {
            LabeledContent {
                Text(item.isFrame ? "Map frame" : item.kind.rawValue.capitalized).foregroundStyle(.secondary)
            } label: {
                Label(item.name, systemImage: item.symbol).font(.headline)
            }
        }
        switch item.kind {
        case .frame, .locator: frameSections(item)
        case .legend: legendSections(item)
        case .scaleBar: scaleBarSections(item)
        case .northArrow: northSections(item)
        case .note, .title: textSections(item)
        case .attribution: attributionSections(item)
        }
    }

    private func frameSections(_ item: LayoutItem) -> some View {
        Group {
            Section("Contents") {
                Picker("Source", selection: .constant("snapshot")) {
                    Text("Larkspur Range · snapshot r7").tag("snapshot")
                }
                .help("Frames view the shared source snapshot; there is no second map to keep in sync. #59")
                Picker("Scale policy", selection: Binding(
                    get: { item.scalePolicy },
                    set: { v in model.layoutEdit("Change Scale Policy") { s in s.pages[s.selectedPage].items[itemIndex(item)].scalePolicy = v } })) {
                    ForEach(ScalePolicy.allCases) { Text($0.rawValue).tag($0) }
                }
                if item.scalePolicy == .fixed {
                    Stepper(value: Binding(
                        get: { item.scaleDenominator },
                        set: { v in model.layoutEdit("Change Frame Scale") { s in s.pages[s.selectedPage].items[itemIndex(item)].scaleDenominator = v } }),
                            in: 5_000...500_000, step: 5_000) {
                        LabeledContent("Scale", value: "1:\(Int(item.scaleDenominator).formatted(.number.grouping(.never)))")
                    }
                }
                Picker("CRS", selection: Binding(
                    get: { item.crs },
                    set: { v in model.layoutEdit("Change Frame CRS") { s in s.pages[s.selectedPage].items[itemIndex(item)].crs = v } })) {
                    Text("WGS 84 / UTM 32N").tag("WGS 84 / UTM 32N")
                    Text("WGS 84 / Web Mercator").tag("WGS 84 / Web Mercator")
                    Text("CH1903+ / LV95").tag("CH1903+ / LV95")
                }
                Toggle("Clip to frame", isOn: Binding(
                    get: { item.clip },
                    set: { v in model.layoutEdit("Toggle Frame Clip") { s in s.pages[s.selectedPage].items[itemIndex(item)].clip = v } }))
                if item.kind == .frame {
                    Toggle("Graticule · 1 km grid", isOn: Binding(
                        get: { item.graticule },
                        set: { v in model.layoutEdit("Toggle Graticule") { s in s.pages[s.selectedPage].items[itemIndex(item)].graticule = v } }))
                }
            }
            Section {
                ForEach(LayoutItem.frameGroups, id: \.self) { group in
                    Toggle(group, isOn: Binding(
                        get: { !item.hiddenGroups.contains(group) },
                        set: { on in model.layoutEdit((on ? "Show " : "Hide ") + group + " in Frame") { s in
                            var groups = s.pages[s.selectedPage].items[itemIndex(item)].hiddenGroups
                            if on { groups.removeAll { $0 == group } } else if !groups.contains(group) { groups.append(group) }
                            s.pages[s.selectedPage].items[itemIndex(item)].hiddenGroups = groups
                        } }))
                }
            } header: {
                Text("Frame Overrides")
            } footer: {
                Text("Detail layers drop out by scale range automatically; these toggles are explicit per-frame exceptions, visible here and undoable. #59")
                    .font(.caption)
            }
            if item.kind == .locator {
                Section {
                    Picker("Extent indicator", selection: Binding(
                        get: { item.extentIndicatorFor ?? "" },
                        set: { v in model.layoutEdit(v.isEmpty ? "Remove Extent Indicator" : "Link Extent Indicator") { s in
                            s.pages[s.selectedPage].items[itemIndex(item)].extentIndicatorFor = v.isEmpty ? nil : v
                        } })) {
                        Text("None").tag("")
                        ForEach(model.layoutState.page.items.filter { $0.isFrame && $0.id != item.id }) {
                            Text($0.name).tag($0.id)
                        }
                    }
                    if item.extentIndicatorFor != nil {
                        Text("The footprint is transformed into this frame's CRS — densified, rotation-aware and clipped — never a drawn rectangle. It follows the referenced frame's extent. #378")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                } header: {
                    Text("Extent Indicator (#378)")
                }
            }
            Section {
                Button {
                    model.frameContents = item.id
                } label: {
                    Label(model.frameContents == item.id ? "Editing Contents — Done" : "Edit Map Contents", systemImage: "map")
                }
                .help("Pan and zoom the map inside the frame without moving the frame. Escape finishes.")
            } footer: {
                Text("Rotation stays unavailable until #171 lands; layout and view state persist separately.")
                    .font(.caption)
            }
        }
    }

    @ViewBuilder private func scaleBarSections(_ item: LayoutItem) -> some View {
        Section("Measurement (#377)") {
            Picker("Linked frame", selection: Binding(
                get: { item.linkedFrame ?? "main" },
                set: { v in model.layoutEdit("Relink Scale Bar") { s in s.pages[s.selectedPage].items[itemIndex(item)].linkedFrame = v } })) {
                ForEach(model.layoutState.page.items.filter(\.isFrame)) { Text($0.name).tag($0.id) }
            }
            LabeledContent("Ground units", value: "Kilometres · 0.5 km segments")
            LabeledContent("Reference", value: "Frame centre · geodesic in UTM 32N")
            Text("The bar is computed at the frame centre. UTM scale varies by less than 0.05 % across this extent.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder private func northSections(_ item: LayoutItem) -> some View {
        Section("Reference (#377)") {
            Picker("North", selection: Binding(
                get: { item.gridNorth },
                set: { v in model.layoutEdit("Change North Reference") { s in s.pages[s.selectedPage].items[itemIndex(item)].gridNorth = v } })) {
                Text("True north").tag(false)
                Text("Grid north (UTM)").tag(true)
            }
            if item.gridNorth {
                LabeledContent("Grid convergence", value: "−0.4° at frame centre")
            }
            Text("Magnetic north is not offered: declination is time-varying and not modelled here.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder private func legendSections(_ item: LayoutItem) -> some View {
        Section("Source (#60)") {
            LabeledContent("Linked frame", value: model.layoutState.page.items.first(where: { $0.id == item.linkedFrame })?.name ?? "—")
            Picker("Entries", selection: .constant("visible")) {
                Text("Visible in frame").tag("visible")
                Text("All configured rules").tag("all")
            }
            LabeledContent("Columns", value: "1 · wraps at page margin")
        }
        Section("Entries") {
            let entries = LegendModel.entries(state: model.state, layoutState: model.layoutState)
            ForEach(entries) { e in
                HStack {
                    Text(e.label)
                        .foregroundStyle(e.orphaned ? Color.orange : Color.primary)
                    Spacer()
                    if e.orphaned {
                        Button("Reconcile") { model.layoutEdit("Reconcile Legend Override") { s in s.legendOverrides.removeValue(forKey: e.id) } }
                            .controlSize(.small)
                    } else if e.overridden {
                        Text("override").font(.caption2).foregroundStyle(.secondary)
                        Button("Reset") { model.layoutEdit("Reset Legend Override") { s in s.legendOverrides.removeValue(forKey: e.id) } }
                            .controlSize(.small)
                    } else {
                        Button("Rename…") { model.layoutEdit("Override Legend Entry") { s in s.legendOverrides[e.id] = e.generatedLabel + " (edited)" } }
                            .controlSize(.small)
                    }
                }
            }
            Text("Entries follow the linked frame's styles. Your text and order overrides survive style changes; removed rules are shown as orphaned, never silently dropped.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder private func textSections(_ item: LayoutItem) -> some View {
        Section("Typography (#373)") {
            Picker("Style", selection: .constant("body")) {
                Text("Map Notes · paragraph style").tag("body")
                Text("Title · character style").tag("title")
            }
            LabeledContent("Font", value: model.layoutState.fontFixed ? "Helvetica Neue" : "Aventa Next — substituted")
                .foregroundStyle(model.layoutState.fontFixed ? Color.primary : Color.orange)
            LabeledContent("Size", value: "8.5 pt · leading 11 pt")
            LabeledContent("Tracking", value: "+0.2 pt")
            if item.overset {
                HStack {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
                    Text("Overset text — the box is too small for its content.")
                        .font(.caption)
                    Spacer()
                    Button("Expand Box") { model.layoutEdit("Expand Text Box") { p in
                        p.pages[p.selectedPage].items[itemIndex(item)].rect.size.height += 0.05
                        p.pages[p.selectedPage].items[itemIndex(item)].overset = false
                    } }.controlSize(.small)
                }
            }
        }
    }

    @ViewBuilder private func attributionSections(_ item: LayoutItem) -> some View {
        Section("Attribution (#379)") {
            Picker("Scope", selection: .constant("page")) {
                Text("This page's frames").tag("page")
                Text("Whole project").tag("project")
            }
            Text(LayoutMath.attribution(imported: model.state.imported))
                .font(.caption).textSelection(.enabled)
            Text("Regenerated from source records; repeated credits are deduplicated. Hidden sources that still contribute to a composite are included.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    private func itemIndex(_ item: LayoutItem) -> Int {
        model.layoutState.page.items.firstIndex(where: { $0.id == item.id })!
    }
}

// MARK: - Proof (#380)

struct ProofView: View {
    @Bindable var model: ConceptModel

    var body: some View {
        Form {
            Section("Soft Proof") {
                Toggle("Proof Colors", isOn: $model.proof.on)
                Picker("Simulate", selection: $model.proof.profile) {
                    Text("FOGRA39 · Coated").tag("FOGRA39 · Coated")
                    Text("GRACoL 2013 · Coated").tag("GRACoL 2013 · Coated")
                    Text("FOGRA47 · Uncoated").tag("FOGRA47 · Uncoated")
                }
                Picker("Rendering intent", selection: $model.proof.intent) {
                    Text("Relative colorimetric").tag("Relative colorimetric")
                    Text("Perceptual").tag("Perceptual")
                }
                Toggle("Simulate paper color", isOn: $model.proof.simulatePaper)
                Toggle("Simulate black ink", isOn: $model.proof.simulateBlack)
                Toggle("Overprint preview", isOn: $model.proof.overprintPreview)
            }
            if model.proof.on {
                Section("Separations") {
                    ForEach(ProofState.plates, id: \.self) { plate in
                        HStack {
                            Circle().fill(plateColor(plate)).frame(width: 10, height: 10)
                            Text(plate)
                            Spacer()
                            Button {
                                if model.proof.hiddenPlates.contains(plate) {
                                    model.proof.hiddenPlates.remove(plate)
                                } else {
                                    model.proof.hiddenPlates.insert(plate)
                                }
                            } label: {
                                Image(systemName: model.proof.hiddenPlates.contains(plate) ? "eye.slash" : "eye")
                                    .foregroundStyle(model.proof.hiddenPlates.contains(plate) ? .secondary : .tertiary)
                            }
                            .buttonStyle(.borderless)
                        }
                    }
                    Text("Screen preview is indicative, not a color-managed separation; trapping and halftones are not simulated. Hiding plates changes only this preview — document colors are untouched.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
        }
        .formStyle(.grouped)
    }

    private func plateColor(_ plate: String) -> Color {
        switch plate {
        case "Cyan": Color(red: 0.0, green: 0.62, blue: 0.87)
        case "Magenta": Color(red: 0.85, green: 0.12, blue: 0.48)
        case "Yellow": Color(red: 0.98, green: 0.83, blue: 0.10)
        case "Black": .black
        default: Color(red: 0.16, green: 0.20, blue: 0.55)
        }
    }
}

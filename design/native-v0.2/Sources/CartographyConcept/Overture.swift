import SwiftUI

/// Fictional features standing in for an Overture Maps extract of the map extent.
/// Geometry, names and counts are invented; category names are illustrative.
enum Overture {
    static let release = "2026-09-17.0"
    static let bucket = "s3://overturemaps-us-west-2/release/\(release)"

    struct Category: Identifiable, Hashable {
        let id: String
        let name: String
        let symbol: String
        let color: Color
    }

    static let categories: [Category] = [
        Category(id: "alpine_hut", name: "Alpine hut", symbol: "house.fill", color: Color(red: 0.55, green: 0.33, blue: 0.20)),
        Category(id: "campground", name: "Campground", symbol: "tent.fill", color: Color(red: 0.24, green: 0.52, blue: 0.30)),
        Category(id: "lodging", name: "Lodging", symbol: "bed.double.fill", color: Color(red: 0.45, green: 0.32, blue: 0.62)),
        Category(id: "scenic_viewpoint", name: "Viewpoint", symbol: "binoculars.fill", color: Color(red: 0.86, green: 0.47, blue: 0.12)),
        Category(id: "drinking_water", name: "Drinking water", symbol: "drop.fill", color: Color(red: 0.13, green: 0.52, blue: 0.78)),
        Category(id: "parking", name: "Parking", symbol: "parkingsign", color: Color(red: 0.20, green: 0.36, blue: 0.72)),
        Category(id: "bus_stop", name: "Bus stop", symbol: "bus.fill", color: Color(red: 0.20, green: 0.36, blue: 0.72)),
        Category(id: "restaurant", name: "Restaurant", symbol: "fork.knife", color: Color(red: 0.78, green: 0.25, blue: 0.22)),
        Category(id: "first_aid", name: "First aid", symbol: "cross.case.fill", color: Color(red: 0.80, green: 0.16, blue: 0.20)),
    ]

    static func category(_ id: String) -> Category { categories.first { $0.id == id }! }

    struct Place: Identifiable {
        let id: String
        let name: String
        let category: String
        let confidence: Double
        let point: CGPoint
        let labeled: Bool
    }

    static let places: [Place] = [
        Place(id: "08f1f…a21", name: "Corvid Bivouac", category: "alpine_hut", confidence: 0.91, point: CGPoint(x: 0.70, y: 0.47), labeled: true),
        Place(id: "08f1f…b07", name: "Wren Lake Campground", category: "campground", confidence: 0.88, point: CGPoint(x: 0.255, y: 0.665), labeled: true),
        Place(id: "08f1f…c3e", name: "Hamlet Inn", category: "lodging", confidence: 0.94, point: CGPoint(x: 0.125, y: 0.80), labeled: false),
        Place(id: "08f1f…d12", name: "Pass Viewpoint", category: "scenic_viewpoint", confidence: 0.77, point: CGPoint(x: 0.52, y: 0.355), labeled: true),
        Place(id: "08f1f…e90", name: "Eastern Lookout", category: "scenic_viewpoint", confidence: 0.71, point: CGPoint(x: 0.86, y: 0.34), labeled: true),
        Place(id: "08f1f…f45", name: "Tarn Spring", category: "drinking_water", confidence: 0.64, point: CGPoint(x: 0.345, y: 0.565), labeled: true),
        Place(id: "08f20…011", name: "Trailhead Parking", category: "parking", confidence: 0.97, point: CGPoint(x: 0.055, y: 0.875), labeled: false),
        Place(id: "08f20…02b", name: "Wren Hamlet", category: "bus_stop", confidence: 0.92, point: CGPoint(x: 0.155, y: 0.835), labeled: false),
        Place(id: "08f20…03c", name: "Hamlet Café", category: "restaurant", confidence: 0.86, point: CGPoint(x: 0.095, y: 0.825), labeled: false),
        Place(id: "08f20…04d", name: "Mountain Rescue Post", category: "first_aid", confidence: 0.82, point: CGPoint(x: 0.42, y: 0.66), labeled: false),
        Place(id: "08f20…05e", name: "Ibex Meadow Spring", category: "drinking_water", confidence: 0.58, point: CGPoint(x: 0.62, y: 0.55), labeled: false),
    ]

    /// Small rotated building footprints, deterministically scattered.
    static let buildings: [Path] = {
        var rng: UInt64 = 0x9E3779B97F4A7C15
        func rand() -> Double {
            rng = rng &* 6364136223846793005 &+ 1442695040888963407
            return Double(rng >> 33) / Double(1 << 31)
        }
        var out: [Path] = []
        let clusters: [(CGPoint, Int, Double)] = [
            (CGPoint(x: 0.115, y: 0.82), 30, 0.040),
            (CGPoint(x: 0.255, y: 0.675), 5, 0.012),
            (CGPoint(x: 0.70, y: 0.475), 2, 0.006),
            (CGPoint(x: 0.462, y: 0.312), 1, 0.0),
        ]
        for (c, n, spread) in clusters {
            for _ in 0..<n {
                let p = CGPoint(x: c.x + (rand() - 0.5) * spread * 1.6, y: c.y + (rand() - 0.5) * spread)
                let w = 0.004 + rand() * 0.004, h = 0.004 + rand() * 0.003
                let a = 0.35 + (rand() - 0.5) * 0.4
                let rect = Path(CGRect(x: -w / 2, y: -h / 2, width: w, height: h))
                out.append(rect.applying(CGAffineTransform(rotationAngle: a)).applying(CGAffineTransform(translationX: p.x, y: p.y)))
            }
        }
        return out
    }()

    struct Segment {
        let cls: String
        let name: String?
        let points: [CGPoint]
    }

    static let segments: [Segment] = [
        Segment(cls: "secondary", name: "Wren Valley Road", points: [
            CGPoint(x: -0.01, y: 0.99), CGPoint(x: 0.04, y: 0.93), CGPoint(x: 0.07, y: 0.88),
            CGPoint(x: 0.10, y: 0.84), CGPoint(x: 0.14, y: 0.82), CGPoint(x: 0.20, y: 0.81)]),
        Segment(cls: "residential", name: nil, points: [
            CGPoint(x: 0.10, y: 0.84), CGPoint(x: 0.11, y: 0.80), CGPoint(x: 0.13, y: 0.78)]),
        Segment(cls: "track", name: "Lake Track", points: [
            CGPoint(x: 0.20, y: 0.81), CGPoint(x: 0.235, y: 0.73), CGPoint(x: 0.255, y: 0.675)]),
        Segment(cls: "path", name: nil, points: [
            CGPoint(x: 0.42, y: 0.66), CGPoint(x: 0.47, y: 0.62), CGPoint(x: 0.58, y: 0.57), CGPoint(x: 0.62, y: 0.55)]),
    ]

    static func segmentPath(_ s: Segment) -> Path {
        var p = Path(); p.addLines(s.points); return p
    }
}

enum SymbolStyle: String, CaseIterable, Identifiable {
    case badge, glyph, dot
    var id: String { rawValue }
    var name: String { rawValue.capitalized }
}

/// Draws imported Overture layers. Shared by the map and the catalog preview.
enum OvertureRenderer {
    static func drawRoads(_ ctx: inout GraphicsContext, transform t: CGAffineTransform, scale s: Double, emphasis: Double = 1) {
        let ink = MapRenderer.ink
        for seg in Overture.segments {
            let p = Overture.segmentPath(seg).applying(t)
            switch seg.cls {
            case "secondary":
                ctx.stroke(p, with: .color(ink.opacity(0.75 * emphasis)), style: StrokeStyle(lineWidth: 3.4 * s, lineCap: .round, lineJoin: .round))
                ctx.stroke(p, with: .color(Color(red: 0.99, green: 0.86, blue: 0.55).opacity(emphasis)), style: StrokeStyle(lineWidth: 2.2 * s, lineCap: .round, lineJoin: .round))
            case "residential":
                ctx.stroke(p, with: .color(ink.opacity(0.6 * emphasis)), style: StrokeStyle(lineWidth: 2.4 * s, lineCap: .round))
                ctx.stroke(p, with: .color(.white.opacity(emphasis)), style: StrokeStyle(lineWidth: 1.4 * s, lineCap: .round))
            default:
                ctx.stroke(p, with: .color(Color(red: 0.42, green: 0.30, blue: 0.20).opacity(0.85 * emphasis)),
                           style: StrokeStyle(lineWidth: 0.9 * s, lineCap: .round, dash: seg.cls == "path" ? [1.5 * s, 2 * s] : [4 * s, 2 * s]))
            }
        }
    }

    static func drawBuildings(_ ctx: inout GraphicsContext, transform t: CGAffineTransform, scale s: Double, emphasis: Double = 1) {
        for b in Overture.buildings {
            let p = b.applying(t)
            ctx.fill(p, with: .color(Color(red: 0.36, green: 0.32, blue: 0.30).opacity(0.9 * emphasis)))
            ctx.stroke(p, with: .color(MapRenderer.ink.opacity(emphasis)), lineWidth: 0.3 * s)
        }
    }

    static func drawPlaces(_ ctx: inout GraphicsContext, toView: (CGPoint) -> CGPoint, scale s: Double,
                           style: SymbolStyle, labels: Bool, halo: Bool, emphasis: Double = 1) {
        for place in Overture.places {
            let c = toView(place.point)
            let cat = Overture.category(place.category)
            switch style {
            case .badge:
                let r = 6.2 * s
                let disc = Path(ellipseIn: CGRect(x: c.x - r, y: c.y - r, width: r * 2, height: r * 2))
                ctx.drawLayer { l in
                    l.addFilter(.shadow(color: .black.opacity(0.25), radius: 1.2 * s, y: 0.6 * s))
                    l.fill(disc, with: .color(cat.color.opacity(emphasis)))
                }
                ctx.stroke(disc, with: .color(.white.opacity(emphasis)), lineWidth: 1.1 * s)
                var img = ctx.resolve(Image(systemName: cat.symbol))
                img.shading = .color(.white.opacity(emphasis))
                ctx.draw(img, in: CGRect(x: c.x - r * 0.58, y: c.y - r * 0.58, width: r * 1.16, height: r * 1.16))
            case .glyph:
                var img = ctx.resolve(Image(systemName: cat.symbol))
                img.shading = .color(cat.color.opacity(emphasis))
                let r = 5.5 * s
                ctx.drawLayer { l in
                    l.addFilter(.shadow(color: .white, radius: 1))
                    l.addFilter(.shadow(color: .white, radius: 1))
                    l.draw(img, in: CGRect(x: c.x - r, y: c.y - r, width: r * 2, height: r * 2))
                }
            case .dot:
                let r = 2.6 * s
                let disc = Path(ellipseIn: CGRect(x: c.x - r, y: c.y - r, width: r * 2, height: r * 2))
                ctx.fill(disc, with: .color(cat.color.opacity(emphasis)))
                ctx.stroke(disc, with: .color(.white.opacity(emphasis)), lineWidth: 0.8 * s)
            }
            if labels && place.labeled {
                let t = Text(place.name).font(.system(size: 6.8 * s, weight: .medium)).foregroundStyle(MapRenderer.ink.opacity(emphasis))
                let at = CGPoint(x: c.x + 9 * s, y: c.y)
                if halo {
                    ctx.drawLayer { h in
                        h.addFilter(.shadow(color: MapRenderer.paper, radius: 1.1))
                        h.addFilter(.shadow(color: MapRenderer.paper, radius: 1.1))
                        h.draw(t, at: at, anchor: .leading)
                    }
                } else {
                    ctx.draw(t, at: at, anchor: .leading)
                }
            }
        }
    }
}

import SwiftUI

/// Map frame dimensions in metres (fictional UTM 32N extent at 1:25 000).
enum Ground {
    static let width = 6400.0
    static let height = 4820.0
    static let originE = 412_300.0
    static let originN = 5_121_800.0

    static func metres(_ a: CGPoint, _ b: CGPoint) -> Double {
        hypot((a.x - b.x) * width, (a.y - b.y) * height)
    }
    static func easting(_ p: CGPoint) -> Double { originE + p.x * width }
    static func northing(_ p: CGPoint) -> Double { originN - p.y * height }
    static func unit(e: Double, n: Double) -> CGPoint {
        CGPoint(x: (e - originE) / width, y: (originN - n) / height)
    }
}

struct Cubic: Equatable {
    var p0, c1, c2, p3: CGPoint

    func point(_ t: Double) -> CGPoint {
        let u = 1 - t
        let a = u * u * u, b = 3 * u * u * t, c = 3 * u * t * t, d = t * t * t
        return CGPoint(x: a * p0.x + b * c1.x + c * c2.x + d * p3.x,
                       y: a * p0.y + b * c1.y + c * c2.y + d * p3.y)
    }

    func split(_ t: Double) -> (Cubic, Cubic) {
        func lerp(_ a: CGPoint, _ b: CGPoint) -> CGPoint { CGPoint(x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t) }
        let p01 = lerp(p0, c1), p12 = lerp(c1, c2), p23 = lerp(c2, p3)
        let p012 = lerp(p01, p12), p123 = lerp(p12, p23), m = lerp(p012, p123)
        return (Cubic(p0: p0, c1: p01, c2: p012, p3: m), Cubic(p0: m, c1: p123, c2: p23, p3: p3))
    }
}

enum NodeKind: String, CaseIterable, Identifiable {
    case corner, smooth, symmetric
    var id: String { rawValue }
    var name: String { rawValue.capitalized }
    var symbol: String {
        switch self {
        case .corner: "angle"
        case .smooth: "point.topleft.down.to.point.bottomright.curvepath"
        case .symmetric: "arrow.left.and.right"
        }
    }
}

/// An editable open Bézier path. Node k sits between segment k-1 and segment k.
struct RoutePath: Equatable {
    var segments: [Cubic]
    var kinds: [NodeKind]

    static let initial = RoutePath(
        segments: [
            Cubic(p0: CGPoint(x: 0.02, y: 0.90), c1: CGPoint(x: 0.10, y: 0.84), c2: CGPoint(x: 0.22, y: 0.86), p3: CGPoint(x: 0.27, y: 0.70)),
            Cubic(p0: CGPoint(x: 0.27, y: 0.70), c1: CGPoint(x: 0.31, y: 0.58), c2: CGPoint(x: 0.38, y: 0.55), p3: CGPoint(x: 0.41, y: 0.45)),
            Cubic(p0: CGPoint(x: 0.41, y: 0.45), c1: CGPoint(x: 0.43, y: 0.38), c2: CGPoint(x: 0.44, y: 0.34), p3: CGPoint(x: 0.46, y: 0.31)),
            Cubic(p0: CGPoint(x: 0.46, y: 0.31), c1: CGPoint(x: 0.52, y: 0.40), c2: CGPoint(x: 0.62, y: 0.44), p3: CGPoint(x: 0.68, y: 0.43)),
            Cubic(p0: CGPoint(x: 0.68, y: 0.43), c1: CGPoint(x: 0.78, y: 0.42), c2: CGPoint(x: 0.88, y: 0.36), p3: CGPoint(x: 0.99, y: 0.40)),
        ],
        kinds: [.corner, .smooth, .smooth, .corner, .smooth, .corner]
    )

    var nodeCount: Int { segments.count + 1 }

    func anchor(_ k: Int) -> CGPoint { k == 0 ? segments[0].p0 : segments[k - 1].p3 }
    func inHandle(_ k: Int) -> CGPoint? { k > 0 ? segments[k - 1].c2 : nil }
    func outHandle(_ k: Int) -> CGPoint? { k < segments.count ? segments[k].c1 : nil }

    // Handle geometry is computed in ground-proportional space so angles survive the frame aspect.
    private static func g(_ p: CGPoint) -> CGPoint { CGPoint(x: p.x * Ground.width, y: p.y * Ground.height) }
    private static func u(_ p: CGPoint) -> CGPoint { CGPoint(x: p.x / Ground.width, y: p.y / Ground.height) }

    mutating func moveAnchor(_ k: Int, to p: CGPoint) {
        let a = anchor(k)
        let d = CGPoint(x: p.x - a.x, y: p.y - a.y)
        if k > 0 {
            segments[k - 1].p3 = p
            segments[k - 1].c2.x += d.x; segments[k - 1].c2.y += d.y
        }
        if k < segments.count {
            segments[k].p0 = p
            segments[k].c1.x += d.x; segments[k].c1.y += d.y
        }
    }

    mutating func moveHandle(_ k: Int, incoming: Bool, to p: CGPoint) {
        if incoming { segments[k - 1].c2 = p } else { segments[k].c1 = p }
        guard kinds[k] != .corner, let other = incoming ? outHandle(k) : inHandle(k) else { return }
        let a = Self.g(anchor(k)), moved = Self.g(p), o = Self.g(other)
        let dx = a.x - moved.x, dy = a.y - moved.y
        let len = hypot(dx, dy)
        guard len > 0.001 else { return }
        let otherLen = kinds[k] == .symmetric ? len : hypot(o.x - a.x, o.y - a.y)
        let mirrored = Self.u(CGPoint(x: a.x + dx / len * otherLen, y: a.y + dy / len * otherLen))
        if incoming { segments[k].c1 = mirrored } else { segments[k - 1].c2 = mirrored }
    }

    mutating func setKind(_ k: Int, _ kind: NodeKind) {
        kinds[k] = kind
        guard kind != .corner, let hi = inHandle(k), let ho = outHandle(k) else { return }
        let a = Self.g(anchor(k)), i = Self.g(hi), o = Self.g(ho)
        var dx = o.x - i.x, dy = o.y - i.y
        let d = hypot(dx, dy)
        guard d > 0.001 else { return }
        dx /= d; dy /= d
        var li = hypot(i.x - a.x, i.y - a.y), lo = hypot(o.x - a.x, o.y - a.y)
        if kind == .symmetric { let m = (li + lo) / 2; li = m; lo = m }
        segments[k - 1].c2 = Self.u(CGPoint(x: a.x - dx * li, y: a.y - dy * li))
        segments[k].c1 = Self.u(CGPoint(x: a.x + dx * lo, y: a.y + dy * lo))
    }

    mutating func scaleHandles(_ k: Int, by f: Double) {
        let a = anchor(k)
        if let h = inHandle(k) { segments[k - 1].c2 = CGPoint(x: a.x + (h.x - a.x) * f, y: a.y + (h.y - a.y) * f) }
        if let h = outHandle(k) { segments[k].c1 = CGPoint(x: a.x + (h.x - a.x) * f, y: a.y + (h.y - a.y) * f) }
    }

    @discardableResult
    mutating func insertNode(segment i: Int, t: Double) -> Int {
        let (a, b) = segments[i].split(t)
        segments.replaceSubrange(i...i, with: [a, b])
        kinds.insert(.smooth, at: i + 1)
        return i + 1
    }

    mutating func deleteNode(_ k: Int) {
        guard segments.count > 1 else { return }
        if k == 0 {
            segments.removeFirst(); kinds.removeFirst()
        } else if k == segments.count {
            segments.removeLast(); kinds.removeLast()
        } else {
            let a = segments[k - 1], b = segments[k]
            segments.replaceSubrange((k - 1)...k, with: [Cubic(p0: a.p0, c1: a.c1, c2: b.c2, p3: b.p3)])
            kinds.remove(at: k)
        }
    }

    mutating func reverse() {
        segments = segments.reversed().map { Cubic(p0: $0.p3, c1: $0.c2, c2: $0.c1, p3: $0.p0) }
        kinds.reverse()
    }

    func path() -> Path {
        var p = Path()
        p.move(to: segments[0].p0)
        for s in segments { p.addCurve(to: s.p3, control1: s.c1, control2: s.c2) }
        return p
    }

    func samples(per n: Int = 24) -> [CGPoint] {
        var out: [CGPoint] = []
        for s in segments { for k in 0...n { out.append(s.point(Double(k) / Double(n))) } }
        return out
    }

    /// Nearest location on the path, measured with the supplied unit→view mapping.
    func nearest(to p: CGPoint, toView: (CGPoint) -> CGPoint) -> (segment: Int, t: Double, distance: Double) {
        var best = (segment: 0, t: 0.0, distance: Double.greatestFiniteMagnitude)
        for (i, s) in segments.enumerated() {
            for k in 0...60 {
                let t = Double(k) / 60
                let v = toView(s.point(t))
                let d = hypot(v.x - p.x, v.y - p.y)
                if d < best.distance { best = (i, t, d) }
            }
        }
        return best
    }

    var lengthMetres: Double {
        let s = samples(per: 40)
        return zip(s, s.dropFirst()).reduce(0) { $0 + Ground.metres($1.0, $1.1) }
    }

    /// Largest distance from the artwork to the source line, in metres.
    var deviationMetres: Double {
        samples(per: 16).map { SourceLine.distanceMetres(from: $0) }.max() ?? 0
    }
}

/// Fictional GPS-derived source geometry the route artwork was drawn from (trails.gpkg fid 112).
enum SourceLine {
    static let points: [CGPoint] = {
        let base = RoutePath.initial.samples(per: 32)
        return base.enumerated().map { i, p in
            let f = Double(i) / Double(base.count - 1)
            let bias = (0.22...0.42).contains(f) ? 0.006 * sin((f - 0.22) / 0.20 * .pi) : 0
            return CGPoint(x: p.x + bias + 0.0016 * sin(Double(i) * 1.7),
                           y: p.y + 0.0012 * sin(Double(i) * 4.3))
        }.enumerated().filter { $0.offset % 3 == 0 || $0.offset == base.count - 1 }.map(\.element)
    }()

    static func nearest(to p: CGPoint) -> CGPoint {
        points.min { Ground.metres($0, p) < Ground.metres($1, p) } ?? p
    }

    static func distanceMetres(from p: CGPoint) -> Double {
        var best = Double.greatestFiniteMagnitude
        for (a, b) in zip(points, points.dropFirst()) {
            let ax = a.x * Ground.width, ay = a.y * Ground.height
            let bx = b.x * Ground.width, by = b.y * Ground.height
            let px = p.x * Ground.width, py = p.y * Ground.height
            let dx = bx - ax, dy = by - ay
            let t = max(0, min(1, ((px - ax) * dx + (py - ay) * dy) / max(dx * dx + dy * dy, 1e-9)))
            best = min(best, hypot(px - (ax + t * dx), py - (ay + t * dy)))
        }
        return best
    }

    static func path() -> Path {
        var p = Path()
        p.addLines(points)
        return p
    }
}

/// Scripted geometry operations the assistant can propose.
enum RouteOps {
    static func gentlerBend(_ r: RoutePath) -> RoutePath {
        var out = r
        let hut = Features.hut
        guard let k = (1..<(r.nodeCount - 1)).min(by: { Ground.metres(r.anchor($0), hut) < Ground.metres(r.anchor($1), hut) }) else { return r }
        out.setKind(k, .smooth)
        out.scaleHandles(k, by: 1.15)
        return out
    }

    static func generalize(_ r: RoutePath) -> RoutePath {
        var out = r
        while out.nodeCount > 4 {
            // Remove the interior anchor whose removal changes the least: the one nearest its neighbours' midpoint.
            let k = (1..<(out.nodeCount - 1)).min { a, b in
                func cost(_ i: Int) -> Double {
                    let p = out.anchor(i - 1), q = out.anchor(i + 1)
                    return Ground.metres(out.anchor(i), CGPoint(x: (p.x + q.x) / 2, y: (p.y + q.y) / 2))
                }
                return cost(a) < cost(b)
            }!
            out.deleteNode(k)
        }
        return out
    }

    static func fitToSource(_ r: RoutePath) -> RoutePath {
        var out = r
        for k in 1..<(r.nodeCount - 1) {
            out.moveAnchor(k, to: SourceLine.nearest(to: r.anchor(k)))
        }
        // Pull handles toward the source as well.
        for i in out.segments.indices {
            out.segments[i].c1 = blend(out.segments[i].c1, SourceLine.nearest(to: out.segments[i].point(0.33)))
            out.segments[i].c2 = blend(out.segments[i].c2, SourceLine.nearest(to: out.segments[i].point(0.66)))
        }
        return out
    }

    private static func blend(_ a: CGPoint, _ b: CGPoint) -> CGPoint {
        CGPoint(x: a.x * 0.5 + b.x * 0.5, y: a.y * 0.5 + b.y * 0.5)
    }
}

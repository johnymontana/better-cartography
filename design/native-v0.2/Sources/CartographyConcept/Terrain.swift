import CoreGraphics
import SwiftUI

/// Procedural, fictional terrain for the concept. Everything is in unit
/// coordinates (0…1 across the map frame) and scaled at draw time.
struct Terrain {
    let tint: CGImage
    let shade: CGImage
    let minorContours: Path
    let majorContours: Path

    static let aspect: Double = 10.12 / 7.62

    struct Peak {
        let name: String
        let elevation: String
        let point: CGPoint
    }

    static let peaks: [Peak] = [
        Peak(name: "Mount Larkspur", elevation: "3 412", point: CGPoint(x: 0.30, y: 0.30)),
        Peak(name: "Corvid Peak", elevation: "3 108", point: CGPoint(x: 0.61, y: 0.22)),
        Peak(name: "Ashgrove Dome", elevation: "2 876", point: CGPoint(x: 0.76, y: 0.62)),
        Peak(name: "Tern Knoll", elevation: "2 240", point: CGPoint(x: 0.47, y: 0.74)),
    ]

    private static let bumps: [(x: Double, y: Double, a: Double, s: Double)] = [
        (0.30, 0.30, 1.00, 0.13),
        (0.61, 0.22, 0.90, 0.11),
        (0.76, 0.62, 0.78, 0.12),
        (0.47, 0.74, 0.45, 0.08),
        (0.45, 0.27, 0.42, 0.10),   // saddle between the two high peaks
        (0.95, 0.15, 0.55, 0.14),
        (0.05, 0.25, 0.40, 0.12),
    ]

    static func height(_ x: Double, _ y: Double) -> Double {
        var h = 0.0
        for b in bumps {
            let dx = (x - b.x) * aspect
            let dy = y - b.y
            h += b.a * exp(-(dx * dx + dy * dy) / (2 * b.s * b.s))
        }
        // Lake basin and valley floor.
        let lx = (x - 0.17) * aspect, ly = y - 0.73
        h -= 0.25 * exp(-(lx * lx + ly * ly) / 0.012)
        h += 0.035 * sin(13 * x + 3 * y) * sin(9 * y - 2 * x)
        h += 0.018 * sin(31 * x + 5) * sin(27 * y + 1)
        h += 0.10 * (1 - y)
        return h
    }

    static func make() -> Terrain {
        let w = 420, h = 316
        var field = [Double](repeating: 0, count: w * h)
        var lo = Double.greatestFiniteMagnitude, hi = -lo
        for j in 0..<h {
            for i in 0..<w {
                let v = height(Double(i) / Double(w - 1), Double(j) / Double(h - 1))
                field[j * w + i] = v
                lo = min(lo, v); hi = max(hi, v)
            }
        }
        for k in field.indices { field[k] = (field[k] - lo) / (hi - lo) }

        var tintBytes = [UInt8](repeating: 255, count: w * h * 4)
        var shadeBytes = [UInt8](repeating: 255, count: w * h * 4)
        let light = normalize3(-1, -1, 1.2)
        for j in 0..<h {
            for i in 0..<w {
                let v = field[j * w + i]
                let (r, g, b) = hypsometric(v)
                let o = (j * w + i) * 4
                tintBytes[o] = UInt8(r * 255); tintBytes[o + 1] = UInt8(g * 255); tintBytes[o + 2] = UInt8(b * 255)

                let x0 = field[j * w + max(i - 1, 0)], x1 = field[j * w + min(i + 1, w - 1)]
                let y0 = field[max(j - 1, 0) * w + i], y1 = field[min(j + 1, h - 1) * w + i]
                let n = normalize3(-(x1 - x0) * 38, -(y1 - y0) * 38, 1)
                let lambert = max(0, n.0 * light.0 + n.1 * light.1 + n.2 * light.2)
                let s = min(1, max(0, 0.42 + 0.78 * lambert))
                let sb = UInt8(s * 255)
                shadeBytes[o] = sb; shadeBytes[o + 1] = sb; shadeBytes[o + 2] = UInt8(min(255, Double(sb) * 1.03))
            }
        }

        let gw = 210, gh = 158
        var coarse = [Double](repeating: 0, count: gw * gh)
        for j in 0..<gh {
            for i in 0..<gw {
                let si = i * (w - 1) / (gw - 1), sj = j * (h - 1) / (gh - 1)
                coarse[j * gw + i] = field[sj * w + si]
            }
        }
        var minor = Path(), major = Path()
        var index = 0
        for level in stride(from: 0.06, through: 0.98, by: 0.035) {
            if index % 5 == 0 {
                marchingSquares(coarse, gw, gh, level, into: &major)
            } else {
                marchingSquares(coarse, gw, gh, level, into: &minor)
            }
            index += 1
        }

        return Terrain(
            tint: image(tintBytes, w, h),
            shade: image(shadeBytes, w, h),
            minorContours: minor,
            majorContours: major
        )
    }

    private static func hypsometric(_ v: Double) -> (Double, Double, Double) {
        let stops: [(Double, (Double, Double, Double))] = [
            (0.00, (0.60, 0.70, 0.55)),
            (0.25, (0.71, 0.77, 0.60)),
            (0.45, (0.84, 0.83, 0.67)),
            (0.62, (0.85, 0.77, 0.64)),
            (0.78, (0.80, 0.77, 0.74)),
            (0.90, (0.93, 0.93, 0.94)),
            (1.00, (0.99, 0.99, 1.00)),
        ]
        for k in 1..<stops.count where v <= stops[k].0 {
            let (a, ca) = stops[k - 1], (b, cb) = stops[k]
            let t = (v - a) / (b - a)
            return (ca.0 + (cb.0 - ca.0) * t, ca.1 + (cb.1 - ca.1) * t, ca.2 + (cb.2 - ca.2) * t)
        }
        return stops.last!.1
    }

    private static func normalize3(_ x: Double, _ y: Double, _ z: Double) -> (Double, Double, Double) {
        let l = (x * x + y * y + z * z).squareRoot()
        return (x / l, y / l, z / l)
    }

    private static func image(_ bytes: [UInt8], _ w: Int, _ h: Int) -> CGImage {
        let provider = CGDataProvider(data: Data(bytes) as CFData)!
        return CGImage(
            width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
            provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent
        )!
    }

    private static func marchingSquares(_ f: [Double], _ w: Int, _ h: Int, _ level: Double, into path: inout Path) {
        func p(_ i: Double, _ j: Double) -> CGPoint { CGPoint(x: i / Double(w - 1), y: j / Double(h - 1)) }
        for j in 0..<(h - 1) {
            for i in 0..<(w - 1) {
                let tl = f[j * w + i], tr = f[j * w + i + 1]
                let br = f[(j + 1) * w + i + 1], bl = f[(j + 1) * w + i]
                var c = 0
                if tl > level { c |= 8 }
                if tr > level { c |= 4 }
                if br > level { c |= 2 }
                if bl > level { c |= 1 }
                if c == 0 || c == 15 { continue }
                let x = Double(i), y = Double(j)
                let top = p(x + (level - tl) / (tr - tl), y)
                let right = p(x + 1, y + (level - tr) / (br - tr))
                let bottom = p(x + (level - bl) / (br - bl), y + 1)
                let left = p(x, y + (level - tl) / (bl - tl))
                func seg(_ a: CGPoint, _ b: CGPoint) { path.move(to: a); path.addLine(to: b) }
                switch c {
                case 1, 14: seg(left, bottom)
                case 2, 13: seg(bottom, right)
                case 3, 12: seg(left, right)
                case 4, 11: seg(top, right)
                case 6, 9: seg(top, bottom)
                case 7, 8: seg(left, top)
                case 5: seg(left, top); seg(bottom, right)
                case 10: seg(left, bottom); seg(top, right)
                default: break
                }
            }
        }
    }
}

/// Fictional vector features in unit coordinates.
enum Features {
    typealias Curve = (CGPoint, CGPoint, CGPoint, CGPoint)

    static let hut = CGPoint(x: 0.46, y: 0.31)

    static let rivers: [[Curve]] = [
        [
            (CGPoint(x: 0.21, y: 0.77), CGPoint(x: 0.26, y: 0.84), CGPoint(x: 0.33, y: 0.86), CGPoint(x: 0.36, y: 0.93)),
            (CGPoint(x: 0.36, y: 0.93), CGPoint(x: 0.38, y: 0.97), CGPoint(x: 0.42, y: 0.99), CGPoint(x: 0.44, y: 1.01)),
        ],
        [
            (CGPoint(x: 0.66, y: 0.45), CGPoint(x: 0.64, y: 0.58), CGPoint(x: 0.62, y: 0.70), CGPoint(x: 0.60, y: 0.84)),
            (CGPoint(x: 0.60, y: 0.84), CGPoint(x: 0.59, y: 0.92), CGPoint(x: 0.62, y: 0.97), CGPoint(x: 0.63, y: 1.01)),
        ],
    ]

    static func lake() -> Path {
        var p = Path()
        let c = CGPoint(x: 0.17, y: 0.73)
        let steps = 72
        for k in 0...steps {
            let t = Double(k) / Double(steps) * 2 * .pi
            let r = 1 + 0.12 * sin(3 * t + 0.6) + 0.06 * sin(5 * t + 1.3)
            let pt = CGPoint(x: c.x + 0.062 * r * cos(t), y: c.y + 0.056 * r * sin(t) * Terrain.aspect * 0.75)
            k == 0 ? p.move(to: pt) : p.addLine(to: pt)
        }
        p.closeSubpath()
        return p
    }

    static func path(_ cubics: [Curve]) -> Path {
        var p = Path()
        guard let first = cubics.first else { return p }
        p.move(to: first.0)
        for c in cubics { p.addCurve(to: c.3, control1: c.1, control2: c.2) }
        return p
    }

    static func samples(_ cubics: [Curve], per segment: Int = 24) -> [CGPoint] {
        var out: [CGPoint] = []
        for (p0, p1, p2, p3) in cubics {
            for k in 0...segment {
                let t = Double(k) / Double(segment), u = 1 - t
                let a = u * u * u, b = 3 * u * u * t, c = 3 * u * t * t, d = t * t * t
                out.append(CGPoint(x: a * p0.x + b * p1.x + c * p2.x + d * p3.x,
                                   y: a * p0.y + b * p1.y + c * p2.y + d * p3.y))
            }
        }
        return out
    }
}

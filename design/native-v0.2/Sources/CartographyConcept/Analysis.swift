import CoreGraphics
import SwiftUI

/// Local raster/vector analysis over the fictional terrain. Results are computed, not scripted.
enum Analysis {
    static let w = 210, h = 158
    static let cellX = Ground.width / Double(w - 1)
    static let cellY = Ground.height / Double(h - 1)
    static let baseElevation = 1970.0, relief = 1460.0

    private static let range: (lo: Double, hi: Double) = {
        var lo = Double.greatestFiniteMagnitude, hi = -lo
        for j in 0..<h { for i in 0..<w {
            let v = Terrain.height(Double(i) / Double(w - 1), Double(j) / Double(h - 1))
            lo = min(lo, v); hi = max(hi, v)
        } }
        return (lo, hi)
    }()

    static func elevation(_ x: Double, _ y: Double) -> Double {
        baseElevation + (Terrain.height(x, y) - range.lo) / (range.hi - range.lo) * relief
    }

    static func elevation(_ p: CGPoint) -> Double { elevation(p.x, p.y) }

    /// Elevation grid in metres, row-major.
    static let grid: [Double] = {
        var g = [Double](repeating: 0, count: w * h)
        for j in 0..<h { for i in 0..<w { g[j * w + i] = elevation(Double(i) / Double(w - 1), Double(j) / Double(h - 1)) } }
        return g
    }()

    /// Slope in degrees, row-major, central differences.
    static let slope: [Double] = {
        var s = [Double](repeating: 0, count: w * h)
        for j in 0..<h { for i in 0..<w {
            let dzdx = (grid[j * w + min(i + 1, w - 1)] - grid[j * w + max(i - 1, 0)]) / (2 * cellX)
            let dzdy = (grid[min(j + 1, h - 1) * w + i] - grid[max(j - 1, 0) * w + i]) / (2 * cellY)
            s[j * w + i] = atan(hypot(dzdx, dzdy)) * 180 / .pi
        } }
        return s
    }()

    static func slopeAt(_ p: CGPoint) -> Double {
        let i = min(max(Int((p.x * Double(w - 1)).rounded()), 0), w - 1)
        let j = min(max(Int((p.y * Double(h - 1)).rounded()), 0), h - 1)
        return slope[j * w + i]
    }

    // MARK: Relief

    static func relief(azimuth: Double, altitude: Double = 45, zFactor: Double, multidirectional: Bool,
                       width: Int = 420, height: Int = 316) -> CGImage {
        var z = [Double](repeating: 0, count: width * height)
        for j in 0..<height { for i in 0..<width {
            z[j * width + i] = elevation(Double(i) / Double(width - 1), Double(j) / Double(height - 1))
        } }
        let cx = Ground.width / Double(width - 1), cy = Ground.height / Double(height - 1)
        let azimuths: [(Double, Double)] = multidirectional
            ? [(225, 0.18), (270, 0.25), (315, 0.38), (360, 0.19)]
            : [(azimuth, 1.0)]
        let alt = altitude * .pi / 180
        var bytes = [UInt8](repeating: 255, count: width * height * 4)
        for j in 0..<height { for i in 0..<width {
            let dzdx = (z[j * width + min(i + 1, width - 1)] - z[j * width + max(i - 1, 0)]) / (2 * cx) * zFactor
            let dzdy = (z[min(j + 1, height - 1) * width + i] - z[max(j - 1, 0) * width + i]) / (2 * cy) * zFactor
            let slopeR = atan(hypot(dzdx, dzdy))
            let aspectR = atan2(dzdy, -dzdx)
            var v = 0.0
            for (az, weight) in azimuths {
                let azR = (360 - az + 90).truncatingRemainder(dividingBy: 360) * .pi / 180
                let lit = cos(.pi / 2 - alt) * cos(slopeR) + sin(.pi / 2 - alt) * sin(slopeR) * cos(azR - aspectR)
                v += max(0, lit) * weight
            }
            let s = UInt8(min(255, max(0, (0.40 + 0.72 * v) * 255)))
            let o = (j * width + i) * 4
            bytes[o] = s; bytes[o + 1] = s; bytes[o + 2] = UInt8(min(255, Double(s) * 1.03))
        } }
        return image(bytes, width, height)
    }

    // MARK: Slope classes

    static func slopeClasses(_ t1: Double, _ t2: Double, _ t3: Double) -> (CGImage, [Double]) {
        var bytes = [UInt8](repeating: 0, count: w * h * 4)
        var counts = [0, 0, 0, 0]
        for k in 0..<(w * h) {
            let s = slope[k]
            let c = s < t1 ? 0 : s < t2 ? 1 : s < t3 ? 2 : 3
            counts[c] += 1
            let (r, g, b, a) = SlopeClass.rgba[c]
            bytes[k * 4] = UInt8(r * a * 255); bytes[k * 4 + 1] = UInt8(g * a * 255)
            bytes[k * 4 + 2] = UInt8(b * a * 255); bytes[k * 4 + 3] = UInt8(a * 255)
        }
        let total = Double(w * h)
        return (image(bytes, w, h, alpha: true), counts.map { Double($0) / total })
    }

    // MARK: Viewshed

    static func viewshed(from observer: CGPoint, eyeHeight: Double, radius: Double) -> (CGImage, Double) {
        let vw = 140, vh = 105
        let eye = elevation(observer) + eyeHeight
        var bytes = [UInt8](repeating: 0, count: vw * vh * 4)
        var visible = 0, inRange = 0
        for j in 0..<vh { for i in 0..<vw {
            let target = CGPoint(x: Double(i) / Double(vw - 1), y: Double(j) / Double(vh - 1))
            let dist = Ground.metres(observer, target)
            guard dist <= radius else { continue }
            inRange += 1
            var maxAngle = -Double.greatestFiniteMagnitude
            let steps = max(4, Int(dist / 60))
            for k in 1..<steps {
                let t = Double(k) / Double(steps)
                let p = CGPoint(x: observer.x + (target.x - observer.x) * t, y: observer.y + (target.y - observer.y) * t)
                maxAngle = max(maxAngle, (elevation(p) - eye) / (dist * t))
            }
            let o = (j * vw + i) * 4
            if (elevation(target) - eye) / max(dist, 1) >= maxAngle || dist < 60 {
                visible += 1
                bytes[o] = UInt8(1.0 * 0.40 * 255); bytes[o + 1] = UInt8(0.80 * 0.40 * 255)
                bytes[o + 2] = UInt8(0.15 * 0.40 * 255); bytes[o + 3] = UInt8(0.40 * 255)
            } else {
                bytes[o] = 0; bytes[o + 1] = 0; bytes[o + 2] = UInt8(0.12 * 0.22 * 255); bytes[o + 3] = UInt8(0.22 * 255)
            }
        } }
        return (image(bytes, vw, vh, alpha: true), inRange > 0 ? Double(visible) / Double(inRange) : 0)
    }

    // MARK: Profiles and zones

    struct ProfilePoint: Identifiable {
        let id: Int
        let point: CGPoint
        let distance: Double
        let elevation: Double
        let slope: Double
    }

    static func profile(_ line: [CGPoint], step: Double = 30) -> [ProfilePoint] {
        guard line.count > 1 else { return [] }
        var dense: [(CGPoint, Double)] = [(line[0], 0)]
        for (a, b) in zip(line, line.dropFirst()) {
            dense.append((b, dense.last!.1 + Ground.metres(a, b)))
        }
        let total = dense.last!.1
        var out: [ProfilePoint] = []
        var k = 0, d = 0.0
        while d <= total {
            while k < dense.count - 2 && dense[k + 1].1 < d { k += 1 }
            let (a, da) = dense[k], (b, db) = dense[k + 1]
            let t = db > da ? (d - da) / (db - da) : 0
            let p = CGPoint(x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t)
            out.append(ProfilePoint(id: out.count, point: p, distance: d, elevation: elevation(p), slope: slopeAt(p)))
            d += step
        }
        return out
    }

    struct Section: Identifiable {
        let id: Int
        let from: Double, to: Double
        let points: [CGPoint]
        let meanSlope: Double, maxSlope: Double
        let minElevation: Double, maxElevation: Double
        let cells: Int
        var label: String { String(format: "%.1f–%.1f km", from / 1000, to / 1000) }
    }

    /// Zonal statistics of the slope raster over corridor zones (cells within `halfWidth` of each section).
    static func sections(_ profile: [ProfilePoint], length: Double, halfWidth: Double = 30) -> [Section] {
        guard let total = profile.last?.distance, total > 0 else { return [] }
        var out: [Section] = []
        var start = 0.0
        while start < total - 1 {
            let end = min(start + length, total)
            let pts = profile.filter { $0.distance >= start && $0.distance <= end }.map(\.point)
            var slopes: [Double] = [], elevs: [Double] = []
            if let minX = pts.map(\.x).min(), let maxX = pts.map(\.x).max(),
               let minY = pts.map(\.y).min(), let maxY = pts.map(\.y).max() {
                let pad = halfWidth / Ground.width
                let i0 = max(0, Int((minX - pad) * Double(w - 1))), i1 = min(w - 1, Int((maxX + pad) * Double(w - 1)) + 1)
                let j0 = max(0, Int((minY - pad) * Double(h - 1))), j1 = min(h - 1, Int((maxY + pad) * Double(h - 1)) + 1)
                for j in j0...j1 { for i in i0...i1 {
                    let c = CGPoint(x: Double(i) / Double(w - 1), y: Double(j) / Double(h - 1))
                    if pts.contains(where: { Ground.metres($0, c) <= halfWidth }) {
                        slopes.append(slope[j * w + i]); elevs.append(grid[j * w + i])
                    }
                } }
            }
            out.append(Section(id: out.count, from: start, to: end, points: pts,
                               meanSlope: slopes.isEmpty ? 0 : slopes.reduce(0, +) / Double(slopes.count),
                               maxSlope: slopes.max() ?? 0,
                               minElevation: elevs.min() ?? 0, maxElevation: elevs.max() ?? 0,
                               cells: slopes.count))
            start = end
        }
        return out
    }

    /// Places whose location is covered by a buffer of `distance` around each section (boundary included).
    static func facilities(in sections: [Section], places: [Overture.Place], distance: Double) -> [[Overture.Place]] {
        sections.map { s in
            places.filter { p in s.points.contains { Ground.metres($0, p.point) <= distance } }
        }
    }

    // MARK: Image helper

    static func image(_ bytes: [UInt8], _ w: Int, _ h: Int, alpha: Bool = false) -> CGImage {
        let provider = CGDataProvider(data: Data(bytes) as CFData)!
        return CGImage(
            width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: alpha ? CGImageAlphaInfo.premultipliedLast.rawValue : CGImageAlphaInfo.noneSkipLast.rawValue),
            provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent
        )!
    }
}

enum SlopeClass {
    static let rgba: [(Double, Double, Double, Double)] = [
        (0.55, 0.75, 0.45, 0.0),
        (0.98, 0.84, 0.30, 0.42),
        (0.95, 0.52, 0.18, 0.55),
        (0.78, 0.13, 0.15, 0.62),
    ]
    static func color(_ c: Int) -> Color {
        let (r, g, b, _) = rgba[c]
        return c == 0 ? Color(red: 0.30, green: 0.62, blue: 0.36) : Color(red: r, green: g, blue: b)
    }
}

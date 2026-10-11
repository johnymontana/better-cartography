// Better Cartography — proprietary, see app/LICENSE.
import CoreGraphics
import Foundation

/// Canvas-space geometry shared by label hit testing and the drag preview.
/// Coordinates are points from the top left, as `Engine.placedLabels` uses.
enum LabelGeometry {
    static func contains(_ point: CGPoint, quad: [CGPoint]) -> Bool {
        guard quad.count == 4 else { return false }
        var positive = false
        var negative = false
        var area: CGFloat = 0
        for i in quad.indices {
            let a = quad[i]
            let b = quad[(i + 1) % quad.count]
            let cross = (b.x - a.x) * (point.y - a.y) - (b.y - a.y) * (point.x - a.x)
            positive = positive || cross > 0.0001
            negative = negative || cross < -0.0001
            area += a.x * b.y - b.x * a.y
        }
        return abs(area) > 0.0001 && !(positive && negative)
    }

    static func handle(quad: [CGPoint]) -> CGPoint? {
        guard quad.count == 4 else { return nil }
        let top = CGPoint(x: (quad[0].x + quad[1].x) / 2, y: (quad[0].y + quad[1].y) / 2)
        let center = CGPoint(x: quad.map(\.x).reduce(0, +) / 4, y: quad.map(\.y).reduce(0, +) / 4)
        let length = max(hypot(top.x - center.x, top.y - center.y), 0.001)
        return CGPoint(x: top.x + (top.x - center.x) / length * 22,
                       y: top.y + (top.y - center.y) / length * 22)
    }

    static func distance(_ a: CGPoint, _ b: CGPoint) -> CGFloat { hypot(a.x - b.x, a.y - b.y) }

    static func rotated(_ point: CGPoint, around anchor: CGPoint, degrees: Double) -> CGPoint {
        let radians = degrees * .pi / 180
        let x = point.x - anchor.x
        let y = point.y - anchor.y
        return CGPoint(x: anchor.x + x * cos(radians) - y * sin(radians),
                       y: anchor.y + x * sin(radians) + y * cos(radians))
    }

    static func rotation(from start: CGPoint, to end: CGPoint, around anchor: CGPoint,
                         initial: Double, snap: Bool) -> Double {
        let delta = (atan2(end.y - anchor.y, end.x - anchor.x)
                     - atan2(start.y - anchor.y, start.x - anchor.x)) * 180 / .pi
        var degrees = initial + delta
        if snap { degrees = (degrees / 15).rounded() * 15 }
        degrees = (degrees + 180).truncatingRemainder(dividingBy: 360)
        if degrees < 0 { degrees += 360 }
        return degrees - 180
    }

    static func movedAnchor(_ anchor: CGPoint, from start: CGPoint, to end: CGPoint) -> CGPoint {
        CGPoint(x: anchor.x + end.x - start.x, y: anchor.y + end.y - start.y)
    }
}

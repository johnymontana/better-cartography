// Better Cartography — proprietary, see app/LICENSE.
import CoreGraphics
import Foundation

/// A clip inherited by a frame. Keep the original quadratic/cubic boundaries
/// and winding rule; a bounding box would expose handles inside holes.
/// Only a frozen CGPath copy crosses the background inspection boundary.
struct RepresentationAnchorClip: Decodable, @unchecked Sendable, Equatable {
    let path: CGPath
    let evenOdd: Bool
    var rule: CGPathFillRule { evenOdd ? .evenOdd : .winding }

    init(path: CGPath, evenOdd: Bool = false) {
        self.path = path.copy() ?? CGMutablePath()
        self.evenOdd = evenOdd
    }
    private enum Keys: String, CodingKey { case commands, evenOdd }
    private enum Op: String, CodingKey { case move, line, quad, cubic }
    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: Keys.self)
        evenOdd = try fields.decode(Bool.self, forKey: .evenOdd)
        var ops = try fields.nestedUnkeyedContainer(forKey: .commands)
        let result = CGMutablePath()
        while !ops.isAtEnd {
            let op = try ops.superDecoder()
            if let tag = try? op.singleValueContainer().decode(String.self), tag == "close" {
                result.closeSubpath()
                continue
            }
            let value = try op.container(keyedBy: Op.self)
            guard value.allKeys.count == 1, let key = value.allKeys.first else {
                throw DecodingError.dataCorrupted(.init(codingPath: op.codingPath, debugDescription: "Expected one clip operation."))
            }
            typealias Position = RepresentationPath.Position
            func pt(_ p: Position) -> CGPoint { CGPoint(x: p.x, y: p.y) }
            switch key {
            case .move: result.move(to: pt(try value.decode(Position.self, forKey: key)))
            case .line: result.addLine(to: pt(try value.decode(Position.self, forKey: key)))
            case .quad, .cubic:
                let points = try value.decode([Position].self, forKey: key).map(pt)
                guard points.count == (key == .quad ? 2 : 3) else {
                    throw DecodingError.dataCorruptedError(forKey: key, in: value, debugDescription: "Wrong number of clip control points.")
                }
                if key == .quad { result.addQuadCurve(to: points[1], control: points[0]) }
                else { result.addCurve(to: points[2], control1: points[0], control2: points[1]) }
            }
        }
        path = result.copy() ?? CGMutablePath()
    }

    func contains(_ point: CGPoint) -> Bool { path.contains(point, using: rule) }

    /// Both supported surfaces have an affine page-to-view transformation.
    func transformed(_ transform: (CGPoint) -> CGPoint) -> Self {
        let o = transform(.zero)
        let x = transform(CGPoint(x: 1, y: 0))
        let y = transform(CGPoint(x: 0, y: 1))
        var matrix = CGAffineTransform(a: x.x-o.x, b: x.y-o.y, c: y.x-o.x, d: y.y-o.y, tx: o.x, ty: o.y)
        return .init(path: path.copy(using: &matrix) ?? CGMutablePath(), evenOdd: evenOdd)
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import CoreGraphics
import Testing

struct LabelGeometryTests {
    private let quad = [CGPoint(x: 0, y: 0), CGPoint(x: 80, y: 0), CGPoint(x: 80, y: 20), CGPoint(x: 0, y: 20)]

    @Test func hitTestIncludesEdgesAndRejectsBoundingBoxCornersOfRotatedLabels() {
        #expect(LabelGeometry.contains(CGPoint(x: 40, y: 10), quad: quad))
        #expect(LabelGeometry.contains(CGPoint(x: 0, y: 10), quad: quad))
        #expect(!LabelGeometry.contains(CGPoint(x: 81, y: 10), quad: quad))
        let rotated = quad.map { LabelGeometry.rotated($0, around: .zero, degrees: 45) }
        #expect(LabelGeometry.contains(LabelGeometry.rotated(CGPoint(x: 40, y: 10), around: .zero, degrees: 45), quad: rotated))
        #expect(!LabelGeometry.contains(CGPoint(x: 55, y: 1), quad: rotated))
        #expect(LabelGeometry.contains(CGPoint(x: 40, y: 10), quad: quad.reversed()))
    }

    @Test func malformedAndDegenerateQuadsDoNotCaptureClicks() {
        #expect(!LabelGeometry.contains(.zero, quad: []))
        #expect(!LabelGeometry.contains(.zero, quad: [.zero, .zero, .zero, .zero]))
        #expect(!LabelGeometry.contains(.zero, quad: Array(quad.prefix(3))))
    }

    @Test func movingPreservesTheDistanceBetweenPointerAndBaselineAnchor() {
        let anchor = CGPoint(x: 100, y: 115)
        let start = CGPoint(x: 120, y: 110)
        let end = CGPoint(x: 220, y: 160)
        #expect(LabelGeometry.movedAnchor(anchor, from: start, to: end) == CGPoint(x: 200, y: 165))
        #expect(LabelGeometry.movedAnchor(anchor, from: start, to: start) == anchor)
    }

    @Test func rotationUsesClockwiseCanvasAnglesAndShiftSnapsToFifteenDegrees() {
        let start = CGPoint(x: 0, y: -10)
        let end = CGPoint(x: 10, y: 0)
        #expect(LabelGeometry.rotation(from: start, to: end, around: .zero, initial: 0, snap: false) == 90)
        let angle = LabelGeometry.rotation(from: start, to: CGPoint(x: 3, y: -10), around: .zero, initial: 0, snap: true)
        #expect(angle == 15)
        #expect(LabelGeometry.rotation(from: start, to: end, around: .zero, initial: 170, snap: false) == -100)
    }

    @Test func rotationHandleStaysOutsideTheTopEdgeAfterRotation() throws {
        let handle = try #require(LabelGeometry.handle(quad: quad))
        #expect(handle == CGPoint(x: 40, y: -22))
        let rotated = quad.map { LabelGeometry.rotated($0, around: .zero, degrees: 90) }
        let rotatedHandle = try #require(LabelGeometry.handle(quad: rotated))
        #expect(abs(rotatedHandle.x - 22) < 0.0001)
        #expect(abs(rotatedHandle.y - 40) < 0.0001)
        #expect(LabelGeometry.handle(quad: []) == nil)
    }

    @Test func rotationKeepsTheAnchorFixed() {
        let anchor = CGPoint(x: 100, y: 50)
        #expect(LabelGeometry.rotated(anchor, around: anchor, degrees: 45) == anchor)
        let result = LabelGeometry.rotated(CGPoint(x: 110, y: 50), around: anchor, degrees: 90)
        #expect(abs(result.x - 100) < 0.0001)
        #expect(abs(result.y - 60) < 0.0001)
    }
}

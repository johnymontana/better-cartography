// Better Cartography — proprietary, see app/LICENSE.
import XCTest
@testable import BetterCartography

extension LayoutCapture {
    @MainActor
    func shapes() async throws {
        let model = layout
        let savedSnap = model.snapping
        model.snapping = false
        defer { model.snapping = savedSnap }
        let geometry = try XCTUnwrap(model.pageGeometry)

        func draw(_ tool: LayoutTool, _ from: CGPoint, _ to: CGPoint, shift: Bool = false) throws -> String {
            XCTAssertTrue(model.chooseTool(tool))
            try edit {
                model.canvasMouseDown(at: geometry.viewPoint(from), shift: shift)
                model.canvasMouseDragged(to: geometry.viewPoint(to), shift: shift)
                model.canvasMouseUp()
            }
            let item = try XCTUnwrap(model.selection.items.first)
            XCTAssertEqual(item.kind.rawValue, tool.rawValue)
            return item.id
        }

        let polygon = try draw(.polygon, CGPoint(x: 120, y: 228), CGPoint(x: 248, y: 356))
        let polygonOrigin = try XCTUnwrap(model.gestureOrigin())
        try edit {
            XCTAssertTrue(model.editShape(polygon, fields: ["sides": 6, "fill": "#72b8bf", "stroke": "#19494f", "stroke_width_pt": 3], origin: polygonOrigin))
        }
        let star = try draw(.star, CGPoint(x: 585, y: 226), CGPoint(x: 718, y: 358))
        let starOrigin = try XCTUnwrap(model.gestureOrigin())
        try edit {
            XCTAssertTrue(model.editShape(star, fields: ["inner": 0.58, "fill": "#f1b46b", "stroke": "#894521", "stroke_width_pt": 3], origin: starOrigin))
        }
        let circle = try draw(.ellipse, CGPoint(x: 360, y: 226), CGPoint(x: 492, y: 306), shift: true)
        let item = try XCTUnwrap(model.selection.items.first)
        XCTAssertEqual(item.bounds.width, item.bounds.height, accuracy: 0.01)
        let circleOrigin = try XCTUnwrap(model.gestureOrigin())
        let width = 40.0 * LayoutUnits.pointsPerMillimetre
        try edit {
            XCTAssertTrue(model.editShape(circle, fields: ["size_pt": [width, 132.0], "fill": "#415e83", "stroke": "#173153", "stroke_width_pt": 3], origin: circleOrigin))
        }
        let resized = try XCTUnwrap(model.selection.items.first)
        XCTAssertEqual(resized.bounds.width, width, accuracy: 0.01)
        try await capture("shapes")
        let expandOrigin = try XCTUnwrap(model.gestureOrigin())
        try edit { XCTAssertTrue(model.expandShape(circle, origin: expandOrigin)) }
        XCTAssertEqual(model.anchorPath?.nodes.count, 4)
        model.selectNodes([1])
        try edit { XCTAssertTrue(model.commitNodeCoordinate("190pt", vertical: true)) }
        XCTAssertEqual(model.anchorPath?.artID, circle)
        try await capture("expanded-shape")
    }
}

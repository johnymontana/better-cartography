// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioLabelTests {
    @Test func inspectorAvoidsBothHandlesAndToolsAtEveryEdge() throws {
        for size in [CGSize(width: 800, height: 355), CGSize(width: 1120, height: 670)] {
            let bounds = CGRect(origin: .zero, size: size)
            let rail = try #require(BoardRailPlacement.leading.frame(in: size))
            for x in [0.0, size.width / 2, size.width - 65] {
                for y in [0.0, size.height / 2, size.height - 40] {
                    let box = CGRect(x: x, y: y, width: 65, height: 40)
                    let frame = try #require(LabelPalette.frame(in: size, target: box, rail: rail))
                    #expect(bounds.contains(frame))
                    #expect(!frame.intersects(box.insetBy(dx: -8, dy: -8)))
                    #expect(!frame.intersects(rail))
                }
            }
            #expect(LabelPalette.frame(in: size, target: bounds, rail: rail) == nil)
        }
    }

    @Test func rotatingAnAutomaticNameDoesNotPinIt() throws {
        let base = LabelOverride(position: nil, rotationDeg: nil, hidden: false, text: "Elk")
        var fields = LabelNumbers(position: MapPoint(x: -110.71, y: 43.65), angle: 0)
        fields.angle = "-14.5"
        let result = try #require(fields.applying(to: base))
        #expect(result.position == nil && result.rotationDeg == -14.5 && result.text == "Elk")
        fields.x = "-110.709"
        let placed = try #require(fields.applying(to: base))
        #expect(placed.position == MapPoint(x: -110.709, y: 43.65))
        #expect(placed.rotationDeg == -14.5)
    }

    @Test func rotatingAlongAPathNeedsAnAnchorAndMovingItKeepsItsAngle() throws {
        let original = LabelOverride(position: nil, rotationDeg: nil, hidden: false, text: "Río")
        let position = MapPoint(x: 11, y: 12)
        var draft = LabelNumbers(position: position, angle: -32.4)
        draft.x = "9"
        #expect(draft.applying(to: original, followsPath: true)?.rotationDeg == -32.4)
        draft.x = "11"
        draft.angle = "20"
        #expect(draft.applying(to: original, followsPath: true)?.position == position)
        draft.angle = "?"
        #expect(draft.issue?.contains("Rotation") == true)
    }

    @Test func numbersNeverRoundTripThroughDisplayPrecisionOrCommitPartialCoordinates() throws {
        let p = MapPoint(x: 110.12598743217652, y: -45.102932987612)
        let base = LabelOverride(position: p, rotationDeg: nil, hidden: false, text: nil)
        var fields = LabelNumbers(position: p, angle: 1.23)
        #expect(fields.applying(to: base) == base)
        for bad in ["", "nan", "-inf", "2e400", "10 metres"] {
            fields.y = bad
            #expect(fields.applying(to: base) == nil)
        }
        fields.y = "-45"
        let updated = try #require(fields.applying(to: base))
        #expect(updated.position == MapPoint(x: p.x, y: -45))
        #expect(updated.rotationDeg == nil)
        fields.angle = "NaN"
        #expect(fields.applying(to: base) == nil)
    }
}

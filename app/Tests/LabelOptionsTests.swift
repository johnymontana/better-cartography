// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

/// `LabelOptions`, compiled into this hostless bundle on its own (see
/// `project.yml`): the label editor's weights, families and lengths.
struct LabelOptionsTests {
    @Test func weightsByHundredsWithTheLabelsOwn() {
        #expect(LabelOptions.weights(including: 600) == [100, 200, 300, 400, 500, 600, 700, 800, 900])
        #expect(LabelOptions.weights(including: 550) == [100, 200, 300, 400, 500, 550, 600, 700, 800, 900])
        #expect(LabelOptions.weights(including: 1000).last == 1000)
    }

    @Test func weightNames() {
        #expect(LabelOptions.weightName(100) == "Thin (100)")
        #expect(LabelOptions.weightName(400) == "Regular (400)")
        #expect(LabelOptions.weightName(600) == "Semibold (600)")
        #expect(LabelOptions.weightName(900) == "Black (900)")
        #expect(LabelOptions.weightName(550) == "550")
    }

    @Test func familiesSortedWithAMissingOneKept() {
        let installed = ["Helvetica", "avenir Next", "Helvetica", "Courier 10"]
        #expect(LabelOptions.fontFamilies(installed: installed, current: nil)
            == ["avenir Next", "Courier 10", "Helvetica"])
        #expect(LabelOptions.fontFamilies(installed: installed, current: "Gill Sans")
            == ["avenir Next", "Courier 10", "Gill Sans", "Helvetica"])
        #expect(LabelOptions.fontFamilies(installed: installed, current: "Helvetica").count == 3)
    }

    @Test func lengthsClampedToTwoDecimals() {
        #expect(LabelOptions.length(0.1 + 0.2, in: 0...10) == 0.3)
        #expect(LabelOptions.length(-1, in: 0...10) == 0)
        #expect(LabelOptions.length(12, in: 0...10) == 10)
        #expect(LabelOptions.length(.nan, in: 0...10) == 0)
        #expect(LabelOptions.length(0.756, in: 0...10) == 0.76)
    }

    @Test func optionalLengthsFromText() {
        #expect(LabelOptions.optionalLength(from: "", in: 0...500) == .some(nil))
        #expect(LabelOptions.optionalLength(from: "  ", in: 0...500) == .some(nil))
        #expect(LabelOptions.optionalLength(from: "14", in: 0...500) == .some(14))
        #expect(LabelOptions.optionalLength(from: "1,5", in: 0...500) == .some(1.5))
        #expect(LabelOptions.optionalLength(from: "0.333", in: 0...500) == .some(0.33))
        #expect(LabelOptions.optionalLength(from: "900", in: 0...500) == .some(500))
        #expect(LabelOptions.optionalLength(from: "-2", in: 0...500) == nil)
        #expect(LabelOptions.optionalLength(from: "inf", in: 0...500) == nil)
        #expect(LabelOptions.optionalLength(from: "ten", in: 0...500) == nil)
    }

    @Test func lengthText() {
        #expect(LabelOptions.lengthText(nil) == "")
        #expect(LabelOptions.lengthText(14) == "14")
        #expect(LabelOptions.lengthText(0.75) == "0.75")
        #expect(LabelOptions.lengthText(1200) == "1200")
    }

    @Test func placementKinds() {
        #expect(LabelOptions.PlacementKind.allCases.map(\.title)
            == ["By geometry", "Point", "Line", "Polygon"])
    }
}

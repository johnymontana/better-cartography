// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

struct StudioAccessTests {
    @Test func numericProofTargetIsFiniteAndWithinPageInPoints() {
        let size = CGSize(width: 200, height: 100)
        #expect(DetailPosition.resolve("12.5", "90", page: size) == CGPoint(x: 12.5, y: 90))
        #expect(DetailPosition.resolve("200", "0", page: size) == CGPoint(x: 200, y: 0))
        for value in ["nan", "-1", "201", "inf", "", "2x"] {
            #expect(DetailPosition.resolve(value, "20", page: size) == nil)
        }
        #expect(DetailPosition.resolve("100", "102", page: size) == nil)
    }

    @Test func labelSearchRetainsDistinctOccurrencesAndMatchesLayerAndID() throws {
        let candidates = [
            LabelSearchRow(index: 10, name: "Río Snake", layer: "Water", feature: 7),
            LabelSearchRow(index: 11, name: "Río Snake", layer: "Water", feature: 16),
            LabelSearchRow(index: 12, name: "高山の町", layer: "Names", feature: 21)
        ]
        #expect(candidates.filter { $0.matches("  rio  ") }.map(\.id) == [10, 11])
        #expect(candidates.filter { $0.matches("#16") }.map(\.id) == [11])
        #expect(candidates.filter { $0.matches("高山") }.map(\.id) == [12])
        #expect(candidates.filter { $0.matches("names") }.map(\.id) == [12])
        #expect(candidates.filter { $0.matches("   ") }.count == 3)
        #expect(candidates[0].spokenTarget != candidates[1].spokenTarget)
        #expect(candidates[0].spokenTarget.contains("Water"))
    }

    @Test func keyboardTraversalDoesNotWrapPastAnEmptyResultOrChooseASubstitute() {
        #expect(LabelSearchRow.moving(nil, by: 1, in: []) == nil)
        #expect(LabelSearchRow.moving(nil, by: 1, in: [2, 5, 8]) == 2)
        #expect(LabelSearchRow.moving(5, by: 1, in: [2, 5, 8]) == 8)
        #expect(LabelSearchRow.moving(2, by: -1, in: [2, 5, 8]) == 2)
        #expect(LabelSearchRow.moving(7, by: 1, in: [2, 5, 8]) == nil)
    }
}

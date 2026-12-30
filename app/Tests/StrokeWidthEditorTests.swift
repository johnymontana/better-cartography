// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Testing

@MainActor
struct StrokeWidthEditorTests {
    @Test func suggestOnlyAnExactSharedNameFromTheEntireFilteredResult() {
        let columns = [ColumnInfo(name: "NAME", dataType: "VARCHAR")]
        let rows = ["Snake River", "Snake River", "Snake river"].enumerated().map { id, name in
            AttributeRow(TablePageRow(featureId: Int64(id), cells: [.text(name)]))
        }
        func name(_ count: Int, total: Int64, filter: Bool = true) -> String? {
            StrokeWidthEditor.sharedName(columns: columns, rows: Array(rows.prefix(count)), total: total, filtered: filter)
        }
        #expect(name(2, total: 2) == "Snake River")
        #expect(name(2, total: 3) == nil)
        #expect(name(3, total: 3) == nil)
        #expect(name(2, total: 2, filter: false) == nil)
        #expect(name(0, total: 0) == nil)
    }

    @Test func exactNameIdentityFollowsTheDatabase() {
        let a = StrokeWidthReview.Input(scope: .name, width: "1.2", name: "Café")
        let b = StrokeWidthReview.Input(scope: .name, width: "1.2", name: "Cafe\u{301}")
        #expect(a != b)
    }

    @Test func droppingOrChangingSelectionNeverBroadensScope() {
        var input = StrokeWidthReview.Input()
        input.scope = .selection
        input.width = "1.2"
        #expect(input.target(confirmed: []) == nil)
        #expect(input.target(confirmed: [22]) == .selection(ids: [22]))
        input.scope = .name
        input.name = "King's Creek"
        #expect(input.target(confirmed: [22]) == .byName(name: "King's Creek"))
        input.scope = .layer
        #expect(input.target(confirmed: [22]) == .layer)
    }
}

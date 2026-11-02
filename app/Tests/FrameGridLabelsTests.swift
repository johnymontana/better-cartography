// Better Cartography — proprietary, see app/LICENSE.
import Testing

@MainActor @Suite(.serialized)
struct FrameGridLabelsTests {
    @Test func editingGridLabelsPreservesOtherGridsAndRefusesAnOutdatedDraft() throws {
        let doc = MapDocument()
        defer { doc.close() }
        let model = LayoutWorkspaceModel(document: doc)
        let undo = try #require(doc.undoManager)
        undo.groupsByEvent = false
        func step<T>(_ body: () throws -> T) rethrows -> T {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            return try body()
        }
        _ = try step { try #require(model.addPage(.a4, landscape: false)) }
        let id = try step { try #require(model.addMapFrame()) }
        let original = try model.gridDraft(frameID: id, rows: [], row: nil, projected: false)
        #expect(step { model.applyGridDraft(original) })
        var rows = try model.gridRows(for: id)
        let first = try #require(rows.first)
        #expect(first.labels?.format == "decimal_degrees")
        let existingSpec = try first.spec(labels: first.labels)
        var edit = try model.gridDraft(frameID: id, rows: rows, row: first, projected: false)
        edit.labels.sides = ["top"]
        edit.labels.format = "dms"
        var second = try model.gridDraft(frameID: id, rows: rows, row: nil, projected: true)
        second.gridCRS = "EPSG:3857"
        #expect(step { model.applyGridDraft(second) })
        #expect(!step { model.applyGridDraft(edit) })
        rows = try model.gridRows(for: id)
        #expect(rows.count == 2)
        #expect(try rows[0].spec(labels: rows[0].labels) == existingSpec)
        let secondSpec = try rows[1].spec(labels: rows[1].labels)
        var current = try model.gridDraft(frameID: id, rows: rows, row: rows[0], projected: false)
        current.labels = edit.labels
        #expect(step { model.applyGridDraft(current) })
        rows = try model.gridRows(for: id)
        #expect(rows[0].labels?.sides == ["top"])
        #expect(rows[0].labels?.format == "dms")
        #expect(try rows[1].spec(labels: rows[1].labels) == secondSpec)
        undo.undo()
        rows = try model.gridRows(for: id)
        #expect(try rows[0].spec(labels: rows[0].labels) == existingSpec)
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor
struct TableReviewTests {
    @Test func calculatorShowsConversionAndInvalidatesOldInputBeforeApplying() async throws {
        let document = MapDocument()
        defer { document.close() }
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: file) }
        try Data(#"{"type":"Feature","properties":{"code":"001"},"geometry":{"type":"Point","coordinates":[1,1]}}"#.utf8).write(to: file)
        let undo = try #require(document.undoManager)
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        document.importFile(at: file)
        undo.endUndoGrouping()
        let layer = try #require(document.engine.listLayers().first?.id)
        document.state.selectedLayerIDs = [layer]
        undo.removeAllActions()
        let revision = document.engine.revision()
        let editor = CalculationEditor(document: document, layerID: layer, column: nil)
        await editor.load()
        editor.draft = .init(name: "derived", dataType: "BIGINT", expression: "'not numeric'")
        await editor.review()
        #expect(editor.preview?.failed == 1)
        #expect(!editor.apply())
        editor.draft.expression = "code"
        editor.draft.dataType = "VARCHAR"
        #expect(editor.preview == nil)
        await editor.review()
        #expect(editor.preview?.rows == 1)
        #expect(editor.preview?.failed == 0)
        #expect(editor.preview?.nulls == 0)
        #expect(document.engine.revision() == revision)
        #expect(!undo.canUndo)
        editor.draft.name = "updated"
        #expect(!editor.apply())
        await editor.review()
        undo.beginUndoGrouping()
        let edited = editor.apply()
        undo.endUndoGrouping()
        #expect(edited)
        #expect(undo.undoActionName == "Add Column “updated”")
        let query = TableQuery(offset: 0, limit: 1, sort: nil, filter: "updated = '001'")
        #expect(try document.engine.queryTable(layerId: layer, query: query).total == 1)
        undo.undo()
        #expect(try !document.engine.describeLayer(layerId: layer).columns.contains { $0.name == "updated" })
        #expect(!editor.apply())
    }
}

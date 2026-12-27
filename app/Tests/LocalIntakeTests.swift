// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct LocalIntakeTests {
    @Test func aRetiredRowCanNeverIndexOrOverwriteNewDrafts() async throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).csv")
        defer { try? FileManager.default.removeItem(at: file) }
        try Data("code,x,y\n001,1,2\n002,3,4\n".utf8).write(to: file)
        let doc = MapDocument()
        defer { doc.close() }
        let model = LocalIntakeModel(document: doc, path: file)
        await model.inspect().value
        let old = try #require(model.drafts.first)
        old.accepted = true
        #expect(model.drafts.first?.accepted == true)
        try Data("id,name\n01,North\n02,South\n".utf8).write(to: file)
        let next = model.inspect()
        #expect(model.drafts.isEmpty)
        #expect(old.policies.count == 3)
        await next.value
        let draft = try #require(model.drafts.first)
        #expect(draft.policies.count == 2)
        old.policies[2] = "real"
        #expect(draft.accepted == false)
        #expect(old.layer.fields.count == 3)
        #expect(draft.layer.fields.map(\.name) == ["id", "name"])
        #expect(draft !== old)
    }

    @Test func chooseCoordinatesAndCancelBeforePublication() async throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).csv")
        defer { try? FileManager.default.removeItem(at: file) }
        try Data("code,x,y\n001,1,1\n002,2,2\n".utf8).write(to: file)
        let doc = MapDocument()
        defer { doc.close() }
        let undo = try #require(doc.undoManager)
        undo.groupsByEvent = false
        let model = LocalIntakeModel(document: doc, path: file)
        await model.inspect().value
        let layer = try #require(model.report?.layers.first)
        #expect(layer.rows == 2)
        #expect(layer.geometry == nil)
        #expect(layer.fields.map(\.suggested) == ["text", "text", "text"])
        model.drafts[0].accepted = true
        model.drafts[0].x = "x"
        model.drafts[0].y = "y"
        let missing = try #require(model.add())
        await missing.value
        #expect(model.message != nil)
        #expect(doc.engine.listLayers().isEmpty)
        model.drafts[0].crs = "EPSG:4326"
        let pending = try #require(model.add())
        model.request.cancel()
        await pending.value
        #expect(doc.engine.listLayers().isEmpty)
        #expect(!undo.canUndo)
        undo.beginUndoGrouping()
        let add = model.add()
        await add?.value
        undo.endUndoGrouping()
        #expect(model.message == nil)
        let id = try #require(doc.state.selectedLayerID)
        let result = try doc.engine.describeLayer(layerId: id)
        #expect(result.rowCount == 2)
        #expect(undo.undoActionName == "Import Local Data")
        undo.undo()
        #expect(doc.engine.listLayers().isEmpty)
        undo.redo()
        #expect(doc.engine.listLayers().map(\.id) == [id])
    }
}

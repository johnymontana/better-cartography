// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor @Suite(.serialized)
struct GeographicEditorTests {
    @Test func refusesAnOldVertexDraftBeforePreparingAndReloadClearsIt() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let file = URL.temporaryDirectory.appending(path: "Geographic-\(UUID()).geojson")
        defer { try? FileManager.default.removeItem(at: file) }
        let road = #"{"type":"Feature","properties":{"site_id":"0007"},"geometry":{"type":"LineString","coordinates":[[-114,48],[-113.9,48.1],[-113.7,48.15]]}}"#
        try Data(road.utf8).write(to: file)
        let source = try document.engine.importVector(path: file.path, name: "Original road")
        document.changed()
        let model = GeographicEditorModel(document: document)
        defer { model.invalidate() }
        await model.reload()?.value
        #expect(model.source == source.id && model.key == "site_id")
        await model.prepare()?.value
        let fork = try #require(model.review?.fork.id)
        let undo = try #require(document.undoManager)
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        model.accept()
        undo.endUndoGrouping()
        await model.reload(fork)?.value
        let id = try #require(model.ids.first)
        await model.read(detail: id)?.value
        model.feature = id
        model.operation = .insert
        model.vertex = "0"
        model.fraction = "0.5"
        await model.prepare()?.value
        #expect(model.review?.affected == [id])
        undo.beginUndoGrouping()
        model.accept()
        undo.endUndoGrouping()
        await model.reload(fork)?.value
        await model.read(detail: id)?.value
        model.operation = .move
        model.feature = id
        model.vertex = "1"
        model.x = "-113.88"
        model.y = "48.08"
        undo.undo()
        let before = document.engine.revision()
        #expect(model.prepare() == nil)
        #expect(model.review == nil && model.message.contains("Reload"))
        #expect(model.read(detail: id) == nil)
        #expect(document.engine.revision() == before)
        await model.reload(fork)?.value
        #expect(model.feature.isEmpty && model.x.isEmpty && model.vertex == "0")
        await model.read(detail: id)?.value
        #expect(model.record?.geometry_wkt?.contains("-113.9 48.1") == true)
    }
}

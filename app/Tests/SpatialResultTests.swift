// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor @Suite(.serialized)
struct SpatialResultTests {
    @Test func previewPublishAndInspectAResultWhoseOriginalWasRemoved() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let file = URL.temporaryDirectory.appending(path: "Lookouts-\(UUID()).geojson")
        defer { try? FileManager.default.removeItem(at: file) }
        let data = #"""
        {"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"site_id":"001"},"geometry":{"type":"Point","coordinates":[-113,48]}},
          {"type":"Feature","properties":{"site_id":"002"},"geometry":{"type":"Point","coordinates":[-114,48]}}
        ]}
        """#
        try Data(data.utf8).write(to: file)
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        func edit<T>(_ action: () throws -> T) rethrows -> T {
            manager.beginUndoGrouping()
            defer { manager.endUndoGrouping() }
            return try action()
        }
        let source = try edit {
            let record = try document.engine.importVector(path: file.path, name: "Lookout records")
            document.registerEngineUndo(actionName: "Import lookouts")
            document.changed()
            return record
        }
        let model = SpatialResultModel(document: document)
        await model.reload()?.value
        #expect(model.key == "site_id")
        model.name = "Selected lookout records"
        model.selectAll = false
        model.keys = "002"
        let revision = document.engine.revision()
        await model.run()?.value
        #expect(model.previewFeatureCount == 1)
        #expect(document.engine.revision() == revision)
        edit { model.accept() }
        #expect(document.engine.listLayers().count == 2)
        manager.undo()
        #expect(document.engine.listLayers().count == 1)
        manager.redo()
        #expect(document.engine.listLayers().count == 2)
        struct Saved: Decodable { let result_id: String }
        let saved = try #require(JSONDecoder().decode([Saved].self, from: Data(document.engine.listAnalysisResults().utf8)).first)
        try edit {
            try document.engine.removeLayer(id: source.id)
            document.registerEngineUndo(actionName: "Remove source")
            document.changed()
        }
        await model.chooseSaved(saved.result_id)?.value
        #expect(model.status.hasPrefix("Unavailable"))
        #expect(model.keys == "002" && !model.selectAll)
        #expect(!model.canRun)
        #expect(document.engine.listLayers().count == 1)
        model.retire()
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioGeographyTests {
    @Test func extendTheLocalPathWithAReviewedVertex() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let route = root.appending(path: "Pass.geojson")
        let raw = Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"route_id":"P-6","name":"Granite Pass"},"geometry":{"type":"LineString","coordinates":[[11,42],[12,43],[13,43]]}}]}"#.utf8)
        try raw.write(to: route)
        let doc = MapDocument()
        defer { doc.close() }
        let undo = try #require(doc.undoManager)
        undo.groupsByEvent = false
        defer { undo.groupsByEvent = true }
        func group<T>(_ body: () -> T) -> T {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            return body()
        }
        group { doc.importFile(at: route) }
        let original = try #require(doc.state.layers.first?.id)
        doc.state.selectedLayerIDs = [original]
        let edit = GeographicEditModel(document: doc)
        await edit.load()?.value
        #expect(edit.isFork)
        #expect(edit.reviewBlock != nil)
        edit.draft.key = "route_id"
        edit.draft.name = "Pass · Local"
        #expect(edit.reviewBlock == nil)
        await edit.preview()?.value
        let revision = doc.engine.revision()
        edit.discard()
        #expect(!edit.apply())
        #expect(doc.engine.revision() == revision)
        await edit.preview()?.value
        let copied = group { edit.apply() }
        try #require(copied)
        await edit.load()?.value
        let before = try #require(edit.inspection?.features.first)
        #expect(before.sources == ["P-6"])
        #expect(edit.layerID != original)
        #expect(edit.beginExtension())
        #expect(edit.draft.action == .insert)
        #expect(edit.draft.vertex == 2)
        edit.draft.x = "14"
        edit.draft.y = "NaN"
        await edit.preview()?.value
        #expect(edit.review == nil)
        #expect(!edit.apply())
        edit.draft.y = "44"
        await edit.preview()?.value
        #expect(edit.review != nil)
        edit.draft.vertexText = "-"
        #expect(edit.review == nil)
        await edit.preview()?.value
        #expect(edit.review == nil)
        #expect(edit.draft.vertexText == "-")
        edit.draft.vertexText = "2"
        edit.draft.x = "15"
        #expect(edit.review == nil)
        await edit.preview()?.value
        #expect(edit.extensionSummary?.contains("(13.0, 43.0) → (15.0, 44.0)") == true)
        let extended = group { edit.apply() }
        try #require(extended)
        await edit.load()?.value
        let after = try #require(edit.inspection?.features.first)
        #expect(after.id == before.id)
        #expect(after.sources == before.sources)
        #expect(after.attributes == before.attributes)
        #expect(after.geometry.vertices.last?.position == .init(x: 15, y: 44))
        #expect(after.geometry.vertices.count == 4)
        #expect(try Data(contentsOf: route) == raw)
        let package = root.appending(path: "Pass.bcarto")
        try doc.engine.savePackage(path: package.path)
        let other = MapDocument()
        defer { other.close() }
        try other.read(from: package, ofType: "com.bettercartography.bcarto.project")
        other.state.selectedLayerIDs = [edit.layerID]
        let reopened = GeographicEditModel(document: other)
        await reopened.load()?.value
        #expect(reopened.inspection?.features.first?.geometry == after.geometry)
        undo.undo()
        await edit.load()?.value
        #expect(edit.inspection?.features.first?.geometry == before.geometry)
        #expect(try Data(contentsOf: route) == raw)
    }
}

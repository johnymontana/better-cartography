// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct DataExportTests {
    @Test func reviewsTheSelectedRowsAndRechecksBeforeReplacing() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let source = dir.appendingPathComponent("towns.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"code":"001"},"geometry":{"type":"Point","coordinates":[1,2]}},
          {"type":"Feature","properties":{"code":"002"},"geometry":{"type":"Point","coordinates":[3,4]}}]}
        """#.utf8).write(to: source)
        let layer = try doc.engine.importVector(path: source.path, name: "Towns")
        doc.state.refresh(from: doc.engine)
        doc.state.selectedLayerIDs = [layer.id]
        doc.state.selectedFeatureLayerID = layer.id
        doc.state.selectedFeatureIDs = [1]
        let revision = doc.engine.revision()
        let model = DataExportModel(document: doc)
        await model.load().value
        let first = try #require(model.draft.layers.first)
        #expect(first.ids == "1")
        model.draft.format = "csv"
        model.draft.csv = "xy"
        let index = try #require(first.columns.firstIndex { $0.source == "code" })
        for i in first.columns.indices { model.draft.layers[0].columns[i].include = i == index }
        await model.preview()?.value
        #expect(model.review?.layers.first?.rows == 1)
        model.accepted = true
        model.draft.layers[0].columns[index].name = "identifier"
        #expect(model.review == nil)
        #expect(!model.accepted)
        let output = dir.appendingPathComponent("towns.csv")
        try Data("prior".utf8).write(to: output)
        await model.preview()?.value
        #expect(model.review?.layers.first?.fields.first?.name == "identifier")
        model.accepted = true
        await model.export(to: output, replace: false)?.value
        #expect(model.message != nil)
        let prior = try String(contentsOf: output, encoding: .utf8)
        #expect(prior == "prior")
        await model.preview()?.value
        model.accepted = true
        await model.export(to: output, replace: true)?.value
        await model.publication?.value
        #expect(model.output == output)
        let text = try String(contentsOf: output, encoding: .utf8)
        #expect(text.contains(#""identifier","x","y""#))
        #expect(text.contains(#""002",3.0,4.0"#))
        #expect(!text.contains("001"))
        #expect(doc.engine.revision() == revision)
    }
}

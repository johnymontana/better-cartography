// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct GpxExportTests {
    @Test func chooseTrackReviewGapsAndExport() async throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let file = root.appendingPathComponent("testdata/m5.5/visitor.gpx")
        let doc = MapDocument()
        defer { doc.close() }
        let undo = try #require(doc.undoManager)
        undo.groupsByEvent = false
        let intake = LocalIntakeModel(document: doc, path: file)
        await intake.inspect().value
        let layers = try #require(intake.report?.layers)
        #expect(layers.map(\.name) == ["Waypoints", "Tracks", "Track points"])
        let track = try #require(layers.firstIndex { $0.name == "Tracks" })
        for i in layers.indices {
            intake.drafts[i].include = i == track
            intake.drafts[i].accepted = true
        }
        undo.beginUndoGrouping()
        await intake.add()?.value
        undo.endUndoGrouping()
        #expect(intake.message == nil)
        let id = try #require(doc.state.selectedLayerID)
        let model = GpxExportModel(document: doc, layerID: id)
        await model.load().value
        #expect(model.draft.kind == "track")
        #expect(model.draft.vertices == "gpx_vertices")
        await model.preview()?.value
        let report = try #require(model.review)
        #expect(report.positions == 5 && report.segments == 2)
        #expect(report.elevations == 4 && report.timestamps == 5)
        model.draft.kind = "route"
        #expect(model.review == nil)
        await model.preview()?.value
        #expect(model.message != nil && model.review == nil)
        model.draft.kind = "track"
        let pending = model.preview()
        model.cancel()
        await pending?.value
        #expect(model.review == nil)
        await model.preview()?.value
        let output = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).gpx")
        defer { try? FileManager.default.removeItem(at: output) }
        await model.export(to: output)?.value
        #expect(model.output == output)
        let xml = try String(contentsOf: output, encoding: .utf8)
        #expect(xml.components(separatedBy: "<trkseg>").count == 3)
        undo.undo()
        #expect(doc.engine.listLayers().isEmpty)
        undo.redo()
        #expect(doc.engine.listLayers().map(\.id) == [id])
    }
}

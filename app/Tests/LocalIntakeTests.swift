// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct LocalIntakeTests {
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

    @Test func kmlReviewAndRefreshKeepThePreviousVersion() async throws {
        let directory = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/intake").standardized
        let doc = MapDocument()
        defer { doc.close() }
        let undo = try #require(doc.undoManager)
        undo.groupsByEvent = false
        let first = LocalIntakeModel(document: doc, path: directory.appending(path: "trails.kmz"))
        await first.inspect().value
        let report = try #require(first.report)
        #expect(report.layers.count == 4)
        let point = try #require(report.kml?.first)
        #expect(point.title == "Alpine › 森林 › Nord › Points")
        #expect(point.ignoredAssets == 1)
        #expect(point.style.point == "#cc6633")
        #expect(point.style.diameterPt == 9)
        #expect(report.layers[0].warnings.contains { $0.contains("Network links") })
        for i in first.drafts.indices {
            first.drafts[i].include = true
            first.drafts[i].accepted = true
        }
        undo.beginUndoGrouping()
        await first.add()?.value
        undo.endUndoGrouping()
        #expect(first.message == nil)
        let group = try #require(doc.state.selectedLayerID)
        #expect(doc.engine.listLayers().map(\.name).contains("Nord"))

        let next = LocalIntakeModel(document: doc, path: directory.appending(path: "trails-update.kml"))
        await next.inspect().value
        next.refreshGroup = group
        let prior = try #require(next.prior)
        #expect(prior.layers.count == 4)
        #expect(prior.target.digest == report.digest)
        let updated = try #require(next.report?.layers.first)
        #expect(updated.fields.map(\.name).contains("data_access"))
        next.drafts[0].accepted = true
        undo.beginUndoGrouping()
        await next.add()?.value
        undo.endUndoGrouping()
        #expect(next.message == nil)
        #expect(doc.state.selectedLayerID == group)
        #expect(undo.undoActionName == "Refresh KML")
        let batch = prior.target.batch
        #expect(doc.engine.listLayers().first { $0.id == batch }?.visible == false)
        undo.undo()
        #expect(doc.engine.listLayers().first { $0.id == batch }?.visible == true)
        undo.redo()
        #expect(doc.engine.listLayers().first { $0.id == batch }?.visible == false)
    }
}

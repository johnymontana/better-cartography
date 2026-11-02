// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor @Suite(.serialized)
struct GeometryInspectionTests {
    @Test func inspectLocateAndRepairKeepsSourceAndSupportsUndo() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let file = URL.temporaryDirectory.appending(path: "Boundaries-\(UUID()).geojson")
        defer { try? FileManager.default.removeItem(at: file) }
        let polygon = #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"site_id":"001"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[4,4],[0,4],[4,0],[0,0]]]}}]}"#
        try Data(polygon.utf8).write(to: file)
        let layer = try document.engine.importVector(path: file.path, name: "Reporting boundary")
        document.changed()
        let model = SpatialResultModel(document: document, isRepair: true)
        defer { model.retire() }
        await model.reload()?.value
        #expect(model.source == layer.id && model.key == "site_id")
        model.checkCoverage = true
        await model.inspectGeometry()?.value
        let inspection = try #require(model.diagnosis)
        let finding = try #require(inspection.report.findings.first)
        #expect(finding.source_key == "001" && finding.code == "self_intersection")
        #expect(inspection.report.coverage.state == "not_applicable")
        let undo = try #require(document.undoManager)
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        model.locate(finding, revision: inspection.revision)
        undo.endUndoGrouping()
        #expect(document.engine.revision() == inspection.revision + 1)
        await model.run()?.value
        #expect(model.previewFeatureCount == 1)
        undo.beginUndoGrouping()
        model.accept()
        undo.endUndoGrouping()
        #expect(document.engine.listLayers().count == 2)
        undo.undo()
        #expect(document.engine.listLayers().map(\.id) == [layer.id])
        undo.redo()
        #expect(document.engine.listLayers().count == 2)
    }
}

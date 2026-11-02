// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

@MainActor @Suite(.serialized)
struct MeasurementInspectorTests {
    @Test func controlRecordAndExplicitPlanarPolicyRoundTrip() async throws {
        let document = MapDocument()
        defer { document.close() }
        let model = MeasurementInspectorModel(document: document)
        let before = try document.engine.projectJson()
        await model.measure()?.value
        let result = try #require(model.measured)
        #expect(result.policy.method == "ellipsoidal")
        #expect(result.lengthM > 0)
        #expect(result.ellipsoid != nil)
        let raw = try #require(model.record)
        let output = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: output) }
        try model.saveRecord(to: output)
        #expect(try Data(contentsOf: output) == Data(raw.utf8))
        model.useMeasuredExtent()
        await model.checkCrs()?.value
        let choice = try #require(model.processing)
        #expect(choice.suggested)
        #expect(try document.engine.projectJson() == before)
        model.acceptCrs()
        model.draft.tolerance = "0.01"
        #expect(model.apply())
        #expect(model.stored)
        #expect(model.draft.processingCrs == choice.targetCrs)
        await model.measure()?.value
        #expect(model.measured?.planar?.targetCrs == choice.targetCrs)
        document.undoManager?.undo()
        model.reload()
        #expect(!model.stored)
        #expect(model.draft.method == "ellipsoidal")
        document.undoManager?.redo()
        model.reload()
        #expect(model.draft.method == "planar")
        #expect(model.draft.tolerance == "0.01")
        model.candidate = "EPSG:4326"
        await model.checkCrs()?.value
        #expect(model.message != nil && model.processing == nil)
        model.sourceCrs = ""
        let unchanged = document.engine.revision()
        await model.measure()?.value
        #expect(model.message != nil && model.record == nil)
        #expect(document.engine.revision() == unchanged)
    }

    @Test func selectedFeatureIsReadOnlyAndRequiresExactlyOneRow() async throws {
        let document = MapDocument()
        defer { document.close() }
        let source = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: source) }
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[-113.2,46.8],[-113.0,47.0]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        document.importFile(at: source)
        document.state.selectedFeatureLayerID = try #require(document.state.layers.first?.id)
        document.state.selectedFeatureIDs = [0]
        let model = MeasurementInspectorModel(document: document)
        let before = try document.engine.projectJson()
        #expect(model.input == "feature")
        await model.measure()?.value
        let measured = try #require(model.measured)
        #expect(measured.lengthM > 0)
        document.state.selectedFeatureIDs = [0, 1]
        await model.measure()?.value
        #expect(model.record == nil && model.message != nil)
        #expect(try document.engine.projectJson() == before)
    }

    @Test func staleAndReplacedDocumentsRefuseDraftWithoutUndo() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = MeasurementInspectorModel(document: document)
        model.draft.tolerance = "0.4"
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        let revision = document.engine.revision()
        #expect(!model.apply() && model.message != nil)
        #expect(document.engine.revision() == revision)
        let current = try document.engine.projectJson()
        try document.engine.loadProjectJson(json: current)
        let replacement = try document.engine.projectJson()
        #expect(!model.apply() && model.message != nil)
        #expect(try document.engine.projectJson() == replacement)
    }
}

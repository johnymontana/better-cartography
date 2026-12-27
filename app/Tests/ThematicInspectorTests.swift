// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

@MainActor @Suite(.serialized)
struct ThematicInspectorTests {
    private func fixture() throws -> MapDocument {
        let source = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: source) }
        let features = [-4, 2, 2, 80].map { value in
            #"{"type":"Feature","properties":{"people":\#(value)},"geometry":{"type":"Point","coordinates":[1,2]}}"#
        }
        try #"{"type":"FeatureCollection","features":[\#(features.joined(separator: ","))]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let document = MapDocument()
        document.importFile(at: source)
        document.state.selectedLayerIDs = [try #require(document.state.layers.first?.id)]
        return document
    }

    @Test func previewIsReadOnlyAndFixedClassesCanBeDetachedAndUndone() async throws {
        let document = try fixture()
        defer { document.close() }
        let model = ThematicInspectorModel(document: document)
        model.draft.recipe.valueSql = "people"
        model.draft.recipe.method = "manual"
        model.draft.recipe.classes = 2
        model.draft.cuts = "3"
        let initial = try document.engine.projectJson()
        await model.preview()?.value
        let report = try #require(model.report)
        #expect(report.summary.counts == [3, 1])
        #expect(report.summary.negative == 1)
        #expect(try document.engine.projectJson() == initial)
        model.draft.recipe.reverse = true
        #expect(model.report == nil)
        #expect(!model.commit())
        await model.preview()?.value
        #expect(model.commit())
        #expect(model.saved?.counts == [3, 1])
        #expect(model.draft.recipe.reverse)
        #expect(model.commit(detach: true))
        #expect(model.saved == nil)
        document.undoManager?.undo()
        model.reload()
        #expect(model.saved?.counts == [3, 1])
        document.undoManager?.redo()
        model.reload()
        #expect(model.saved == nil)
    }

    @Test func stopAndStaleReviewNeverInstallGeneratedRules() async throws {
        let document = try fixture()
        defer { document.close() }
        let model = ThematicInspectorModel(document: document)
        model.draft.recipe.valueSql = "people"
        let pending = model.preview()
        model.cancel()
        await pending?.value
        #expect(model.report == nil)
        await model.preview()?.value
        #expect(model.report != nil)
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        let revision = document.engine.revision()
        #expect(!model.commit())
        #expect(model.message != nil)
        #expect(document.engine.revision() == revision)
    }
}

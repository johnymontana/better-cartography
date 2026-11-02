// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct RasterPreparationTests {
    private func finish(_ model: RasterPreparationModel) async throws {
        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .seconds(60))
        while model.busy && clock.now < deadline {
            try await Task.sleep(for: .milliseconds(20))
        }
        try #require(!model.busy, "Raster work did not settle within one minute.")
    }

    @Test func gridDraftRestoresOrderedBandsAndPhysicalValues() throws {
        var draft = PreparationDraft()
        draft.crs = "EPSG:32100"
        draft.origin = "0, 100"
        draft.resolution = "10, 20"
        draft.extent = "0 20 40 100"
        draft.bands = "3, 1"
        draft.sampling = "bilinear"
        draft.missing = "-9999"
        draft.values = "apply_scale_offset"
        draft.polygon = "POLYGON ((0 20, 40 20, 40 100, 0 20))"
        let spec = try draft.spec()
        var reopened = PreparationDraft()
        reopened.load(try JSONDecoder().decode(PreparationSpec.self, from: JSONEncoder().encode(spec)))
        #expect(try reopened.spec().bands == [3, 1])
        #expect(reopened.crs == "EPSG:32100")
        #expect(reopened.values == "apply_scale_offset")
        #expect(try reopened.spec().output_nodata.value == -9999)
        #expect(reopened.polygon == draft.polygon)
        reopened.resolution = "10, NaN"
        #expect(throws: PreparationProblem.self) { try reopened.spec() }
    }

    @Test func actualFileRequiresReviewedGridAndStagesOneUndoableLayer() async throws {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let data = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let source = try doc.engine.importFile(path: data.path, name: "Elevation")
        doc.state.refresh(from: doc.engine)
        let model = RasterPreparationModel(document: doc)
        defer { model.invalidate() }
        model.reload()
        try await finish(model)
        #expect(model.selected?.layer == source.id)
        #expect(model.canRun)
        var draft = model.draft
        draft.sampling = "nearest"
        model.editDraft(draft)
        let rev = doc.engine.revision()
        model.estimate()
        try await finish(model)
        #expect(model.message.contains("8 × 8"), "\(model.message)")
        model.run()
        try await finish(model)
        try #require(model.hasPreview, "\(model.message)")
        #expect(doc.engine.revision() == rev)
        model.invalidate()
        #expect(!model.hasPreview)
        #expect(doc.engine.listLayers().map(\.id) == [source.id])

        model.run()
        try await finish(model)
        try #require(model.hasPreview, "\(model.message)")
        let manager = try #require(doc.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        model.accept()
        manager.endUndoGrouping()
        try await finish(model)
        #expect(doc.engine.revision() == rev + 1)
        #expect(doc.engine.listLayers().count == 2)
        #expect(model.savedId != "")
        #expect(model.status.hasPrefix("Current"))
        #expect(model.draft.sampling == "nearest")
        manager.undo()
        try await doc.synchronizeAgentContext(attachSelection: false)
        #expect(doc.engine.listLayers().map(\.id) == [source.id])
    }
}

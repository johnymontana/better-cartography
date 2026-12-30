// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioProjectionTests {
    @Test func missingGridDiscardsOnlyTheResultAndLeavesTheCustomGeometry() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let model = MeasurementInspectorModel(document: doc)
        let before = try doc.engine.projectJson()
        model.wkt = "LINESTRING(-111 46,-110.9 46.1)"
        await model.measure()?.value
        #expect(model.record != nil)
        #expect(model.extentOrigin == .example)
        model.useMeasuredExtent()
        #expect(model.extentOrigin == .measured("Custom WKT"))
        model.east = "-110.89"
        #expect(model.extentOrigin == .edited)
        model.sourceCrs = "+proj=longlat +ellps=clrk66 +nadgrids=carto-missing-test-grid.tif +type=crs"
        await model.measure()?.value
        #expect(model.record == nil)
        #expect(model.measured == nil)
        #expect(model.message != nil)
        #expect(model.wkt == "LINESTRING(-111 46,-110.9 46.1)")
        #expect(try doc.engine.projectJson() == before)
    }

    @Test func filteringNeverAppliesThePreviousPreset() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let picker = ProjectionPickerModel(engine: doc.engine, currentCrs: doc.state.crs,
            viewExtent: doc.state.extent, tab: .browse, state: doc.state) { _ in Issue.record("Applied a stale projection") }
        #expect(picker.presetRows.map(\.crs) == MainMenu.projectionPresets.map(\.crs))
        picker.selection = picker.presetRows.first?.id
        picker.query = "nonexistent-projection-00001111"
        #expect(!picker.canApply)
        #expect(picker.selection == nil)
        picker.apply()
        let limit = ContinuousClock.now.advanced(by: .seconds(30))
        while picker.searching {
            try #require(ContinuousClock.now < limit)
            try await Task.sleep(for: .milliseconds(50))
        }
        #expect(picker.allRows.isEmpty)
        #expect(picker.selectedRow == nil)
        picker.apply()
    }

    @Test func onlyTheReviewedProjectionCanChangeAnUnmodifiedMap() async throws {
        let document = MapDocument()
        defer { document.close() }
        var applied: [String] = []
        let model = ProjectionPickerModel(engine: document.engine, currentCrs: document.state.crs,
                                          viewExtent: document.state.extent, tab: .custom) { applied.append($0) }
        let before = try document.engine.projectJson()
        func settle() async throws {
            let limit = ContinuousClock.now.advanced(by: .seconds(30))
            while case .loading = model.preview {
                try #require(ContinuousClock.now < limit)
                try await Task.sleep(for: .milliseconds(50))
            }
        }
        model.customTextBinding.wrappedValue = "EPSG:999999"
        #expect(!model.canApply)
        model.apply()
        try await settle()
        guard case .failed = model.preview else { Issue.record("An invalid CRS must fail"); return }
        model.apply()
        #expect(applied.isEmpty)
        #expect(try document.engine.projectJson() == before)
        model.customTextBinding.wrappedValue = "EPSG:4326"
        #expect(!model.canApply)
        try await settle()
        #expect(model.canApply)
        model.locked = true
        #expect(!model.canApply)
        #expect(model.applyExplanation?.contains("Unlock") == true)
        model.apply()
        #expect(applied.isEmpty)
        model.locked = false
        _ = try document.engine.setCrs(crs: "EPSG:32612")
        model.apply()
        #expect(applied.isEmpty)
        #expect(!model.canApply)
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioRecipeTests {
    @Test func toolsMatchTheDerivedOperationSet() {
        let keys = StudioSpatialTool.allCases.map(\.rawValue)
        #expect(Set(keys) == ["by_location","nearest_join","buffer","measure","nearest","extract",
                             "merge","clip","intersect","difference","dissolve"])
        var options = SpatialOptions()
        options.kind = "buffer"
        options.epsg = "32631"
        #expect(options.input?.operation.settings?.unit == "metres")
        options.kind = "simplify"
        #expect(options.input == nil)
    }

    @Test func recheckingAndChangingUnitsRetireAStagedBuffer() async throws {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let url = FileManager.default.temporaryDirectory.appending(path: "Trails-\(UUID()).geojson")
        defer { try? FileManager.default.removeItem(at: url) }
        try Data(#"""
        {"type":"FeatureCollection","features":[
            {"type":"Feature","properties":{"code":"Loop"},"geometry":{"type":"LineString","coordinates":[[1,1],[1.1,1.1],[1.25,1.3]]}},
            {"type":"Feature","properties":{"code":"Spur"},"geometry":{"type":"LineString","coordinates":[[1,1],[1.2,1.03]]}}
        ]}
        """#.utf8).write(to: url)
        try #require(doc.performEngineEdit("Trails", changesSchema: true) {
            _ = try $0.importVector(path: url.path, name: "Trails")
            return true
        })
        let id = try #require(doc.state.layers.first?.id)
        let model = DerivedVectorRecipeModel(document: doc)
        model.setRepairMode(false, process: true)
        await model.refresh(selecting: id)?.value
        model.spatial.kind = "buffer"
        #expect(model.studioBlocker?.contains("key") == true)
        model.keyColumn = "code"
        model.useKeys = true
        model.keys = "\u{2028}"
        #expect(model.listedKeys == ["\u{2028}"] && model.studioBlocker?.contains("EPSG") == true)
        model.keys = "Loop"
        #expect(model.studioBlocker?.contains("EPSG") == true)
        let revision = doc.engine.revision()
        await model.checkGeometry()?.value
        #expect(model.inspection?.findings.rows == 2)
        #expect(doc.engine.revision() == revision)
        model.spatial.epsg = "32631"
        #expect(model.studioBlocker == nil)
        await model.estimate()?.value
        await model.run()?.value
        let first = try #require(model.preview, "\(model.notice ?? "Missing preview")")
        #expect(first.rows == 1 && model.canApply)
        #expect(StudioSpatialTool.parameters(first.request).contains("10 metres"))
        model.spatial.distance.unit = "feet"
        #expect(model.preview == nil && !model.canApply && !model.apply())
        model.spatial.distance.radius = ""
        #expect(model.guidance?.contains("distance") == true)
        model.spatial.distance.radius = "10"
        #expect(model.sourceID == id && model.keys == "Loop")
        await model.estimate()?.value
        await model.run()?.value
        let final = try #require(model.preview)
        #expect(final.process?.distance?.unit == "feet")
        #expect(StudioSpatialTool.parameters(final.request).contains("10 international feet"))
        #expect(final.request.keys == ["Loop"])
        #expect(doc.engine.revision() == revision)
        model.discard()
        #expect(!model.canApply)
        model.spatial.kind = "extract"
        model.spatial.filterField = "code"
        model.spatial.literal = "é"
        await model.estimate()?.value
        try #require(model.plan != nil)
        model.spatial.literal = "e\u{301}"
        #expect(model.plan == nil)
        await model.refresh(selecting: "missing")?.value
        #expect(model.sourceID.isEmpty && !model.canEstimate)
    }
}

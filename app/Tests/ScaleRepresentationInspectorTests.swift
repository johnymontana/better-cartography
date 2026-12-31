// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct ScaleRepresentationInspectorTests {
    @Test func proposedRangesKeepProtectedKeysAndConvertPaperTolerance() throws {
        let plan = try #require(CoverageScalePlan("create an overview using 0.3 mm at 1:10,000"))
        #expect(plan.groundMetres == 3)
        var settings = ScaleRepresentationSettings()
        settings.keyColumn = "area_id"
        settings.protectedKeys = ["west"]
        let detail = plan.draft(overview: false, keeping: settings)
        let overview = plan.draft(overview: true, keeping: detail)
        #expect(detail.name == "Detail" && detail.targetScale == 100 && detail.maxScale == 4999)
        #expect(overview.name == "Overview" && overview.targetScale == 10_000 && overview.maxScale == 20_000)
        #expect(overview.minScale == detail.maxScale + 1)
        #expect(overview.keyColumn == "area_id" && overview.protectedKeys == ["west"])
        #expect(CoverageScalePlan("make an overview using 3 metres") == nil)
        #expect(CoverageScalePlan("an overview at 1:0 using 0.3 mm") == nil)
    }

    @Test func protectionReviewsRequireTheSameKeyBytes() {
        var reviewed = ScaleRepresentationSettings()
        reviewed.protectedKeys = ["caf\u{00e9}"]
        var changed = reviewed
        #expect(changed.matchesReview(reviewed))
        changed.protectedKeys = ["cafe\u{0301}"]
        #expect(!changed.matchesReview(reviewed))
        changed = reviewed
        reviewed.name = "caf\u{00e9}"
        changed.name = "cafe\u{0301}"
        #expect(!changed.matchesReview(reviewed))
    }

    @Test func settingsCarryLiteralKeysAndExplicitOptOut() throws {
        var settings = ScaleRepresentationSettings()
        settings.keyColumn = "Area ID"
        settings.protectedKeys = ["West, Upper", "", "002"]
        settings.enabled = false
        settings.gapMetres = 0.2
        let payload = try settings.payload(revision: 14)
        #expect(payload.contains(#""key_column":"Area ID""#))
        #expect(payload.contains(#""protected_keys":["West, Upper","002"]"#))
        #expect(payload.contains(#""unit":"paper_millimetres""#))
        #expect(payload.contains(#""gap_metres":0.2"#))
        #expect(payload.contains(#""enabled":false"#))
        #expect(payload.contains(#""expected_revision":14"#))
    }

    @Test func geographicDegreesRefuseProjectedPreview() async throws {
        let input = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: input) }
        let source = #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"a"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#
        try source.write(to: input, atomically: true, encoding: .utf8)
        let document = MapDocument()
        defer { document.close() }
        document.importFile(at: input)
        let sourceID = try #require(document.state.layers.first?.id)
        document.state.selectedLayerIDs = [sourceID]
        let model = ScaleRepresentationModel(document: document)
        await model.load()?.value
        let info = try #require(model.info)
        #expect(info.metresPerUnit == nil)
        #expect(info.variants.isEmpty)
        let before = document.engine.revision()
        model.settings.keyColumn = "code"
        await model.preview()?.value
        #expect(model.message != nil)
        #expect(model.review == nil)
        #expect(!model.apply())
        #expect(document.engine.revision() == before)
    }
}

// Exercise the native row selection, geometry and export paths without
// requiring a window server or manipulating a user's active selection.
extension ScaleRepresentationInspectorTests {
    @Test func drawingLeavesTheGeographicCSVUnchanged() async throws {
        let output = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: output) }
        let doc = MapDocument()
        defer { doc.close() }
        let path = output.appending(path: "Estuary.geojson")
        let data = #"""
        {"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[
          {"type":"Feature","properties":{"district":"Marsh"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[250,60],[475,40],[500,180],[496,190],[502,200],[500,210],[520,420],[340,460],[150,435],[0,260],[0,0]]]}},
          {"type":"Feature","properties":{"district":"Harbour"},"geometry":{"type":"Polygon","coordinates":[[[475,40],[620,60],[760,110],[850,245],[810,360],[655,375],[520,420],[500,210],[502,200],[496,190],[500,180],[475,40]]]}}
        ]}
        """#
        try Data(data.utf8).write(to: path)
        let imported = doc.performEngineEdit("Import", changesSchema: true, onError: { Issue.record($0) }) { engine in
            _ = try engine.importVector(path: path.path, name: "Estuary")
            _ = try engine.setCrs(crs: "EPSG:3857")
            try engine.setViewExtent(extent: ViewExtent(minX: -120, minY: -125, maxX: 970, maxY: 570))
            return true
        }
        try #require(imported)
        let id = try #require(doc.state.layers.first?.id)
        doc.state.selectedLayerIDs = [id]
        let variants = ScaleRepresentationModel(document: doc)
        await variants.load()?.value
        #expect(variants.info?.metresPerUnit == 1)
        variants.settings = .init(name: "Estuary study", keyColumn: "district",
                                  minScale: 2_000, targetScale: 5_000, maxScale: 9_000,
                                  unit: "ground_metres", tolerance: 12, protectedKeys: [])
        await variants.preview()?.value
        let applied = variants.apply()
        try #require(applied, Comment(rawValue: variants.message ?? "Could not publish drawing"))
        variants.discard()
        func export(_ name: String) async throws -> Data {
            let model = DataExportModel(document: doc)
            await model.load().value
            model.draft.format = "csv"
            await model.preview()?.value
            model.accepted = true
            let url = output.appending(path: name + ".csv")
            await model.export(to: url, replace: false)?.value
            await model.publication?.value
            try #require(model.output == url, Comment(rawValue: model.message ?? "No export"))
            return try Data(contentsOf: url)
        }
        let original = try await export("before")
        let row = try #require(doc.engine.queryTable(layerId: id, query: TableQuery(
            offset: 0, limit: 2, sort: nil, filter: nil)).rows.first?.featureId)
        let editor = RepresentationAnchorEditor(document: doc)
        editor.activate(.map(width: 800, height: 500))
        editor.tableSelection = { CanvasSelection(layer: id, ids: [row], snapshot: nil) }
        editor.inspectSelection()
        await editor.pending?.value
        let picked = try #require(editor.inspection, Comment(rawValue: editor.message ?? "No selection"))
        #expect(picked.drawing?.key == "Marsh")
        let nodes = picked.drawnDisplay.vertices
        let left = try #require(nodes.min { $0.position.x < $1.position.x })
        let index = try #require(nodes.firstIndex { $0.id == left.id })
        #expect(editor.selectVertex(index))
        editor.nudge(dx: -1, dy: 0)
        await editor.pending?.value
        let moved = try #require(editor.inspection)
        #expect(moved.drawing?.edited == true)
        #expect(moved.sourceDisplay == picked.sourceDisplay)
        #expect(moved.drawnDisplay != picked.drawnDisplay)
        let after = try await export("after")
        #expect(original == after)
        editor.reset()
        await editor.pending?.value
        #expect(editor.inspection?.drawnDisplay == picked.drawnDisplay)
        #expect(editor.inspection?.drawing?.edited == false)
    }
}

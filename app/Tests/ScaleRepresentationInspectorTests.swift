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

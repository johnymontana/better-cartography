// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct ScaleRepresentationInspectorTests {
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

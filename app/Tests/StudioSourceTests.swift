// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor @Suite(.serialized)
struct StudioSourceTests {
    @Test func reviewUsesKeysAndRejectsAStaleSnapshot() throws {
        let preview = try CatalogJSON.decode(CatalogRefreshPreview.self, from: LayerRefreshTextTests.previewJSON)
        let impact = StudioRefreshImpact(preview)
        #expect(impact.requiresDecision && impact.lostLabels == ["C"])
        #expect(impact.removed == ["C"] && impact.ambiguous == ["E"])
        #expect(impact.changed == 3 && impact.retainedLabels == 1)
        #expect(impact.canApply(layer: preview.layerId, revision: preview.revision,
                                locked: false, reviewed: true))
        #expect(!impact.canApply(layer: preview.layerId, revision: preview.revision,
                                 locked: false, reviewed: false))
        #expect(!impact.canApply(layer: preview.layerId, revision: preview.revision + 1,
                                 locked: false, reviewed: true))
        #expect(!impact.canApply(layer: "other", revision: preview.revision, locked: false, reviewed: true))
        #expect(!impact.canApply(layer: preview.layerId, revision: preview.revision, locked: true, reviewed: true))
    }

    @Test func offlineAndPortableAreSeparate() {
        let r = CatalogLayerOfflineReadiness(layerId: "mine", layerName: "DEM", kind: "terrain",
            state: .offline, coveredArea: nil, requestedArea: nil, linkedFiles: ["/moved/file.tif"],
            sourcePinning: .notApplicable)
        #expect(StudioSourceText.scope(r).contains("external"))
        #expect(!StudioSourceText.scope(r).contains("qualified"))
        var remote = r
        remote.linkedFiles = []
        remote.state = .needsNetwork(reason: "Tiles unavailable", owner: "Tiles",
                                     bytesEstimate: .init(value: nil, reason: "Variable"))
        #expect(StudioSourceText.scope(remote).contains("network"))
        let copy = StudioSourceText.disclosure(remote, locations: ["https://example.org/area?credential=secret"])
        #expect(copy.contains("example.org") && copy.contains("unknown"))
        #expect(!copy.contains("credential") && !copy.contains("secret"))
    }
}

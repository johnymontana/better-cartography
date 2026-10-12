import CartoEngine
import Testing

struct TerrainRenderStatusTests {
    @Test func pendingFinalNeverLabelsRetainedPreviewAsReady() {
        let status = TerrainRenderStatusSpec(layerId: "test", generation: 2, requestId: "test-request-2", quality: .final,
            availableQuality: .preview, displayedQuality: .preview, stage: .executing, compatibleFallback: true, diagnostic: nil,
            completedWindows: 4, cpuNodes: 0, metalNodes: 4, cacheHits: 0, fallbackReasons: [])
        let text = TerrainRenderStatusText.summary(status)
        #expect(text.contains("Rendering final"))
        #expect(text.contains("previous Preview"))
        #expect(!text.contains("ready"))
    }
    @Test func completedFinalDoesNotClaimItWasSubmitted() {
        let status = TerrainRenderStatusSpec(layerId: "test", generation: 2, requestId: "test-request-2", quality: .final,
            availableQuality: .final, displayedQuality: .preview, stage: .ready,
            compatibleFallback: true, diagnostic: nil, completedWindows: 4,
            cpuNodes: 0, metalNodes: 4, cacheHits: 0, fallbackReasons: [])
        let text = TerrainRenderStatusText.summary(status)
        #expect(text.contains("Final relief available"))
        #expect(text.contains("previous Preview"))
        #expect(!text.contains("ready"))
    }
    @Test func completedFinalDoesNotRelabelAnOlderFinalImage() {
        let status = TerrainRenderStatusSpec(layerId: "test", generation: 3, requestId: "test-request-3", quality: .final,
            availableQuality: .final, displayedQuality: .final, stage: .ready,
            compatibleFallback: true, diagnostic: nil, completedWindows: 4,
            cpuNodes: 0, metalNodes: 4, cacheHits: 0, fallbackReasons: [])
        let text = TerrainRenderStatusText.summary(status)
        #expect(text.contains("Final relief available"))
        #expect(text.contains("previous Final"))
        #expect(!text.contains("ready"))
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioLightTests {
    @Test func clockwiseFromProcessingGridNorthAndWrapsAcrossNorth() throws {
        let center = CGPoint(x: 99, y: 60)
        func read(_ x: CGFloat, _ y: CGFloat) throws -> Double {
            try #require(LightBearing.degrees(at: CGPoint(x: center.x + x, y: center.y + y), center: center))
        }
        #expect(try read(0, -50) == 0)
        #expect(try read(50, 0) == 90)
        #expect(try read(0, 50) == 180)
        #expect(try read(-50, 0) == 270)
        #expect(try read(-1, -60) > 359)
        #expect(try read(1, -60) < 1)
        #expect(LightBearing.degrees(at: center, center: center) == nil)
        #expect(LightBearing.degrees(at: CGPoint(x: CGFloat.nan, y: 7), center: center) == nil)
        #expect(LightBearing.step(359, by: 1) == 0)
        #expect(LightBearing.step(0, by: -1) == 359)
    }

    @Test func preserveActualRequestedAndDisplayedQualityAndIsolateGenerations() {
        func item(_ generation: UInt64, _ layer: String = "relief") -> TerrainRenderStatusSpec {
            TerrainRenderStatusSpec(layerId: layer, generation: generation, requestId: "render-\(generation)",
                quality: .final, availableQuality: .preview, displayedQuality: .preview,
                stage: .executing, compatibleFallback: true, diagnostic: nil,
                completedWindows: 0, cpuNodes: 0, metalNodes: 0, cacheHits: 0, fallbackReasons: [])
        }
        let statuses = [item(1), item(3), item(2), item(8, "contours")]
        let latest = ReliefStatus.latest(in: statuses, layerID: "relief")
        #expect(latest?.requestId == "render-3")
        #expect(ReliefStatus.latest(in: statuses, layerID: "absent") == nil)
        let message = latest.map(ReliefStatus.description) ?? ""
        #expect(message.contains("Generation 3"))
        #expect(message.contains("Rendering final"))
        #expect(message.contains("previous Preview"))
    }
}

// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioTerrainProofTests {
    private let plate = TerrainProofUsage(width: 7200, height: 10800, dpi: 300, tileSide: 1024, tiles: 88,
                                          frames: 1, peakMemoryBytes: 20_000_000, diskBytes: 311_040_000, revision: 9,
                                          warnings: [])

    private func crop(_ scale: TerrainProofCrop.Scale, backing: Double = 2, size: CGSize = CGSize(width: 800, height: 600),
                      center: CGPoint = CGPoint(x: 3072, y: 4096), physical: Double? = 120) -> TerrainProofCrop? {
        TerrainProofCrop(usage: plate, scale: scale, center: center, viewport: size,
                         backing: backing, pointsPerInch: physical)
    }

    @Test func fitSamplesTheWholePageAndClickFindsASeam() throws {
        let fit = try #require(crop(.fit))
        #expect(fit.x == 0 && fit.y == 0 && fit.width == 7200 && fit.height == 10800)
        #expect(fit.outputWidth == 800 && fit.outputHeight == 1200)
        #expect(fit.size == CGSize(width: 400, height: 600))
        let position = fit.position(CGPoint(x: 200, y: 300))
        #expect(position == CGPoint(x: 3600, y: 5400))
        let retina = try #require(crop(.pixels))
        #expect(retina.x == 2272 && retina.y == 3496)
        #expect(retina.outputWidth == 1600 && retina.outputHeight == 1200)
        #expect(retina.width == retina.outputWidth && retina.height == retina.outputHeight)
        #expect(retina.pan(CGSize(width: 50, height: -75)) == CGPoint(x: 2972, y: 4246))
        let standard = try #require(crop(.pixels, backing: 1))
        #expect(standard.width == 800 && standard.height == 600 && standard.size == retina.size)
    }

    @Test func actualSizeUsesActiveDisplayAndClampsAtTrim() throws {
        let bottom = try #require(crop(.physical, center: CGPoint(x: 7200, y: 10800)))
        #expect(bottom.width == 2000 && bottom.height == 1500)
        #expect(bottom.x + bottom.width == 7200 && bottom.y + bottom.height == 10800)
        #expect(bottom.size == CGSize(width: 800, height: 600))
        #expect(bottom.outputWidth == 1600 && bottom.outputHeight == 1200)
        #expect(crop(.physical, physical: nil) == nil && crop(.physical, physical: .nan) == nil)
        #expect(crop(.fit, backing: .infinity) == nil && crop(.pixels, size: .zero) == nil)
    }

    @Test func resizingNeverStretchesFullResolutionOrExceedsTheCropLimit() throws {
        for size in [CGSize(width: 6000, height: 4000), CGSize(width: 240, height: 8000),
                     CGSize(width: 6048, height: 80), CGSize(width: 1536, height: 1068)] {
            for mode in TerrainProofCrop.Scale.allCases {
                let sample = try #require(crop(mode, size: size))
                #expect(sample.outputWidth <= 2048 && sample.outputHeight <= 2048)
                #expect(sample.outputWidth * sample.outputHeight <= 2_097_152)
                #expect(sample.outputWidth <= sample.width && sample.outputHeight <= sample.height)
                if mode == .pixels {
                    #expect(sample.outputWidth == sample.width && sample.outputHeight == sample.height)
                    let expected = CGSize(width: Double(sample.width) / 2, height: Double(sample.height) / 2)
                    #expect(sample.size == expected)
                }
            }
        }
    }

    @Test func noAutomaticWorkAndNoLateFailureAfterStopOrPageSwitch() async throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document)
        let page = try #require(model.addPage(.a4, landscape: true))
        let session = StudioProofSession(origin: .drawing, pageID: page.id, frame: nil,
                                         layoutAvailable: true, mapSize: .zero)
        session.printReview = true
        let proof = session.terrainProof
        #expect(!proof.open && proof.usage == nil)
        let revision = document.engine.revision()
        proof.prepare(pageID: page.id, engine: document.engine)
        proof.stop()
        let deadline = ContinuousClock.now + .seconds(5)
        while proof.stopping && ContinuousClock.now < deadline { await Task.yield() }
        #expect(proof.stopped && proof.usage == nil && proof.problem == nil)
        proof.prepare(pageID: UUID().uuidString, engine: document.engine)
        let timeout = ContinuousClock.now + .seconds(5)
        while proof.problem == nil && ContinuousClock.now < timeout { await Task.yield() }
        #expect(proof.problem != nil && proof.displayed == nil && proof.usage == nil)
        proof.prepare(pageID: page.id, engine: document.engine)
        session.choose(nil)
        await Task.yield()
        #expect(!proof.open && proof.problem == nil && proof.displayed == nil && proof.usage == nil)
        #expect(document.engine.revision() == revision)
    }
}

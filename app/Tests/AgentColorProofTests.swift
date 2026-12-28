// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreGraphics
import Foundation
import Testing

@MainActor struct AgentColorProofTests {
    @Test func transformsCompositedScreenColorsInLinearLight() throws {
        let source: [UInt8] = [255, 0, 0, 255, 213, 40, 40, 255, 24, 128, 32, 255, 255, 255, 255, 255]
        let space = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        let data = try #require(CGDataProvider(data: Data(source) as CFData))
        let alpha = CGImageAlphaInfo.premultipliedLast.rawValue
        let image = try #require(CGImage(width: 4, height: 1, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: 16,
            space: space, bitmapInfo: .init(rawValue: alpha), provider: data, decode: nil,
            shouldInterpolate: false, intent: .defaultIntent))
        let proof = AgentColorProof.simulate(image)
        #expect(proof.count == 5)
        for (mode, reference) in [(AgentColorProof.Mode.original, [255, 0, 0]),
                                   (.gray, [127, 127, 127]), (.protan, [109, 95, 0]),
                                   (.deutan, [163, 144, 0]), (.tritan, [255, 0, 15])] {
            let transformed = try #require(proof[mode])
            var bytes = [UInt8](repeating: 0, count: 16)
            try bytes.withUnsafeMutableBytes { buffer in
                let context = try #require(CGContext(data: buffer.baseAddress, width: 4, height: 1, bitsPerComponent: 8,
                    bytesPerRow: 16, space: space, bitmapInfo: alpha))
                context.draw(transformed, in: CGRect(x: 0, y: 0, width: 4, height: 1))
            }
            for component in 0..<3 {
                #expect(abs(Int(bytes[component]) - reference[component]) <= 2, "\(mode)")
                #expect(bytes[12 + component] >= 253)
            }
            if mode == .gray {
                // The original red and green trail strokes nearly coincide.
                #expect(abs(Int(bytes[4]) - Int(bytes[8])) <= 2)
                #expect(bytes[4] == bytes[5] && bytes[5] == bytes[6])
            }
        }
    }

    @Test func boundedPreviewPreservesMapAndHistory() async throws {
        let engine = Engine()
        let path = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../evals/skills/data/trails.geojson")
        _ = try engine.importVector(path: path.standardized.path, name: "Trails")
        let project = try engine.projectJson(), revision = engine.revision(), undo = engine.canUndo()
        let proof = try await AgentColorProof.render(engine: engine, width: 224, height: 300)
        #expect(proof.revision == revision && proof.images.count == 5)
        #expect(proof.images.values.allSatisfy { $0.width == 224 && $0.height == 300 })
        let unavailable = try? await AgentColorProof.render(engine: engine, width: 1025, height: 300)
        #expect(unavailable == nil)
        #expect(try engine.projectJson() == project && engine.revision() == revision && engine.canUndo() == undo)
    }
}

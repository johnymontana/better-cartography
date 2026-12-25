// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Metal
import Testing

@MainActor @Suite(.serialized)
struct LayoutProofTests {
    private func exportPNG(_ engine: Engine, to url: URL) async throws -> Data {
        let runner = PageExportRunner(engine: engine, documentName: "Proof", directory: nil, preflight: {})
        runner.choices.format = .png
        runner.choices.pages = "1"
        runner.choices.dpi = 72
        runner.run(to: url)
        for _ in 0..<1000 where runner.isRunning { try await Task.sleep(for: .milliseconds(10)) }
        try #require(!runner.isRunning)
        return try Data(contentsOf: url)
    }

    @Test func proofSurvivesReopenWithoutChangingEditsOrExports() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document)
        _ = try #require(model.addPage(.a4, landscape: false))
        try #require(model.addRectangle())
        let before = try document.engine.projectJson()
        let first = try await exportPNG(document.engine, to: root.appendingPathComponent("before.png"))
        let proof = document.proof
        defer { UserDefaults.standard.removeObject(forKey: "LayoutProof.v1." + document.engine.documentId()) }
        proof.change(\.enabled, to: true)
        proof.change(\.intent, to: "perceptual")
        proof.change(\.paper, to: true)
        #expect(proof.name != nil)
        #expect(proof.problem == nil)
        #expect(model.drawRequest?.proof?.count == 33 * 33 * 33 * 16)
        #expect(try document.engine.projectJson() == before)
        let second = try await exportPNG(document.engine, to: root.appendingPathComponent("after.png"))
        #expect(first == second)

        let url = root.appendingPathComponent("proof.bcarto")
        let type = "com.bettercartography.bcarto.project"
        document.fileType = type
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: url, ofType: type, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: url, ofType: type)
        #expect(reopened.proof.settings == proof.settings)
        #expect(reopened.proof.cube == proof.cube)
        reopened.proof.change(\.profile, to: "missing")
        #expect(reopened.proof.problem != nil)
        #expect(reopened.proof.cube == nil)
        #expect(reopened.proof.name == nil)
    }

    @Test func onlyProofedFramesCompositeThePaperAndChangingProofRedraws() throws {
        let doc = MapDocument()
        defer {
            UserDefaults.standard.removeObject(forKey: "LayoutProof.v1." + doc.engine.documentId())
            doc.close()
        }
        let model = LayoutWorkspaceModel(document: doc)
        _ = try #require(model.addPage(.a4, landscape: false))
        let device = try #require(MTLCreateSystemDefaultDevice())
        let queue = try #require(device.makeCommandQueue())
        let renderer = LayoutPageRenderer(engine: doc.engine, queue: queue)
        let spec = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: 320, height: 320, mipmapped: false)
        spec.usage = [.renderTarget, .shaderRead, .shaderWrite]
        spec.storageMode = .shared
        let texture = try #require(device.makeTexture(descriptor: spec))
        func pixels() throws -> Data {
            renderer.request = model.drawRequest
            let rendered = try renderer.renderArtwork(into: texture, viewSize: CGSize(width: 320, height: 320))
            try #require(rendered)
            let fence = try #require(queue.makeCommandBuffer())
            fence.commit()
            fence.waitUntilCompleted()
            try #require(fence.status == .completed)
            var data = Data(count: 320 * 320 * 4)
            data.withUnsafeMutableBytes { (p: UnsafeMutableRawBufferPointer) in
                if let base = p.baseAddress {
                    texture.getBytes(base, bytesPerRow: 320 * 4, from: MTLRegionMake2D(0, 0, 320, 320), mipmapLevel: 0)
                }
            }
            return data
        }
        let original = try pixels()
        let center = (160 * 320 + 160) * 4
        #expect(original[center + 3] == 0)
        doc.proof.change(\.enabled, to: true)
        let paper = try pixels()
        #expect(paper[center + 3] == 255)
        #expect(paper[3] == 0)
        doc.proof.change(\.enabled, to: false)
        #expect(try pixels() == original)
    }
}

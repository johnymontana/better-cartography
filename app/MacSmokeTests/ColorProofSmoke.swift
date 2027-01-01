// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CoreImage
import MetalKit
import SwiftUI
import XCTest
@testable import BetterCartography

extension Journey {
    /// Two human-prepared fixtures use the same rule colors, widths, label
    /// settings and linked key as the headless checks. Here the geometry is
    /// two fictional trails in a disposable copy of the bundled relief.
    func colorProof() async throws {
        let document = try await BundledSampleLoader.makeDocument()
        defer { document.close() }
        let engine = document.engine
        for layer in document.state.layers where layer.kind == "vector" {
            try engine.removeLayer(id: layer.id)
        }
        let trails = try engine.importVector(path: skillTasks.appending(path: "data/trails.geojson").path, name: "Trails")
        let page = try JSONValue.parse(engine.pageAdd(specJson: #"{"name":"Proof","size_pt":[612,792]}"#))
        let pageID = try XCTUnwrap(page["id"]?.stringValue)
        let frame = try JSONValue.parse(engine.artAddFrame(pageId: pageID,
            specJson: #"{"name":"Main","at_pt":[36,180],"size_pt":[240,320],"scale_denominator":750000}"#))
        let frameID = try XCTUnwrap(frame["node"]?["id"]?.stringValue)
        // Legend samples are twice the label size. A 16 pt sample hid the
        // second dash of South's 10 pt stroke / 8 pt gap. Show both strokes.
        let legend = try JSONValue.parse(engine.pageLegendAdd(pageId: pageID,
            specJson: #"{"name":"Key","frame":"\#(frameID)","entries_policy":"all_rules","at_pt":[12,10],"heading":"Key","font":{"family":"Helvetica","size_pt":14}}"#))
        let keyID = try XCTUnwrap(legend["node"]?["id"]?.stringValue)
        var images = [CGImage](), keys = [CGImage]()
        for task in ["sk1111a-grayscale", "sk1111b-revised"] {
            let url = skillTasks.appending(path: task + ".yaml")
            let setup = try JSONValue.parse(String(contentsOf: url, encoding: .utf8))
            let style = try XCTUnwrap(setup["turns"]?.arrayValue?.first?["arguments"]?["style"])
            let rules = style.jsonText.replacingOccurrences(of: "NAME = 'Canada'", with: "name = 'North'")
                .replacingOccurrences(of: "NAME = 'Mexico'", with: "name = 'South'")
            _ = try engine.setStyle(layerId: trails.id, json: rules)
            document.state.refresh(from: engine)
            let before = try engine.projectJson(), revision = engine.revision(), undo = engine.canUndo()
            let rows = try await colorConversation(task, document: document, aliases: ["Countries": trails.id],
                                                   artwork: ["Key": keyID])
            XCTAssertTrue(rows.contains { $0.kind == .skill && $0.skillID == "color-accessibility" })
            let linked = try JSONValue.parse(engine.pageLegendGet(artId: keyID))
            let entries = try XCTUnwrap(linked["entries"]?.arrayValue)
            XCTAssertEqual(entries.compactMap { $0["label"]?.stringValue }, ["North", "South"])
            XCTAssertTrue(entries.allSatisfy { $0["sample_kind"] == .string("line") && $0["id"]?["layer_id"] == .string(trails.id) })
            XCTAssertEqual(linked["overflow"], .array([]))
            let proof = try await AgentColorProof.render(engine: engine, width: 224, height: 300)
            let key = try renderedKey(document, pageID: pageID)
            let gray = try XCTUnwrap(key[.gray])
            for entry in entries {
                let dashed = task == "sk1111b-revised" && entry["label"] == .string("South")
                try checkGrayStroke(gray, entry: entry, dashed: dashed)
            }
            for mode in AgentColorProof.Mode.allCases {
                let image = try XCTUnwrap(proof.images[mode])
                let sample = try XCTUnwrap(key[mode])
                if mode == .original || mode == .gray {
                    images.append(image)
                    keys.append(sample)
                } else {
                    try write(NSBitmapImageRep(cgImage: image), task + "-" + mode.rawValue)
                }
            }
            XCTAssertEqual(try engine.projectJson(), before)
            XCTAssertEqual(engine.revision(), revision)
            XCTAssertEqual(engine.canUndo(), undo)
        }
        try await captureColorReview("color-accessibility") {
            VStack(alignment: .leading, spacing: 12) {
                Text("Assistant · Will this still work in black and white?").font(.title2.bold())
                Text("Fictional trails · Tetons relief · 224 × 300 px · local screen proofs at 72 dpi")
                HStack(alignment: .top, spacing: 10) {
                    ForEach(images.indices, id: \.self) { index in
                        VStack(alignment: .leading, spacing: 6) {
                            Text((index < 2 ? "Original" : "Revised") + (index.isMultiple(of: 2) ? " · sRGB" : " · Grayscale")).bold()
                            Image(decorative: images[index], scale: 1)
                            Image(decorative: keys[index], scale: 1)
                        }
                    }
                }
                Text("Left · Two solid 2 pt lines and pale text.   Right · Same hues, wider dashed South line and dark text with white halos.")
                Text("Grayscale uses linear sRGB luminance. Separate protan, deutan and tritan estimates use Machado et al. (2009).")
                    .font(.caption)
            }.padding(18)
        }
    }

    /// Check the actual grayscale pixels at 72 dpi. A line entry alone
    /// cannot tell us whether the gap survived at the displayed size.
    private func checkGrayStroke(_ image: CGImage, entry: JSONValue, dashed: Bool) throws {
        let box = try XCTUnwrap(entry["sample_box_pt"]?.arrayValue?.compactMap(\.doubleValue))
        guard box.count == 4, box[2] - box[0] >= 28 else {
            return XCTFail("The linked legend must show two strokes and the intervening gap")
        }
        // Box coordinates are local to the legend at (12, 10), y down.
        let y = floor(10 + (box[1] + box[3]) / 2)
        let srgb = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
        let pixel = try XCTUnwrap(CGContext(data: nil, width: 1, height: 1, bitsPerComponent: 8,
            bytesPerRow: 4, space: srgb, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        pixel.setBlendMode(.copy)
        for offset in [5.0, 14.0, 23.0] {
            let x = floor(12 + box[0] + offset)
            let crop = try XCTUnwrap(image.cropping(to: CGRect(x: x, y: y, width: 1, height: 1)))
            pixel.draw(crop, in: CGRect(x: 0, y: 0, width: 1, height: 1))
            let intensity = try XCTUnwrap(pixel.data).assumingMemoryBound(to: UInt8.self)[0]
            if dashed && offset == 14 {
                XCTAssertGreaterThan(intensity, 230, "Expected paper between the two dashes")
            } else {
                XCTAssertLessThan(intensity, 200, "A stroke is missing from the grayscale legend")
            }
        }
    }

    /// Read the linked samples from the actual Layout display list. The
    /// frame sits below the crop. The paper under Layout's transparency is white.
    private func renderedKey(_ document: MapDocument, pageID: String) throws -> [AgentColorProof.Mode: CGImage] {
        let queue = try XCTUnwrap(CanvasGPU.queue)
        let width = 224, height = 90
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: width,
                                                                   height: height, mipmapped: false)
        descriptor.usage = [.renderTarget, .shaderRead]
        let texture = try XCTUnwrap(queue.device.makeTexture(descriptor: descriptor))
        try document.engine.renderPageIntoTexture(
            pageId: pageID, device: LayoutPageRenderer.handle(queue.device), queue: LayoutPageRenderer.handle(queue),
            texture: LayoutPageRenderer.handle(texture), width: UInt32(width), height: UInt32(height),
            zoom: 1, offsetX: 0, offsetY: 0)
        let fence = try XCTUnwrap(queue.makeCommandBuffer())
        fence.commit()
        fence.waitUntilCompleted()
        XCTAssertEqual(fence.status, .completed)
        let srgb = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
        let crop = try XCTUnwrap(CIImage(mtlTexture: texture, options: [.colorSpace: srgb]))
        let paper = crop.oriented(.downMirrored).composited(over: CIImage(color: .white))
        let key = try XCTUnwrap(CIContext(mtlDevice: queue.device).createCGImage(paper, from: crop.extent,
                                                                              format: .RGBA8, colorSpace: srgb))
        return AgentColorProof.simulate(key)
    }
}

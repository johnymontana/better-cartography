// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioRaster() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSDocumentController.shared.documents.isEmpty else { throw StudioSample.Failure.requiresIsolatedHost }
        let root = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let screenshots = URL(fileURLWithPath: root)
        let output = try fixtureDirectory(in: screenshots)
        let source = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let copy = output.appending(path: "Elevation.tif")
        try FileManager.default.copyItem(at: source, to: copy)
        let doc = MapDocument()
        defer { doc.close() }
        let history = try XCTUnwrap(doc.undoManager)
        history.groupsByEvent = false
        defer { history.groupsByEvent = true }
        func group(_ edit: () throws -> Void) rethrows {
            history.beginUndoGrouping()
            defer { history.endUndoGrouping() }
            try edit()
        }
        group { doc.importFile(at: copy) }
        let id = try XCTUnwrap(doc.state.layers.first?.id)
        doc.state.selectedLayerIDs = [id]
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.setFrame(.init(origin: window.frame.origin, size: .init(width: 1320, height: 910)), display: true)
        window.makeKeyAndOrderFront(nil)
        host.showInspector(tab: .style)
        func settle() async throws {
            window.contentView?.layoutSubtreeIfNeeded()
            window.displayIfNeeded()
            try await Task.sleep(for: .milliseconds(550))
        }
        func capture(_ state: String) async throws {
            // The Metal drawable may trail the inspector while a new
            // scene builds. Sample only the center of this test window,
            // away from panels, overlays and any NoData boundary.
            let visible = state == "raster" || state == "raster-restored"
            let deadline = ContinuousClock.now.advanced(by: .seconds(25))
            var png = Data()
            while true {
                try await settle()
                let image = try await StudioWindowCapture.capture(window)
                png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
                let color = try XCTUnwrap(image.colorAt(x: image.pixelsWide / 2, y: image.pixelsHigh / 2)?
                    .usingColorSpace(.sRGB))
                if (color.saturationComponent > 0.25) == visible { break }
                if ContinuousClock.now >= deadline {
                    XCTFail("Unexpected pixel coverage for \(state) at canvas center: \(color)")
                    break
                }
            }
            try png.write(to: screenshots.appending(path: "studio-\(state).png"), options: .withoutOverwriting)
        }
        group { host.canvas?.zoomToFit(nil) }
        try await settle()
        let engine = doc.engine
        let original = try engine.rasterStyle(layerId: id)
        var edited = original
        edited.bands = .singleBand(band: 1, ramp: .named(name: "viridis"), min: nil, max: nil, interpolate: false)
        edited.nodataTransparent.toggle()
        let prepared = try engine.prepareRasterStyle(layerId: id, style: edited)
        group {
            XCTAssertTrue(doc.performEngineEdit("Change Raster Style") { try $0.applyPreparedRasterStyle(layerId: id, prepared: prepared) })
        }
        func render() async throws -> Data {
            try await Task.detached(priority: .medium) {
                try engine.renderPng(width: 320, height: 240)
            }.value
        }
        let before = try await render()
        let target = EffectsTarget.layer(id)
        let revision = engine.revision()
        let glow = ##"{"op":"add","spec":{"kind":"inner_glow","size_pt":10,"color":"#ffffff","choke":0.25,"opacity":1,"blend":"normal"}}"##
        group {
            XCTAssertTrue(doc.performScopedEngineEdit("Change Effects") { engine, admission in
                try target.apply(glow, engine: engine, revision: revision, admission: admission)
            })
        }
        XCTAssertEqual(try target.read(engine).effects.filter(\.enabled).count, 1)
        let map = try await render()
        XCTAssertFalse(before == map)
        let path = output.appending(path: "effect.png")
        try await Task.detached(priority: .medium) {
            let job = try engine.prepareRasterExport(options: .init(format: .png,
                size: .pixels(width: 320, height: 240, dpi: 72), bits: 8,
                background: .init(r: 255, g: 255, b: 255, a: 255), worldFile: false, extent: nil))
            _ = try job.run(path: path.path, listener: nil)
        }.value
        func pixels(_ data: Data) throws -> Data {
            let rep = try XCTUnwrap(NSBitmapImageRep(data: data))
            let image = try XCTUnwrap(rep.cgImage)
            XCTAssertEqual(image.width, 320)
            XCTAssertEqual(image.height, 240)
            let context = try XCTUnwrap(CGContext(data: nil, width: 320, height: 240, bitsPerComponent: 8,
                bytesPerRow: 1280, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            context.draw(image, in: CGRect(x: 0, y: 0, width: 320, height: 240))
            return Data(bytes: try XCTUnwrap(context.data), count: 1280 * 240)
        }
        XCTAssertTrue(try pixels(map) == pixels(Data(contentsOf: path)))
        try await capture("raster")
        let scale = doc.state.scaleDenominator
        XCTAssertGreaterThan(scale, 1)
        group {
            XCTAssertTrue(doc.performEngineEdit("Change Scale Range") {
                try $0.setLayerScaleRange(id: id, minScale: nil, maxScale: scale * 1.05)
            })
        }
        group { host.canvas?.zoomOut(nil) }
        try await capture("raster-range")
        XCTAssertNotNil(doc.state.hiddenByScale[id])
        history.undo()
        try await settle()
        XCTAssertNil(doc.state.hiddenByScale[id])
        history.undo()
        XCTAssertNil(doc.state.layers.first?.maxScale)
        history.undo()
        XCTAssertTrue(try target.read(engine).effects.isEmpty)
        let reverted = try await render()
        XCTAssertTrue(reverted == before)
        history.undo()
        XCTAssertEqual(try engine.rasterStyle(layerId: id), original)
        let moved = output.appending(path: "Temporarily offline.tif")
        try FileManager.default.moveItem(at: copy, to: moved)
        defer { try? FileManager.default.moveItem(at: moved, to: copy) }
        let beforeRetry = engine.revision()
        func waitForRead(failed: Bool) async throws {
            let timeout = ContinuousClock.now.advanced(by: .seconds(50))
            repeat {
                try await settle()
                guard ContinuousClock.now < timeout else {
                    XCTFail("Expected raster read failure \(failed), saw \(doc.state.renderWarnings)")
                    return
                }
            } while !doc.state.renderWarnings.isEmpty != failed
        }
        try doc.recheckRaster(id)
        try await waitForRead(failed: true)
        XCTAssertThrowsError(try engine.layerRasterInspection(layerId: id))
        try await capture("raster-offline")
        try FileManager.default.moveItem(at: moved, to: copy)
        try doc.recheckRaster(id)
        try await waitForRead(failed: false)
        try await capture("raster-restored")
        XCTAssertEqual(engine.revision(), beforeRetry)
        XCTAssertEqual(try engine.rasterStyle(layerId: id), original)
    }
}

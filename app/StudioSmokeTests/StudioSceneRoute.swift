// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Metal
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Cascade Creek crosses the sample canyon. Keep its USGS geometry and
    /// use high-contrast test ink only in the protected sample's private copy.
    @MainActor
    func checkSceneRoute(_ sample: StudioSample, scene: String, view: String) async throws {
        try setLandmarkStudyCrop(sample.document, scene: scene, view: view)
        let doc = sample.document, engine = doc.engine, host = sample.controller
        let owner = engine.documentLifecycleControl()
        let undo = try XCTUnwrap(doc.undoManager)
        @MainActor func step<T>(_ body: () -> T) -> T {
            let previous = undo.groupsByEvent
            undo.groupsByEvent = false
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping(); undo.groupsByEvent = previous }
            return body()
        }
        @MainActor func edit(_ action: (Engine) throws -> Bool) -> Bool {
            step {
                doc.performScopedEngineEdit("Prepare Cascade Creek", expectedHistory: owner,
                    onError: { XCTFail(String(describing: $0)) }) { e, _ in try action(e) }
            }
        }
        let catalog = try engine.sceneFeatures(sceneId: scene)
        let layer = try XCTUnwrap(catalog.candidates.first { $0.name == "Rivers" })
        // An earlier opt-in exchange test may already have bound this line.
        for feature in catalog.features where feature.layerId == layer.layerId && feature.key == "01598653" {
            XCTAssertTrue(edit { try $0.editSceneFeature(sceneId: scene, edit: .remove(featureId: feature.featureId),
                                                        expectedRevision: $0.revision()) })
        }
        let style = ##"{"rules":[{"name":"Canyon route","symbol":{"layers":[{"type":"stroke","width":1.6,"color":"#bc331f"}]}}]}"##
        XCTAssertTrue(edit { try $0.setStyle(layerId: layer.layerId, json: style) })
        let route = SceneFeatureAction.add(layerId: layer.layerId, keyColumn: "name", key: "Cascade Creek", height: .ground)
        XCTAssertTrue(edit { try $0.editSceneFeature(sceneId: scene, edit: route, expectedRevision: $0.revision()) })
        let features = try engine.sceneFeatures(sceneId: scene).features
        let creek = try XCTUnwrap(features.first { $0.key == "Cascade Creek" && $0.role == "Route" })
        sample.window.makeKeyAndOrderFront(nil)
        try await sample.resize(1320, 854)
        host.layoutPreferenceChanged(enabled: true)
        host.showLayout()
        XCTAssertTrue(host.isLayoutVisible && host.switchStudio(to: .drawing))
        let layout = try XCTUnwrap(host.layoutWorkspace?.model)
        _ = try XCTUnwrap(step { layout.addPage(.a4, landscape: true) })
        let placement = TerrainPlacement(origin: try XCTUnwrap(layout.gestureOrigin()), scene: scene, view: view, map: nil)
        let box = CGRect(x: 42, y: 64, width: 758, height: 465)
        let id = try XCTUnwrap(step { layout.addTerrainFrame(placement, rect: box) })
        let initial = try engine.artTerrainFrameGet(artId: id)
        let camera = SceneCamera(targetEM: 517940, targetNM: 4845780, targetHM: 2420, headingDeg: 180,
                                 depressionDeg: 50, widthM: 8200, pivotM: 2420, exaggeration: 1.5)
        XCTAssertTrue(step { layout.setTerrainFrame(initial, camera: camera, action: "Look across the canyon") })
        let revision = engine.revision()
        layout.fitPage()
        layout.guidesVisible = false
        if host.overlay != nil { host.dismissOverlay() }
        let key = try XCTUnwrap(layout.terrainKey)
        for _ in 0..<300 where layout.pageTerrain.ready != key { try await sample.settle() }
        XCTAssertEqual(layout.pageTerrain.ready, key)
        XCTAssertEqual(layout.pageTerrain.warnings, [])
        try await sample.settle()
        try await sample.capture("cased-route")
        host.reviewTerrainRoutes(nil)
        let review = try XCTUnwrap(layout.terrainReview, layout.errorMessage ?? "Missing route sheet")
        for _ in 0..<25 where sample.window.attachedSheet == nil { try await sample.settle() }
        let sheet = try XCTUnwrap(sample.window.attachedSheet)
        review.require(creek, selected: true)
        XCTAssertEqual(review.required, [creek.featureId])
        let cancelled = try XCTUnwrap(review.compare(in: layout))
        review.stop()
        await cancelled.value
        XCTAssertNil(review.routeReport)
        let running = try XCTUnwrap(review.compare(in: layout))
        await running.value
        let report = try XCTUnwrap(review.routeReport, review.message ?? "Review did not complete.")
        let summary = try XCTUnwrap(report.routes.first)
        XCTAssertEqual(summary.featureId, creek.featureId)
        XCTAssertGreaterThan(summary.visibleM, 0)
        XCTAssertGreaterThan(summary.hiddenM, 0)
        XCTAssertTrue(summary.requiredGap)
        XCTAssertGreaterThan(summary.runCount, 1)
        XCTAssertEqual(Int(summary.runCount), summary.runs.count)
        XCTAssertEqual(summary.visibleM + summary.hiddenM + summary.unknownM + summary.clippedM,
                       summary.totalM, accuracy: 0.001)
        XCTAssertNotNil(summary.longestGap)
        XCTAssertFalse(review.canApply)
        for (a, b) in zip(summary.runs, summary.runs.dropFirst()) {
            XCTAssertLessThanOrEqual(a.endM, b.startM + 0.001)
        }
        let longest = try XCTUnwrap(summary.runs.max { $0.endM - $0.startM < $1.endM - $1.startM })
        let point = CGPoint(x: box.minX + longest.midXPt, y: box.minY + longest.midYPt)
        let pixels = try routeInk(layout: layout, at: point)
        XCTAssertGreaterThan(pixels.ink, 4)
        XCTAssertGreaterThan(pixels.casing, 4)
        try await Task.sleep(for: .milliseconds(600))
        let image = try await StudioWindowCapture.capture(sheet)
        let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
        try png.write(to: sample.output.appending(path: "studio-route-gap.png"), options: .withoutOverwriting)
        let data: [String: Any] = [
            "inkPixels": pixels.ink, "casingPixels": pixels.casing, "spacingM": report.spacingM,
            "method": report.measurementMethod, "runs": Int(summary.runCount), "totalM": summary.totalM,
            "visibleM": summary.visibleM, "hiddenM": summary.hiddenM, "unknownM": summary.unknownM,
            "clippedM": summary.clippedM, "requiredGap": summary.requiredGap
        ]
        try JSONSerialization.data(withJSONObject: data, options: [.sortedKeys]).write(
            to: sample.output.appending(path: "route-review.json"), options: .withoutOverwriting)
        layout.terrainReview = nil
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(try engine.sceneFeatures(sceneId: scene).features, features)
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: id).pose?.camera, camera)
    }

    /// Read a crop from the real Metal page renderer, avoiding selection
    /// chrome. At 3 px/pt the casing has fully covered pixels on both sides.
    @MainActor
    private func routeInk(layout: LayoutWorkspaceModel, at point: CGPoint) throws -> (ink: Int, casing: Int) {
        let page = try XCTUnwrap(layout.selectedPage)
        let size = CGSize(width: ceil(page.width), height: ceil(page.height))
        let board = LayoutPasteboard(zoom: 1)
        let location = try XCTUnwrap(board.geometry(page, in: size)).viewPoint(point)
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice())
        let queue = try XCTUnwrap(device.makeCommandQueue())
        let renderer = LayoutPageRenderer(engine: layout.document.engine, queue: queue)
        renderer.request = LayoutPageDrawRequest(page: page, pasteboard: board,
            generation: layout.document.state.pageGeneration, mapGeneration: layout.document.state.refreshGeneration,
            terrainGeneration: layout.pageTerrain.generation)
        let spec = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm,
            width: Int(size.width) * 3, height: Int(size.height) * 3, mipmapped: false)
        spec.storageMode = .shared
        spec.usage = [.renderTarget, .shaderRead]
        let texture = try XCTUnwrap(device.makeTexture(descriptor: spec))
        XCTAssertTrue(try renderer.renderArtwork(into: texture, viewSize: size))
        let fence = try XCTUnwrap(queue.makeCommandBuffer())
        fence.commit()
        fence.waitUntilCompleted()
        XCTAssertEqual(fence.status, .completed)
        let x = Int(location.x * 3), y = Int(location.y * 3)
        guard x >= 36, x + 36 <= texture.width, y >= 36, y + 36 <= texture.height else {
            throw EngineError.Failed(message: "The run midpoint was outside the sample frame.")
        }
        let region = MTLRegionMake2D(x - 36, y - 36, 72, 72)
        var pixels = [UInt32](repeating: 0, count: 72 * 72)
        pixels.withUnsafeMutableBytes { buffer in
            if let address = buffer.baseAddress {
                texture.getBytes(address, bytesPerRow: 72 * 4, from: region, mipmapLevel: 0)
            }
        }
        return (pixels.filter { $0 == 0xffbc331f }.count, pixels.filter { $0 == 0xfffffaed }.count)
    }
}

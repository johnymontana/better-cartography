// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Metal
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Read the actual page renderer, without selection handles or inspector
    /// chrome. Plain placeholder rectangles cannot pass the colour check.
    @MainActor
    private func terrainPixels(_ layout: LayoutWorkspaceModel, _ centers: [CGPoint]) throws -> [Data] {
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice())
        let queue = try XCTUnwrap(device.makeCommandQueue())
        let renderer = LayoutPageRenderer(engine: layout.document.engine, queue: queue)
        renderer.request = layout.drawRequest
        let size = CGSize(width: 1320, height: 854)
        let scale: CGFloat = 2
        let geometry = try XCTUnwrap(layout.pasteboard.geometry(try XCTUnwrap(layout.selectedPage), in: size))
        let spec = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm,
            width: Int(size.width * scale), height: Int(size.height * scale), mipmapped: false)
        spec.storageMode = .shared
        spec.usage = [.renderTarget, .shaderRead]
        let texture = try XCTUnwrap(device.makeTexture(descriptor: spec))
        XCTAssertTrue(try renderer.renderArtwork(into: texture, viewSize: size))
        let fence = try XCTUnwrap(queue.makeCommandBuffer())
        fence.commit()
        fence.waitUntilCompleted()
        XCTAssertEqual(fence.status, .completed)
        return centers.map { center in
            let point = geometry.viewPoint(center)
            let rect = MTLRegionMake2D(Int(point.x * scale) - 72, Int(point.y * scale) - 40, 144, 80)
            var pixels = [UInt32](repeating: 0, count: 144 * 80)
            pixels.withUnsafeMutableBytes { buffer in
                if let address = buffer.baseAddress {
                    texture.getBytes(address, bytesPerRow: 144 * 4, from: rect, mipmapLevel: 0)
                }
            }
            XCTAssertGreaterThan(Set(pixels.filter { $0 >> 24 > 0 }).count, 128)
            return pixels.withUnsafeBytes { Data($0) }
        }
    }

    @MainActor
    func checkSceneFrame(_ sample: StudioSample, scene: String, view: String) async throws {
        let document = sample.document, host = sample.controller
        let engine = document.engine
        sample.window.makeKeyAndOrderFront(nil)
        try await sample.resize(1320, 854)
        host.layoutPreferenceChanged(enabled: true)
        host.showLayout()
        XCTAssertTrue(host.isLayoutVisible)
        XCTAssertTrue(host.switchStudio(to: .drawing))
        let layout = try XCTUnwrap(host.layoutWorkspace?.model)
        let undo = try XCTUnwrap(document.undoManager)
        @MainActor func step<T>(_ manager: UndoManager, _ body: () -> T) -> T {
            let previous = manager.groupsByEvent
            manager.groupsByEvent = false
            manager.beginUndoGrouping()
            defer { manager.endUndoGrouping(); manager.groupsByEvent = previous }
            return body()
        }
        let page = try XCTUnwrap(step(undo) { layout.addPage(.a4, landscape: true) })
        layout.snapping = false
        layout.fitPage()
        try await sample.settle()

        @MainActor func settle(_ model: LayoutWorkspaceModel, after: Int? = nil) async throws {
            let expected = try XCTUnwrap(model.terrainKey)
            for _ in 0..<300 {
                if model.pageTerrain.ready == expected, after.map({ model.pageTerrain.generation > $0 }) ?? true { break }
                if !model.pageTerrain.warnings.isEmpty { break }
                try await sample.settle()
            }
            XCTAssertEqual(model.pageTerrain.warnings, [])
            XCTAssertEqual(model.pageTerrain.ready, expected)
            if let after { XCTAssertGreaterThan(model.pageTerrain.generation, after) }
            try await sample.settle()
        }
        @MainActor func insert(y: Double) async throws -> String {
            host.insertTerrainFrame(nil)
            let picker = try XCTUnwrap(layout.terrainPicker, layout.errorMessage ?? "Expected a frame picker")
            for _ in 0..<20 where sample.window.attachedSheet == nil { try await sample.settle() }
            XCTAssertNotNil(sample.window.attachedSheet)
            picker.select(scene, engine: engine)
            picker.view = view
            layout.acceptTerrainChoice(picker, draw: true)
            for _ in 0..<20 where sample.window.attachedSheet != nil { try await sample.settle() }
            XCTAssertNil(sample.window.attachedSheet)
            XCTAssertNotNil(layout.terrainPlacement, picker.error ?? "Expected drawing mode")
            let geometry = try XCTUnwrap(layout.pageGeometry)
            layout.canvasMouseDown(at: geometry.viewPoint(CGPoint(x: 106, y: y)), shift: false)
            layout.canvasMouseDragged(to: geometry.viewPoint(CGPoint(x: 736, y: y + 225)), shift: false)
            step(undo) { layout.canvasMouseUp() }
            let id = try XCTUnwrap(layout.selectedTerrainItem?.id, layout.errorMessage ?? "Expected terrain artwork")
            XCTAssertEqual(try engine.artTerrainFrameGet(artId: id).viewId, view)
            return id
        }
        let first = try await insert(y: 53)
        let second = try await insert(y: 318)
        XCTAssertNotEqual(first, second)
        try await settle(layout)
        let centers = [CGPoint(x: 421, y: 165), CGPoint(x: 421, y: 430)]
        let baseline = try terrainPixels(layout, centers)
        try await sample.capture("terrain-frames")

        let geometry = try XCTUnwrap(layout.pageGeometry)
        let start = geometry.viewPoint(centers[1])
        let end = geometry.viewPoint(CGPoint(x: 500, y: 419))
        let initial = try engine.artTerrainFrameGet(artId: second)
        XCTAssertTrue(layout.canvasReturn())
        let generation = layout.pageTerrain.generation
        layout.canvasMouseDown(at: start, shift: false)
        layout.canvasMouseDragged(to: geometry.viewPoint(CGPoint(x: 470, y: 420)), shift: false)
        layout.canvasMouseDragged(to: end, shift: false)
        try await settle(layout, after: generation)
        let preview = try terrainPixels(layout, centers)
        XCTAssertEqual(preview[0], baseline[0])
        XCTAssertNotEqual(preview[1], baseline[1])
        layout.canvasMouseDragged(to: geometry.viewPoint(CGPoint(x: 560, y: 450)), shift: false)
        XCTAssertTrue(layout.canvasEscape())
        XCTAssertNotNil(layout.activeFrameContents)
        XCTAssertNil(layout.activeFrameContents?.gesture)
        XCTAssertTrue(layout.canvasEscape())
        XCTAssertNil(layout.activeFrameContents)
        try await sample.settle()
        XCTAssertEqual(try terrainPixels(layout, centers), baseline)
        XCTAssertEqual(engine.revision(), initial.revision)

        XCTAssertTrue(layout.canvasDoubleClick(at: start))
        layout.canvasMouseDown(at: start, shift: false)
        layout.canvasMouseDragged(to: geometry.viewPoint(CGPoint(x: 455, y: 427)), shift: false)
        layout.canvasMouseDragged(to: end, shift: false)
        step(undo) { layout.canvasMouseUp() }
        let local = try engine.artTerrainFrameGet(artId: second)
        XCTAssertTrue(local.localCamera, layout.errorMessage ?? "Expected a local camera")
        XCTAssertNotEqual(initial.pose, local.pose)
        XCTAssertEqual(initial.pose, try engine.artTerrainFrameGet(artId: first).pose)
        try await settle(layout)
        try await sample.capture("terrain-contents")
        XCTAssertTrue(layout.canvasEscape())
        undo.undo()
        XCTAssertFalse(try engine.artTerrainFrameGet(artId: second).localCamera)
        undo.redo()
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: second).pose, local.pose)
        var shared = try XCTUnwrap(initial.pose)
        shared.camera.headingDeg = 245
        XCTAssertTrue(step(undo) {
            document.performScopedEngineEdit("Change shared camera", onError: { XCTFail(String(describing: $0)) }) { e, _ in
                try e.editSceneView(sceneId: scene, edit: .update(viewId: view, pose: shared),
                                    expectedRevision: e.revision()) != nil
            }
        })
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: first).pose, shared)
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: second).pose, local.pose)
        let angle = Double.pi / 60
        XCTAssertTrue(step(undo) {
            layout.setFrameBox(second, .init(origin: [126, 300], size: [600, 230],
                linear: [cos(angle), sin(angle), -sin(angle), cos(angle)]), actionName: "Turn Terrain Frame")
        })
        try await settle(layout)
        _ = try terrainPixels(layout, centers)
        try await sample.capture("terrain-rotated")

        let output = sample.output.appending(path: "Tetons Frames.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: output, ofType: "com.bettercartography.bcarto.project", for: .saveToOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let (opened, existing) = try await NSDocumentController.shared.openDocument(withContentsOf: output, display: true)
        let copy = try XCTUnwrap(opened as? MapDocument)
        defer { copy.close() }
        XCTAssertFalse(existing)
        let window = try XCTUnwrap(copy.windowControllers.first as? MapWindowController)
        window.layoutPreferenceChanged(enabled: true)
        window.showLayout()
        let reopened = try XCTUnwrap(window.layoutWorkspace?.model)
        reopened.select(page.id)
        reopened.selectItems([second])
        try await settle(reopened)
        let beforeReset = try copy.engine.artTerrainFrameGet(artId: second)
        XCTAssertEqual(beforeReset.width, 600)
        XCTAssertEqual(beforeReset.pose, local.pose)
        let manager = try XCTUnwrap(copy.undoManager)
        step(manager) { reopened.resetTerrainFrame(beforeReset) }
        XCTAssertEqual(try copy.engine.artTerrainFrameGet(artId: second).pose, shared)
        manager.undo()
        XCTAssertEqual(try copy.engine.artTerrainFrameGet(artId: second).pose, local.pose)
        XCTAssertEqual(try copy.engine.artTerrainFrameGet(artId: first).pose, shared)
        try await settle(reopened)
        _ = try terrainPixels(reopened, centers)
    }
}

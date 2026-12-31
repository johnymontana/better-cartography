// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// The bundled Tetons map is a protected template. Edit its private
    /// untitled copy, then open the independently keyed Save To package.
    @MainActor
    func testStudioTerrainScenes() async throws {
        let sample = try await StudioSample.open()
        let document = sample.document
        defer { document.close() }
        try await sample.resize(1100, 720)

        func showScenes(_ host: MapWindowController) throws -> StudioSceneModel {
            host.layoutPreferenceChanged(enabled: false)
            let menu = try XCTUnwrap(NSApp.mainMenu?.item(withTitle: "View")?.submenu)
            menu.update()
            let item = try XCTUnwrap(menu.item(withTitle: "3D Scenes"))
            let action = try XCTUnwrap(item.action)
            if NSApp.isActive {
                XCTAssertTrue(item.isEnabled)
                XCTAssertTrue(NSApp.sendAction(action, to: item.target, from: item))
            } else {
                // A long sample load can outlast the host's foreground time.
                // Target only this test window without reclaiming focus.
                XCTAssertTrue(host.validateMenuItem(item))
                XCTAssertTrue(NSApp.sendAction(action, to: host, from: item))
            }
            XCTAssertTrue(host.isSceneVisible && !host.isLayoutAvailable)
            XCTAssertEqual(host.studio.mode, .workbench)
            XCTAssertFalse(host.hasMapCommandTarget || host.canExportMapOrPages)
            return try XCTUnwrap(host.sceneModel)
        }

        let model = try showScenes(sample.controller)
        XCTAssertTrue(model.scenes.isEmpty)
        XCTAssertEqual(document.engine.pageList(), "[]")
        try await sample.settle()
        model.begin(name: "Tetons · East face")
        let draft = try XCTUnwrap(model.editor)
        let relief = try XCTUnwrap(draft.source)
        XCTAssertEqual(relief.name, "Relief")
        XCTAssertFalse(relief.usesLinkedFiles)
        for _ in 0..<30 where sample.window.attachedSheet == nil { try await sample.settle() }
        let sheet = try XCTUnwrap(sample.window.attachedSheet)
        try await Task.sleep(for: .milliseconds(550))
        let image = try await StudioWindowCapture.capture(sheet)
        let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
        try png.write(to: sample.output.appending(path: "studio-scene-create.png"), options: .withoutOverwriting)

        let undo = try XCTUnwrap(document.undoManager)
        @MainActor func step<T>(_ body: () -> T) -> T {
            let previous = undo.groupsByEvent
            undo.groupsByEvent = false
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping(); undo.groupsByEvent = previous }
            return body()
        }
        step { model.commit(draft) }
        let created = try XCTUnwrap(model.selected, draft.error ?? "Expected a 3D scene")
        XCTAssertEqual(created.layerId, relief.layerId)
        XCTAssertEqual(created.name, "Tetons · East face")
        XCTAssertEqual(created.crop.minX, relief.extent.minX)
        XCTAssertEqual(created.styleScaleDenominator, relief.styleScaleDenominator)
        for _ in 0..<30 where sample.window.attachedSheet != nil { try await sample.settle() }
        XCTAssertNil(sample.window.attachedSheet)
        try await sample.settle()
        try await sample.capture("scene-summary")

        // Await the pane’s cancellable models before inspecting their output.
        // Save the rendered preview separately from the authored settings window.
        let id = created.sceneId
        @MainActor func read(_ doc: MapDocument) async throws -> SceneSurfaceRead {
            let surface = SceneSurfaceModel()
            let engine = doc.engine
            await surface.inspect(engine, sceneID: id, revision: engine.revision())?.value
            return try XCTUnwrap(surface.result, surface.error ?? "No verified terrain")
        }
        @MainActor func render(_ doc: MapDocument, _ grid: SceneSurfaceRead, _ camera: SceneCamera? = nil,
                    saveImage: Bool = false) async throws -> (frame: ScenePreviewRead, centre: ScenePoint) {
            let preview = StudioPreviewModel()
            let revision = doc.engine.revision()
            await preview.render(grid, document: doc, revision: revision, camera: camera)?.value
            let frame = try XCTUnwrap(preview.frame, preview.notice ?? "No projected scene")
            XCTAssertEqual(preview.displayedRevision, revision)
            let image = try XCTUnwrap(preview.image)
            let centre = try XCTUnwrap(frame.pick(x: UInt32(image.width / 2), y: UInt32(image.height / 2)),
                                       "Expected terrain at the centre of the Tetons frame")
            if saveImage {
                let bitmap = NSBitmapImageRep(cgImage: image)
                let bytes = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
                try bytes.write(to: sample.output.appending(path: "studio-scene-preview.png"), options: .withoutOverwriting)
            }
            return (frame, centre)
        }

        let initial = document.engine.revision()
        let terrain = try await read(document)
        let coverage = terrain.coverage(tint: false)
        XCTAssertGreaterThan(coverage.validCount, 0)
        let camera: SceneCamera
        do {
            let fitted = try await render(document, terrain).frame
            camera = try fitted.navigate(panRight: 0, panDown: 0, orbitDeg: 20, pitchDeg: 5, zoom: 1.1)
            XCTAssertEqual(camera.headingDeg, 20)
            XCTAssertEqual(camera.depressionDeg, 30)
            XCTAssertLessThan(camera.widthM, fitted.camera().widthM)
        }
        let rotated = try await render(document, terrain, camera).centre
        XCTAssertEqual(document.engine.revision(), initial)

        let owner = document.engine.documentLifecycleControl()
        let views = try document.engine.sceneViews(sceneId: id)
        let save = StudioSavedViewDraft(owner: owner, catalog: views, selected: nil, action: .save,
            live: SavedViewPose(camera: camera, crop: nil, showColors: true))
        save.name = "Guidebook"
        let savedID = try XCTUnwrap(step { save.commit(in: document) }, save.error ?? "Could not save the view")
        let settings = try document.engine.sceneAppearance(sceneId: id)
        let lakes = try XCTUnwrap(settings.candidates.first { $0.name == "Lakes" })
        let changed = step {
            document.performScopedEngineEdit("Change Scene Appearance", expectedHistory: owner,
                onError: { XCTFail(String(describing: $0)) }) { engine, _ in
                try engine.setSceneAppearance(sceneId: id, palette: "alpine", shaded: true,
                    waterLayerId: lakes.layerId, waterVisible: true, expectedRevision: settings.revision)
            }
        }
        XCTAssertTrue(changed)
        undo.undo()
        XCTAssertEqual(try document.engine.sceneAppearance(sceneId: id).palette, settings.palette)
        undo.redo()
        model.refresh()
        let authored = try XCTUnwrap(model.selected)
        let styled = try await read(document)
        let passes = try XCTUnwrap(styled.appearanceTextures())
        XCTAssertTrue(passes.waterMask.contains(255))
        XCTAssertNotEqual(passes.landAlbedoRgba, passes.albedoRgba)
        XCTAssertNotEqual(passes.shadedRgba, passes.albedoRgba)
        XCTAssertEqual(styled.coverage(tint: false).generation, coverage.generation)
        let colored = try await render(document, styled, camera, saveImage: true).centre
        XCTAssertEqual(colored.heightM, rotated.heightM)
        try await sample.settle()
        try await sample.capture("scene-appearance")

        // Exercise the real workspace switch and wait for its displayed
        // revision. A standalone renderer image cannot prove UI readiness.
        model.viewing = true
        for _ in 0..<120 {
            if model.activePreview?.displayedRevision == document.engine.revision() { break }
            try await Task.sleep(for: .milliseconds(250))
        }
        let live = try XCTUnwrap(model.activePreview)
        XCTAssertEqual(live.displayedRevision, document.engine.revision(), live.notice ?? "Preview did not settle")
        XCTAssertEqual(live.camera?.headingDeg, camera.headingDeg)
        XCTAssertEqual(live.camera?.depressionDeg, camera.depressionDeg)
        try await sample.capture("scene-orbit")
        try await checkSceneRefinement(sample, live, styled, camera)
        model.viewing = false
        try await sample.settle()

        var alternativeID: String?
        let duplicated = step {
            document.performScopedEngineEdit("Duplicate Scene", expectedHistory: owner,
                onError: { XCTFail(String(describing: $0)) }) { engine, _ in
                alternativeID = try engine.changeSceneLinks(sceneId: id, edit: .duplicate(name: "Alternative"),
                    expectedRevision: engine.revision())
                return alternativeID != nil
            }
        }
        XCTAssertTrue(duplicated)
        let alternative = try XCTUnwrap(alternativeID)
        let cloned = try XCTUnwrap(try document.engine.sceneViews(sceneId: alternative).views.first)
        XCTAssertNotEqual(cloned.viewId, savedID)
        XCTAssertEqual(try document.engine.sceneReferences(sceneId: id).users.count, 2)
        undo.undo()
        XCTAssertEqual(try document.engine.sceneReferences(sceneId: id).users.count, 1)

        let copy = sample.output.appending(path: "Tetons Scene.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: copy, ofType: "com.bettercartography.bcarto.project", for: .saveToOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let (opened, existing) = try await NSDocumentController.shared.openDocument(withContentsOf: copy, display: true)
        let map = try XCTUnwrap(opened as? MapDocument)
        defer { map.close() }
        XCTAssertFalse(existing)
        XCTAssertNotEqual(document.engine.documentId(), map.engine.documentId())
        let host = try XCTUnwrap(map.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        try await sample.settle()
        let reopened = try showScenes(host)
        let restored = try XCTUnwrap(reopened.selected)
        XCTAssertEqual(restored.sceneId, created.sceneId)
        XCTAssertEqual(restored.layerId, created.layerId)
        XCTAssertEqual(restored.name, created.name)
        XCTAssertEqual(restored.revision, authored.revision)
        XCTAssertTrue(restored.sourceCurrent && !restored.usesLinkedFiles)
        let saved = try XCTUnwrap(try map.engine.sceneViews(sceneId: id).views.first { $0.isDefault })
        XCTAssertEqual(saved.viewId, savedID)
        XCTAssertEqual(saved.name, "Guidebook")
        XCTAssertTrue(saved.pose.showColors)
        XCTAssertEqual(saved.pose.camera.headingDeg, camera.headingDeg)
        XCTAssertEqual(saved.pose.camera.widthM, camera.widthM, accuracy: 0.001)
        let appearance = try map.engine.sceneAppearance(sceneId: id)
        XCTAssertEqual(appearance.palette, "alpine")
        XCTAssertTrue(appearance.shaded && appearance.waterVisible)
        XCTAssertEqual(appearance.waterLayerId, lakes.layerId)
        let reread = try await read(map)
        XCTAssertEqual(reread.appearanceTextures()?.waterMask, passes.waterMask)
        let recalled = try await render(map, reread, saved.pose.camera).frame
        XCTAssertEqual(recalled.camera().depressionDeg, camera.depressionDeg)
        XCTAssertEqual(map.engine.pageList(), "[]")
        XCTAssertFalse(map.isDocumentEdited)
    }

    @MainActor
    private func checkSceneRefinement(_ sample: StudioSample, _ live: StudioPreviewModel,
                                     _ terrain: SceneSurfaceRead, _ initial: SceneCamera) async throws {
        let doc = sample.document
        let revision = doc.engine.revision()
        let coverage = terrain.coverage(tint: false)
        XCTAssertGreaterThan(coverage.stride, 1)
        let native = coverage.resolutionM
        let overview = native * Double(coverage.stride)
        // Frame the range instead of the flat valley for the seam check.
        let centre = try XCTUnwrap(terrain.sample(x: coverage.width * 27 / 100, y: coverage.height * 39 / 100))
        var camera = initial
        camera.targetEM = centre.eastingM
        camera.targetNM = centre.northingM
        camera.targetHM = Double(try XCTUnwrap(centre.elevationM))
        camera.headingDeg = 0
        camera.depressionDeg = 90
        camera.widthM = native * 160

        weak var cached: SceneSurfaceRead?
        @MainActor func check(_ label: String, drag: Bool = false, reuse: Bool = false) async throws {
            let before = live.frame
            let start = ContinuousClock.now
            await live.render(terrain, document: doc, revision: revision, camera: camera,
                              debounce: drag) { grid, pose, patch, control in
                if drag {
                    XCTAssertNil(patch)
                } else {
                    XCTAssertNotNil(patch)
                    if reuse { XCTAssertTrue(cached === patch) }
                    cached = patch
                }
                return try await StudioPreviewModel.project(grid, pose, patch, control)
            }?.value
            let elapsed = start.duration(to: .now)
            let frame = try XCTUnwrap(live.frame)
            XCTAssertFalse(frame === before, live.notice ?? "No replacement preview")
            XCTAssertFalse(live.notice?.contains("memory budget exceeded") == true, live.notice ?? "")
            XCTAssertEqual(frame.camera(), camera)
            let info = frame.image()
            XCTAssertNotNil(frame.pick(x: info.width / 2, y: info.height / 2))
            let mixed = !drag && camera.depressionDeg < 90
            XCTAssertEqual(info.spacingM, mixed || drag ? overview : native)
            XCTAssertEqual(info.focusSpacingM, mixed ? native : nil)
            XCTAssertEqual(live.backend.contains("m focus"), mixed)
            print("Studio scene", label, "\(info.width)×\(info.height)", elapsed, live.backend)
        }

        try await check("native overhead")
        try await sample.settle()
        try await sample.capture("scene-detail")
        camera.depressionDeg = 25
        try await check("first mixed read")
        try await sample.settle()
        try await sample.capture("scene-focus")
        for run in 1...10 {
            camera.headingDeg += 2
            try await check("drag \(run)", drag: true)
            try await check("cached mixed \(run)", reuse: true)
        }
        let displayed = live.frame
        camera.headingDeg += 2
        await live.render(terrain, document: doc, revision: revision, camera: camera) { grid, pose, patch, control in
            let late = try await StudioPreviewModel.project(grid, pose, patch, control)
            let start = ContinuousClock.now
            live.stop()
            print("Studio scene Stop before delivery", start.duration(to: .now))
            XCTAssertTrue(control.isCancelled())
            return late
        }?.value
        XCTAssertTrue(live.frame === displayed)
        XCTAssertNil(live.control)
        XCTAssertNil(cached)
        XCTAssertEqual(doc.engine.revision(), revision)
    }
}

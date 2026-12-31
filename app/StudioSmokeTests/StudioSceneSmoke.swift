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
                    saveImage: Bool = false) async throws -> (camera: SceneCamera, height: Double) {
            let preview = StudioPreviewModel()
            let revision = doc.engine.revision()
            await preview.render(grid, document: doc, revision: revision, camera: camera)?.value
            let frame = try XCTUnwrap(preview.frame, preview.notice ?? "No projected scene")
            XCTAssertEqual(preview.displayedRevision, revision)
            let pick = try XCTUnwrap(frame.pick(x: 480, y: 320), "Expected terrain at the centre of the Tetons frame")
            if camera == nil {
                let explored = try frame.navigate(panRight: 0, panDown: 0, orbitDeg: 20, pitchDeg: 5, zoom: 1.1)
                XCTAssertEqual(explored.headingDeg, 20)
                XCTAssertEqual(explored.depressionDeg, 30)
                XCTAssertLessThan(explored.widthM, frame.camera().widthM)
            }
            if saveImage {
                let bitmap = NSBitmapImageRep(cgImage: try XCTUnwrap(preview.image))
                let bytes = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
                try bytes.write(to: sample.output.appending(path: "studio-scene-preview.png"), options: .withoutOverwriting)
            }
            // Retain the measurements only. Each live depth frame owns a
            // process memory grant, including after it leaves the screen.
            return (frame.camera(), Double(pick.heightM))
        }

        let initial = document.engine.revision()
        let terrain = try await read(document)
        let coverage = terrain.coverage(tint: false)
        XCTAssertGreaterThan(coverage.validCount, 0)
        _ = try await render(document, terrain)
        let camera = SceneCamera(targetEM: 520185, targetNM: 4838715, targetHM: 3005,
                                 headingDeg: 270, depressionDeg: 25, widthM: 59000,
                                 pivotM: 3005, exaggeration: 2)
        let rotated = try await render(document, terrain, camera)
        XCTAssertEqual(document.engine.revision(), initial)

        let owner = document.engine.documentLifecycleControl()
        let views = try document.engine.sceneViews(sceneId: id)
        let save = StudioSavedViewDraft(owner: owner, catalog: views, selected: nil, action: .save,
            live: SavedViewPose(camera: camera, crop: nil, showColors: true))
        save.name = "Guide west"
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
        let colored = try await render(document, styled, camera, saveImage: true)
        XCTAssertEqual(colored.height, rotated.height)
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

        // Verify the selected page profile survives a fork without granting
        // rights for any external delivery on behalf of the author.
        let engine = document.engine
        let profiles = try engine.sceneProfiles(sceneId: id)
        let draftProfile = StudioProfileDraft(catalog: profiles, views: try engine.sceneViews(sceneId: id).views,
                                              owner: owner, id: nil)
        draftProfile.reset("page")
        draftProfile.settings.pivotM = camera.pivotM
        XCTAssertEqual(draftProfile.settings.viewId, savedID)
        XCTAssertEqual(draftProfile.settings.ppi, 300)
        var pageID: String?
        let applied = step {
            document.performScopedEngineEdit("Review Guide Page", expectedHistory: owner,
                onError: { XCTFail(String(describing: $0)) }) { engine, _ in
                pageID = try engine.editSceneProfile(sceneId: id, edit: .create(name: "Guide Page", settings: draftProfile.settings),
                                                      expectedRevision: profiles.revision)
                return pageID != nil
            }
        }
        XCTAssertTrue(applied)
        let profile = try XCTUnwrap(pageID)
        let revision = engine.revision()
        let build = SceneBuildModel()
        await build.run(.validate, engine: engine, scene: id, profile: profile, revision: revision)?.value
        let checked = try XCTUnwrap(build.validation, build.message ?? "Expected current guide profile")
        let privateFolder = sample.output.appending(path: "Private Test", directoryHint: .isDirectory)
        await build.run(.build(privateFolder), engine: engine, scene: id, profile: profile, revision: revision)?.value
        XCTAssertEqual(build.report?.fingerprint, checked.fingerprint)
        let plan = try engine.sceneTransferPlan(sceneId: id, profileId: profile, expectedRevision: revision)
        XCTAssertThrowsError(try engine.checkSceneTransfer(sceneId: id, profileId: profile,
                                                           expectedRevision: revision, approval: plan.template))
        let sourceID = engine.documentId()
        let protected = sample.output.appending(path: "Protected.bcarto", directoryHint: .isDirectory)
        let verified = try await Task.detached(priority: .userInitiated) {
            try engine.saveProtectedSceneCopy(documentId: sourceID, expectedRevision: revision, destination: protected.path)
        }.value
        XCTAssertTrue(verified.verified)
        XCTAssertEqual(verified.parentId, sourceID)
        XCTAssertEqual(verified.sceneIds, [id])
        XCTAssertEqual(verified.profiles, 1)
        XCTAssertEqual(engine.documentId(), sourceID)
        XCTAssertEqual(engine.revision(), revision)
        let savedRevision = try XCTUnwrap(try engine.terrainScenes().scenes.first).revision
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
        XCTAssertGreaterThanOrEqual(savedRevision, authored.revision)
        XCTAssertEqual(restored.revision, savedRevision)
        let reopenedProfile = try XCTUnwrap(try map.engine.sceneProfiles(sceneId: id).profiles.first)
        XCTAssertEqual(reopenedProfile.profileId, profile)
        XCTAssertFalse(reopenedProfile.stale)
        XCTAssertEqual(reopenedProfile.fingerprint, checked.fingerprint)
        XCTAssertTrue(restored.sourceCurrent && !restored.usesLinkedFiles)
        let saved = try XCTUnwrap(try map.engine.sceneViews(sceneId: id).views.first { $0.isDefault })
        XCTAssertEqual(saved.viewId, savedID)
        XCTAssertEqual(saved.name, "Guide west")
        XCTAssertEqual(saved.pose.camera, camera)
        XCTAssertTrue(saved.pose.showColors)
        XCTAssertEqual(saved.pose.camera.headingDeg, camera.headingDeg)
        XCTAssertEqual(saved.pose.camera.widthM, camera.widthM, accuracy: 0.001)
        let appearance = try map.engine.sceneAppearance(sceneId: id)
        XCTAssertEqual(appearance.palette, "alpine")
        XCTAssertTrue(appearance.shaded && appearance.waterVisible)
        XCTAssertEqual(appearance.waterLayerId, lakes.layerId)
        let reread = try await read(map)
        XCTAssertEqual(reread.appearanceTextures()?.waterMask, passes.waterMask)
        let recalled = try await render(map, reread, saved.pose.camera)
        XCTAssertEqual(recalled.camera, camera)
        XCTAssertEqual(recalled.height, colored.height)
        if FileManager.default.fileExists(atPath: sample.output.appending(path: "MeasureOrbit").path) {
            // Native 960 × 640 debug preview. The first read here is already warm.
            // Time read + preview separately from sequential orbit frames.
            let clock = ContinuousClock()
            var warm = [Double]()
            var orbit = [Double]()
            func elapsed(_ start: ContinuousClock.Instant) -> Double {
                let t = start.duration(to: clock.now).components
                return Double(t.seconds) * 1000 + Double(t.attoseconds) / 1e15
            }
            for _ in 0..<10 {
                let start = clock.now
                let grid = try await read(map)
                _ = try await render(map, grid, camera)
                warm.append(elapsed(start))
            }
            let began = clock.now
            while began.duration(to: clock.now) < .seconds(30) {
                var pose = camera
                pose.headingDeg = (camera.headingDeg + elapsed(began) * 0.012).truncatingRemainder(dividingBy: 360)
                let start = clock.now
                _ = try await render(map, reread, pose)
                orbit.append(elapsed(start))
            }
            let timings = try JSONEncoder().encode(["warmReadAndRenderMS": warm, "sequentialOrbitMS": orbit])
            try timings.write(to: sample.output.appending(path: "preview-times.json"), options: .withoutOverwriting)
        }
        XCTAssertEqual(map.engine.pageList(), "[]")
        XCTAssertFalse(map.isDocumentEdited)
        try await checkGuideRevision(document: map, output: sample.output, scene: id, profile: profile,
                                     water: lakes.layerId, camera: camera)
    }
}

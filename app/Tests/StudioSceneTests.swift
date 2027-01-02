// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioSceneTests {
    @Test func aHiddenMapDoesNotRequestADrawableDuringSceneWork() {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let view = MapCanvasView(frame: NSRect(x: 0, y: 0, width: 320, height: 200), device: nil)
        let parent = NSView(frame: view.frame)
        let window = NSWindow(contentRect: view.frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = parent
        defer { window.contentView = nil }
        parent.addSubview(view)
        let renderer = MapCanvasRenderer(engine: document.engine, queue: nil, extent: document.state.extent)
        var attempts = 0
        renderer.onFailure = { _ in attempts += 1 }
        parent.isHidden = true
        renderer.draw(in: view)
        #expect(attempts == 0)
        view.needsDisplay = false
        parent.isHidden = false
        #expect(view.needsDisplay)
        renderer.draw(in: view)
        #expect(attempts == 1)
    }

    @Test func cameraMailboxReplacesPendingWorkAndStopClearsIt() async {
        let lane = ScenePreviewQueue()
        var completed: [Int] = []
        let drain = lane.submit {
            completed.append(0)
            for i in 1...100 {
                _ = lane.submit { completed.append(i) }
            }
            await Task.yield()
        }
        await drain.value
        #expect(completed == [0, 100])
        let stopped = lane.submit { completed.append(-1) }
        lane.clear()
        await stopped.value
        #expect(completed == [0, 100])
        await lane.submit { completed.append(101) }.value
        #expect(completed == [0, 100, 101])
    }

    @Test func sceneCommandsStayInTheOriginatingWindowEvenWithLayoutHidden() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        let suite = "studio-scenes-\(UUID())"
        let prefs = try #require(UserDefaults(suiteName: suite))
        defer { document.close(); prefs.removePersistentDomain(forName: suite) }
        let first = MapWindowController(document: document, preferences: prefs)
        let second = MapWindowController(document: document, preferences: prefs)
        document.addWindowController(first)
        document.addWindowController(second)
        first.layoutPreferenceChanged(enabled: false)
        let revision = document.engine.revision()
        let original = first.shellPreferences
        let menu = try #require(MainMenu.build().item(withTitle: "View")?.submenu)
        let scenes = try #require(menu.item(withTitle: "3D Scenes"))
        let action = try #require(scenes.action)
        #expect(action == #selector(MapWindowController.toggleScenes(_:)))
        NSApp.sendAction(action, to: first, from: scenes)
        #expect(first.validateMenuItem(scenes) && scenes.state == .on)
        #expect(second.validateMenuItem(scenes) && scenes.state == .off)
        #expect(first.isSceneVisible && !first.isLayoutAvailable)
        #expect(first.studio.mode == .workbench && first.sceneModel?.active == true)
        #expect(first.canvas?.view.isHiddenOrHasHiddenAncestor == true)
        #expect(!first.hasMapCommandTarget && !first.allowsViewportCommand)
        #expect(!second.isSceneVisible && second.hasMapCommandTarget)
        #expect(!first.switchStudio(to: .proof))
        #expect(!first.switchStudio(to: .drawing))
        #expect(first.studio.review == nil && first.fileExportRoute == .unavailable)
        #expect(!first.canExportMapOrPages)
        first.askAssistant(nil)
        first.toggleLabels(nil)
        first.showInspector(tab: .style)
        #expect(first.isSceneVisible)
        #expect(!first.composerPresentation.isPresented && first.canvas?.labelsMode == false)
        first.showProcessing(.importDEM)
        #expect(first.isProcessingVisible && first.studio.taskOrigin?.workspace == .scenes)
        #expect(first.fileExportRoute == .unavailable)
        first.showCatalog()
        #expect(first.isCatalogVisible && first.studio.taskOrigin?.workspace == .scenes)
        first.returnFromStudioTask()
        #expect(first.isSceneVisible && first.sceneModel?.active == true)
        first.toggleScenes(nil)
        #expect(first.hasMapCommandTarget && first.shellPreferences == original)
        #expect(document.engine.revision() == revision && document.engine.pageList() == "[]")
    }

    @Test func returningFromIntakeKeepsTheDraftButCannotRetargetAReplacement() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let model = StudioSceneModel(document: document)
        model.activate()
        model.begin(name: "East face")
        let draft = try #require(model.editor)
        #expect(draft.source == nil)
        let revision = document.engine.revision()
        model.commit(draft)
        #expect(draft.error != nil && model.editor === draft)
        #expect(document.engine.revision() == revision)
        model.parkForIntake(draft)
        #expect(model.needsIntake)
        model.deactivate()
        model.activate()
        let resumed = try #require(model.editor)
        #expect(resumed.name == draft.name && resumed !== draft)
        model.parkForIntake(resumed)
        model.deactivate()
        try document.engine.newProject(name: "Replacement")
        model.activate()
        #expect(model.editor == nil && model.scenes.isEmpty)
    }

    @Test func namedSceneSurvivesHistoryAndAnOfflineSaveToWithoutAPage() async throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let dem = directory.appending(path: "elevation.tif")
        let fixture = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        try FileManager.default.copyItem(at: fixture, to: dem)
        let document = MapDocument()
        defer { document.close() }
        let history = try #require(document.undoManager)
        history.groupsByEvent = false
        func step(_ edit: () -> Void) {
            history.beginUndoGrouping()
            defer { history.endUndoGrouping() }
            edit()
        }
        let intake = StudioElevationImport(document: document)
        intake.source = dem.path
        intake.processingCRS = "EPSG:3857"
        intake.resolution = "500"
        intake.managed = true
        await intake.inspect()?.value
        await intake.prepare()?.value
        try #require(intake.canAdd, "\(intake.error ?? "Expected prepared elevation")")
        step { intake.add() }
        let layer = try #require(document.state.selectedLayerID)

        let model = StudioSceneModel(document: document)
        model.activate()
        model.begin(name: "Tetons")
        let create = try #require(model.editor)
        let source = try #require(create.source)
        #expect(source.layerId == layer && !source.usesLinkedFiles)
        step { model.commit(create) }
        let created = try #require(model.selected)
        #expect(created.name == "Tetons" && created.sourceCurrent)
        #expect(history.undoActionName == "Create 3D Scene")
        history.undo()
        #expect(try document.engine.terrainScenes().scenes.isEmpty)
        history.redo()
        model.refresh()
        #expect(model.selected?.sceneId == created.sceneId)

        model.begin(renaming: created)
        let rename = try #require(model.editor)
        rename.name = "East face"
        step { model.commit(rename) }
        #expect(model.selected?.name == "East face" && history.undoActionName == "Rename 3D Scene")
        model.begin(renaming: model.selected)
        let stale = try #require(model.editor)
        stale.name = "Late edit"
        history.undo()
        #expect(history.canRedo)
        // macOS clears Redo when ending even an empty explicit group.
        // A rejected edit must register nothing and leave history intact.
        model.commit(stale)
        #expect(stale.error != nil)
        #expect(history.canRedo)
        #expect(try document.engine.terrainScenes().scenes.first?.name == "Tetons")
        history.redo()
        #expect(document.engine.pageList() == "[]")

        let copy = directory.appending(path: "East face.bcarto")
        let contents = try DocumentIdentitySaves().contents(for: .saveToOperation, engine: document.engine)
        try DocumentPackageIO.write(contents: contents, to: copy, original: nil)
        try FileManager.default.removeItem(at: dem)
        let opened = Engine()
        try DocumentPackageIO.read(engine: opened, from: copy)
        let reloaded = try #require(try opened.terrainScenes().scenes.first)
        #expect(opened.documentId() != document.engine.documentId())
        #expect(reloaded.sceneId == created.sceneId && reloaded.layerId == layer)
        #expect(reloaded.sourceCurrent && !reloaded.usesLinkedFiles)
        #expect(reloaded.name == "East face")
        #expect(reloaded.revision == created.revision + 1)
        #expect(reloaded.gridCrs == source.gridCrs && reloaded.projectCrs == created.projectCrs)
        #expect(reloaded.crop.minX == source.extent.minX && reloaded.crop.maxY == source.extent.maxY)
        #expect(reloaded.styleScaleDenominator == source.styleScaleDenominator)
        #expect(opened.pageList() == "[]")
        let surface = SceneSurfaceModel()
        let readRevision = opened.revision()
        await surface.inspect(opened, sceneID: reloaded.sceneId, revision: readRevision)?.value
        let result = try #require(surface.result, "\(surface.error ?? "Missing elevation coverage")")
        let color = result.coverage(tint: true)
        let mask = result.coverage(tint: false)
        #expect(color.sceneId == reloaded.sceneId && color.generation.count == 64)
        #expect(color.width <= 257 && color.height <= 257 && color.validCount > 0)
        #expect(color.validCount == mask.validCount && color.resolutionM == 500)
        #expect(result.sample(x: color.width, y: 0) == nil)
        #expect(opened.revision() == readRevision)
        surface.clear()
        #expect(surface.result == nil)

        // A second composition can keep three exact default edges, changing
        // only its west edge and style scale. Invalid input keeps the draft.
        model.editor = nil
        model.refresh()
        model.begin(name: "Jenny Lake")
        let custom = try #require(model.editor)
        let revision = document.engine.revision()
        custom.coverage.minX = "not a number"
        step { model.commit(custom) }
        #expect(custom.error != nil && model.editor === custom)
        #expect(document.engine.revision() == revision)
        custom.coverage.minX = String(source.extent.maxX)
        step { model.commit(custom) }
        #expect(document.engine.revision() == revision)
        let midpoint = 0.5 * (source.extent.minX + source.extent.maxX)
        custom.coverage.minX = String(midpoint)
        custom.coverage.scale = "48000"
        step { model.commit(custom) }
        let cropped = try #require(model.selected)
        #expect(cropped.sceneId != created.sceneId && cropped.layerId == created.layerId)
        #expect(cropped.crop.minX == midpoint && cropped.crop.maxY == source.extent.maxY)
        #expect(cropped.styleScaleDenominator == 48000 && model.scenes.count == 2)

        // A Save To copy shares scene IDs with the original, but never a read.
        let liveRevision = document.engine.revision()
        await surface.inspect(document.engine, sceneID: created.sceneId, revision: liveRevision)?.value
        let grid = try #require(surface.result)
        let owner = document.engine.documentLifecycleControl()
        #expect(grid.matchesDocument(owner: owner, revision: liveRevision))
        #expect(!grid.matchesDocument(owner: owner, revision: liveRevision + 1))
        #expect(!result.matchesDocument(owner: owner, revision: readRevision))
        let preview = StudioPreviewModel()
        let cancelled = preview.render(grid, document: document, revision: liveRevision)
        let control = try #require(preview.control)
        preview.stop()
        await cancelled?.value
        #expect(control.isCancelled() && preview.image == nil && preview.notice == nil)

        // Resolve a real projection, then inject Stop or Close in the gap
        // between native completion and delivery to the viewport.
        let ready = try await StudioPreviewModel.project(grid, nil, nil, TerrainOperationControl())
        let stopped = preview.render(grid, document: document, revision: liveRevision) { _, _, _, stop in
            preview.stop()
            #expect(stop.isCancelled())
            return ready
        }
        let running = try #require(preview.control)
        await stopped?.value
        #expect(running.isCancelled() && preview.control == nil)
        #expect(preview.frame == nil && preview.image == nil && preview.notice == nil)
        let late = preview.render(grid, document: document, revision: liveRevision) { _, _, _, _ in
            owner.invalidate()
            return ready
        }
        await late?.value
        #expect(owner.isClosed() && !grid.matchesDocument(owner: owner, revision: liveRevision))
        #expect(preview.frame == nil && preview.image == nil && preview.camera == nil)
        #expect(preview.displayedRevision == nil && preview.notice == nil && preview.control == nil)
    }
}

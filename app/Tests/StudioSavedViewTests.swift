// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioSavedViewTests {
    @Test func aReviewedViewCannotBeRetargetedOrUpdateALockedPose() async throws {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let history = try #require(doc.undoManager)
        history.groupsByEvent = false
        func step<T>(_ body: () throws -> T) rethrows -> T {
            history.beginUndoGrouping()
            defer { history.endUndoGrouping() }
            return try body()
        }
        let dem = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let intake = StudioElevationImport(document: doc)
        intake.source = dem.path
        intake.processingCRS = "EPSG:3857"
        intake.resolution = "500"
        intake.managed = true
        await intake.inspect()?.value
        await intake.prepare()?.value
        try #require(intake.canAdd)
        step { intake.add() }
        let model = StudioSceneModel(document: doc)
        model.activate()
        model.begin(name: "Tetons")
        let create = try #require(model.editor)
        step { model.commit(create) }
        let scene = try #require(model.selected)
        func read() throws -> SavedViewCatalog { try doc.engine.sceneViews(sceneId: scene.sceneId) }
        func edit(_ action: StudioSavedViewDraft.Action, _ heading: Double = 90) throws -> StudioSavedViewDraft {
            let catalog = try read()
            let b = catalog.sceneCrop
            let camera = SceneCamera(targetEM: (b.minX + b.maxX) / 2, targetNM: (b.minY + b.maxY) / 2,
                targetHM: 15, headingDeg: heading, depressionDeg: 25, widthM: 9000, pivotM: 0, exaggeration: 2)
            return StudioSavedViewDraft(owner: doc.engine.documentLifecycleControl(), catalog: catalog,
                selected: catalog.views.first, action: action,
                live: SavedViewPose(camera: camera, crop: nil, showColors: true))
        }

        let save = try edit(.save)
        save.name = "Valley"
        let valley = try #require(step { save.commit(in: doc) })
        let first = try #require(try read().views.first)
        #expect(first.viewId == valley && first.isDefault)
        #expect(first.consumers.first?.id == scene.sceneId)
        let stale = try edit(.update, 0)
        let other = try edit(.save, 270)
        other.name = "Opposite"
        let opposite = try #require(step { other.commit(in: doc) })
        #expect(opposite != valley)
        #expect(step { stale.commit(in: doc) } == nil && stale.error != nil)

        let update = try edit(.update, 180)
        update.showColors = false
        update.crop.maxX = String(update.camera.targetEM)
        #expect(step { update.commit(in: doc) } == valley)
        let changed = try read().views
        #expect(changed[0].pose.camera.headingDeg == 180 && !changed[0].pose.showColors)
        #expect(changed[0].pose.crop?.maxX == update.camera.targetEM)
        #expect(changed[1].viewId == opposite && changed[1].pose.camera.headingDeg == 270)
        history.undo()
        #expect(try read().views.first?.pose.camera.headingDeg == 90)
        history.redo()
        let lock = try edit(.lock)
        #expect(step { lock.commit(in: doc) } == valley)
        let locked = try read().revision
        let blocked = try edit(.update, 45)
        #expect(step { blocked.commit(in: doc) } == nil && blocked.error != nil)
        #expect(try read().revision == locked)
        #expect(doc.engine.pageList() == "[]")
    }
}

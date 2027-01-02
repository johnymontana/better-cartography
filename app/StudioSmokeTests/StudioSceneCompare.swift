// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// The reprojected public sample has a NoData fringe. Explicitly crop
    /// the study view inside surveyed coverage, as an author can do in
    /// Saved Views. Do not infer coverage or discard gaps in the solver.
    @MainActor
    func setLandmarkStudyCrop(_ doc: MapDocument, scene: String, view: String) throws {
        let views = try doc.engine.sceneViews(sceneId: scene)
        var pose = try XCTUnwrap(views.views.first { $0.viewId == view }?.pose)
        pose.crop = TerrainSceneExtent(minX: 500400, minY: 4812000, maxX: 539500, maxY: 4865900)
        let undo = try XCTUnwrap(doc.undoManager)
        let events = undo.groupsByEvent
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        defer { undo.endUndoGrouping(); undo.groupsByEvent = events }
        XCTAssertTrue(doc.performScopedEngineEdit("Crop to surveyed terrain",
            onError: { XCTFail(String(describing: $0)) }) { engine, _ in
            try engine.editSceneView(sceneId: scene, edit: .update(viewId: view, pose: pose),
                                     expectedRevision: engine.revision()) != nil
        })
    }

    /// A fresh page in the private copy of the bundled USGS sample. The four
    /// NHD names are unique keys in this fixture. Use the actual displayed
    /// grid here, separately from the 25 m study grid in the engine test.
    @MainActor
    func checkSceneCompare(_ sample: StudioSample, scene: String, view: String, camera: SceneCamera) async throws {
        let doc = sample.document, host = sample.controller
        try setLandmarkStudyCrop(doc, scene: scene, view: view)
        let engine = doc.engine, undo = try XCTUnwrap(doc.undoManager)
        let owner = engine.documentLifecycleControl()
        @MainActor func step<T>(_ body: () -> T) -> T {
            let previous = undo.groupsByEvent
            undo.groupsByEvent = false
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping(); undo.groupsByEvent = previous }
            return body()
        }
        @MainActor func edit(_ action: (Engine) throws -> Bool) -> Bool {
            step {
                doc.performScopedEngineEdit("Prepare sample comparison", expectedHistory: owner,
                    onError: { XCTFail(String(describing: $0)) }) { e, _ in try action(e) }
            }
        }
        let names = ["Jackson Lake", "Jenny Lake", "Leigh Lake", "Phelps Lake"]
        let catalog = try engine.sceneFeatures(sceneId: scene)
        let layer = try XCTUnwrap(catalog.candidates.first { $0.name == "Lakes" })
        for name in names {
            let action = SceneFeatureAction.add(layerId: layer.layerId, keyColumn: "name", key: name, height: .ground)
            XCTAssertTrue(edit { try $0.editSceneFeature(sceneId: scene, edit: action, expectedRevision: $0.revision()) })
        }
        sample.window.makeKeyAndOrderFront(nil)
        try await sample.resize(1320, 854)
        host.layoutPreferenceChanged(enabled: true)
        host.showLayout()
        XCTAssertTrue(host.isLayoutVisible && host.switchStudio(to: .drawing))
        let layout = try XCTUnwrap(host.layoutWorkspace?.model)
        _ = try XCTUnwrap(step { layout.addPage(.a4, landscape: true) })
        let place = TerrainPlacement(origin: try XCTUnwrap(layout.gestureOrigin()), scene: scene, view: view, map: nil)
        let id = try XCTUnwrap(step { layout.addTerrainFrame(place, rect: CGRect(x: 42, y: 64, width: 758, height: 465)) })
        let source = try engine.artTerrainFrameGet(artId: id)
        if source.pose?.camera != camera {
            XCTAssertTrue(step { layout.setTerrainFrame(source, camera: camera, action: "Use east viewpoint") })
        }
        let base = try engine.artTerrainFrameGet(artId: id)
        let shared = try XCTUnwrap(try engine.sceneViews(sceneId: scene).views.first { $0.viewId == view })
        for _ in 0..<300 where layout.pageTerrain.ready != layout.terrainKey { try await sample.settle() }
        XCTAssertEqual(layout.pageTerrain.warnings, [])

        @MainActor func open() async throws -> TerrainCameraReview {
            host.requireTerrainFeatures(nil)
            let review = try XCTUnwrap(layout.terrainReview, layout.errorMessage ?? "No frame was selected.")
            for _ in 0..<25 where sample.window.attachedSheet == nil { try await sample.settle() }
            XCTAssertNotNil(sample.window.attachedSheet)
            for feature in review.catalog.features where feature.layerId == layer.layerId && names.contains(feature.key) {
                review.require(feature, selected: true)
            }
            XCTAssertEqual(review.required.count, 4)
            return review
        }
        @MainActor func capture(_ name: String) async throws {
            try await Task.sleep(for: .milliseconds(480))
            let sheet = try XCTUnwrap(sample.window.attachedSheet)
            let image = try await StudioWindowCapture.capture(sheet)
            let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try png.write(to: sample.output.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
        }
        @MainActor func run(_ review: TerrainCameraReview) async throws -> SceneComparison {
            let job = try XCTUnwrap(review.compare(in: layout), review.message ?? "Comparison could not start.")
            await job.value
            return try XCTUnwrap(review.result, review.message ?? "Comparison did not complete.")
        }
        @MainActor func close() async throws {
            layout.terrainReview = nil
            for _ in 0..<25 where sample.window.attachedSheet != nil { try await sample.settle() }
            XCTAssertNil(sample.window.attachedSheet)
        }

        let review = try await open()
        try await capture("required-lakes")
        let cancelled = try XCTUnwrap(review.compare(in: layout))
        review.stop()
        await cancelled.value
        XCTAssertNil(review.result)
        XCTAssertFalse(review.running || review.canApply)
        let report = try await run(review)
        let east = try XCTUnwrap(report.candidates.first { $0.camera.headingDeg == 270 && $0.camera.depressionDeg == 25 })
        let west = try XCTUnwrap(report.candidates.first { $0.camera.headingDeg == 90 && $0.camera.depressionDeg == 25 })
        XCTAssertEqual(east.viewpoint, "From east")
        XCTAssertEqual(west.viewpoint, "From west")
        XCTAssertEqual(east.camera.exaggeration, 2)
        XCTAssertEqual(west.camera.exaggeration, 2)
        XCTAssertEqual(east.anchors.count, 4)
        XCTAssertEqual(west.anchors.count, 4)
        XCTAssertNotEqual(east.rgba, west.rgba)
        XCTAssertGreaterThan(east.clearCount, west.clearCount)
        for feature in review.features where ["Leigh Lake", "Phelps Lake"].contains(feature.key) {
            XCTAssertEqual(west.status(for: feature.featureId), .occluded, feature.key)
        }
        let eastShare = try XCTUnwrap(east.water?.occludedShare)
        let westShare = try XCTUnwrap(west.water?.occludedShare)
        XCTAssertLessThan(eastShare, westShare)
        struct Visibility: Encodable {
            let side: String
            let heading, angle, factor, spacingM: Double
            let anchors: [String: String]
            let allWater, occluded, unknown, borderline, outside: Int
            let occludedFraction: Double
        }
        let metrics = try [east, west].map { candidate in
            let water = try XCTUnwrap(candidate.water)
            let marks = Dictionary(uniqueKeysWithValues: review.features.map {
                ($0.key, candidate.status(for: $0.featureId).title)
            })
            return Visibility(side: candidate.viewpoint, heading: candidate.camera.headingDeg,
                angle: candidate.camera.depressionDeg, factor: candidate.camera.exaggeration, spacingM: report.spacingM,
                anchors: marks, allWater: water.sampleCount, occluded: Int(water.occluded), unknown: Int(water.unknown),
                borderline: Int(water.borderline), outside: Int(water.outside), occludedFraction: try XCTUnwrap(water.occludedShare))
        }
        try JSONEncoder().encode(metrics).write(to: sample.output.appending(path: "visibility.json"), options: .withoutOverwriting)
        review.choice = west.name
        try await capture("camera-comparison")
        try await close()
        XCTAssertEqual(engine.revision(), base.revision)
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: id), base)
        XCTAssertFalse(review.apply(in: layout))

        try await sample.resize(800, 500)
        let compact = try await open()
        _ = try await run(compact)
        compact.choice = west.name
        compact.focus = compact.features.first { $0.key == "Leigh Lake" }?.featureId
        try await capture("camera-compact")
        var changed = shared.pose
        changed.camera.headingDeg += 1
        XCTAssertTrue(edit { try $0.editSceneView(sceneId: scene, edit: .update(viewId: view, pose: changed),
                                                  expectedRevision: $0.revision()) != nil })
        XCTAssertFalse(compact.apply(in: layout))
        XCTAssertTrue(compact.stale)
        XCTAssertNil(compact.result)
        try await close()
        let changedRevision = engine.revision()
        undo.undo()
        XCTAssertEqual(engine.revision(), changedRevision + 1, "Undo should revert only the shared view edit.")
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: id).pose, base.pose)
        XCTAssertEqual(try engine.sceneViews(sceneId: scene).views.first { $0.viewId == view }?.pose, shared.pose)
        try await sample.resize(1320, 854)
        // Undo may clear the art selection. Reselect the frame just as
        // an author would before asking for a new comparison.
        layout.select(base.pageId)
        layout.selectItems([id])
        for _ in 0..<50 where !layout.canRequireFeatures { try await sample.settle() }
        XCTAssertEqual(layout.selectedTerrainItem?.id, id)
        XCTAssertEqual(layout.pageSnapshotRevision, engine.revision())
        let fresh = try await open()
        _ = try await run(fresh)
        fresh.choice = west.name
        XCTAssertTrue(step { fresh.apply(in: layout) }, fresh.message ?? "The chosen camera was refused.")
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: id).pose?.camera, west.camera)
        XCTAssertEqual(try engine.sceneViews(sceneId: scene).views.first { $0.viewId == view }?.pose, shared.pose)
        undo.undo()
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: id).pose, base.pose)
        undo.redo()
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: id).pose?.camera, west.camera)
    }
}

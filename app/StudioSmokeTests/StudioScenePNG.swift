// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import ImageIO
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// RunScenes + RunScenePNG. Use the bundled public-domain USGS DEM
    /// independently of the local vectors in the lake-lettering proof.
    @MainActor
    func checkScenePNG(_ sample: StudioSample, terrain: String, camera: SceneCamera) async throws {
        let document = sample.document, host = sample.controller, engine = document.engine
        let owner = engine.documentLifecycleControl(), history = try XCTUnwrap(document.undoManager)
        @MainActor func step<T>(_ action: () -> T) -> T {
            let events = history.groupsByEvent
            history.groupsByEvent = false
            history.beginUndoGrouping()
            defer { history.endUndoGrouping(); history.groupsByEvent = events }
            return action()
        }
        @MainActor func edit(_ action: (Engine, NativeEditAdmission) throws -> Bool) throws {
            let changed = step {
                document.performScopedEngineEdit("Prepare PNG proof", expectedHistory: owner,
                    onError: { XCTFail(String(describing: $0)) }, action)
            }
            if !changed { throw EngineError.Failed(message: "The PNG fixture edit failed.") }
        }
        @MainActor func wait(_ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(180)
            while !ready(), ContinuousClock.now < deadline { try await sample.settle() }
            if !ready() { throw EngineError.Failed(message: "The PNG proof did not settle.") }
        }
        var created: TerrainSceneSummary?
        try edit { e, _ in
            created = try e.createTerrainScene(layerId: terrain, name: "Teton Range · Relief", crop: nil,
                                                styleScaleDenominator: nil, expectedRevision: e.revision())
            return true
        }
        let scene = try XCTUnwrap(created?.sceneId)
        let appearance = try engine.sceneAppearance(sceneId: scene)
        if appearance.palette != "alpine" || !appearance.shaded || appearance.waterLayerId != nil {
            try edit { e, _ in
                try e.setSceneAppearance(sceneId: scene, palette: "alpine", shaded: true,
                    waterLayerId: nil, waterVisible: false, expectedRevision: e.revision())
            }
        }
        XCTAssertNil(try engine.sceneAppearance(sceneId: scene).waterLayerId)
        XCTAssertTrue(try engine.sceneFeatures(sceneId: scene).features.isEmpty)
        let views = try engine.sceneViews(sceneId: scene)
        let view = StudioSavedViewDraft(owner: owner, catalog: views, selected: nil, action: .save,
                                        live: SavedViewPose(camera: camera, crop: nil, showColors: true))
        view.name = "Looking west"
        let savedView = try XCTUnwrap(step { view.commit(in: document) }, view.error ?? "Missing view")
        try await sample.resize(1320, 854)
        host.layoutPreferenceChanged(enabled: true)
        host.showLayout()
        XCTAssertTrue(host.isLayoutVisible && host.switchStudio(to: .drawing))
        let model = try XCTUnwrap(host.layoutWorkspace?.model)
        if host.overlay != nil { host.dismissOverlay() }
        let page = try XCTUnwrap(step { model.addPage(LayoutPageSpec(name: "Teton Range", sizePt: [1728, 2592])) })
        let placement = TerrainPlacement(origin: try XCTUnwrap(model.gestureOrigin()), scene: scene, view: savedView, map: nil)
        let box = CGRect(x: 78.75, y: 275.75, width: 1570.5, height: 2040.5)
        let frame = try XCTUnwrap(step { model.addTerrainFrame(placement, rect: box) })
        let rotation = #"{"art_ids":["\#(frame)"],"op":{"type":"rotate","angle_deg":1.25}}"#
        try edit { e, admission in
            try e.artTransformNative(admission: admission, expectedRevision: e.revision(), requestJson: rotation)
        }
        for spec in [
            #"{"at_pt":[80,179],"content":"Teton Range","font":{"family":"Georgia","size_pt":104}}"#,
            #"{"at_pt":[84,2448],"content":"WYOMING     /     LOOKING WEST     /     RELIEF  2×","font":{"family":"Helvetica","size_pt":28}}"#,
            #"{"at_pt":[84,2500],"content":"U.S. Geological Survey, 3D Elevation Program 1 arc-second DEM, tile n44w111","font":{"family":"Helvetica","size_pt":22}}"#
        ] {
            try edit { e, admission in
                _ = try e.artAddTextNative(admission: admission, pageId: page.id, specJson: spec)
                return true
            }
        }
        model.fitPage()
        try await wait { model.pageTerrain.ready == model.terrainKey && model.terrainKey != nil }
        let project = sample.output.appending(path: "Tetons PNG.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: project, ofType: "com.bettercartography.bcarto.project", for: .saveToOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        XCTAssertTrue(host.switchStudio(to: .proof))
        let session = try XCTUnwrap(host.studio.review)
        XCTAssertEqual(session.pageID, page.id)
        let proof = session.terrainProof
        proof.prepare(pageID: page.id, engine: engine)
        try await wait { proof.displayed != nil || proof.problem != nil }
        XCTAssertNil(proof.problem)
        try await sample.capture("terrain-png-fit")
        proof.inspect(CGPoint(x: 3072, y: 4096))
        try await wait { proof.displayed?.crop.scale == .pixels || proof.problem != nil }
        let reference = try XCTUnwrap(proof.displayed)
        let crop = reference.crop
        XCTAssertEqual(crop.width, crop.outputWidth)
        XCTAssertEqual(crop.height, crop.outputHeight)
        let detail = try XCTUnwrap(NSBitmapImageRep(cgImage: reference.image).representation(using: .png, properties: [:]))
        try detail.write(to: sample.output.appending(path: "terrain-png-detail.png"), options: .withoutOverwriting)

        let runner = try XCTUnwrap(StudioTerrainPNG.present(in: model, session: session, page: page))
        defer { runner.close() }
        let opening = runner.settings
        XCTAssertFalse(opening.finalOutput)
        XCTAssertEqual(opening.background, .white)
        XCTAssertEqual(runner.size.width, 7200)
        XCTAssertEqual(runner.size.height, 10800)
        XCTAssertEqual(runner.size.dpi, 300)
        runner.settings.background = .transparent
        let accepted = runner.settings
        for _ in 0..<30 where sample.window.attachedSheet == nil { try await sample.settle() }
        let sheet = try XCTUnwrap(sample.window.attachedSheet)
        @MainActor func capture(_ name: String) async throws {
            try await Task.sleep(for: .milliseconds(550))
            let image = try await StudioWindowCapture.capture(sheet)
            let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try png.write(to: sample.output.appending(path: "studio-terrain-png-\(name).png"), options: .withoutOverwriting)
        }
        try await capture("settings")
        let url = sample.output.appending(path: accepted.filename(page.name))
        // A previous valid PNG, created in this fresh root and nowhere else.
        try detail.write(to: url, options: .withoutOverwriting)
        XCTAssertNil(runner.export(to: url, replacing: true, confirming: opening, review: nil))
        XCTAssertNil(runner.export(to: url, replacing: true, confirming: accepted, review: "{}"))
        XCTAssertFalse(runner.busy)
        XCTAssertTrue(proof.open)
        let first = try XCTUnwrap(runner.export(to: url, replacing: true, confirming: accepted, review: nil),
                                  runner.message ?? "Could not start PNG export")
        let deadline = ContinuousClock.now + .seconds(40)
        while runner.checking && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(runner.writing, runner.message ?? "The writer did not start")
        XCTAssertFalse(proof.open)
        XCTAssertNil(proof.usage)
        XCTAssertNil(runner.export(to: url, replacing: true, confirming: accepted, review: nil))
        runner.stop()
        XCTAssertTrue(runner.stopping)
        await first.value
        XCTAssertFalse(runner.stopping || runner.busy)
        XCTAssertNil(runner.saved)
        XCTAssertNotNil(runner.message)
        XCTAssertEqual(try Data(contentsOf: url), detail)

        let retry = try XCTUnwrap(runner.export(to: url, replacing: true, confirming: accepted, review: nil),
                                  runner.message ?? "Could not retry PNG export")
        await retry.value
        let saved = try XCTUnwrap(runner.saved, runner.message ?? "No PNG receipt")
        XCTAssertEqual(saved.url, url)
        XCTAssertFalse(saved.beforeStop)
        let usage = saved.usage
        XCTAssertEqual(usage.revision, runner.size.revision)
        XCTAssertEqual(usage.width, 7200)
        XCTAssertEqual(usage.height, 10800)
        XCTAssertEqual(usage.dpi, 300)
        XCTAssertGreaterThan(usage.peakMemoryBytes, 0)
        XCTAssertLessThanOrEqual(usage.peakMemoryBytes, 1 << 30)
        try await capture("saved")
        runner.done()
        for _ in 0..<30 where sample.window.attachedSheet != nil { try await sample.settle() }
        XCTAssertNil(sample.window.attachedSheet)
        XCTAssertEqual(session.pageID, page.id)
        XCTAssertEqual(model.document.engine.revision(), usage.revision)
        XCTAssertTrue(host.switchStudio(to: .drawing))

        // ImageIO reads the actual file's header without expanding a 311 MB
        // bitmap in the app. Preserve the crop coordinates for pixel checks.
        let source = try XCTUnwrap(CGImageSourceCreateWithURL(url as CFURL, nil))
        let info = try XCTUnwrap(CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [String: Any])
        let png = try XCTUnwrap(info[kCGImagePropertyPNGDictionary as String] as? [String: Any])
        XCTAssertEqual(info[kCGImagePropertyPixelWidth as String] as? Int, 7200)
        XCTAssertEqual(info[kCGImagePropertyPixelHeight as String] as? Int, 10800)
        XCTAssertEqual(info[kCGImagePropertyHasAlpha as String] as? Bool, true)
        XCTAssertNotNil(png[kCGImagePropertyPNGsRGBIntent as String])
        for key in [kCGImagePropertyPNGXPixelsPerMeter, kCGImagePropertyPNGYPixelsPerMeter] {
            let density = try XCTUnwrap(png[key as String] as? NSNumber)
            XCTAssertEqual(density.doubleValue * 0.0254, 300, accuracy: 0.02)
        }
        let report = ["peakReservedBytes": usage.peakMemoryBytes, "diskBytes": usage.diskBytes,
                      "width": UInt64(crop.width), "height": UInt64(crop.height),
                      "x": UInt64(crop.x), "y": UInt64(crop.y)]
        try JSONEncoder().encode(report).write(to: sample.output.appending(path: "terrain-png-usage.json"),
                                               options: .withoutOverwriting)
    }
}

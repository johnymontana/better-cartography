// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Opt-in only. A rotated mixed plate on the private USGS sample. Keep
    /// the project and measurements next to the screenshots for repeat runs.
    @MainActor
    func checkSceneProof(_ sample: StudioSample, scene: String, view: String, camera: SceneCamera) async throws {
        try setLandmarkStudyCrop(sample.document, scene: scene, view: view)
        let document = sample.document, host = sample.controller, engine = document.engine
        let owner = engine.documentLifecycleControl(), history = try XCTUnwrap(document.undoManager)
        @MainActor func step<T>(_ action: () -> T) -> T {
            let events = history.groupsByEvent
            history.groupsByEvent = false
            history.beginUndoGrouping()
            defer { history.endUndoGrouping(); history.groupsByEvent = events }
            return action()
        }
        @MainActor func edit(_ action: (Engine, NativeEditAdmission) throws -> Bool) -> Bool {
            step {
                document.performScopedEngineEdit("Prepare terrain proof", expectedHistory: owner,
                    onError: { XCTFail(String(describing: $0)) }, action)
            }
        }
        @MainActor func wait(_ name: String, until target: () -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(180)
            while !target(), ContinuousClock.now < deadline { try await sample.settle() }
            guard target() else { throw EngineError.Failed(message: "Timed out waiting for \(name).") }
        }
        let catalog = try engine.sceneFeatures(sceneId: scene)
        let lakes = try XCTUnwrap(catalog.candidates.first { $0.name == "Lakes" })
        if !catalog.features.contains(where: { $0.layerId == lakes.layerId && $0.key == "Leigh Lake" }) {
            let add = SceneFeatureAction.add(layerId: lakes.layerId, keyColumn: "name", key: "Leigh Lake", height: .ground)
            XCTAssertTrue(edit { e, _ in try e.editSceneFeature(sceneId: scene, edit: add, expectedRevision: e.revision()) })
        }
        sample.window.makeKeyAndOrderFront(nil)
        try await sample.resize(1320, 854)
        host.layoutPreferenceChanged(enabled: true)
        host.showLayout()
        XCTAssertTrue(host.isLayoutVisible && host.switchStudio(to: .drawing))
        let model = try XCTUnwrap(host.layoutWorkspace?.model)
        if host.overlay != nil { host.dismissOverlay() }
        model.guidesVisible = false
        let page = try XCTUnwrap(step { model.addPage(LayoutPageSpec(name: "Teton Range", sizePt: [1728, 2592])) })
        let placement = TerrainPlacement(origin: try XCTUnwrap(model.gestureOrigin()), scene: scene, view: view, map: nil)
        let box = CGRect(x: 78.75, y: 275.75, width: 1570.5, height: 2040.5)
        let id = try XCTUnwrap(step { model.addTerrainFrame(placement, rect: box) })
        let frame = try engine.artTerrainFrameGet(artId: id)
        if frame.pose?.camera != camera {
            XCTAssertTrue(step { model.setTerrainFrame(frame, camera: camera, action: "Look west") })
        }
        let rotation = #"{"art_ids":["\#(id)"],"op":{"type":"rotate","angle_deg":1.25}}"#
        XCTAssertTrue(edit { e, admission in
            try e.artTransformNative(admission: admission, expectedRevision: e.revision(), requestJson: rotation)
        })
        var titles: [String] = []
        for spec in [
            #"{"at_pt":[80,179],"content":"Teton Range","font":{"family":"Georgia","size_pt":104}}"#,
            #"{"at_pt":[84,2450],"content":"WYOMING     /     LOOKING WEST     /     RELIEF  2×","font":{"family":"Helvetica","size_pt":28}}"#
        ] {
            XCTAssertTrue(edit { e, admission in
                let json = try e.artAddTextNative(admission: admission, pageId: page.id, specJson: spec)
                titles.append(try JSONDecoder().decode(LayoutArtItem.self, from: Data(json.utf8)).id)
                return true
            })
        }
        model.selectItems([id])
        model.fitPage()
        model.reviewLettering()
        let editor = try XCTUnwrap(model.lettering, model.errorMessage ?? "No label review")
        try await wait("label suggestions") { !editor.loading }
        let suggested = try XCTUnwrap(editor.report?.labels.first { $0.key == "Leigh Lake" }, editor.error ?? "No lake")
        editor.select(suggested.selectionID)
        let anchor = try XCTUnwrap(LetteringPoint.point(suggested.anchorPt))
        editor.fields.text = "LEIGH LAKE"
        editor.fields.baseline = LetteringPoint([anchor.x + 46, anchor.y - 30])
        XCTAssertTrue(step { editor.commit(.pin, in: model) }, editor.error ?? "Pin failed")
        try await wait("pin") { !editor.loading }
        XCTAssertTrue(step { editor.commit(.approve, in: model) }, editor.error ?? editor.selected?.problem ?? "Approval failed")
        try await wait("approval") { !editor.loading }
        XCTAssertTrue(editor.selected?.approved == true)
        model.lettering = nil
        try await wait("settled draft") { sample.window.attachedSheet == nil && model.pageTerrain.ready == model.terrainKey }
        let transform = try XCTUnwrap(model.pageItems.first { $0.id == id }?.transform)
        guard transform.count == 6, transform[1] != 0 else { throw EngineError.Failed(message: "Expected rotation") }
        let world = CGAffineTransform(a: transform[0], b: transform[1], c: transform[2], d: transform[3],
                                      tx: transform[4], ty: transform[5])
        func output(_ local: CGPoint) -> CGPoint {
            let point = local.applying(world)
            return CGPoint(x: point.x * 300 / 72, y: point.y * 300 / 72)
        }
        // Choose an interior shared tile corner near the approved leader.
        func seam(_ point: Double, _ length: Double) -> Double {
            let count = (length * 300 / 72).rounded()
            let n = min(floor((count - 1) / 1024), max(1, (point * count / length / 1024).rounded()))
            return n * 1024 * length / count
        }
        let corner = output(CGPoint(x: seam(anchor.x, box.width), y: seam(anchor.y, box.height)))
        let project = sample.output.appending(path: "Tetons Proof.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: project, ofType: "com.bettercartography.bcarto.project", for: .saveToOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let revision = engine.revision(), before = try titles.map { try engine.artGet(artId: $0) }
        XCTAssertTrue(host.switchStudio(to: .proof))
        let session = try XCTUnwrap(host.studio.review)
        XCTAssertEqual(session.pageID, page.id)
        let proof = session.terrainProof
        try await sample.settle()
        XCTAssertFalse(proof.open)
        proof.prepare(pageID: page.id, engine: engine)
        try await sample.settle()
        proof.stop()
        try await wait("Stop") { !proof.stopping }
        XCTAssertTrue(proof.stopped && proof.usage == nil && proof.displayed == nil, proof.problem ?? "Late proof after Stop")

        @MainActor func rendered(_ scale: TerrainProofCrop.Scale) async throws -> TerrainProofCrop {
            try await wait(scale.rawValue) { proof.displayed?.crop.scale == scale || proof.problem != nil }
            return try XCTUnwrap(proof.displayed?.crop, proof.problem ?? "No crop")
        }
        @MainActor func detail() async throws -> (TerrainProofCrop, [UInt32]) {
            proof.inspect(corner)
            let crop = try await rendered(.pixels)
            XCTAssertEqual(crop.outputWidth, crop.width)
            XCTAssertEqual(crop.outputHeight, crop.height)
            XCTAssertEqual(crop.pan(.zero).x, corner.x, accuracy: 0.51)
            XCTAssertEqual(crop.pan(.zero).y, corner.y, accuracy: 0.51)
            let image = try XCTUnwrap(proof.displayed?.image)
            let pixels = try await Task.detached { try Self.proofPixels(image) }.value
            let sampled = stride(from: 0, to: pixels.count, by: 101).map { pixels[$0] }
            XCTAssertGreaterThan(Set(sampled).count, 8, "The seam crop must contain actual ink.")
            return (crop, pixels)
        }
        proof.prepare(pageID: page.id, engine: engine)
        let fit = try await rendered(.fit)
        XCTAssertEqual(fit.width, 7200)
        XCTAssertEqual(fit.height, 10800)
        try await sample.capture("terrain-proof-fit")
        proof.scale = .physical
        let actual = try await rendered(.physical)
        XCTAssertLessThan(actual.width, fit.width)
        try await sample.capture("terrain-proof-size")
        proof.scale = .fit
        _ = try await rendered(.fit)
        let (first, pixels) = try await detail()
        let a = try XCTUnwrap(proof.usage)
        XCTAssertEqual(a.tileSide, 1024)
        XCTAssertEqual(a.frames, 1)
        XCTAssertEqual(a.dpi, 300)
        XCTAssertEqual(a.revision, revision)
        XCTAssertGreaterThan(a.diskBytes, UInt64(16_777_216 * 4))
        try await sample.capture("terrain-proof-detail")
        proof.inspect(output(anchor))
        try await wait("leader") { proof.displayed?.crop != first || proof.problem != nil }
        XCTAssertNil(proof.problem)
        try await sample.capture("terrain-proof-leader")
        proof.close()
        proof.prepare(pageID: page.id, engine: engine, tileSide: 512)
        _ = try await rendered(.fit)
        let (second, other) = try await detail()
        let b = try XCTUnwrap(proof.usage)
        XCTAssertEqual(b.tileSide, 512)
        XCTAssertGreaterThan(b.tiles, a.tiles)
        XCTAssertEqual(b.diskBytes, a.diskBytes)
        XCTAssertEqual(first, second)
        XCTAssertTrue(pixels.elementsEqual(other), "Different pixels across tile sizes")
        for usage in [a, b] {
            XCTAssertFalse(usage.warnings.contains { message in
                let warning = message.lowercased()
                return warning.contains("leader") || warning.contains("anchor") || warning.contains("leigh")
            }, usage.warnings.joined(separator: " "))
            XCTAssertGreaterThan(usage.peakMemoryBytes, 0)
            XCTAssertLessThanOrEqual(usage.peakMemoryBytes, 1 << 30)
        }
        let report = [a, b].map { usage in
            ["tileSide": UInt64(usage.tileSide), "tiles": UInt64(usage.tiles), "peakReservedBytes": usage.peakMemoryBytes,
             "diskBytes": usage.diskBytes, "x": UInt64(first.x), "y": UInt64(first.y),
             "width": UInt64(first.width), "height": UInt64(first.height)]
        }
        try JSONEncoder().encode(report).write(to: sample.output.appending(path: "proof-usage.json"), options: .withoutOverwriting)
        try await sample.resize(1120, 780)
        try await wait("resized crop") { proof.displayed?.crop != second || proof.problem != nil }
        let resized = try XCTUnwrap(proof.displayed?.crop, proof.problem ?? "No resized crop")
        XCTAssertEqual(resized.outputWidth, resized.width)
        XCTAssertEqual(resized.outputHeight, resized.height)
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(try titles.map { try engine.artGet(artId: $0) }, before)
        // Let a real edit race with another pending crop. The draft must
        // retire, even when its engine work has already completed.
        proof.inspect(.zero)
        XCTAssertTrue(step { model.apply(LayoutPagePatch(sizePt: [1728, 2600]), to: page.id, actionName: "Resize page") })
        try await wait("stale plate retirement") { proof.usage == nil && proof.displayed == nil }
        XCTAssertNotNil(proof.problem)
        XCTAssertTrue(host.switchStudio(to: .drawing))
        history.undo()
        try await document.synchronizeAgentContext(attachSelection: false)
        XCTAssertEqual(try titles.map { try engine.artGet(artId: $0) }, before)
        XCTAssertEqual(model.pages.first { $0.id == page.id }?.sizePt, [1728, 2592])
    }

    nonisolated private static func proofPixels(_ image: CGImage) throws -> [UInt32] {
        var pixels = [UInt32](repeating: 0, count: image.width * image.height)
        try pixels.withUnsafeMutableBytes { storage in
            guard let space = CGColorSpace(name: CGColorSpace.sRGB),
                  let context = CGContext(data: storage.baseAddress, width: image.width, height: image.height,
                                          bitsPerComponent: 8, bytesPerRow: image.width * 4, space: space,
                                          bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
            else { throw CocoaError(.fileReadCorruptFile) }
            context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        }
        return pixels
    }
}

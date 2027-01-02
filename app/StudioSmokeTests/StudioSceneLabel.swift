// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Metal
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Work only in the USGS sample's private document. The companion frame
    /// lives on its own sheet so the first 12 × 8 inch page can be published.
    @MainActor
    func checkSceneLabel(_ sample: StudioSample, scene: String, view: String, camera: SceneCamera) async throws {
        try setLandmarkStudyCrop(sample.document, scene: scene, view: view)
        let document = sample.document, engine = document.engine, host = sample.controller
        let owner = engine.documentLifecycleControl(), undo = try XCTUnwrap(document.undoManager)
        @MainActor func step<T>(_ body: () -> T) -> T {
            let previous = undo.groupsByEvent
            undo.groupsByEvent = false
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping(); undo.groupsByEvent = previous }
            return body()
        }
        @MainActor func featureEdit(_ action: SceneFeatureAction) -> Bool {
            step {
                document.performScopedEngineEdit("Update sample lakes", expectedHistory: owner,
                    onError: { XCTFail(String(describing: $0)) }) { e, _ in
                    try e.editSceneFeature(sceneId: scene, edit: action, expectedRevision: e.revision())
                }
            }
        }
        let catalog = try engine.sceneFeatures(sceneId: scene)
        let lakes = try XCTUnwrap(catalog.candidates.first { $0.name == "Lakes" })
        for key in ["Leigh Lake", "Jenny Lake"] {
            if !catalog.features.contains(where: { $0.layerId == lakes.layerId && $0.key == key }) {
                XCTAssertTrue(featureEdit(.add(layerId: lakes.layerId, keyColumn: "name", key: key, height: .ground)))
            }
        }
        let features = try engine.sceneFeatures(sceneId: scene).features
        let leigh = try XCTUnwrap(features.first { $0.key == "Leigh Lake" })
        let jenny = try XCTUnwrap(features.first { $0.key == "Jenny Lake" })
        sample.window.makeKeyAndOrderFront(nil)
        try await sample.resize(1320, 854)
        host.layoutPreferenceChanged(enabled: true)
        host.showLayout()
        XCTAssertTrue(host.isLayoutVisible && host.switchStudio(to: .drawing))
        let layout = try XCTUnwrap(host.layoutWorkspace?.model)
        if host.overlay != nil { host.dismissOverlay() }
        layout.guidesVisible = false
        let box = CGRect(x: 36, y: 36, width: 792, height: 504)
        @MainActor func insert(_ name: String) throws -> (String, String) {
            let page = try XCTUnwrap(step { layout.addPage(LayoutPageSpec(name: name, sizePt: [864, 576])) })
            XCTAssertEqual(page.width * 300 / 72, 3600)
            XCTAssertEqual(page.height * 300 / 72, 2400)
            let place = TerrainPlacement(origin: try XCTUnwrap(layout.gestureOrigin()), scene: scene, view: view, map: nil)
            return (page.id, try XCTUnwrap(step { layout.addTerrainFrame(place, rect: box) }))
        }
        let (pageID, id) = try insert("Leigh Lake")
        let (_, sibling) = try insert("Saved camera")
        let siblingPose = try engine.artTerrainFrameGet(artId: sibling).pose
        layout.select(pageID)
        layout.selectItems([id])
        layout.fitPage()
        @MainActor func setCamera(_ pose: SceneCamera) throws {
            let current = try engine.artTerrainFrameGet(artId: id)
            if current.pose?.camera != pose {
                XCTAssertTrue(step { layout.setTerrainFrame(current, camera: pose, action: "Change frame camera") })
            }
        }
        @MainActor func settlePage() async throws {
            let expected = try XCTUnwrap(layout.terrainKey)
            for _ in 0..<300 where layout.pageTerrain.ready != expected { try await sample.settle() }
            XCTAssertEqual(layout.pageTerrain.ready, expected, layout.pageTerrain.warnings.joined(separator: " "))
            try await sample.settle()
        }
        @MainActor func ready(_ editor: TerrainLettering) async throws -> TerrainLabelReview {
            for _ in 0..<300 where editor.loading { try await sample.settle() }
            let item = try XCTUnwrap(editor.selected, editor.error ?? "Expected a label target.")
            try await settlePage()
            return item
        }
        @MainActor func open() async throws -> TerrainLettering {
            try await settlePage()
            host.reviewTerrainLabels(nil)
            let editor = try XCTUnwrap(layout.lettering, layout.errorMessage ?? "Expected Label Review")
            _ = try await ready(editor)
            let label = try XCTUnwrap(editor.report?.labels.first { $0.featureId == leigh.featureId })
            editor.select(label.selectionID)
            return editor
        }
        @MainActor func close() async throws {
            let dismissed = try XCTUnwrap(layout.lettering)
            layout.lettering = nil
            XCTAssertTrue(dismissed.stale)
            XCTAssertFalse(dismissed.ready)
            for _ in 0..<25 where sample.window.attachedSheet != nil { try await sample.settle() }
            XCTAssertNil(sample.window.attachedSheet)
        }
        @MainActor func capture(_ name: String) async throws {
            try await Task.sleep(for: .milliseconds(540))
            let image = try await StudioWindowCapture.capture(try XCTUnwrap(sample.window.attachedSheet))
            let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try png.write(to: sample.output.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
        }

        try setCamera(camera)
        let editor = try await open()
        let proposal = try XCTUnwrap(editor.selected)
        XCTAssertNil(proposal.id)
        XCTAssertEqual(proposal.visibility, .clear)
        let anchor = try XCTUnwrap(LetteringPoint.point(proposal.anchorPt))
        let origin = try XCTUnwrap(editor.fields.baseline.position)
        let revision = engine.revision()
        editor.fields.text = "LEIGH LAKE"
        editor.fields.priority = "50"
        let target = CGPoint(x: anchor.x + 58, y: anchor.y - 38)
        editor.move(.text, by: CGSize(width: target.x - origin.x, height: target.y - origin.y))
        editor.endMove()
        editor.enableBend(true)
        let initialBend = try XCTUnwrap(editor.fields.bend.position)
        editor.move(.bend, by: CGSize(width: anchor.x + 26 - initialBend.x, height: target.y - 4 - initialBend.y))
        editor.endMove()
        let baseline = try XCTUnwrap(editor.fields.baseline.values), bend = try XCTUnwrap(editor.fields.bend.values)
        XCTAssertEqual(engine.revision(), revision)
        try await capture("lettering-draft")
        XCTAssertTrue(step { editor.commit(.pin, in: layout) }, editor.error ?? "Pin failed")
        let pin = try await ready(editor)
        XCTAssertTrue(pin.pinned && !pin.approved)
        XCTAssertEqual(pin.baselinePt, baseline)
        XCTAssertEqual(pin.bendPt, bend)
        XCTAssertTrue(step { editor.commit(.approve, in: layout) }, editor.error ?? pin.problem ?? "Approval failed")
        let approved = try await ready(editor)
        XCTAssertTrue(approved.approved)
        XCTAssertEqual(approved.approvedAnchorPt, approved.anchorPt)
        try await close()
        layout.selectItems([])
        try await sample.settle()
        try await sample.capture("lettering-pinned")
        let atTwo = try letteringHeights(layout, box: box, label: approved)
        let output = sample.output.appending(path: "Tetons Lettering.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: output, ofType: "com.bettercartography.bcarto.project", for: .saveToOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }

        layout.selectItems([id])
        var one = camera
        one.exaggeration = 1
        try setCamera(one)
        let changed = try await open()
        let pending = try XCTUnwrap(changed.selected)
        XCTAssertEqual(pending.baselinePt, baseline)
        XCTAssertEqual(pending.bendPt, bend)
        XCTAssertEqual(pending.approvedAnchorPt, approved.approvedAnchorPt)
        XCTAssertFalse(pending.approved)
        XCTAssertNotEqual(pending.anchorPt, pending.approvedAnchorPt)
        try await capture("leader-proposal")
        XCTAssertTrue(step { changed.commit(.approve, in: layout) }, changed.error ?? pending.problem ?? "Approval failed")
        let revised = try await ready(changed)
        XCTAssertEqual(revised.approvedAnchorPt, pending.anchorPt)
        XCTAssertEqual(revised.boundsPt, approved.boundsPt)
        try await close()
        let atOne = try letteringHeights(layout, box: box, label: revised)
        for (a, b) in zip(atOne, atTwo) { XCTAssertEqual(a, b, accuracy: 0.5) }
        for heights in [atOne, atTwo] {
            XCTAssertEqual(try XCTUnwrap(heights.first), try XCTUnwrap(heights.last), accuracy: 1)
        }
        let measurements = ["oneXHeightPt": atOne, "twoXHeightPt": atTwo, "pixelsPerPoint": [2.0, 4.0]]
        try JSONEncoder().encode(measurements).write(to: sample.output.appending(path: "lettering.json"),
                                                     options: .withoutOverwriting)
        var west = camera
        west.headingDeg = 90
        try setCamera(west)
        let hidden = try await open()
        let occluded = try XCTUnwrap(hidden.selected)
        XCTAssertEqual(occluded.visibility, .occluded)
        XCTAssertNil(occluded.anchorPt)
        XCTAssertEqual(occluded.text, "LEIGH LAKE")
        XCTAssertEqual(occluded.baselinePt, baseline)
        XCTAssertFalse(occluded.approved || hidden.commit(.approve, in: layout))
        try await capture("leader-hidden")
        try await close()
        undo.undo()
        let restored = try await open()
        XCTAssertEqual(restored.selected?.baselinePt, baseline)
        XCTAssertEqual(restored.selected?.bendPt, bend)
        XCTAssertTrue(restored.selected?.approved == true)
        XCTAssertTrue(featureEdit(.visible(featureId: leigh.featureId, visible: false)))
        XCTAssertFalse(restored.validate(in: layout))
        XCTAssertFalse(restored.commit(.detach, in: layout))
        try await close()

        let missing = try await open()
        let kept = try XCTUnwrap(missing.selected)
        XCTAssertEqual(kept.text, "LEIGH LAKE")
        XCTAssertEqual(kept.featureId, leigh.featureId)
        XCTAssertEqual(kept.baselinePt, baseline)
        XCTAssertFalse(kept.approved || kept.canApprove)
        XCTAssertTrue(step { missing.commit(.relink(jenny.featureId), in: layout) })
        let relinked = try await ready(missing)
        XCTAssertEqual(relinked.text, kept.text)
        XCTAssertEqual(relinked.baselinePt, baseline)
        XCTAssertEqual(relinked.featureId, jenny.featureId)
        XCTAssertFalse(relinked.approved)
        XCTAssertTrue(step { missing.commit(.suppress, in: layout) })
        let suppressed = try await ready(missing)
        XCTAssertTrue(suppressed.suppressed)
        XCTAssertTrue(step { missing.commit(.suppress, in: layout) })
        _ = try await ready(missing)
        XCTAssertTrue(step { missing.commit(.reset, in: layout) })
        let reset = try await ready(missing)
        XCTAssertFalse(reset.pinned)
        XCTAssertNil(reset.bendPt)
        try await close()
        undo.undo()
        let manual = try await openAfterRelink(layout, sample: sample, id: relinked.id)
        XCTAssertEqual(manual.selected?.baselinePt, baseline)
        XCTAssertEqual(manual.selected?.bendPt, bend)
        XCTAssertTrue(step { manual.commit(.detach, in: layout) })
        XCTAssertTrue(layout.pageItems.contains { $0.kind == .text })
        undo.undo()
        XCTAssertFalse(layout.pageItems.contains { $0.kind == .text })
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: sibling).pose, siblingPose)
        let control = try TerrainOperationControl.forSceneMaterial(), finalRevision = engine.revision()
        let other = try await Task.detached {
            try engine.reviewTerrainLabels(artId: sibling, expectedRevision: finalRevision, control: control)
        }.value
        XCTAssertTrue(other.report().labels.allSatisfy { $0.id == nil })
    }

    @MainActor
    private func openAfterRelink(_ layout: LayoutWorkspaceModel, sample: StudioSample, id: String?) async throws -> TerrainLettering {
        layout.reviewLettering()
        let editor = try XCTUnwrap(layout.lettering)
        for _ in 0..<300 where editor.loading { try await sample.settle() }
        let row = try XCTUnwrap(editor.report?.labels.first { $0.id == id })
        editor.select(row.selectionID)
        return editor
    }

    @MainActor
    private func letteringHeights(_ layout: LayoutWorkspaceModel, box: CGRect, label: TerrainLabelReview) throws -> [Double] {
        let bounds = try XCTUnwrap(label.boundsPt)
        guard bounds.count == 4, bounds.allSatisfy(\.isFinite) else {
            throw EngineError.Failed(message: "Missing label bounds.")
        }
        let page = try XCTUnwrap(layout.selectedPage)
        let size = CGSize(width: page.width, height: page.height)
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice()), queue = try XCTUnwrap(device.makeCommandQueue())
        let renderer = LayoutPageRenderer(engine: layout.document.engine, queue: queue)
        renderer.request = LayoutPageDrawRequest(page: page, pasteboard: LayoutPasteboard(zoom: 1),
            generation: layout.document.state.pageGeneration, mapGeneration: layout.document.state.refreshGeneration,
            terrainGeneration: layout.pageTerrain.generation)
        return try [2.0, 4.0].map { scale in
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
            // Exclude the leader and halo at the left edge. Count rows of
            // opaque label ink in the word, in physical points.
            let x = Int((box.minX + bounds[0] + 4) * scale)
            let y = Int((box.minY + bounds[1]) * scale)
            let width = Int((bounds[2] - bounds[0] - 6) * scale)
            let height = Int(ceil((bounds[3] - bounds[1]) * scale)) + 1
            guard x > 0, y > 0, width > 0, height > 0, x + width < texture.width, y + height < texture.height else {
                throw EngineError.Failed(message: "Label bounds fell outside the test page.")
            }
            var pixels = [UInt32](repeating: 0, count: width * height)
            pixels.withUnsafeMutableBytes { buffer in
                if let address = buffer.baseAddress {
                    texture.getBytes(address, bytesPerRow: width * 4,
                                     from: MTLRegionMake2D(x, y, width, height), mipmapLevel: 0)
                }
            }
            let rows = Set(pixels.indices.filter { pixels[$0] == 0xff1a2738 }.map { $0 / width })
            let first = try XCTUnwrap(rows.min()), last = try XCTUnwrap(rows.max())
            let measured = Double(last - first + 1) / scale
            XCTAssertGreaterThan(measured, 5)
            XCTAssertLessThan(measured, 12)
            return measured
        }
    }
}

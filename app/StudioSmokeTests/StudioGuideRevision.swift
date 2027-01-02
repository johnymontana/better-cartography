// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Only the bundled public-domain USGS sample. The approvals below are
    /// test inputs for this clip, never persisted as authorization for a user.
    @MainActor
    func checkGuideRevision(document: MapDocument, output: URL, scene: String, profile: String,
                            water: String, camera: SceneCamera) async throws {
        let engine = document.engine
        let owner = engine.documentLifecycleControl()
        let undo = try XCTUnwrap(document.undoManager)
        func edit(_ body: () -> Bool) throws {
            let previous = undo.groupsByEvent
            undo.groupsByEvent = false
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping(); undo.groupsByEvent = previous }
            guard body() else { throw EngineError.Failed(message: "Expected an edit to the test map.") }
        }
        func review(_ layer: String, revised: Bool = false) throws -> SceneTransferApproval {
            let plan = try engine.sceneTransferPlan(sceneId: scene, profileId: profile, expectedRevision: engine.revision())
            var approval = plan.template
            guard plan.elements.count == 2, approval.layers.count == 2,
                  plan.elements.contains(where: { $0.name == "Relief" && $0.mode == "Preserve" }),
                  plan.elements.contains(where: { $0.layerId == layer && $0.mode == "Bake" }) else {
                throw EngineError.Failed(message: "Unexpected layers in the sample transfer.")
            }
            for (index, item) in plan.elements.enumerated() {
                if let reason = item.blocker { throw EngineError.Failed(message: reason) }
                if item.layerId == layer {
                    approval.layers[index].attribution = "U.S. Geological Survey, National Hydrography Dataset"
                        + (revised ? " with a synthetic Jenny Lake test edit" : "")
                }
                approval.layers[index].lossesConfirmed = true
                approval.layers[index].rightsConfirmed = true
                approval.layers[index].siteReviewed = true
            }
            _ = try engine.checkSceneTransfer(sceneId: scene, profileId: profile,
                                              expectedRevision: engine.revision(), approval: approval)
            return approval
        }
        func probe(_ folder: String, _ approval: SceneTransferApproval) async throws -> SceneBuildReport {
            let build = SceneBuildModel()
            let path = output.appending(path: folder, directoryHint: .isDirectory)
            await build.run(.build(path, approval), engine: engine, scene: scene,
                            profile: profile, revision: engine.revision())?.value
            let report = try XCTUnwrap(build.report, build.message ?? "No guide proof")
            XCTAssertEqual(Set(report.products.map(\.name)), ["probe.glb", "proof.png", "measurement.json"])
            XCTAssertEqual(try engine.verifySceneBuild(folder: path.path).products, report.products)
            XCTAssertEqual(try engine.sceneViews(sceneId: scene).views.first?.pose.camera, camera)
            return report
        }
        let originalReview = try review(water)
        if FileManager.default.fileExists(atPath: output.appending(path: "RunScenes").path) {
            for phase in ["terrain model", "guide proof"] {
                let pending = SceneBuildModel()
                let path = output.appending(path: "Stopped " + phase, directoryHint: .isDirectory)
                let task = try XCTUnwrap(pending.run(.build(path, originalReview), engine: engine,
                    scene: scene, profile: profile, revision: engine.revision()))
                let deadline = ContinuousClock.now.advanced(by: .seconds(60))
                var observed = false
                while pending.waiting && ContinuousClock.now < deadline {
                    if engine.jobList().contains(where: {
                        $0.operationId == "terrain.scene.run_guide_probe" && $0.state == .running &&
                            $0.progress?.stage == phase
                    }) {
                        observed = true
                        break
                    }
                    try await Task.sleep(for: .milliseconds(1))
                }
                let stop = ContinuousClock.now
                pending.stop()
                let acknowledged = stop.duration(to: .now)
                await task.value
                print("Stop during \(phase), UI request \(acknowledged), worker returned \(stop.duration(to: .now))")
                XCTAssertTrue(observed, pending.message ?? "Did not observe \(phase)")
                XCTAssertNil(pending.report)
                XCTAssertFalse(pending.waiting)
                XCTAssertFalse(FileManager.default.fileExists(atPath: path.path))
            }
        }
        let original = try await probe("Original", originalReview)
        document.state.selectedLayerIDs = [water]
        let editor = GeographicEditModel(document: document)
        await editor.load()?.value
        editor.draft.name = "Practice lakes"
        editor.draft.key = "gnis_id"
        await editor.preview()?.value
        _ = try XCTUnwrap(editor.review, editor.status ?? "No editable preview")
        try edit { editor.apply() }
        let fork = editor.layerID
        XCTAssertNotEqual(water, fork)
        try edit {
            document.performScopedEngineEdit("Link Practice Lakes", expectedHistory: owner,
                onError: { XCTFail(String(describing: $0)) }) { engine, _ in
                try engine.setSceneAppearance(sceneId: scene, palette: "alpine", shaded: true,
                    waterLayerId: fork, waterVisible: true, expectedRevision: engine.revision())
            }
        }
        func refreshProfile() throws {
            let catalog = try engine.sceneProfiles(sceneId: scene)
            let previous = try XCTUnwrap(catalog.profiles.first { $0.profileId == profile })
            XCTAssertTrue(previous.stale)
            var settings = previous.settings
            settings.layers = catalog.layers.map {
                ProfileLayerRule(layerId: $0.layerId, required: $0.role == "Terrain",
                                 mode: $0.layerId == fork ? "bake" : "preserve")
            }
            try edit {
                document.performScopedEngineEdit("Review Guide Page", expectedHistory: owner,
                    onError: { XCTFail(String(describing: $0)) }) { engine, _ in
                    _ = try engine.editSceneProfile(sceneId: scene,
                        edit: .update(profileId: profile, name: previous.name, settings: settings),
                        expectedRevision: catalog.revision)
                    return true
                }
            }
        }
        try refreshProfile()
        let initialReview = try review(fork)
        let before = try await probe("Before", initialReview)
        func digest(_ report: SceneBuildReport, _ name: String) throws -> String {
            try XCTUnwrap(report.products.first { $0.name == name }).sha256
        }
        for file in ["probe.glb", "proof.png"] {
            XCTAssertEqual(try digest(original, file), try digest(before, file))
        }

        await editor.load()?.value
        let jenny = try XCTUnwrap(editor.inspection?.features.first { $0.sources.contains("01590084") })
        editor.draft.action = .move
        editor.draft.id = jenny.id
        // Synthetic Jenny Lake revision from Lakes-Jenny-B.geojson (GNIS 01590084).
        editor.draft.vertex = 46
        editor.draft.x = "-110.72066"
        editor.draft.y = "43.765085"
        await editor.preview()?.value
        _ = try XCTUnwrap(editor.review, editor.status ?? "No shoreline preview")
        try edit { editor.apply() }
        XCTAssertEqual(fork, editor.layerID)
        XCTAssertThrowsError(try engine.validateSceneBuild(sceneId: scene, profileId: profile,
                                                            expectedRevision: engine.revision()))
        try refreshProfile()
        XCTAssertThrowsError(try engine.checkSceneTransfer(sceneId: scene, profileId: profile,
            expectedRevision: engine.revision(), approval: initialReview))
        let after = try await probe("After", review(fork, revised: true))
        XCTAssertNotEqual(before.fingerprint, after.fingerprint)
        for file in ["probe.glb", "proof.png"] {
            XCTAssertNotEqual(try digest(before, file), try digest(after, file))
        }
        for (name, report) in [("Original", original), ("Before", before)] {
            XCTAssertEqual(try engine.verifySceneBuild(folder: output.appending(path: name).path).products, report.products)
        }
        let revised = output.appending(path: "Jenny revised.bcarto", directoryHint: .isDirectory)
        let revision = engine.revision()
        let result = try await Task.detached {
            try engine.saveProtectedSceneCopy(documentId: engine.documentId(), expectedRevision: revision,
                                              destination: revised.path)
        }.value
        XCTAssertTrue(result.verified)
    }
}

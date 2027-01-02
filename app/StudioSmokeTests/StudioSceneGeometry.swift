// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// The sole terrain approval is for this private copy of the bundled
    /// USGS fixture. No decision is saved or applied to another profile.
    @MainActor
    func checkSceneGeometry(_ sample: StudioSample, model: StudioSceneModel,
                            scene: String, view: String) async throws {
        let doc = sample.document
        let engine = doc.engine
        let owner = engine.documentLifecycleControl()
        let catalog = try engine.sceneProfiles(sceneId: scene)
        let draft = StudioProfileDraft(catalog: catalog, views: try engine.sceneViews(sceneId: scene).views,
                                       owner: owner, id: "")
        XCTAssertEqual(draft.settings.target, "model")
        XCTAssertEqual(draft.settings.heightFactor, 1)
        XCTAssertNil(draft.settings.viewId)
        draft.settings.pivotM = 3005
        let undo = try XCTUnwrap(doc.undoManager)
        var profileID: String?
        var previousApproval: SceneTransferApproval?
        var hashes: [String] = []
        for name in ["Full scene", "Geometry", "Geometry with view", "Geometry 2x"] {
            let revision = engine.revision()
            if name == "Geometry" {
                draft.settings.clip = TerrainSceneExtent(minX: 512685, minY: 4832715, maxX: 527685, maxY: 4844715)
            }
            if name == "Geometry with view" { draft.settings.viewId = view }
            if name == "Geometry 2x" { draft.settings.heightFactor = 2 }
            let edit = profileID.map {
                SceneProfileEdit.update(profileId: $0, name: "Tetons terrain", settings: draft.settings)
            } ?? .create(name: "Tetons terrain", settings: draft.settings)
            let byEvent = undo.groupsByEvent
            undo.groupsByEvent = false
            undo.beginUndoGrouping()
            let changed = doc.performScopedEngineEdit("Review Terrain Geometry", expectedHistory: owner,
                onError: { XCTFail(String(describing: $0)) }) { engine, _ in
                let saved = try engine.editSceneProfile(sceneId: scene, edit: edit, expectedRevision: revision)
                profileID = saved ?? profileID
                return engine.revision() != revision
            }
            undo.endUndoGrouping()
            undo.groupsByEvent = byEvent
            XCTAssertTrue(changed)
            model.refresh()
            let profile = try XCTUnwrap(profileID)
            let current = engine.revision()
            let build = SceneBuildModel()
            await build.run(.validateGeometry, engine: engine, scene: scene, profile: profile, revision: current)?.value
            if name == "Full scene" {
                XCTAssertTrue(build.failed)
                XCTAssertNil(build.validation)
                XCTAssertTrue(build.message?.contains("512,000") == true, build.message ?? "Missing sample limit")
                continue
            }
            let checked = try XCTUnwrap(build.validation, build.message ?? "Expected a valid geometry clip")
            let plan = try engine.sceneTransferPlan(sceneId: scene, profileId: profile, expectedRevision: current)
            let terrain = try XCTUnwrap(plan.elements.firstIndex { $0.name == "Relief" && $0.mode == "Preserve" })
            guard plan.elements.count == 2, plan.template.layers.count == 2,
                  plan.elements[terrain].role == "Terrain", plan.elements[terrain].required,
                  plan.elements.contains(where: { $0.name == "Lakes" && $0.mode == "Omit" }) else {
                throw EngineError.Failed(message: "Unexpected terrain or water in the sample geometry review.")
            }
            let folder = sample.output.appending(path: name, directoryHint: .isDirectory)
            if let previousApproval {
                XCTAssertThrowsError(try engine.checkSceneTransfer(sceneId: scene, profileId: profile,
                    expectedRevision: current, approval: previousApproval))
            } else {
                await build.run(.geometry(folder, plan.template), engine: engine, scene: scene,
                                profile: profile, revision: current)?.value
                XCTAssertTrue(build.failed)
                XCTAssertNil(build.report)
                XCTAssertFalse(FileManager.default.fileExists(atPath: folder.path))
            }
            var approval = plan.template
            for index in approval.layers.indices { approval.layers[index].lossesConfirmed = true }
            approval.layers[terrain].rightsConfirmed = true
            approval.layers[terrain].siteReviewed = true
            _ = try engine.checkSceneTransfer(sceneId: scene, profileId: profile,
                                              expectedRevision: current, approval: approval)
            previousApproval = approval
            await build.run(.geometry(folder, approval), engine: engine, scene: scene,
                            profile: profile, revision: current)?.value
            let report = try XCTUnwrap(build.report, build.message ?? "No geometry receipt")
            XCTAssertEqual(report.fingerprint, checked.fingerprint)
            XCTAssertEqual(Set(report.products.map(\.name)), ["terrain.glb", "credits.json"])
            let metrics = try XCTUnwrap(report.glb)
            XCTAssertEqual(metrics.heightFactor, draft.settings.heightFactor)
            XCTAssertEqual(metrics.pivotM, draft.settings.pivotM)
            XCTAssertEqual(metrics.originM.count, 3)
            XCTAssertGreaterThan(metrics.triangles, 0)
            XCTAssertGreaterThan(metrics.vertices, 0)
            XCTAssertGreaterThan(metrics.decodedBytes, 0)
            XCTAssertLessThanOrEqual(metrics.maxCoordinateErrorM, 0.01)
            XCTAssertEqual(metrics.maxSimplificationErrorM, 0)
            let verified = try await Task.detached { try engine.verifySceneBuild(folder: folder.path) }.value
            XCTAssertEqual(verified.glb, metrics)
            XCTAssertEqual(verified.products, report.products)
            XCTAssertEqual(engine.revision(), current)
            hashes.append(try XCTUnwrap(report.products.first { $0.name == "terrain.glb" }).sha256)
            if name == "Geometry" {
                let profile = try XCTUnwrap(try engine.sceneProfiles(sceneId: scene).profiles.first {
                    $0.profileId == report.profileId
                })
                try await captureSceneExport(sample, model: model, profile: profile, build: build,
                                             filename: "studio-scene-geometry.png")
            }
        }
        XCTAssertEqual(hashes[0], hashes[1], "A saved camera must not affect geometry.")
        XCTAssertNotEqual(hashes[1], hashes[2], "Explicit exaggeration must change the mesh.")
    }

    @MainActor
    func captureSceneExport(_ sample: StudioSample, model: StudioSceneModel, profile: PublishedSceneProfile,
                            build: SceneBuildModel, filename: String) async throws {
        let content = SceneGeometrySheet(model: model, scene: try XCTUnwrap(model.selected),
            profile: profile, revision: try XCTUnwrap(build.report?.revision), build: build)
        try await capturePublishingSheet(content, sample: sample, filename: filename)
    }

    @MainActor
    func capturePublishingSheet<Content: View>(_ content: Content, sample: StudioSample, filename: String) async throws {
        let sheet = NSWindow(contentViewController: NSHostingController(rootView: content))
        sample.window.beginSheet(sheet, completionHandler: nil)
        defer { sample.window.endSheet(sheet) }
        try await sample.settle()
        let image = try await StudioWindowCapture.capture(sheet)
        let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
        try png.write(to: sample.output.appending(path: filename), options: .withoutOverwriting)
    }
}

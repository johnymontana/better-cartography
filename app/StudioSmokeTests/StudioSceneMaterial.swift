// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Only the protected sample's unsaved copy, after the other scene checks.
    /// The public USGS reach is a line fixture for the route representation.
    @MainActor
    func prepareSampleModel(_ sample: StudioSample, model: StudioSceneModel, scene: String,
                            view: String? = nil) throws -> (PublishedSceneProfile, String, String) {
        let document = sample.document
        let engine = document.engine
        let owner = engine.documentLifecycleControl()
        let undo = try XCTUnwrap(document.undoManager)
        func edit(_ action: (Engine) throws -> Bool) throws {
            let previous = undo.groupsByEvent
            undo.groupsByEvent = false
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping(); undo.groupsByEvent = previous }
            let changed = document.performScopedEngineEdit("Prepare Sample Materials", expectedHistory: owner,
                onError: { XCTFail(String(describing: $0)) }) { engine, _ in try action(engine) }
            guard changed else { throw EngineError.Failed(message: "Expected an edit in the sample scene.") }
        }

        let features = try engine.sceneFeatures(sceneId: scene)
        let rivers = try XCTUnwrap(features.candidates.first { $0.name == "Rivers" })
        let route = SceneFeatureAction.add(layerId: rivers.layerId, keyColumn: "gnis_id", key: "01598653", height: .ground)
        if features.features.isEmpty {
            try edit { try $0.editSceneFeature(sceneId: scene, edit: route, expectedRevision: features.revision) }
        } else {
            guard features.features.count == 1, let linked = features.features.first,
                  linked.layerId == rivers.layerId, linked.keyColumn == "gnis_id", linked.key == "01598653",
                  linked.mode == "ground", linked.visible, !linked.suppressed else {
                throw EngineError.Failed(message: "Unexpected linked feature in the sample map.")
            }
        }
        let catalog = try engine.sceneProfiles(sceneId: scene)
        let draft = StudioProfileDraft(catalog: catalog, views: [], owner: owner, id: "")
        let lakes = try XCTUnwrap(catalog.layers.first { $0.name == "Lakes" && $0.role == "Water" })
        // 768 × 512 native 30 m sample centres, including both ends.
        draft.settings.clip = TerrainSceneExtent(minX: 508665, minY: 4833015, maxX: 531675, maxY: 4848345)
        draft.settings.viewId = view
        draft.settings.pivotM = 3005
        draft.settings.triangleLimit = 2_000_000
        for index in draft.settings.layers.indices {
            let id = draft.settings.layers[index].layerId
            if id == lakes.layerId { draft.settings.layers[index].mode = "bake" }
            if id == rivers.layerId { draft.settings.layers[index].mode = "preserve" }
        }
        let name = view == nil ? "Tetons · Water and Cascade Creek" : "Tetons · Artist Kit"
        var profileID: String?
        try edit { engine in
            profileID = try engine.editSceneProfile(sceneId: scene,
                edit: .create(name: name, settings: draft.settings),
                expectedRevision: catalog.revision)
            return profileID != nil
        }
        model.refresh()
        let id = try XCTUnwrap(profileID)
        let profile = try XCTUnwrap(try engine.sceneProfiles(sceneId: scene).profiles.first { $0.profileId == id })
        return (profile, lakes.layerId, rivers.layerId)
    }

    @MainActor
    func sampleTransferApproval(_ plan: SceneTransferPlan, lakes: String, rivers: String) throws -> SceneTransferApproval {
        var approval = plan.template
        guard plan.elements.count == 3, approval.layers.count == 3,
              plan.elements.contains(where: { $0.name == "Relief" && $0.role == "Terrain" && $0.mode == "Preserve" }),
              plan.elements.contains(where: { $0.layerId == lakes && $0.role == "Water mask" && $0.mode == "Bake" }),
              plan.elements.contains(where: { $0.layerId == rivers && $0.role == "Route" && $0.mode == "Preserve" }) else {
            throw EngineError.Failed(message: "Unexpected components in the public fixture.")
        }
        for (index, item) in plan.elements.enumerated() {
            if let reason = item.blocker { throw EngineError.Failed(message: reason) }
            if item.layerId == rivers || item.layerId == lakes {
                approval.layers[index].attribution = "U.S. Geological Survey, National Hydrography Dataset"
            }
            approval.layers[index].rightsConfirmed = true
            approval.layers[index].lossesConfirmed = true
            approval.layers[index].siteReviewed = true
        }
        return approval
    }

    @MainActor
    func checkSceneMaterial(_ sample: StudioSample, model: StudioSceneModel, scene: String) async throws {
        let (profile, lakes, rivers) = try prepareSampleModel(sample, model: model, scene: scene)
        let id = profile.profileId
        let engine = sample.document.engine
        let revision = engine.revision()
        XCTAssertThrowsError(try engine.validateSceneGlb(sceneId: scene, profileId: id, expectedRevision: revision))

        var previous: SceneTransferApproval?
        var hashes = Set<String>()
        var terrain: SceneGlbMetrics?
        for material in [SceneGlbMaterial.relightable, .baked] {
            let build = SceneBuildModel()
            await build.run(.validateMaterial(material), engine: engine, scene: scene, profile: id,
                            revision: revision)?.value
            let checked = try XCTUnwrap(build.validation, build.message ?? "Missing material validation")
            XCTAssertEqual(checked.fingerprint, profile.fingerprint)
            let plan = try engine.sceneMaterialPlan(sceneId: scene, profileId: id, expectedRevision: revision,
                                                    material: material)
            let folder = sample.output.appending(path: material.title, directoryHint: .isDirectory)
            // A blank review or a review for the other lighting mode must
            // fail at the writer boundary, before creating any folder.
            await build.run(.geometry(folder, previous ?? plan.template, material: material), engine: engine,
                            scene: scene, profile: id, revision: revision)?.value
            XCTAssertTrue(build.failed)
            XCTAssertNil(build.report)
            XCTAssertFalse(FileManager.default.fileExists(atPath: folder.path))
            let approval = try sampleTransferApproval(plan, lakes: lakes, rivers: rivers)
            _ = try engine.checkSceneMaterialTransfer(sceneId: scene, profileId: id, expectedRevision: revision,
                                                       material: material, approval: approval)
            previous = approval
            await build.run(.geometry(folder, approval, material: material), engine: engine, scene: scene,
                            profile: id, revision: revision)?.value
            let report = try XCTUnwrap(build.report, build.message ?? "Missing textured GLB")
            XCTAssertEqual(report.fingerprint, checked.fingerprint)
            XCTAssertEqual(Set(report.products.map(\.name)), ["terrain.glb", "credits.json"])
            hashes.insert(try XCTUnwrap(report.products.first { $0.name == "terrain.glb" }).sha256)
            let metrics = try XCTUnwrap(report.glb)
            if let terrain { XCTAssertEqual(metrics, terrain) }
            terrain = metrics
            XCTAssertEqual(metrics.vertices, 393_216)
            XCTAssertEqual(metrics.triangles, 783_874)
            XCTAssertEqual(metrics.maxSimplificationErrorM, 0)
            let components = try XCTUnwrap(report.components)
            XCTAssertEqual(components.material, material)
            XCTAssertTrue(components.water)
            XCTAssertEqual(components.waterVertices, metrics.vertices)
            XCTAssertEqual(components.waterTriangles, metrics.triangles)
            XCTAssertEqual(components.routes, 1)
            XCTAssertGreaterThan(components.routeTriangles, 0)
            XCTAssertGreaterThan(components.routeVertices, 0)
            XCTAssertEqual(components.textureBytes, 393_216 * 4 * 2)
            let verified = try await Task.detached { try engine.verifySceneBuild(folder: folder.path) }.value
            XCTAssertEqual(verified.glb, metrics)
            XCTAssertEqual(verified.components, components)
            XCTAssertEqual(verified.products, report.products)
            XCTAssertEqual(engine.revision(), revision)
            try await captureSceneExport(sample, model: model, profile: profile, build: build,
                filename: material == .baked ? "studio-scene-painted.png" : "studio-scene-material.png")
        }
        XCTAssertEqual(hashes.count, 2, "Baked and relightable materials must differ.")
    }
}

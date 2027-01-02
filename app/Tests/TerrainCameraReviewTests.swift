// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct TerrainCameraReviewTests {
    private let camera = SceneCamera(targetEM: 100, targetNM: 200, targetHM: 20, headingDeg: 270,
                                    depressionDeg: 25, widthM: 5000, pivotM: 20, exaggeration: 2)

    @Test func pointStatusNeverBorrowsVisibilityFromAreaSamples() {
        let statuses: [SceneVisibility] = [.clear, .occluded, .outside, .unknown, .borderline]
        let sampled = SceneVisibilityCounts(clear: 95, occluded: 2, outside: 1, unknown: 1, borderline: 1)
        let points = statuses.enumerated().map { index, status in
            SceneAnchorReview(featureId: "\(index)", eastingM: 25, northingM: 48, derived: true,
                              status: status, x: nil, y: nil, area: sampled)
        }
        var view = SceneCameraCandidate(name: "Current", camera: camera, anchors: points, water: sampled, rgba: Data())
        #expect(view.clearCount == 1)
        #expect(view.status(for: "missing") == .unknown)
        #expect(view.status(for: "1") == .occluded)
        #expect(Set(statuses.map(\.title)).count == 5)
        #expect(Set(statuses.map(\.symbol)).count == 5)
        #expect(sampled.sampleCount == 100)
        #expect(sampled.occludedShare == 0.02)
        let empty = SceneVisibilityCounts(clear: 0, occluded: 0, outside: 0, unknown: 0, borderline: 0)
        #expect(empty.occludedShare == nil)
        #expect(view.viewpoint == "From east")
        view.camera.headingDeg = 90
        #expect(view.viewpoint == "From west")
    }

    @Test func onlyEligibleFeaturesCanEnterAnEightPointBrief() {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let revision = document.engine.revision()
        let frame = TerrainFrameInfo(artId: "frame", pageId: "page", sceneId: "scene", viewId: "view",
            sceneName: "Range", viewName: "Valley", width: 300, height: 200, revision: revision,
            pose: SavedViewPose(camera: camera, crop: nil, showColors: true), problem: nil,
            viewLocked: false, localCamera: false, requiredFeatureIds: [])
        func item(_ name: String, _ role: String = "Area", mode: String = "ground",
                  visible: Bool = true, suppressed: Bool = false) -> SceneFeatureSummary {
            SceneFeatureSummary(featureId: name, layerId: "lakes", keyColumn: "name", key: name,
                                role: role, mode: mode, metres: 0, visible: visible, suppressed: suppressed)
        }
        let blocked = [item("hidden", visible: false), item("pending", suppressed: true), item("path", "Route"),
                       item("tower", "Marker", mode: "relative")]
        let available = [item("point", "Marker")] + (1...8).map { item("area \($0)") }
        let catalog = SceneFeatureCatalog(revision: revision, candidates: [], features: blocked + available)
        let review = TerrainFrameReview(frame: frame, catalog: catalog, owner: document.engine.documentLifecycleControl())
        for feature in blocked + [item("different scene")] { review.require(feature, selected: true) }
        #expect(review.required.isEmpty)
        for feature in available { review.require(feature, selected: true) }
        #expect(review.features == Array(available.prefix(8)))
        review.require(available[0], selected: false)
        review.require(available[8], selected: true)
        #expect(review.features == Array(available.dropFirst()))

        let model = LayoutWorkspaceModel(document: document)
        model.terrainReview = review
        #expect(!model.canSwitchSheet)
        #expect(review.compare(in: model) == nil)
        #expect(review.stale && !review.canApply)
        #expect(!review.apply(in: model))
        model.terrainReview = nil
        #expect(document.engine.revision() == revision)
    }
}

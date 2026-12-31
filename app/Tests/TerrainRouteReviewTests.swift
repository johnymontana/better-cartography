// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct TerrainRouteReviewTests {
    private let frame = TerrainFrameInfo(artId: "frame", pageId: "page", sceneId: "scene", viewId: "view",
        sceneName: "Range", viewName: "Valley", width: 200, height: 100, revision: 1,
        pose: SavedViewPose(camera: SceneCamera(targetEM: 100, targetNM: 200, targetHM: 20, headingDeg: 270,
            depressionDeg: 25, widthM: 5000, pivotM: 20, exaggeration: 2), crop: nil, showColors: true),
        problem: nil, viewLocked: false, localCamera: false, requiredFeatureIds: [])

    @Test func intervalsUseOriginalGroundOffsetsAndKeepAllGapCauses() {
        let sections = [
            SceneRouteRun(startM: 4, endM: 13, phasePt: 12, midXPt: 14, midYPt: 6),
            SceneRouteRun(startM: 40, endM: 91, phasePt: 0, midXPt: 70, midYPt: 10)
        ]
        let route = SceneRouteReview(featureId: "trail", totalM: 100, visibleM: 60, hiddenM: 25,
                                     clippedM: 12, unknownM: 3, requiredGap: true, runCount: 2, runs: sections)
        #expect(route.longestGap == (13.0..<40.0))
        #expect(route.nextGap(after: 1) == (91.0..<100.0))
        #expect(route.nextGap(after: 2) == nil)
        #expect(route.actions.count == 3)
        let absent = SceneRouteReview(featureId: "trail", totalM: 200, visibleM: 0, hiddenM: 200,
                                      clippedM: 0, unknownM: 0, requiredGap: true, runCount: 0, runs: [])
        #expect(absent.longestGap == (0.0..<200.0))
        #expect(absent.actions.count == 1)
        #expect(TerrainRouteReview.share(1, of: 100_000) == "<0.01%")
        #expect(TerrainRouteReview.share(99_999, of: 100_000) == ">99.99%")
        #expect(TerrainRouteReview.share(0, of: 0) == "—")
    }

    @Test func detailUsesFrameRotationWithoutMovingTheCamera() throws {
        let item = LayoutArtItem(id: "frame", name: "Frame", transform: [0, 1, -1, 0, 300, 20],
                                 boundsPt: [200, 20, 300, 220], kind: .terrainFrame)
        let box = try #require(LayoutFrameContents(terrain: frame, item: item, items: [item], epoch: "test"))
        let run = SceneRouteRun(startM: 0, endM: 10, phasePt: 0, midXPt: 40, midYPt: 20)
        let camera = TerrainRouteReview.pasteboard(frame: box, page: CGSize(width: 600, height: 400),
                                                   viewport: CGSize(width: 300, height: 200), run: run)
        // (40, 20) rotates and translates to page point (280, 60).
        let zoom = try #require(camera.zoom)
        #expect(abs(zoom - 4) < 1e-9)
        #expect(abs(camera.pan.width - 80) < 1e-9)
        #expect(abs(camera.pan.height - 560) < 1e-9)
        #expect(box.terrain?.pose == frame.pose)
    }

    @Test func onlyVisibleGroundLinesCanBeRequiredAndNoCameraCanBeApplied() {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        func feature(_ name: String, role: String = "Route", mode: String = "ground",
                     visible: Bool = true, suppressed: Bool = false) -> SceneFeatureSummary {
            SceneFeatureSummary(featureId: name, layerId: "routes", keyColumn: "name", key: name,
                                role: role, mode: mode, metres: 0, visible: visible, suppressed: suppressed)
        }
        let all = [feature("trail"), feature("peak", role: "Marker"), feature("closed", visible: false),
                   feature("needs review", suppressed: true), feature("elevated", mode: "relative")]
        let review = TerrainFrameReview(frame: frame, catalog: SceneFeatureCatalog(revision: 1, candidates: [], features: all),
                                        owner: doc.engine.documentLifecycleControl(), purpose: .routes)
        for item in all { review.require(item, selected: true) }
        #expect(review.required == ["trail"])
        #expect(review.available.count == 4)
        #expect(!review.canApply)
        let model = LayoutWorkspaceModel(document: doc)
        model.terrainReview = review
        let revision = doc.engine.revision()
        #expect(review.compare(in: model) == nil)
        #expect(review.stale && review.routeReport == nil)
        #expect(doc.engine.revision() == revision)
    }
}

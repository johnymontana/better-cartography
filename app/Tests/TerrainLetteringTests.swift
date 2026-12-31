// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct TerrainLetteringTests {
    private var label: TerrainLabelReview {
        TerrainLabelReview(id: "label", featureId: "lake", key: "Leigh", text: "LEIGH LAKE", priority: 50,
                           pinned: true, suppressed: false, leader: true, approved: false, visibility: .clear,
                           anchorM: [4000, 2000], anchorPt: [16, 84], approvedAnchorPt: [19, 90],
                           baselinePt: [44.234123, 22.769999], boundsPt: [44, 12, 120, 24],
                           bendPt: [23.95432, 23], leaderStartPt: [42, 21], problem: nil)
    }

    @Test func approvalRequiresTheCurrentVisiblePointAndReviewedPlacement() {
        #expect(label.canApprove)
        for state in [SceneVisibility.occluded, .unknown, .outside, .borderline] {
            var row = label
            row.visibility = state
            #expect(!row.canApprove)
        }
        var row = label
        row.anchorPt = nil
        #expect(!row.canApprove)
        row = label
        row.anchorPt = [100, .nan]
        #expect(!row.canApprove)
        row = label
        row.leaderStartPt = nil
        #expect(!row.canApprove)
        row = label
        row.id = nil
        #expect(!row.canApprove)
        #expect(row.selectionID != label.selectionID)
        row = label
        row.problem = "Another label is in the way."
        #expect(!row.canApprove)
        row = label
        row.suppressed = true
        #expect(!row.canApprove)
        row = label
        row.approved = true
        #expect(!row.canApprove)
        row = label
        row.leader = false
        #expect(!row.canApprove)
    }

    @Test func wordingEditsKeepExactCoordinatesAndIncompleteFieldsBlockPinning() {
        var fields = TerrainLetteringFields(label)
        fields.text = "Leigh Lake"
        #expect(fields.problem == nil)
        #expect(fields.baseline.values == label.baselinePt)
        #expect(fields.bend.values == label.bendPt)
        fields.baseline.x = "58.5"
        #expect(fields.baseline.values == [58.5, 22.769999])
        fields.baseline.y = "NaN"
        #expect(fields.problem != nil)
        fields.baseline.y = "23"
        fields.bend.x = "-"
        #expect(fields.problem != nil)
        fields.elbow = false
        #expect(fields.problem == nil)
        for priority in ["", "1.5", "1001", "-1001"] {
            fields.priority = priority
            #expect(fields.problem != nil)
        }
        fields.priority = "-1000"
        #expect(fields.problem == nil)
        for wording in ["   ", "Lake\nShore", String(repeating: "é", count: 257)] {
            fields.text = wording
            #expect(fields.problem != nil)
        }
    }

    @Test func screenDragInRotatedFrameMapsBackToFramePoints() throws {
        let item = LayoutArtItem(id: "ridge", name: "Ridge", transform: [0, 1, -1, 0, 300, 20],
                                 boundsPt: [200, 20, 300, 220], kind: .terrainFrame)
        let camera = SceneCamera(targetEM: 120, targetNM: 400, targetHM: 32, headingDeg: 270,
                                 depressionDeg: 25, widthM: 6000, pivotM: 32, exaggeration: 2)
        let frame = TerrainFrameInfo(artId: item.id, pageId: "page", sceneId: "scene", viewId: "west",
                                     sceneName: "Range", viewName: "West", width: 200, height: 100, revision: 1,
                                     pose: SavedViewPose(camera: camera, crop: nil, showColors: true),
                                     problem: nil, viewLocked: false, localCamera: false, requiredFeatureIds: [])
        let contents = try #require(LayoutFrameContents(terrain: frame, item: item, items: [item], epoch: "test"))
        let panel = LetteringGeometry(frame: contents, viewport: CGSize(width: 212, height: 412))
        let pixel = panel.view(CGPoint(x: 40, y: 20))
        #expect(abs(pixel.x - 166) < 1e-6)
        #expect(abs(pixel.y - 86) < 1e-6)
        let move = panel.local(CGSize(width: 16, height: 12))
        #expect(abs(move.width - 6) < 1e-6)
        #expect(abs(move.height + 8) < 1e-6)
    }
}

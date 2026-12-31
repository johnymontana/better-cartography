// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct TerrainPreflightTests {
    private let target = PrintFindingTarget(type: "artwork", documentID: nil, pageID: "page", artID: "range")

    @Test func navigatorClassifiesTheReviewedPageBeforePreflight() throws {
        let session = StudioProofSession(origin: .drawing, pageID: "plan", frame: nil,
                                         layoutAvailable: true, mapSize: .zero)
        let parked = StudioSheetArtwork.Key(pageID: "plan", generation: 2)
        let plan = StudioSheetArtwork(key: parked, items: [])
        session.choose("ridge")
        #expect(session.check == nil && session.entryPage == "plan")
        let current = StudioSheetArtwork.Key(pageID: try #require(session.pageID), generation: 2)
        #expect(plan.kind(for: current) == .checking)
        let frame = LayoutArtItem(id: "terrain", name: "Terrain", boundsPt: [0, 0, 200, 100], kind: .terrainFrame)
        let draft = StudioSheetArtwork(key: current, items: [frame])
        #expect(draft.kind(for: current) == .terrain)
        #expect(draft.kind(for: .init(pageID: "ridge", generation: 3)) == .checking)
        #expect(StudioSheetArtwork(key: current, items: nil).kind(for: current) == .unavailable)
        session.choose("plan")
        #expect(draft.kind(for: parked) == .checking && plan.kind(for: parked) == .plan)
    }

    @Test func hiddenTerrainDoesNotMarkAnIndependentMapSheetAsDraft() {
        let frame = LayoutArtItem(id: "terrain", name: "Terrain", boundsPt: [0, 0, 200, 100],
                                  kind: .terrainFrame, parentID: "group")
        let plan = LayoutArtItem(id: "map", name: "Locator", boundsPt: [0, 0, 80, 60], kind: .frame)
        func group(_ visible: Bool) -> LayoutArtItem {
            LayoutArtItem(id: "group", name: "Detail", visible: visible, boundsPt: [0, 0, 200, 100], kind: .group)
        }
        #expect(!LayoutWorkspaceModel.showsTerrain([plan]))
        #expect(!LayoutWorkspaceModel.showsTerrain([plan, group(false), frame]))
        #expect(LayoutWorkspaceModel.showsTerrain([plan, group(true), frame]))
    }

    @Test func actionsResolveTheOriginalEntityAndNeverSubstituteAnotherLabel() {
        func label(_ id: String) -> PrintFinding {
            PrintFinding(code: "TERRAIN-03", severity: "error", target: target, evidence: .object([
                "message": .string("Review Leigh Lake."), "action": .string("review_labels"),
                "scene_id": .string("scene"), "label_id": .string(id), "feature_id": .string("lake")
            ]), remedies: [])
        }
        let first = label("left")
        #expect(first.message == "Review Leigh Lake.")
        #expect(first.terrainLink?.action == .lettering)
        #expect(first.terrainLink?.featureID == "lake")
        #expect(first.terrainLink?.labelID == "left")
        #expect(first.terrainLink != label("right").terrainLink)
        let unknown = PrintFinding(code: "TERRAIN-08", severity: "error", target: target,
            evidence: .object(["action": .string("unknown")]), remedies: [])
        #expect(unknown.terrain && unknown.terrainLink == nil)
    }

    @Test func screenOnlyBlockerCannotUseThePhotoWarningOrInheritAReceipt() throws {
        let blocked = PrintFinding(code: "IMG-02", severity: "error", target: target, evidence: .object([
            "reason": .string("terrain_frame_preview_only"), "message": .string("Screen preview only.")
        ]), remedies: [])
        let warning = PrintFinding(code: "TERRAIN-05", severity: "warning", target: target,
            evidence: try JSONValue.parse(#"{"action":"review_resolution","source_ppi":120,"effective_ppi":[98,93]}"#),
            remedies: [])
        let report = PrintPreflightReport(documentID: "doc", revision: 24, findings: [blocked, warning], accepted: [
            .init(evidence_sha256: "old", code: "IMG-02", target: target)
        ])
        #expect(report.hasTerrain && blocked.previewOnly)
        #expect(!report.isAccepted(blocked))
        #expect(blocked.message == "Screen preview only.")
        #expect(warning.terrainLink?.action == .resolution)
        #expect(warning.resolutionText?.contains("93 ppi") == true)
    }

    @Test func unavailableRequirementsNeedExplicitReplacementAndCannotEditAStaleFrame() {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let revision = document.engine.revision()
        let frame = TerrainFrameInfo(artId: "range", pageId: "page", sceneId: "scene", viewId: "view",
            sceneName: "Range", viewName: "West", width: 200, height: 100, revision: revision, pose: nil,
            problem: nil, viewLocked: false, localCamera: false, requiredFeatureIds: ["lake", "removed", "hidden"])
        func area(_ id: String, visible: Bool = true) -> SceneFeatureSummary {
            SceneFeatureSummary(featureId: id, layerId: "water", keyColumn: "id", key: "Leigh Lake",
                                role: "Area", mode: "ground", metres: 0, visible: visible, suppressed: false)
        }
        let items = [area("lake"), area("hidden", visible: false), area("similar")]
        let catalog = SceneFeatureCatalog(revision: revision, candidates: [], features: items)
        let owner = document.engine.documentLifecycleControl()
        let review = TerrainFrameReview(frame: frame, catalog: catalog, owner: owner)
        #expect(review.required == ["lake"])
        #expect(review.unavailableRequirements == ["removed", "hidden"])
        #expect(review.canSaveRequirements)
        review.require(items[0], selected: false)
        #expect(review.required.isEmpty && review.canSaveRequirements)
        let layout = LayoutWorkspaceModel(document: document)
        layout.terrainReview = review
        #expect(!review.saveRequirements(in: layout))
        #expect(review.stale && !review.canSaveRequirements)
        #expect(document.engine.revision() == revision)
        let routes = TerrainFrameReview(frame: frame, catalog: catalog, owner: owner, purpose: .routes)
        #expect(!routes.canSaveRequirements && routes.required.isEmpty)
    }
}

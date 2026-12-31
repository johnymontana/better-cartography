// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// #360: board 16's refresh sheet lays out the engine's `RefreshPreview` as
/// given. The fixture is the preview `refresh_preview_reports_exact_counts_
/// schema_and_edits` computes (Fixture Places refreshed from v1 served with
/// A's population changed, B moved, C removed, G added, `class` renamed
/// `kind`, `elevation_m` added; D's name edited by hand).
struct LayerRefreshTextTests {
    static let previewJSON = #"""
    {"refresh_id":"92af0121-5751-4c39-8bc4-81c71bab18af","job_id":"0dbecd36-2ac9-4608-b512-a14d4f50ce9d","layer_id":"9a5083c8-47a6-403c-a044-73e9790d983c","layer_name":"Fixture Places","revision":6,"dataset_id":"fixture.places","provider_id":"fixture","from_release":{"id":"v1","date":null,"pinned":true,"verified_on":null,"note":"the committed fixture file places-v1.geojson"},"to_release":{"id":"v1","date":null,"pinned":true,"verified_on":null,"note":"the committed fixture file places-v1.geojson"},"same_release":true,"plan_id":"ef42a835effc286c1563a146e2542f66d4f630114c1603d47a9d1a036bc6ca97","area":{"kind":{"kind":"current_view","extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08}},"bounds":{"west":10.0,"south":50.0,"east":10.1,"north":50.08},"crs":"EPSG:4326","axis_order":"lon_lat","source_crs":"EPSG:4326","source_extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08},"frozen_at_revision":6},"clip":true,"destination":{"destination_host":"127.0.0.1:8765","sends":"HTTP GET byte-range requests for one file","can_reveal_area":false},"download_bytes":null,"feature_key":{"column":"id","scope":"fixture pack","stability":"stable within the pack"},"counts":{"live_total":7,"candidate_total":7,"added":1,"removed":1,"changed":3,"changed_attributes":2,"changed_geometry":1,"unchanged":0,"ambiguous":1,"unkeyed_live":1,"unkeyed_candidate":1},"added":["G"],"removed":["C"],"ambiguous":["E"],"changed":[{"key":"A","geometry_changed":false,"attributes":[{"column":"population","live":1200,"candidate":1300}]},{"key":"B","geometry_changed":true,"attributes":[]},{"key":"D","geometry_changed":false,"attributes":[{"column":"name","live":"Dunmore Edited","candidate":"Dunmore"}]}],"edits":{"detection":"unknown","reason":"this build keeps no per-feature edit history and no copy of the rows first delivered, so a hand edit cannot be told from a provider update: every changed feature is listed","candidates":["A","B","D"],"default":"keep_mine"},"schema":{"geometry_column":"geom","crs_from":"EPSG:4326","crs_to":"EPSG:4326","mapping":[{"from":"id","to":"id","data_type_from":"VARCHAR","data_type_to":"VARCHAR","kind":"same","evidence":null},{"from":"name","to":"name","data_type_from":"VARCHAR","data_type_to":"VARCHAR","kind":"same","evidence":null},{"from":"population","to":"population","data_type_from":"INTEGER","data_type_to":"INTEGER","kind":"same","evidence":null},{"from":"class","to":"kind","data_type_from":"VARCHAR","data_type_to":"VARCHAR","kind":"renamed","evidence":"values agree on 3 of 3 matched features (proposed)"}],"added":[{"name":"elevation_m","data_type":"INTEGER"}]},"references":[],"label_overrides":{"kept":1,"lost":["C"]},"blockers":[],"applicable":true}
    """#

    private func preview(_ text: String = previewJSON) throws -> CatalogRefreshPreview {
        try CatalogJSON.decode(CatalogRefreshPreview.self, from: text)
    }

    @Test func savedGridsAllowReviewWithoutAFeatureKey() {
        for kind in ["raster", "terrain"] {
            #expect(LayerSourceText.reviewTitle(kind: kind, hasFeatureKey: false) == "Compare Saved Versions…")
            #expect(LayerSourceText.reviewTitle(kind: kind, hasFeatureKey: true) == "Compare Saved Versions…")
        }
        #expect(LayerSourceText.reviewTitle(kind: "vector", hasFeatureKey: true) == "Preview Refresh…")
        #expect(LayerSourceText.reviewTitle(kind: "vector", hasFeatureKey: false) == nil)
        #expect(LayerSourceText.reviewTitle(kind: "group", hasFeatureKey: true) == nil)
        #expect(LayerSourceText.reviewTitle(kind: nil, hasFeatureKey: true) == nil)
    }

    @Test func thePreviewDecodesAndTheTilesAreTheEngineCounts() throws {
        let p = try preview()
        #expect(p.layerName == "Fixture Places")
        #expect(p.edits.detection == "unknown")
        #expect(p.applicable)
        #expect(LayerRefreshText.tiles(p) == [
            .init(title: "Added", value: "+1", tone: .added),
            .init(title: "Removed", value: "−1", tone: .removed),
            .init(title: "Changed", value: "3", tone: .changed),
            .init(title: "Unchanged", value: "0", tone: .neutral),
        ])
        #expect(LayerRefreshText.subtitle(p) == "fixture · v1 (same release) · Current view")
        #expect(LayerRefreshText.undoName(p) == "Refresh “Fixture Places”")
    }

    @Test func refreshNamesTheFeatureAndScopeOfEachChangedBasePath() throws {
        let p = try preview(Self.previewJSON.replacingOccurrences(
            of: #""blockers":[]"#,
            with: #""overrides":{"geometry_changed":[{"key":"B","scope":"layer"},{"key":"C","scope":"frame:inset"}],"orphaned":[{"key":"gone","scope":"layer"}],"ambiguous":[{"key":"duplicate","scope":"frame:inset"}]},"blockers":[]"#))
        let edits = try #require(p.overrides?.geometryChanged)
        #expect(edits.map(\.key) == ["B", "C"])
        #expect(edits.map(\.scopeTitle) == ["Layer", "Map frame inset"])
        #expect(p.overrides?.orphaned?.first?.key == "gone")
        #expect(p.overrides?.ambiguous?.first?.scopeTitle == "Map frame inset")
        #expect(try preview().overrides?.geometryChanged == nil)
    }

    @Test func schemaShowsTheProposedRenameAddedColumnAndUnmatchedFeatures() throws {
        let rows = LayerRefreshText.schemaRows(try preview())
        #expect(rows.map(\.0) == ["class", "elevation_m", "Ambiguous keys", "Without a key"])
        #expect(rows[0].1 == "renamed → kind")
        #expect(rows[1].1.hasPrefix("added · "))
        #expect(rows[2].1 == "1 · replaced, never merged")
        #expect(rows[3].1 == "1 now · 1 new · replaced")
    }

    @Test func yourEditsListEveryChangedFeatureWithWhatDiffers() throws {
        let p = try preview()
        let rows = LayerRefreshText.editRows(p)
        #expect(rows.map(\.0) == ["A", "B", "D"])
        #expect(rows[0].1 == "population: 1,200 → 1,300")
        #expect(rows[1].1 == "moved")
        #expect(rows[2].1 == "name: Dunmore Edited → Dunmore")
        let note = LayerRefreshText.editsNote(p)
        #expect(note.hasPrefix("Matched by id only, never by name."))
        #expect(note.contains("Hand edits and provider updates appear together"))
        #expect(note.contains("Label edits of C are dropped"))
    }

    @Test func aDroppedColumnIsCalledOutUnderEitherChoice() throws {
        let p = try preview(Self.previewJSON.replacingOccurrences(
            of: #"{"from":"population","to":"population","data_type_from":"INTEGER","data_type_to":"INTEGER","kind":"same","evidence":null}"#,
            with: #"{"from":"population","to":null,"data_type_from":"INTEGER","data_type_to":null,"kind":"dropped","evidence":"the new release has no such column"}"#))
        #expect(LayerRefreshText.schemaRows(p).first { $0.0 == "population" }?.1 == "dropped")
        #expect(LayerRefreshText.editsNote(p).contains(
            "The new release has no population: Refresh removes it with either choice, even a column you made; Undo restores it."))
        #expect(!LayerRefreshText.editsNote(try preview()).contains("The new release has no"))
    }

    @Test func footerNamesTheHostAndAnUnknownSizeTruthfully() throws {
        let p = try preview()
        #expect(LayerRefreshText.footer(p)
            == "Downloads an unknown size from 127.0.0.1:8765. The current snapshot stays in the project, so Undo restores it exactly.")
        let sized = try preview(Self.previewJSON.replacingOccurrences(
            of: #""download_bytes":null"#, with: #""download_bytes":1230"#))
        #expect(LayerRefreshText.footer(sized).hasPrefix("Downloads ≈ "))
    }

    @Test func blockersAreTheEngineReasons() throws {
        let blocked = try preview(Self.previewJSON
            .replacingOccurrences(of: #""blockers":[]"#,
                                  with: #""blockers":[{"code":"missing_columns","reason":"the new release has no class column"}]"#)
            .replacingOccurrences(of: #""applicable":true"#, with: #""applicable":false"#))
        #expect(!blocked.applicable)
        #expect(LayerRefreshText.blockers(blocked) == "the new release has no class column")
    }

    @Test func theApplyRequestEncodesAsTheEngineReadsIt() throws {
        let request = CatalogRefreshApplyRequest(refreshId: "r-1", edits: "keep_mine", mapping: nil)
        #expect(try CatalogJSON.encodeText(request) == #"{"edits":"keep_mine","refresh_id":"r-1"}"#)
    }

    @Test func theToolbarFollowsTheRefreshPreviewJob() throws {
        let record = JobRecord(id: "job-1", kind: .import, operationId: "catalog.refresh.preview",
                               idempotencyKey: nil, label: "Refreshing Fixture Places", state: .running,
                               cancelRequested: false, progress: JobProgress(stage: "compare", done: 0, total: nil),
                               outputs: [], resultJson: nil, diagnostic: nil, recoveryDirectory: nil)
        let job = try #require(NetworkJobPresentation(record: record, stages: []))
        #expect(job.title == "Refreshing Fixture Places")
        #expect(job.detail == "Comparing with your layer")
        #expect(LayerRefreshText.progress(record) == "Comparing with your layer")
    }

    @Test func cancellingBetweenPollsOnlyDiscardsTheOriginalPreview() throws {
        let p = try preview()
        #expect(CatalogRefreshPreview.cancellationTarget(in: Self.previewJSON, jobID: p.jobId, layerID: p.layerId) == p.refreshId)
        #expect(CatalogRefreshPreview.cancellationTarget(in: Self.previewJSON, jobID: "another", layerID: p.layerId) == nil)
        #expect(CatalogRefreshPreview.cancellationTarget(in: Self.previewJSON, jobID: p.jobId, layerID: "another") == nil)
        #expect(CatalogRefreshPreview.cancellationTarget(in: "{}", jobID: p.jobId, layerID: p.layerId) == nil)
    }

    @Test func fieldDecisionsRequireACompleteCurrentReview() throws {
        let json = #"""
        {"review_id":"current","has_baseline":true,"fields":[{"column":"population","local":1,"upstream":1,"conflicts":1}],
        "conflicts":[{"key":"D","column":"population","base":"80","live":"81","candidate":"82"}],
        "conflict_count":1,"split_keys":["F"],"warnings":["Duplicate IDs"],
        "from_licence":{"status":"known","name":"Fixture"},"to_licence":{"status":"known","name":"Fixture"}}
        """#
        var comparison = try CatalogJSON.decode(CatalogRefreshAnalysis.self, from: json)
        #expect(comparison.fields.first?.conflicts == 1)
        #expect(comparison.splitKeys == ["F"])
        #expect(comparison.approval(choices: [:], acknowledged: true) == nil)
        #expect(comparison.approval(choices: [0: "take_theirs"], acknowledged: false) == nil)
        #expect(comparison.approval(choices: [0: "guess"], acknowledged: true) == nil)
        let review = try #require(comparison.approval(choices: [0: "take_theirs"], acknowledged: true))
        let request = CatalogRefreshApplyRequest(refreshId: "staged", edits: "keep_mine", mapping: nil, review: review)
        #expect(try CatalogJSON.encodeText(request) == #"{"edits":"keep_mine","refresh_id":"staged","review":{"decisions":[{"choice":"take_theirs","column":"population","key":"D"}],"review_id":"current"}}"#)
        comparison.conflictCount = 2
        #expect(comparison.approval(choices: [0: "keep_mine"], acknowledged: true) == nil)
    }

}

// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// #57: the Source section presents the engine's `LayerSourceReport` as
/// given; Copy Attribution copies the engine's `attribution_text` byte for
/// byte. The fixture is `carto catalog source --json` of a loopback fixture add.
struct LayerSourceTextTests {
    @Test @MainActor func clockRollbackRearmsTheSameFeedCutoff() async {
        let schedule = LayerFeedSchedule(cutoffs: [100, 110, 120], clockRevision: 0)
        var time: TimeInterval = 90
        var delays: [TimeInterval] = []
        var updates: [Int64] = []
        await schedule.observe(now: { time }, sleep: { delay in
            delays.append(delay)
            switch delays.count {
            case 1: time = 95
            case 2: time = 100
            default: time = 125
            }
        }, update: { updates.append($0) })
        #expect(delays == [10, 5, 10])
        #expect(updates == [90, 95, 100, 125])
        #expect(schedule != LayerFeedSchedule(cutoffs: schedule.cutoffs, clockRevision: 1))
    }

    static let reportJSON = #"""
    {"layer_id":"b03325c7-b4e5-421f-9f20-b70c18c367e2","layer_name":"Fixture Places","provider_name":null,"attribution_text":"Catalog fixture pack (synthetic)","snapshot":{"dataset_id":"fixture.places","provider_id":"fixture","release":{"id":"v1","date":null,"pinned":true,"verified_on":null,"note":"the committed fixture file places-v1.geojson"},"plan_id":"9ab18d652c3e2615b3417212ccbf5eae0bb2ca7bae0ee841cbf436bc29fb2de9","requested_area":{"kind":{"kind":"current_view","extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08}},"bounds":{"west":10.0,"south":50.0,"east":10.1,"north":50.08},"crs":"EPSG:4326","axis_order":"lon_lat","source_crs":"EPSG:4326","source_extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08},"frozen_at_revision":1},"delivered_area":{"west":10.01,"south":50.01,"east":10.09,"north":50.07},"requested_detail":null,"delivered_detail":null,"delivered_count":7,"completeness":{"kind":"complete"},"resolved_assets":[{"location":"http://127.0.0.1:8765/vector/places-v1.geojson","bytes":1230,"sha256":"7125621074155f409f89ee25497e119d31516300a8a7fefee0d1a37bb4c695d8","etag":"\"7125621074155f40\"","last_modified":null}],"transformations":["kept features intersecting the area"],"feature_key":{"column":"id","scope":"fixture pack","stability":"stable within the pack"},"licence":{"status":"known","name":"CC0-1.0","url":null,"attribution":"Catalog fixture pack (synthetic)","checked_on":null,"restrictions":[],"note":null},"attribution":"Catalog fixture pack (synthetic)","retrieved_on":"2026-10-20","credential":{"kind":"none"}}}
    """#

    private func report(_ text: String = reportJSON) throws -> CatalogLayerSourceReport {
        try CatalogJSON.decode(CatalogLayerSourceReport.self, from: text)
    }

    private func sceneRows(_ dataset: String, _ scenes: String) throws -> [(String, String)] {
        let imagery = #"""
        "dataset_id":"\#(dataset)","imagery":{"scenes":[\#(scenes)],"priority":"least_cloud",
        "rule":"first valid pixel","stretch":{"kind":"fixed","min":0,"max":0.3},
        "stretch_applied":[[0,0.3],[0,0.3],[0,0.3]],"materialisation":"aoi_window",
        "grid":{"crs":"EPSG:32632","resolution_m":10,"origin":[571000,5540000],"width":2,"height":2,
        "lonlat":{"west":10,"south":50,"east":10.1,"north":50.08}}}
        """#
        let json = Self.reportJSON.replacingOccurrences(of: #""dataset_id":"fixture.places""#, with: imagery)
        return LayerSourceText.rows(try report(json)).filter { $0.0.hasPrefix("Scene ") }
    }

    @Test func sentinelReceiptKeepsMosaicOrderAndOnlyUsesTheScenesOwnMask() throws {
        let scenes = #"""
        {"item_id":"S2B_later","collection":"sentinel-2-c1-l2a","datetime":"2026-07-21T18:20:00Z",
         "cloud_cover":80,"coverage":{"scene_id":"S2B_later","asset_key":"scl","area_key":"area",
         "etag":"tag","bytes_read":32,"inside":4,"observed":3,"clear":3,"clear_percent":75},
         "assets":[{"key":"scl","role":"info","href":"https://example.invalid/private","band_index":1}]},
        {"item_id":"S2A_earlier","collection":"sentinel-2-c1-l2a","datetime":"2026-07-05T18:20:00Z",
         "cloud_cover":0,"assets":[]}
        """#
        let rows = try sceneRows(CatalogStac.sentinelC1ID, scenes)
        #expect(rows.map(\.0) == ["Scene 1", "Scene 2"])
        #expect(rows.map(\.1) == [
            "S2B_later · \(CatalogText.date("2026-07-21")) · 75% locally clear",
            "S2A_earlier · \(CatalogText.date("2026-07-05")) · Local coverage unknown",
        ])
        let changed = scenes.replacingOccurrences(of: #""scene_id":"S2B_later""#, with: #""scene_id":"S2A_earlier""#)
        let mismatched = try sceneRows(CatalogStac.sentinelC1ID, changed)
        #expect(mismatched.first?.1.hasSuffix("Local coverage unknown") == true)
    }

    @Test func landsatReceiptDistinguishesContributionFromLocalClearCoverage() throws {
        let rows = try sceneRows(CatalogStac.landsatID, #"""
        {"item_id":"LC09_01","collection":"landsat-c2-l2","datetime":"2026-07-03T16:29:00Z",
         "assets":[],"landsat":{"platform":"landsat-9","product_id":"LC09_L2SP","level":"L2SP",
         "processed":"2026-07-05","footprint":[[10,50],[11,50],[11,51],[10,50]],"valid_pixels":0}},
        {"item_id":"LC08_02","collection":"landsat-c2-l2","datetime":null,"assets":[]}
        """#)
        #expect(rows.map(\.1) == [
            "LC09_01 · \(CatalogText.date("2026-07-03")) · 0 valid pixels contributed",
            "LC08_02 · Date unknown",
        ])
    }

    @Test func theReportDecodesAndShowsReleaseAreaAndLicence() throws {
        let r = try report()
        #expect(r.layerName == "Fixture Places")
        #expect(r.snapshot.completeness == .complete)
        #expect(r.snapshot.deliveredCount == 7)
        let rows = Dictionary(uniqueKeysWithValues: LayerSourceText.rows(r).map { ($0.0, $0.1) })
        #expect(LayerSourceText.rows(r).map(\.0) == [
            "Provider", "Dataset", "Release", "Requested", "Requested area", "Delivered", "Delivered area",
            "Licence", "Attribution", "Retrieved",
        ])
        // Not bundled: the provider's id, never an invented name.
        #expect(rows["Provider"] == "fixture")
        #expect(rows["Dataset"] == "fixture.places")
        #expect(rows["Release"] == "v1 (pinned) · not verified live")
        #expect(rows["Requested area"] == "10…10.1, 50…50.08 · EPSG:4326 lon/lat · read in EPSG:4326 at revision 1")
        #expect(rows["Requested"] == "Current view")
        #expect(rows["Delivered"] == "7 features · complete")
        #expect(rows["Licence"] == "CC0-1.0 · not checked live")
        #expect(rows["Attribution"] == "Catalog fixture pack (synthetic)")
        #expect(rows["Retrieved"] == CatalogText.date("2026-10-20"))
    }

    @Test func osmFileVerificationKeepsTopologyGapsVisible() throws {
        var r = try report()
        for provider in ["osm", "osm-local"] {
            r.snapshot.providerId = provider
            r.snapshot.deliveredDetail = "1 incomplete relation · 3 missing members"
            let rows = Dictionary(uniqueKeysWithValues: LayerSourceText.rows(r).map { ($0.0, $0.1) })
            #expect(rows["Delivered"] == "7 features · file verified")
            #expect(rows["Before area filtering"] == r.snapshot.deliveredDetail)
        }
    }

    @Test func copyAttributionIsTheEngineStringExactly() throws {
        let r = try report()
        let raw = try #require(
            try JSONSerialization.jsonObject(with: Data(Self.reportJSON.utf8)) as? [String: Any])
        #expect(LayerSourceText.copyText(r) == raw["attribution_text"] as? String)
        // None given: nothing to copy, and the row says so.
        let none = try report(Self.reportJSON.replacingOccurrences(
            of: #""attribution_text":"Catalog fixture pack (synthetic)""#, with: #""attribution_text":null"#))
        #expect(LayerSourceText.copyText(none) == nil)
        #expect(LayerSourceText.rows(none).first { $0.0 == "Attribution" }?.1 == "None given")
    }

    @Test func partialUnknownAndNewerCompletenessReadTruthfully() throws {
        let partial = try report(Self.reportJSON.replacingOccurrences(
            of: #""completeness":{"kind":"complete"}"#,
            with: #""completeness":{"kind":"partial","missing":"one row group"}"#))
        #expect(LayerSourceText.delivered(partial.snapshot) == "7 features · partial: one row group")
        let unknown = try report(Self.reportJSON.replacingOccurrences(
            of: #""completeness":{"kind":"complete"},"#,
            with: #""completeness":{"kind":"unknown","reason":"no count"},"#)
            .replacingOccurrences(of: #""delivered_count":7"#, with: #""delivered_count":null"#))
        #expect(LayerSourceText.delivered(unknown.snapshot) == "Uncounted features · unknown: no count")
        // A raster has no feature count; its delivered detail stands instead.
        let raster = try report(Self.reportJSON.replacingOccurrences(
            of: #""delivered_detail":null,"delivered_count":7"#,
            with: #""delivered_detail":"z13 Terrarium tiles: 19.11 m per pixel","delivered_count":null"#))
        #expect(LayerSourceText.delivered(raster.snapshot) == "z13 Terrarium tiles: 19.11 m per pixel · complete")
        let newer = try report(Self.reportJSON.replacingOccurrences(
            of: #""completeness":{"kind":"complete"}"#, with: #""completeness":{"kind":"sampled"}"#))
        #expect(newer.snapshot.completeness == .other("sampled"))
    }

    @Test func theSourcesListNamesProviderAndRelease() {
        let bundled = LayerSourceSummary(
            providerId: "natural-earth", providerName: "Natural Earth", datasetId: "natural-earth.ne_110m_lakes",
            releaseId: "ca96624", retrievedOn: "2026-10-20", feedExpiresAt: nil, attribution: "Made with Natural Earth",
            completeness: "complete")
        #expect(LayerSourcesList.subtitle(bundled) == "Natural Earth · ca96624")
        var fixture = bundled
        fixture.providerName = nil
        fixture.providerId = "fixture"
        #expect(LayerSourcesList.subtitle(fixture) == "fixture · ca96624")
        fixture.feedExpiresAt = 100
        #expect(LayerSourcesList.subtitle(fixture, at: 99).contains("Expires"))
        #expect(LayerSourcesList.subtitle(fixture, at: 100).hasPrefix("Stale"))
    }
}

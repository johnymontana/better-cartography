// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// #359: the Source section's offline rows present the engine's
/// `OfflineReadinessReport` and the `catalog.offline.run` job records as
/// given; every reason is the engine's. The fixtures are the shapes
/// `carto catalog offline --json` prints. Deterministic mapping evidence,
/// not on-screen qualification.
@MainActor @Suite
struct LayerOfflineTextTests {
    static let notPinned = #"""
    {"ready":true,"layers":[{"layer_id":"L1","layer_name":"Fixture Places","kind":"vector","state":{"state":"offline"},"covered_area":{"west":9.9,"south":49.9,"east":10.1,"north":50.1},"requested_area":{"kind":{"kind":"current_view","extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08}},"bounds":{"west":10.0,"south":50.0,"east":10.1,"north":50.08},"crs":"EPSG:4326","axis_order":"lon_lat","source_crs":"EPSG:4326","source_extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08},"frozen_at_revision":1},"linked_files":[],"source_pinning":{"state":"not_pinned","pinnable":1,"bytes_estimate":{"value":1230,"reason":null},"gaps":[]}}]}
    """#

    private func layer(_ text: String) throws -> CatalogLayerOfflineReadiness {
        try #require(try CatalogJSON.decode(CatalogOfflineReport.self, from: text).layers.first)
    }

    private func replacing(_ old: String, _ new: String) -> String {
        Self.notPinned.replacingOccurrences(of: old, with: new)
    }

    @Test func aCatalogLayerIsReadyWithItsCoveredAreaAndPinnableFiles() throws {
        let r = try layer(Self.notPinned)
        #expect(r.state == .offline)
        #expect(LayerOfflineText.offline(r) == "Ready · covers 9.90–10.10° E, 49.90–50.10° N")
        #expect(LayerOfflineText.sourceFiles(r) == "Not pinned · about \(CatalogText.bytes(1230))")
        #expect(LayerOfflineText.gaps(r).isEmpty)
        #expect(LayerOfflineText.canPrepare(r))
    }

    @Test func pinnedPartialAndUnpinnableRowsCarryTheEnginesReasons() throws {
        let pinned = try layer(replacing(
            #""source_pinning":{"state":"not_pinned","pinnable":1,"bytes_estimate":{"value":1230,"reason":null},"gaps":[]}"#,
            #""source_pinning":{"state":"pinned","files":2,"bytes":1200000}"#))
        #expect(LayerOfflineText.sourceFiles(pinned) == "2 pinned · \(CatalogText.bytes(1_200_000))")
        #expect(!LayerOfflineText.canPrepare(pinned))
        let noDigest = try layer(replacing(
            #""pinnable":1,"bytes_estimate":{"value":1230,"reason":null},"gaps":[]"#,
            #""pinnable":0,"bytes_estimate":{"value":null,"reason":"no file can be pinned"},"gaps":[{"location":"https://h/release/part-0.parquet","code":"no_digest","reason":"no SHA-256 was recorded"}]"#))
        #expect(LayerOfflineText.sourceFiles(noDigest) == "Not pinned · no file can be pinned")
        #expect(LayerOfflineText.gaps(noDigest) == ["part-0.parquet: no SHA-256 was recorded"])
        #expect(!LayerOfflineText.canPrepare(noDigest))
        let unknownSize = try layer(replacing(
            #""bytes_estimate":{"value":1230,"reason":null}"#,
            #""bytes_estimate":{"value":null,"reason":"a file's size was not recorded"}"#))
        #expect(LayerOfflineText.sourceFiles(unknownSize) == "Unknown size: a file's size was not recorded")
        let partial = try layer(replacing(
            #""source_pinning":{"state":"not_pinned","pinnable":1,"bytes_estimate":{"value":1230,"reason":null},"gaps":[]}"#,
            #""source_pinning":{"state":"partial","files":1,"bytes":10,"gaps":[{"location":"https://h/a.tif","code":"missing_in_package","reason":"its pinned copy is not in the package"}]}"#))
        #expect(LayerOfflineText.sourceFiles(partial) == "1 pinned · \(CatalogText.bytes(10)) · 1 not pinned")
        #expect(LayerOfflineText.canPrepare(partial))
    }

    @Test func remoteLayersNeedTheNetworkWithTheirOwner() throws {
        let tiles = try layer(replacing(
            #""state":{"state":"offline"}"#,
            ##""state":{"state":"needs_network","reason":"XYZ raster tiles are fetched as the map is viewed","owner":"#272/#273","bytes_estimate":{"value":null,"reason":"unknown"}}"##)
            .replacingOccurrences(of: #""source_pinning":{"state":"not_pinned","pinnable":1,"bytes_estimate":{"value":1230,"reason":null},"gaps":[]}"#,
                                  with: #""source_pinning":{"state":"not_applicable"}"#))
        #expect(LayerOfflineText.offline(tiles)
                == "Needs network: XYZ raster tiles are fetched as the map is viewed (#272/#273)")
        #expect(LayerOfflineText.sourceFiles(tiles) == nil)
        #expect(!LayerOfflineText.canPrepare(tiles))
    }

    @Test func westAndSouthAreasNameTheirHemispheres() {
        #expect(LayerOfflineText.area(CatalogGeographicBounds(west: -10, south: -5, east: 20, north: 55))
                == "10.00° W–20.00° E, 5.00° S–55.00° N")
    }

    private func record(_ state: JobState, stage: String? = nil, done: UInt64 = 0, total: UInt64? = nil,
                        result: String? = nil, diagnostic: String? = nil) -> JobRecord {
        JobRecord(id: "job-1", kind: .import, operationId: "catalog.offline.run", idempotencyKey: nil,
                  label: "Preparing “Fixture Places” offline", state: state, cancelRequested: false,
                  progress: stage.map { JobProgress(stage: $0, done: done, total: total) },
                  outputs: [], resultJson: result, diagnostic: diagnostic, recoveryDirectory: nil)
    }

    @Test func theJobShowsItsStageAndOutcome() {
        #expect(LayerOfflineText.stage(record(.running, stage: "resolve_assets")) == "Checking source files")
        #expect(LayerOfflineText.stage(record(.running, stage: "download", done: 10, total: 1230))
                == "Downloading · \(NetworkJobPresentation.bytes(10)) of \(NetworkJobPresentation.bytes(1230))")
        #expect(LayerOfflineText.stage(record(.running, stage: "download", done: 412_345))
                == "Downloading · \(NetworkJobPresentation.bytes(412_345)) of an unknown size")
        #expect(LayerOfflineText.stage(record(.running, stage: "verify")) == "Verifying SHA-256")
        #expect(LayerOfflineText.stage(record(.running, stage: "pin")) == "Pinning into the project")
        let done = #"{"job_id":"job-1","layer_id":"L1","pinned":[{"location":"http://127.0.0.1/a.geojson","path":"assets/sources/ab.geojson","sha256":"ab","bytes":1230}],"already_pinned":0,"gaps":[],"covered_area":null}"#
        #expect(LayerOfflineText.outcome(record(.completed, result: done))
                == "Pinned 1 file · \(CatalogText.bytes(1230))")
        let nothing = done.replacingOccurrences(of: #""pinned":[{"location":"http://127.0.0.1/a.geojson","path":"assets/sources/ab.geojson","sha256":"ab","bytes":1230}]"#, with: #""pinned":[]"#)
        #expect(LayerOfflineText.outcome(record(.completed, result: nothing)) == "Nothing new to pin")
        #expect(LayerOfflineText.outcome(record(.cancelled)) == "Cancelled · nothing was pinned")
        #expect(LayerOfflineText.outcome(record(.failed, diagnostic: "download failed (HTTP 404)"))
                == "download failed (HTTP 404)")
    }

    @Test func aRefusalIsShownAsTheEnginesReason() {
        #expect(LayerOfflineText.refusal("“Roads” was not added from the catalog, so it has no source files to pin")
                == "Not started · “Roads” was not added from the catalog, so it has no source files to pin")
    }

    /// The engine refuses a layer it does not know: nothing starts, and the
    /// model keeps the engine's reason for the section, until a job or a
    /// fresh report.
    @Test func anEngineRefusalIsKeptForTheSection() throws {
        let document = MapDocument(); defer { document.close() }
        let model = LayerOfflineModel(document: document, layerID: "00000000-0000-0000-0000-000000000000")
        model.prepare()
        let refusal = try #require(model.refusal)
        #expect(!refusal.isEmpty)
        #expect(model.live == nil)
        model.clearRefusal()
        #expect(model.refusal == nil)
    }

    /// A job the model did not start is this layer's only when the engine
    /// says so by layer id; a job of the same label is not.
    @Test func aJobOfTheSameLabelIsNotMatchedByName() {
        let document = MapDocument(); defer { document.close() }
        let model = LayerOfflineModel(document: document, layerID: "L1")
        model.observe(record(.running, stage: "download", done: 10), sequence: 1)
        #expect(model.live == nil)
        // Its result names the layer: that settles it.
        let done = #"{"job_id":"job-1","layer_id":"L1","pinned":[],"already_pinned":0,"gaps":[],"covered_area":null}"#
        model.observe(record(.completed, result: done), sequence: 2)
        #expect(model.last?.id == "job-1")
    }
}

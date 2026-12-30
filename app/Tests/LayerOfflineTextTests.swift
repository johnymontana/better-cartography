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

    @Test func unavailableInputsDifferFromOfflineCopyGaps() throws {
        var row = try layer(Self.notPinned)
        let gap = CatalogOfflineGap(location: nil, code: "missing_in_package", reason: "not pinned yet")
        row.sourcePinning = .partial(files: 1, bytes: 123, gaps: [gap])
        #expect(LayerSourceNotice(row)?.unavailable == false)
        row.sourcePinning = .notPinned(pinnable: 1, bytesEstimate: .init(value: 10, reason: nil), gaps: [gap])
        #expect(LayerSourceNotice(row)?.text.contains("not pinned yet") == true)
        row.sourcePinning = .notApplicable
        row.linkedFiles = ["/unavailable/dem.tif"]
        #expect(LayerSourceNotice(row, readable: { _ in false })?.unavailable == true)
        row.linkedFiles = ["https://example.invalid/tile"]
        #expect(LayerSourceNotice(row, readable: { _ in false }) == nil)
    }

    @Test func aLocalArchiveReportsBoundsAndAStoredPartialImageCanBeChecked() throws {
        let local = #"""
        {"ready":true,"layers":[{"layer_id":"map","layer_name":"Subset","kind":"vector",
         "state":{"state":"offline"},"linked_files":["/tmp/example.pmtiles"],"tile_source":"PMTiles",
         "covered_area":{"west":9.9,"south":49.9,"east":10.1,"north":50.1},
         "source_pinning":{"state":"not_applicable"}}]}
        """#
        let archive = try layer(local)
        #expect(LayerOfflineText.offline(archive).contains("Local archive · bounds"))
        #expect(!LayerOfflineText.canPrepare(archive))
        let partial = #"""
        {"ready":true,"layers":[{"layer_id":"map","layer_name":"Trails","kind":"raster",
         "state":{"state":"offline"},"linked_files":[],"map_delivery":"Partial display image · 2 missing tiles or chunks",
         "covered_area":null,"source_pinning":{"state":"not_pinned","pinnable":0,
         "bytes_estimate":{"value":null,"reason":"no remote source"},"gaps":[]}}]}
        """#
        let stored = try layer(partial)
        #expect(stored.mapDelivery?.hasPrefix("Partial") == true)
        #expect(stored.coveredArea == nil)
        #expect(LayerOfflineText.canPrepare(stored))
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

    // MARK: #318 terrain

    private func terrainRecord(_ state: JobState, stage: String? = nil, done: UInt64 = 0, total: UInt64? = nil,
                               result: String? = nil, diagnostic: String? = nil) -> JobRecord {
        JobRecord(id: "job-t", kind: .import, operationId: "terrain.offline.run", idempotencyKey: nil,
                  label: "Preparing “Relief” offline", state: state, cancelRequested: false,
                  progress: stage.map { JobProgress(stage: $0, done: done, total: total) },
                  outputs: [], resultJson: result, diagnostic: diagnostic, recoveryDirectory: nil)
    }

    /// The shape `carto terrain source offline --json` prints.
    static let terrainOutcome = #"""
    {"job_id":"job-t","layer_id":"T1","materialised":[{"location":"https://terrain.example/dem.tif","path":"assets/terrain/ab.tif","sha256":"ab","bytes":2048}],"requested_area":{"west":7.4,"south":46.9,"east":7.5,"north":47.0},"covered_area":{"west":7.39,"south":46.89,"east":7.51,"north":47.01},"bytes":4096,"encoding":"geotiff"}
    """#

    @Test func theTerrainSectionFollowsTheTerrainJob() {
        #expect(LayerOfflineText.operationID(for: .catalog) == "catalog.offline.run")
        #expect(LayerOfflineText.operationID(for: .terrain) == "terrain.offline.run")
        #expect(LayerOfflineText.terrainStage(terrainRecord(.running, stage: "resolve_assets"))
                == "Checking the remote elevation")
        #expect(LayerOfflineText.terrainStage(terrainRecord(.running, stage: "download", done: 10, total: 4096))
                == "Downloading · \(NetworkJobPresentation.bytes(10)) of \(NetworkJobPresentation.bytes(4096))")
        #expect(LayerOfflineText.terrainStage(terrainRecord(.running, stage: "verify")) == "Verifying the elevation")
        #expect(LayerOfflineText.terrainStage(terrainRecord(.running, stage: "materialise")) == "Copying into the map")
        #expect(LayerOfflineText.terrainStage(terrainRecord(.running, stage: "commit")) == "Adding to the map")
        #expect(LayerOfflineText.terrainOutcome(terrainRecord(.completed, result: Self.terrainOutcome))
                == "Copied 1 file into the map · \(CatalogText.bytes(4096)) downloaded · covers 7.39–7.51° E, 46.89–47.01° N")
        #expect(LayerOfflineText.terrainOutcome(terrainRecord(.cancelled)) == "Cancelled · nothing was copied")
        #expect(LayerOfflineText.terrainOutcome(terrainRecord(.failed, diagnostic: "download failed (HTTP 404)"))
                == "download failed (HTTP 404)")
    }

    @Test func aRemoteTerrainLayerCanBePreparedAndAManagedOneCannot() throws {
        let remote = try layer(replacing(
            #""state":{"state":"offline"}"#,
            ##""state":{"state":"needs_network","reason":"a source DEM is read from an HTTPS URL as it is needed","owner":"#318","bytes_estimate":{"value":null,"reason":"unknown"}}"##)
            .replacingOccurrences(of: #""kind":"vector""#, with: #""kind":"terrain""#))
        #expect(LayerOfflineText.canPrepareTerrain(remote))
        let managed = try layer(Self.notPinned.replacingOccurrences(of: #""kind":"vector""#, with: #""kind":"terrain""#))
        #expect(!LayerOfflineText.canPrepareTerrain(managed))
    }

    /// A terrain job's result names its layer: another layer's is not this one's.
    @Test func aTerrainJobIsMatchedByItsResultsLayer() {
        let document = MapDocument(); defer { document.close() }
        let model = LayerOfflineModel(document: document, layerID: "T1", operation: .terrain)
        model.observe(record(.completed, result: #"{"job_id":"job-1","layer_id":"T1","pinned":[],"already_pinned":0,"gaps":[],"covered_area":null}"#), sequence: 1)
        #expect(model.last == nil, "a catalog job is not the terrain section's")
        model.observe(terrainRecord(.completed, result: Self.terrainOutcome), sequence: 2)
        #expect(model.last?.id == "job-t")
    }

    @Test func theConflictReportDecodesAndNamesItsActions() throws {
        let json = #"""
        {"layer_id":"T1","layer_name":"Relief","recorded":{"crs":"EPSG:2056","vertical_unit":"metres","pixel_size_m":10.0,"extent":[2600000,1199840,2600160,1200000],"locations":["/data/dem.tif"],"location_kinds":["linked_file"]},"candidate":{"crs":"EPSG:4326","vertical_unit":"metres","pixel_size_m":16017.3,"extent":[0,0,32,32],"locations":["/data/lonlat.tif"],"location_kinds":["linked_file"]},"conflicts":[{"code":"crs_differs","blocking":true,"reason":"the new DEM is in EPSG:4326","detail":{}},{"code":"derived_layers","blocking":false,"reason":"1 generated layer(s)","detail":{"layer_ids":["C1"]}}],"blocking":true,"retouch":"none in this build (#317)"}
        """#
        let report = try CatalogJSON.decode(TerrainSourceConflicts.self, from: json)
        #expect(report.blocking)
        #expect(report.retouch == "none in this build (#317)")
        #expect(TerrainSourceText.facts(report.recorded) == "EPSG:2056 · metres · 10 m native")
        #expect(TerrainSourceText.acceptTitle("crs_differs") == "Accept a different CRS")
        #expect(TerrainSourceText.conflict(report.conflicts[0])
                == "the new DEM is in EPSG:4326 — accept to replace anyway")
        #expect(TerrainSourceText.conflict(report.conflicts[1]) == "1 generated layer(s)")
        #expect(TerrainSourceText.isLinked(report))
        #expect(TerrainSourceText.canRelink(report))
        var remote = report
        remote.recorded.locationKinds = ["https"]
        #expect(!TerrainSourceText.canRelink(remote))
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

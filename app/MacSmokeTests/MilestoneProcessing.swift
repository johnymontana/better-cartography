// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import XCTest
@testable import BetterCartography

extension MilestoneHost {
    func processing() async throws {
        let parcels = try add(file("parcels.geojson", #"""
        {"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"code":"bow"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[2,2],[2,0],[0,2],[0,0]]]}},
          {"type":"Feature","properties":{"code":"good"},"geometry":{"type":"Polygon","coordinates":[[[5,0],[6,0],[6,1],[5,0]]]}}
        ]}
        """#), name: "Parcels")
        let points = try add(fixture("m5.5/join-points.geojson"), name: "Study points")
        let zones = try add(fixture("m5.5/join-zones.geojson"), name: "Zones")
        let stations = try add(file("stations.geojson", #"""
        {"type":"FeatureCollection","features":[
         {"type":"Feature","properties":{"key_id":"a"},"geometry":{"type":"Point","coordinates":[10.015,50.075]}},
         {"type":"Feature","properties":{"key_id":"b"},"geometry":{"type":"Point","coordinates":[10.005,50.075]}},
         {"type":"Feature","properties":{"key_id":"c"},"geometry":{"type":"Point","coordinates":[10.25,50.125]}}
        ]}
        """#), name: "Stations")
        let elevation = try add(fixture("catalog-fixtures/raster/dem-nodata.tif"), name: "Elevation", raster: true)
        let workspace = try XCTUnwrap(controller.processingWorkspace)
        let model = workspace.derived
        let revision = document.engine.revision()

        func open(_ recipe: TerrainWorkspaceRecipe, _ id: String, key: String) async throws {
            document.state.selectedLayerIDs = [id]
            controller.showProcessing(recipe, sourceID: id)
            XCTAssertTrue(controller.isProcessingVisible && workspace.recipe == recipe)
            XCTAssertTrue(controller.inspector?.workspaceOverride === workspace.results)
            try await journey.wait(recipe.rawValue, timeout: .seconds(20)) { !model.listing.isLoading }
            XCTAssertNil(model.listingError)
            XCTAssertEqual(model.sourceID, id)
            model.keyColumn = key
        }

        func preview(_ name: String) async throws -> DerivedVectorReport {
            let estimate = try XCTUnwrap(model.estimate(), model.notice ?? "No estimate for \(name)")
            await estimate.value
            _ = try XCTUnwrap(model.plan, model.notice ?? "Missing plan for \(name)")
            let run = try XCTUnwrap(model.run(), model.notice ?? "Unable to start \(name)")
            await run.value
            let report = try XCTUnwrap(model.preview, model.notice ?? "Unable to review \(name)")
            XCTAssertTrue(model.canApply, report.conflicts.joined(separator: " "))
            XCTAssertEqual(document.engine.revision(), revision)
            try await capture(name, in: window)
            return report
        }

        try await open(.repair, parcels, key: "code")
        model.coverage = true
        model.tolerance = "0"
        let check = try XCTUnwrap(model.checkGeometry())
        await check.value
        let findings = try XCTUnwrap(model.inspection?.findings, model.notice ?? "No geometry check")
        XCTAssertEqual(findings.invalid, 1)
        let issue = try XCTUnwrap(findings.diagnostics.first)
        XCTAssertEqual(issue.reason, "self_intersection")
        model.selectIssue(issue, zoom: false)
        XCTAssertEqual(document.state.selectedFeatureIDs, [issue.rowId])
        try await capture("442-geometry", in: window)
        model.useIssue(issue)
        let repaired = try await preview("442-repair")
        XCTAssertEqual(repaired.repair?.changes.first?.after?.pieces, 2)
        model.discard()

        try await open(.vectorTools, points, key: "point_id")
        model.name = "Interior station"
        model.spatial.epsg = "3857"
        model.spatial.decimals = 3
        model.spatial.filterField = "point_id"
        model.spatial.literal = "inside"
        let filtered = try await preview("443-vector")
        XCTAssertEqual(filtered.rows, 1)
        XCTAssertEqual(filtered.crs, "EPSG:3857")
        model.discard()

        model.sourceID = stations
        model.keyColumn = "key_id"
        model.name = "Station buffers"
        model.spatial = SpatialOptions()
        model.spatial.kind = "buffer"
        let suggestion = try XCTUnwrap(model.suggestProjection())
        await suggestion.value
        XCTAssertEqual(model.projection?.targetCrs, "EPSG:32632")
        model.spatial.epsg = "32632"
        model.spatial.distance.segments = 64
        model.spatial.distance.radius = "10"
        model.spatial.distance.unit = "feet"
        let buffered = try await preview("444-buffer")
        let distances = try XCTUnwrap(buffered.process?.distance)
        XCTAssertEqual(distances.samples.first?.distance, 10)
        XCTAssertEqual(distances.unit, "feet")
        model.discard()

        model.sourceID = points
        model.keyColumn = "point_id"
        model.name = "Study areas per station"
        model.spatial = SpatialOptions()
        model.spatial.kind = "by_location"
        model.spatial.epsg = "3857"
        model.spatial.other = zones
        model.spatial.otherKey = "area_id"
        model.spatial.location.predicate = "covered_by"
        model.spatial.location.mode = "summary"
        model.spatial.location.aggregates = [SpatialAggregate(field: "value", function: "sum", output: "zone_sum")]
        let joined = try await preview("445-location")
        let locations = try XCTUnwrap(joined.process?.location)
        XCTAssertEqual(locations.pairs, 6)
        XCTAssertEqual(locations.multiple, 2)
        XCTAssertEqual(locations.unmatched, 1)
        model.selectMatches()
        XCTAssertEqual(document.state.selectedFeatureIDs, Set(locations.selectedRowIds))
        model.discard()

        try await open(.sampleRaster, stations, key: "key_id")
        model.sampling.raster = elevation
        model.sampling.method = "nearest"
        let sample = try await preview("451-samples")
        let sampled = try XCTUnwrap(sample.sample)
        XCTAssertEqual(sampled.valid, 1)
        XCTAssertEqual(sampled.rows.first?.value, 101)
        XCTAssertEqual(sampled.rows.map(\.reason).compactMap { $0 }, ["nodata", "outside_coverage"])
        XCTAssertTrue(edit { model.apply() })
        XCTAssertEqual(undo.undoActionName, "Sample Raster at Points")
        controller.showMap()
        undo.undo()
        XCTAssertEqual(document.engine.listLayers().count, 5)

        document.state.selectedLayerIDs = [elevation]
        try await rasterGrid(elevation)
        try journey.log("Verified geometry review, repair, filtering, buffers, location summary, point sampling and raster grid preparation.")
    }

    /// RasterPreparationSheet owns a reference model in @State. Obtain that
    /// instance from this specific sheet, then wait for its onAppear job.
    private func rasterGrid(_ id: String) async throws {
        let view = RasterPreparationSheet(document: document, layerID: id)
        let child = Mirror(reflecting: view).children.first { $0.label == "_model" }
        let model = try XCTUnwrap(child?.value as? State<RasterPreparationModel>).wrappedValue
        let host = NSHostingController(rootView: view)
        host.sizingOptions = .preferredContentSize
        let presenter = try XCTUnwrap(window.contentViewController)
        presenter.presentAsSheet(host)
        _ = try await sheet()
        try await journey.wait("Source raster grid", timeout: .seconds(30)) {
            !model.listing.isLoading && !model.request.isLoading && (model.info != nil || model.notice != nil)
        }
        let info = try XCTUnwrap(model.info, model.notice ?? "No raster grid")
        XCTAssertEqual(info.size, [8, 8])
        model.draft.resampling = "nearest"
        let estimate = try XCTUnwrap(model.estimate())
        await estimate.value
        let run = try XCTUnwrap(model.run(), model.notice ?? "No raster preview job")
        await run.value
        let report = try XCTUnwrap(model.preview, model.notice ?? "No raster preview")
        XCTAssertEqual(report.recipe.validPixels, 60)
        try await capture("450-raster")
        XCTAssertTrue(edit { model.apply() })
        try await closeSheet()
        XCTAssertEqual(undo.undoActionName, "Prepare Raster")
        undo.undo()
        XCTAssertEqual(document.engine.listLayers().count, 5)
    }
}

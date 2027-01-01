// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Shared native and app-hosted fixture. Give the imported feature table a
/// synthetic acquisition receipt and its exact pinned bytes without running a
/// provider, then detach a separate elevation source after saving.
struct OfflineStudy {
    let package, detached, link: URL
    let terrainID: String
    let placesID: String

    init(directory: URL, unreadable: Bool = false) throws {
        let fixtures = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../../../../testdata/catalog-fixtures").standardized
        let vector = fixtures.appending(path: "vector/places-v1.geojson")
        package = directory.appending(path: "Fieldwork.bcarto")
        link = directory.appending(path: "linked-elevation.tif")
        detached = directory.appending(path: "detached.tif")
        try FileManager.default.copyItem(at: fixtures.appending(path: "raster/dem-nodata.tif"), to: link)
        let engine = Engine()
        try engine.setTerrainWritable(writable: true)
        let terrain = try engine.beginTerrainImport(options: TerrainImportOptions(
            sources: [TerrainSourceSpec(location: .linkedFile(path: link.path), band: 1,
                                        assumeHorizontalCrs: nil, assumeVerticalUnit: nil, attribution: "")],
            copyIntoMap: false, processingCrs: "EPSG:3857", resolutionM: 500,
            mapScaleDenominator: 100_000, parentId: nil), control: TerrainOperationControl())
        terrainID = try engine.commitPreparedTerrain(prepared: terrain.prepare(), name: "External relief").id
        try engine.setLayerVisibility(id: terrainID, visible: false)
        placesID = try engine.importVector(path: vector.path, name: "Field locations").id
        try engine.setViewExtent(extent: .init(minX: 1_110_000, minY: 6_440_000, maxX: 1_130_000, maxY: 6_463_000))
        try engine.savePackage(path: package.path)
        let path = package.appending(path: "project.json")
        guard var project = try JSONSerialization.jsonObject(with: Data(contentsOf: path)) as? [String: Any],
              var layers = project["layers"] as? [[String: Any]],
              let index = layers.firstIndex(where: { $0["id"] as? String == placesID }) else {
            throw CocoaError(.coderReadCorrupt)
        }
        let digest = "7125621074155f409f89ee25497e119d31516300a8a7fefee0d1a37bb4c695d8"
        let pinned = "assets/sources/\(digest).geojson"
        let target = package.appending(path: pinned)
        try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: vector, to: target)
        let record = #"""
            {
              "dataset_id":"fixture.places","provider_id":"fixture","release":{"id":"v1","pinned":true},
              "plan_id":"\#(digest)",
              "requested_area":{
                "kind":{"kind":"current_view","extent":{"min_x":10,"min_y":50,"max_x":10.15,"max_y":50.1}},
                "bounds":{"west":10,"south":50,"east":10.15,"north":50.1},"crs":"EPSG:4326","axis_order":"lon_lat",
                "source_crs":"EPSG:4326","source_extent":{"min_x":10,"min_y":50,"max_x":10.15,"max_y":50.1},"frozen_at_revision":1
              },
              "delivered_area":{"west":10.01,"south":50.01,"east":10.12,"north":50.07},
              "delivered_count":8,"completeness":{"kind":"complete"},
              "resolved_assets":[{"location":"https://example.invalid/places.geojson","bytes":1230,"sha256":"\#(digest)",
                "pinned":{"path":"\#(pinned)","sha256":"\#(digest)","bytes":1230}}],
              "transformations":[],"licence":{"status":"known","name":"CC0-1.0","restrictions":[]},
              "attribution":"Catalog fixture pack (synthetic)","retrieved_on":"2026-10-20","credential":{"kind":"none"}
            }
            """#
        let snapshot = try JSONSerialization.jsonObject(with: Data((unreadable ? "{}" : record).utf8))
        layers[index]["provenance"] = ["kind": "catalog", "snapshot": snapshot]
        project["layers"] = layers
        try JSONSerialization.data(withJSONObject: project).write(to: path, options: .atomic)
        // The synthetic receipt changed the saved bytes. Model an unstamped
        // writer, as in carto_testkit::unstamp_fixture, before detaching the link.
        try engine.manifestJson().write(to: package.appending(path: "manifest.json"),
                                        atomically: true, encoding: .utf8)
        try FileManager.default.moveItem(at: link, to: detached)
    }
}

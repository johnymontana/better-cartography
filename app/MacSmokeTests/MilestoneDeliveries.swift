// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import XCTest
@testable import BetterCartography

extension MilestoneHost {
    func alpine() async throws {
        let first = try await inspect(fixture("intake/trails.kmz"))
        let report = try XCTUnwrap(first.report)
        let point = try XCTUnwrap(report.kml?.first)
        XCTAssertEqual(point.title, "Alpine › 森林 › Nord › Points")
        XCTAssertEqual(point.ignoredAssets, 1)
        XCTAssertEqual(point.style.point, "#cc6633")
        XCTAssertEqual(point.style.diameterPt, 9)
        XCTAssertTrue(report.layers.first?.warnings.contains { $0.contains("Network links") } == true)
        XCTAssertEqual(report.layers.count, 4)
        for index in first.drafts.indices {
            first.drafts[index].include = true
            first.drafts[index].accepted = true
        }
        try await capture("436-kmz")
        try await publish(first)
        let group = try XCTUnwrap(document.state.selectedLayerID)

        let update = try await inspect(fixture("intake/trails-update.kml"))
        update.refreshGroup = group
        let previous = try XCTUnwrap(update.prior)
        XCTAssertEqual(previous.target.digest, report.digest)
        XCTAssertEqual(previous.layers.count, 4)
        let revised = try XCTUnwrap(update.report?.layers.first)
        XCTAssertTrue(revised.fields.contains { $0.name == "data_access" })
        update.drafts[revised.index].accepted = true
        try await capture("436-refresh")
        try await publish(update)
        XCTAssertEqual(document.state.selectedLayerID, group)
        let batch = previous.target.batch
        func visible() -> Bool? { document.engine.listLayers().first { $0.id == batch }?.visible }
        XCTAssertEqual(visible(), false)
        XCTAssertEqual(undo.undoActionName, "Refresh KML")
        undo.undo()
        XCTAssertEqual(visible(), true)
        undo.redo()
        XCTAssertEqual(visible(), false)
        try journey.log("436 verified KMZ hierarchy, ignored resources and reversible KML refresh.")
    }

    func survey() async throws {
        let first = try await inspect(fixture("intake/two-geometries.parquet"))
        let layers = try XCTUnwrap(first.report?.layers)
        XCTAssertEqual(layers.count, 2)
        XCTAssertTrue(first.drafts.allSatisfy { !$0.include })
        let layer = try XCTUnwrap(layers.first { $0.name.hasSuffix("/ survey") })
        XCTAssertEqual(layer.crs, "EPSG:4326")
        first.drafts[layer.index].include = true
        first.drafts[layer.index].accepted = true
        first.drafts[layer.index].parquet.key = "code"
        try await capture("438-geometry")
        try await publish(first)
        let original = try XCTUnwrap(document.state.selectedLayerID)
        let update = try await inspect(fixture("intake/revised.parquet"))
        let before = document.engine.revision()
        try await settle()
        try await complete(update.reviewParquet(), "Parquet revision preview", update.message)
        let result = try XCTUnwrap(update.revisionPreview?.counts, update.message ?? "No Parquet review")
        XCTAssertEqual(result.column, "survey")
        XCTAssertEqual(result.retained, 1)
        XCTAssertEqual(result.removed, 1)
        XCTAssertEqual(result.added, 1)
        XCTAssertEqual(document.engine.revision(), before)
        try await capture("438-revision")
        try await publish(update)
        let added = try XCTUnwrap(document.state.selectedLayerID)
        XCTAssertNotEqual(added, original)
        for id in [original, added] {
            XCTAssertEqual(try document.engine.describeLayer(layerId: id).rowCount, 2)
        }
        try journey.log("438 verified explicit GeoParquet geometry selection and both keyed revisions.")
    }

    /// Same metres and keys as m5.5/shared-seam.csv. Supply the source CRS
    /// to GDAL explicitly so the intake sheet can verify the projected units.
    func representations() async throws {
        let input = try file("districts.geojson", #"""
        {"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"urn:ogc:def:crs:EPSG::3857"}},"features":[
         {"type":"Feature","properties":{"area_id":"west"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[11,2],[9,4],[11,6],[9,8],[10,10],[0,10],[0,0]]]}},
         {"type":"Feature","properties":{"area_id":"east"},"geometry":{"type":"Polygon","coordinates":[[[10,0],[20,0],[20,10],[10,10],[9,8],[11,6],[9,4],[11,2],[10,0]]]}}
        ]}
        """#)
        let source = try await inspect(input)
        let layer = try XCTUnwrap(source.report?.layers.first)
        XCTAssertEqual(layer.crs, "EPSG:3857")
        source.drafts[layer.index].accepted = true
        try await publish(source)
        let id = try XCTUnwrap(document.state.selectedLayerID)
        document.showScaleRepresentations(nil)
        let presented = try await sheet()
        let model = try XCTUnwrap(presented.contentViewController as? NSHostingController<ScaleRepresentationInspector>).rootView.model
        try await journey.wait("Inspect polygon coverage", timeout: .seconds(20)) {
            !model.request.isLoading && (model.info != nil || model.message != nil)
        }
        let info = try XCTUnwrap(model.info, model.message ?? "No scale settings")
        XCTAssertEqual(info.metresPerUnit, 1)
        XCTAssertTrue(info.variants.isEmpty)
        let before = document.engine.revision()
        model.settings.keyColumn = "area_id"
        try await settle()
        try await complete(model.preview(), "Overview preview", model.message)
        let overview = try XCTUnwrap(model.review, model.message ?? "No simplified seam")
        XCTAssertEqual(overview.groundMetres, 3)
        XCTAssertEqual(overview.counts.changed, 2)
        XCTAssertEqual(overview.counts.sourceVertices, 18)
        XCTAssertEqual(overview.counts.resultVertices, 10)
        XCTAssertEqual(document.engine.revision(), before)
        try await capture("448-overview", end: true)
        XCTAssertTrue(edit { model.apply() })
        try await journey.wait("Reload Overview", timeout: .seconds(20)) { !model.request.isLoading }
        XCTAssertEqual(model.info?.variants.first?.settings.name, "Overview")
        XCTAssertEqual(undo.undoActionName, "Set Scale Representation")
        model.settings.protectedKeys = ["west"]
        try await settle()
        try await complete(model.preview(), "Protected seam preview", model.message)
        let protected = try XCTUnwrap(model.review, model.message ?? "No protected seam")
        XCTAssertEqual(protected.counts.changed, 0)
        XCTAssertEqual(protected.counts.resultVertices, 18)
        try await capture("448-protected", end: true)
        model.discard()
        try await closeSheet()
        undo.undo()
        XCTAssertEqual(try document.engine.describeLayer(layerId: id).rowCount, 2)
        undo.redo()

        // A saved drawing variant must never replace authoritative vertices
        // in a geographic delivery. Check both rings through Foundation.
        document.state.selectedLayerIDs = [id]
        let export = try await exportSheet()
        export.draft.format = "geojson"
        let url = try await write(export, name: "districts-original.geojson")
        let data = try Data(contentsOf: url)
        let root = try XCTUnwrap(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        let features = try XCTUnwrap(root["features"] as? [[String: Any]])
        XCTAssertEqual(features.count, 2)
        for feature in features {
            let geometry = try XCTUnwrap(feature["geometry"] as? [String: Any])
            let rings = try XCTUnwrap(geometry["coordinates"] as? [[[Double]]])
            XCTAssertEqual(rings.first?.count, 9)
        }
        try journey.log("448 verified 18 to 10 vertices, protected seam, Undo/Redo and original geometry in GeoJSON.")
    }

    private func exportSheet() async throws -> DataExportModel {
        document.exportGeographicData(nil)
        let model = try await boundModel(DataExportModel.self)
        try await journey.wait("Load selected tables", timeout: .seconds(20)) {
            !model.request.isLoading && (!model.draft.layers.isEmpty || model.message != nil)
        }
        _ = try XCTUnwrap(model.draft.layers.first, model.message ?? "No selected tables")
        return model
    }

    @discardableResult
    private func write(_ model: DataExportModel, name: String, evidence: String? = nil) async throws -> URL {
        let revision = document.engine.revision()
        try await settle()
        try await complete(model.preview(), "Export review for \(name)", model.message)
        let review = try XCTUnwrap(model.review, model.message ?? "No export review")
        XCTAssertEqual(review.revision, revision)
        XCTAssertEqual(review.layers.count, model.draft.layers.count)
        XCTAssertTrue(review.layers.allSatisfy { $0.rows == 2 && !$0.derived })
        model.accepted = true
        if let evidence {
            let sites = try XCTUnwrap(review.layers.first { $0.name == "sites" })
            XCTAssertEqual(sites.targetCrs, "EPSG:4326")
            XCTAssertEqual(sites.zRows, 2)
            XCTAssertEqual(sites.fields.map(\.name), ["identifier", "name", "value"])
            XCTAssertEqual(sites.fields.last?.nulls, 1)
            try await capture(evidence, end: true)
        }
        let output = journey.root.appendingPathComponent(name)
        try await complete(model.export(to: output, replace: false), "Stage \(name)", model.message)
        try await complete(model.publication, "Publish \(name)", model.message)
        XCTAssertEqual(model.output, output, model.message ?? "No published file")
        XCTAssertEqual(document.engine.revision(), revision)
        try await closeSheet(alreadyClosing: true)
        return output
    }

    /// Exercise the documented independent readback recipe. The smoke script
    /// passes all three outputs to testdata/intake/check_delivery.py.
    func deliveries() async throws {
        func load(_ name: String) async throws -> String {
            let intake = try await inspect(fixture("intake/" + name))
            let layer = try XCTUnwrap(intake.report?.layers.first)
            XCTAssertEqual(layer.rows, 2)
            intake.drafts[layer.index].accepted = true
            try await publish(intake)
            return try XCTUnwrap(document.state.selectedLayerID)
        }
        let sites = try await load("places.geojson")
        let notes = try await load("names.csv")
        for format in ["geopackage", "geojson", "csv"] {
            document.state.selectedLayerIDs = format == "geopackage" ? [sites, notes] : [sites]
            let model = try await exportSheet()
            XCTAssertEqual(model.draft.layers.count, format == "geopackage" ? 2 : 1)
            model.draft.format = format
            if format == "csv" { model.draft.csv = "xy" }
            if model.draft.allowsTarget { model.draft.target = "EPSG:4326" }
            model.draft.discardZm = true
            for index in model.draft.layers.indices {
                let layer = model.draft.layers[index]
                model.draft.layers[index].name = layer.id == sites ? "sites" : "notes"
                let code = try XCTUnwrap(layer.columns.firstIndex { $0.source == "code" })
                model.draft.layers[index].columns[code].name = "identifier"
            }
            let name = format == "geopackage" ? "delivery.gpkg" : "sites." + model.draft.suffix
            try await write(model, name: name, evidence: "452-" + format)
        }
        try journey.log("452 exported both GeoPackage tables and the point-layer GeoJSON and XY CSV without changing the map.")
    }
}

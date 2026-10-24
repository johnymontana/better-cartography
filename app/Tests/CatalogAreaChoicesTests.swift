// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// #778: the area choices decode and encode as the engine's JSON, the
/// model asks the engine for a corridor of the one selected line, and the
/// plan's outline, requested area and area rule are what the views show.
@MainActor
struct CatalogAreaChoicesTests {
    @Test func areaKindsRoundTripTheEngineJSON() throws {
        let corridor = #"{"distance_m":500,"feature":{"feature_id":0,"layer_id":"4d1c"},"kind":"route_corridor"}"#
        let kind = try CatalogJSON.decode(CatalogAreaKind.self, from: corridor)
        #expect(kind == .routeCorridor(line: [], distanceM: 500,
                                       feature: CatalogFeatureBinding(layerId: "4d1c", featureId: 0, layerRevision: nil)))
        #expect(try CatalogJSON.encodeText(kind) == corridor)
        #expect(kind.name == "route_corridor")
        #expect(kind.title == "Route corridor · 500 m")
        let frozen = try CatalogJSON.decode(CatalogAreaKind.self, from:
            #"{"kind":"route_corridor","line":[[-110.7,43.5],[-110.6,43.6]],"distance_m":1500.0,"feature":{"layer_id":"4d1c","feature_id":2,"layer_revision":4}}"#)
        guard case .routeCorridor(let line, let distance, let feature) = frozen else { Issue.record("\(frozen)"); return }
        #expect(line == [[-110.7, 43.5], [-110.6, 43.6]] && distance == 1500 && feature?.layerRevision == 4)
        #expect(frozen.title == "Route corridor · 1.5 km")
        let polygon = #"{"feature":{"feature_id":3,"layer_id":"4d1c"},"kind":"selected_polygon"}"#
        let p = try CatalogJSON.decode(CatalogAreaKind.self, from: polygon)
        #expect(try CatalogJSON.encodeText(p) == polygon)
        #expect(p.title == "Selected polygon" && p.name == "selected_polygon")
        let typed = #"{"bounds":{"east":-110.6,"north":43.6,"south":43.4,"west":-110.9},"kind":"typed_bounds"}"#
        let t = try CatalogJSON.decode(CatalogAreaKind.self, from: typed)
        #expect(try CatalogJSON.encodeText(t) == typed)
        #expect(t.title == "Typed bounds" && t.name == "typed_bounds")
        // The rule is sent only when it cuts; an old plan without it decodes.
        var request = CatalogPlanRequest(datasetId: "overture.places", area: t)
        #expect(!(try CatalogJSON.encodeText(request)).contains("area_rule"))
        request.areaRule = .clip
        #expect(try CatalogJSON.encodeText(request).contains(#""area_rule":"clip""#))
    }

    @Test func resultTextNamesTheRule() {
        #expect(CatalogText.result("clipped_working_copy", clip: true) == "Intersecting features, editable working copy")
        #expect(CatalogText.result("clipped_working_copy", clip: true, rule: .clip) == "Clipped to the area, editable working copy")
        #expect(CatalogText.result("clipped_working_copy", clip: false, rule: .clip) == "Everything delivered, editable working copy")
        #expect(CatalogText.result("clipped_working_copy", clip: true, rule: .clip, raster: true)
                == "Cropped to the area's envelope, managed copy")
        #expect(CatalogAreaChoices.metres(500) == "500 m")
        #expect(CatalogAreaChoices.area(CatalogAreaEstimate(value: 2.4523, reason: nil)) == "≈ 2.45 km²")
        #expect(CatalogAreaChoices.area(CatalogAreaEstimate(value: nil, reason: "area unsupported: x")) == "Unknown · area unsupported: x")
        #expect(CatalogTypedBoundsPopover.parse(west: "170", south: "-20", east: "-170", north: "-10")
                == CatalogGeographicBounds(west: 170, south: -20, east: -170, north: -10))
        #expect(CatalogTypedBoundsPopover.parse(west: "x", south: "1", east: "2", north: "3") == nil)
        #expect(CatalogCorridorPopover.parse("500") == 500)
        #expect(CatalogCorridorPopover.parse("0") == nil && CatalogCorridorPopover.parse("100001") == nil)
    }

    /// The outline is mapped like the render: its extent grown to the
    /// frame's aspect around its centre, y down.
    @Test func outlineMapsIntoTheFittedImage() {
        let outline = CatalogAreaOutline(crs: "EPSG:3857", extent: CatalogBbox(minX: 0, minY: 0, maxX: 10, maxY: 10),
                                         rings: [[[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]]])
        let rings = CatalogAreaChoices.project(outline, into: CGSize(width: 200, height: 100))
        // A square in a 2:1 frame: 100 pixels wide, centred, y flipped.
        #expect(rings.count == 1)
        #expect(rings[0][0] == CGPoint(x: 50, y: 100))
        #expect(rings[0][2] == CGPoint(x: 150, y: 0))
    }

    /// A river in the attribute table: Route corridor… plans a corridor of
    /// it; the plan carries the outline and the requested area, both change
    /// with the distance, and typed bounds across 180° are blocked.
    @Test func corridorOfTheSelectedLinePlansWithOutlineAndArea() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let source = directory.appendingPathComponent("river.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[-110.75,43.40],[-110.72,43.45],[-110.70,43.50]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let document = MapDocument()
        defer { document.close() }
        let client = RecordingCatalogClient(engine: document.engine)
        let model = CatalogSearchModel(document: document, client: client, launcher: NotInThisBuildLauncher())
        document.importFile(at: source)
        let layer = try #require(document.state.layers.first?.id)
        model.select("overture.places")
        await model.settle()
        // Nothing selected: the corridor is not offered a feature.
        #expect(model.areaFeatureHelp(polygon: false) == CatalogAreaChoices.selectLineHelp)
        // Selected polygon is disabled in the picker and says why.
        #expect(model.areaFeatureHelp(polygon: true) == CatalogAreaChoices.selectPolygonHelp)
        #expect(CatalogAreaPicker.selectedPolygonTitle(model.areaFeatureHelp(polygon: true))
                == "Selected polygon (select one polygon feature in the attribute table)")
        #expect(CatalogAreaPicker.selectedPolygonTitle(nil) == "Selected polygon")
        model.chooseRouteCorridor(distanceM: 500)
        await model.settle()
        #expect(model.areaKind == .mapExtent)
        document.state.selectedFeatureLayerID = layer
        document.state.selectedFeatureIDs = [0]
        #expect(model.areaFeatureHelp(polygon: false) == nil)
        model.chooseRouteCorridor(distanceM: 500)
        await model.settle()
        let p500 = try #require(model.plan, "\(model.planError ?? "no error")")
        #expect(p500.area.kind.title == "Route corridor · 500 m")
        #expect(p500.acquirable)
        let outline = try #require(p500.areaOutline)
        #expect(outline.crs == "EPSG:3857" && outline.rings.count == 1 && outline.rings[0].count > 16)
        let km2 = try #require(p500.estimates.areaKm2?.value)
        #expect(km2 > 11 && km2 < 14)
        #expect(try #require(p500.area.footprint).areaKm2 == km2)
        let rows = CatalogPlanForm.estimateRows(p500)
        #expect(rows.last?.title == "Requested area" && rows.last?.value.hasPrefix("≈ ") == true)
        let lines = CatalogPlanForm.lines(p500, attributionRequired: true)
        #expect(lines.contains("Area: Route corridor · 500 m"))
        #expect(lines.contains { $0.hasPrefix("Buffer of feature 0 by 500 m · layer revision") })
        #expect(lines.contains("Area rule: Intersect · features meeting the area, kept whole"))
        #expect(CatalogAreaChoices.outline(of: p500, for: model.areaKind) == outline)
        #expect(CatalogAreaChoices.outline(of: p500, for: .routeCorridor(line: [], distanceM: 1000,
            feature: model.singleSelectedFeature)) == nil, "a plan for another distance is not outlined")
        // 1000 m: a larger area and another plan.
        model.chooseRouteCorridor(distanceM: 1000)
        await model.settle()
        let p1000 = try #require(model.plan)
        #expect(try #require(p1000.estimates.areaKm2?.value) > 1.9 * km2)
        #expect(p1000.planId != p500.planId)
        // Clip cuts: another plan id, and the inspector says so.
        model.areaRule = .clip
        await model.settle()
        let cut = try #require(model.plan)
        #expect(cut.areaRule == .clip && cut.planId != p1000.planId)
        #expect(CatalogPlanForm.lines(cut, attributionRequired: true).contains("Result: Clipped to the area, editable working copy"))
        // A line is not a polygon: the engine refuses Selected polygon.
        model.chooseSelectedPolygon()
        await model.settle()
        #expect(model.plan == nil && model.planError?.contains("select one polygon feature") == true)
        // Across 180°: blocked with the remedy, Add disabled.
        model.chooseTypedBounds(CatalogGeographicBounds(west: 170, south: -20, east: -170, north: -10))
        await model.settle()
        let blocked = try #require(model.plan)
        #expect(!blocked.acquirable && !model.canAdd)
        #expect(model.addDisabledReason?.contains("plan 170…180 and -180…-170 as two areas") == true)
        // The coverage preview renders the outline's extent.
        let preview = CatalogCoveragePreviewModel(document: document)
        preview.activate(for: p500.area.kind)
        // Before the plan's outline arrives the corridor is not shown as the
        // whole map: a placeholder, no image, nothing outlined.
        #expect(preview.error == CatalogCoveragePreviewModel.outlinePending)
        #expect(preview.image == nil && preview.outlineRings.isEmpty)
        preview.update(for: p500.area.kind, outline: outline)
        #expect(preview.error == nil)
        #expect(preview.outlineRings.count == 1)
        #expect(preview.outlineRings[0].allSatisfy { (0...1).contains($0.x) && (0...1).contains($0.y) })
        // Hidden and shown again, the outline is kept.
        preview.deactivate()
        preview.activate(for: p500.area.kind)
        #expect(preview.outlineRings.count == 1)
    }

    /// After the add, the Source section names the requested area's kind
    /// apart from the delivered envelope.
    @Test func sourceRowsShowTheRequestedCorridor() throws {
        let json = LayerSourceTextTests.reportJSON.replacingOccurrences(
            of: #""requested_area":{"kind":{"kind":"current_view","extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08}}"#,
            with: #""requested_area":{"footprint":{"wkt":"POLYGON ((10 50, 10.1 50, 10.1 50.08, 10 50))","area_km2":2.45},"kind":{"kind":"route_corridor","line":[[10.0,50.0],[10.1,50.08]],"distance_m":500.0}"#)
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: json)
        let rows = Dictionary(uniqueKeysWithValues: LayerSourceText.rows(report).map { ($0.0, $0.1) })
        #expect(rows["Requested"] == "Route corridor · 500 m · Buffer of a 2-vertex line by 500 m · ≈ 2.45 km²")
        #expect(rows["Delivered area"] == "10.01…10.09, 50.01…50.07 · EPSG:4326 lon/lat")
    }
}

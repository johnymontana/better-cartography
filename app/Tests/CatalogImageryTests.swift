// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// WMS/WMTS imagery (#348): the sheet names the kinds, the plan's imagery
/// options encode as the engine's `OgcImageryRequest`, the resolved plan
/// and the layer's offer decode, and the result kinds read as the board
/// says. No request is made.
@MainActor
struct CatalogImageryTests {
    @Test func kindsAndResultsReadAsTheBoardSays() throws {
        let json = #"""
        {"service_url":"https://wms.example.org/wms","kind":"wms","version":"1.3.0","title":"Fixture WMS",
         "retrieved_on":"2026-10-22","licence_text":null,"output_formats":["image/png"],
         "datasets":[{"id":"wms.fx_relief-01234567","title":"Relief"}],"unsupported":[]}
        """#
        #expect(try CatalogJSON.decode(CatalogServiceDescription.self, from: json).kindTitle == "WMS 1.3.0")
        let wmts = json.replacingOccurrences(of: #""kind":"wms","version":"1.3.0""#, with: #""kind":"wmts","version":"1.0.0""#)
        #expect(try CatalogJSON.decode(CatalogServiceDescription.self, from: wmts).kindTitle == "WMTS 1.0.0")
        #expect(CatalogText.result("service_image", clip: true) == "Service image copy (not editable features)")
        #expect(CatalogText.result("live_service_link", clip: true) == "Live service link (needs network)")
        #expect(CatalogCollection.services.contains(try hit("wms.fx_relief-01234567")))
        #expect(CatalogCollection.services.contains(try hit("wmts.fx_relief-01234567")))
    }

    @Test func optionsEncodeAsTheEnginesRequest() throws {
        var request = CatalogPlanRequest(datasetId: "wms.fx_relief-01234567", area: .mapExtent)
        request.ogcImagery = CatalogOgcImageryRequest(style: "grey", crs: "EPSG:2056", resolution: 4,
                                                      tileMatrixSet: nil, storage: "live", keepPartial: true)
        let text = try CatalogJSON.encodeText(request)
        let object = try #require(try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
        let imagery = try #require(object["ogc_imagery"] as? [String: Any])
        #expect(imagery["style"] as? String == "grey")
        #expect(imagery["crs"] as? String == "EPSG:2056")
        #expect(imagery["resolution"] as? Double == 4)
        #expect(imagery["storage"] as? String == "live")
        #expect(imagery["keep_partial"] as? Bool == true)
        #expect(CatalogOgcImageryRequest().isEmpty)
        // The engine accepts the shape: a plan for an unknown dataset fails
        // on the dataset, not on the request's fields.
        do {
            _ = try Engine().catalogPlan(requestJson: text)
            Issue.record("an unknown dataset is refused")
        } catch {
            #expect(!"\(error)".contains("unknown field"))
        }
    }

    @Test func aNamedMatrixEncodesItsIdentifierAndOmitsAutomaticResolution() throws {
        let request = CatalogOgcImageryRequest(tileMatrixSet: "lv95", tileMatrix: "24")
        let encoded = try CatalogJSON.encodeText(request)
        let raw = try #require(try JSONSerialization.jsonObject(with: Data(encoded.utf8)) as? [String: Any])
        #expect(raw["tile_matrix_set"] as? String == "lv95")
        #expect(raw["tile_matrix"] as? String == "24")
        #expect(raw["resolution"] == nil)
        let set = #"""
        {"identifier":"lv95","crs":{"identifier":"EPSG:2056","code":"EPSG:2056",
         "axis_order":"east_north","unit":"metre"},"matrices":[{"identifier":"24","cell_size":10.0}]}
        """#
        let choices = try CatalogJSON.decode(CatalogTileMatrixSet.self, from: set)
        #expect(choices.matrices?.first?.identifier == request.tileMatrix)
        #expect(choices.matrices?.first?.cellSize == 10)
    }

    @Test func thePlanAndTheOfferDecode() throws {
        let plan = #"""
        {"kind":"wmts","endpoint":"https://t.example/wmts","version":"1.0.0","layer":"fx:relief","style":"default",
         "crs":{"identifier":"urn:ogc:def:crs:EPSG::2056","code":"EPSG:2056","axis_order":"east_north","unit":"metre",
                "metres_per_unit":1.0,"bbox":null},
         "format":"image/png","transparent":true,"time":"2026-01-01","requested_resolution":10.0,
         "tile_matrix_set":"lv95","tile_matrix":"24","pixel_size":10.0,"extent":[0,0,1,1],"width":200,"height":100,
         "requests":3,"storage":{"mode":"live","basis":"the service's terms (AccessConstraints: x) do not say"},
         "keep_partial":false,"cache_key":"00"}
        """#
        let p = try CatalogJSON.decode(CatalogOgcImageryPlan.self, from: plan)
        let rows = CatalogImageryText.lines(p).map { "\($0.title): \($0.value)" }
        #expect(rows == ["CRS: urn:ogc:def:crs:EPSG::2056 (east, north)", "Tile matrix: lv95 · 24",
                         "Image: 200 × 100 px", "Storage: Live service link (needs network)"])
        let offer = #"""
        {"layer":"fx:relief","crs":[{"identifier":"EPSG:4326","code":"EPSG:4326","axis_order":"north_east",
          "unit":"degree","metres_per_unit":111319.49,"bbox":null}],"unsupported_crs":[],"formats":["image/png"],
         "styles":[{"name":"default","title":"Default","legend_url":null,"is_default":true}],
         "dimensions":[{"name":"time","units":"ISO8601","default":"2026-01-01","extent":"2025-01-01,2026-01-01",
           "multiple_values":false,"nearest_value":false,"current":false}],
         "max_width":256,"max_height":256,"opaque":false,"min_scale_denominator":null,"max_scale_denominator":null,
         "attribution":{"title":"Fixture Survey","url":null,"logo_url":null},"access_constraints":"none","fees":"none",
         "get_map_url":"https://wms.example.org/wms","tile_matrix_sets":[],"resource_urls":[],"get_tile_url":null}
        """#
        let layer = try CatalogJSON.decode(CatalogOgcImageryLayer.self, from: offer)
        #expect(layer.dimensions.first?.values == ["2025-01-01", "2026-01-01"])
        #expect(layer.styles.first?.isDefault == true)
        #expect(CatalogImageryText.axis(layer.crs[0].axisOrder) == "north, east")
    }

    private func hit(_ id: String) throws -> CatalogSearchHit {
        let json = #"""
        {"dataset_id":"\#(id)","title":"Relief","provider_name":"x","geometry":{"raster":{"bands":4}},
         "licence_status":"check","credential":"none","release_id":"r",
         "estimates":{"features":{"value":null,"reason":"r"},"download_bytes":{"value":null,"reason":"r"},
         "disk_bytes":{"value":null,"reason":"r"},"requests":{"value":null,"reason":"r"}},"matched":[],"score":0}
        """#
        return try CatalogJSON.decode(CatalogSearchHit.self, from: json)
    }
}

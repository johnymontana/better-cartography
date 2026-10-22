// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// Connect a Service (#349): the sheet's reply decodes, the collection lists
/// only service datasets, and a refused URL reaches the user's text without
/// any request (the engine refuses a query string before sending).
@MainActor
struct CatalogServiceTests {
    @Test func servicesCollectionHoldsOnlyServiceDatasets() throws {
        let page = try CatalogJSON.decode(CatalogSearchPage.self, from: try Engine().catalogSearch(requestJson: #"{"text":""}"#))
        #expect(!page.hits.isEmpty)
        // No bundled dataset is a service dataset.
        #expect(page.hits.filter(CatalogCollection.services.contains).isEmpty)
        #expect(CatalogCollection.services.title == "Connected Services")
    }

    @Test func descriptionDecodesFromEngineJSON() throws {
        let json = #"""
        {"service_url":"https://example.org/wfs","kind":"wfs","version":"2.0.0","title":"Fixture WFS",
         "retrieved_on":"2026-10-21","licence_text":null,"output_formats":["application/json"],
         "datasets":[{"id":"wfs.fx_places-01234567","title":"Places","extra":1}],
         "unsupported":[{"name":"fx:raster","reason":"no GML geometry"}]}
        """#
        let d = try CatalogJSON.decode(CatalogServiceDescription.self, from: json)
        #expect(d.kindTitle == "WFS 2.0.0")
        #expect(d.datasets.map(\.id) == ["wfs.fx_places-01234567"])
        #expect(d.unsupported.first?.reason == "no GML geometry")
    }

    @Test func aURLWithAKeyIsRefusedWithTheReason() throws {
        let engine = Engine()
        do {
            _ = try engine.catalogDescribeService(url: "https://example.org/wfs?apikey=secret")
            Issue.record("a URL with a query string was described")
        } catch {
            let message = CatalogText.message(error)
            #expect(message.contains("connection profile"))
            #expect(!message.contains("secret"))
        }
    }
}

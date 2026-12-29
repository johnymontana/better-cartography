// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// STAC imagery (#347): the scene picker's rows decode from the engine's
/// JSON and present date, cloud, coverage and CRS; a plan request carries
/// the imagery choices as the engine's `service_options`; a search is the
/// user's click, never a side effect of selecting a dataset.
@MainActor
struct CatalogStacTests {
    @Test func regionalPilotUsesOfflineNamesAndRefusesExternalURLs() throws {
        let engine = Engine()
        let before = engine.revision()
        let names = ["Get hydrographie in Québec", "Höhenmodell", "awa", "shorelines", "eau Afrique", "cobertura"]
        let ids = ["qc.bassins", "swisstopo.swissalti3d", "linz.rivers-50327", "dea.shorelines", "deafrica.clear-2023", "mapbiomas.cover-11"]
        for (term, id) in zip(names, ids) {
            let result = try CatalogRegionSource.lookup(term, in: engine)
            #expect(result.datasetId == id)
            #expect(!result.credit.isEmpty)
        }
        #expect(throws: (any Error).self) {
            _ = try CatalogRegionSource.lookup("https://example.invalid?sig=secret", in: engine)
        }
        #expect(engine.revision() == before)
    }

    @Test func regionalNativeReviewAddsOnlyTheChosenDistribution() throws {
        let engine = Engine()
        let item = try CatalogRegionSource.lookup("hydrographie Québec", in: engine)
        let before = engine.revision()
        #expect(throws: (any Error).self) {
            _ = try engine.prepareRegion(datasetId: item.datasetId, path: "metadata.html",
                                         control: ServiceDescribeControl())
        }
        let review = try engine.prepareRegion(datasetId: item.datasetId, path: nil,
                                              control: ServiceDescribeControl())
        #expect(engine.revision() == before)
        let edit = try engine.documentLifecycleControl().beginNativeEdit()
        defer { edit.finish() }
        let layer = try engine.commitRegionNative(admission: edit, review: review)
        let json = try #require(engine.layerSource(layerId: layer))
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: json)
        #expect(report.snapshot.datasetId == item.datasetId)
        #expect(report.snapshot.requestedDetail == item.delivery)
        #expect(report.snapshot.attribution == item.credit)
        #expect(engine.listLayers().count == 1)
    }

    @Test func reviewedSwissSurveySurvivesEarlierBrowse() async {
        let document = MapDocument()
        defer { document.close() }
        let client = RecordingCatalogClient(engine: document.engine)
        let model = CatalogSearchModel(document: document, client: client, launcher: NotInThisBuildLauncher())
        model.browse(.elevation)
        model.reviewSavedSource(CatalogSwissSurvey.dataset)
        await model.settle()
        #expect(model.selectedDatasetId == CatalogSwissSurvey.dataset)
        #expect(model.descriptor?.id == CatalogSwissSurvey.dataset)
    }

    @Test func onlyExplicitSceneQualityRequestsSkipDatasetSearch() {
        #expect(CatalogComposerRoute.query(from: "Find the clearest image over my trail in July") == nil)
        #expect(CatalogComposerRoute.query(from: "Find Sentinel-2") == "Sentinel-2")
        #expect(CatalogComposerRoute.query(from: "Find “clearest image”") == "“clearest image”")
        #expect(CatalogComposerRoute.query(from: "Find cloud cover") == "cloud cover")
    }

    @Test func collectionOneEvidenceAndPixelRefusalAreOffline() throws {
        let engine = Engine()
        let before = engine.revision()
        let report = try engine.catalogSceneEvidence(offset: 0)
        #expect(report.contains(#""scenes":[]"#))
        let choice = CatalogSceneRead(searchId: "old", itemId: "not-returned", purpose: .mask, area: .mapExtent)
        let request = try CatalogJSON.encodeText(choice)
        #expect(request.contains(#""purpose":"clear_coverage""#))
        #expect(!request.contains("href"))
        #expect(throws: (any Error).self) {
            _ = try engine.catalogSceneRead(requestJson: request, control: ServiceDescribeControl())
        }
        let wire = #"{"search_id":"July","dataset_id":"stac.sentinel-2-c1-l2a-a7f9cdcd","requests":2,"candidates":[{"item_id":"later","cloud_cover":78,"coverage":{"observed":4,"inside":4,"clear":3,"clear_percent":75}},{"item_id":"missing","cloud_cover":0}]}"#
        let search = try CatalogJSON.decode(CatalogSceneSearch.self, from: wire)
        #expect(search.searchId == "July")
        #expect(search.candidates.first?.coverage?.clearPercent == 75)
        #expect(search.candidates.last?.coverage == nil)
        #expect(engine.revision() == before)
    }

    static let search = #"""
    {"dataset_id":"stac.s2-fixture-01234567","searched_on":"2026-10-22",
     "request":{"collections":["s2-fixture"],"bbox":{"west":10,"south":50,"east":10.1,"north":50.08},"datetime":null,"limit":100},
     "matched":4,"truncated":null,"requests":2,
     "candidates":[
      {"item_id":"s2-32632","collection":"s2-fixture","datetime":"2026-08-01T10:00:00Z","cloud_cover":5.0,
       "bbox":{"west":9.97,"south":49.98,"east":10.11,"north":50.09},"covers_area":true,"epsg":32632,
       "thumbnail":"https://example.org/thumb.jpg",
       "assets":[{"key":"red","role":"red","href":"https://example.org/B04.tif","media_type":null,"band_index":1,
                  "published_checksum":"1220ab","published_size":700}],"problem":null},
      {"item_id":"missing-band","collection":"s2-fixture","datetime":"2026-08-05T10:00:00Z","cloud_cover":3.0,
       "bbox":null,"covers_area":false,"epsg":32632,"thumbnail":null,"assets":[],
       "problem":"item missing-band has no green band asset"}]}
    """#

    @Test func pickerRowsDecodeAndPresentTheScene() throws {
        let s = try CatalogJSON.decode(CatalogSceneSearch.self, from: Self.search)
        #expect(s.candidates.map(\.itemId) == ["s2-32632", "missing-band"])
        let first = s.candidates[0]
        #expect(first.summary.contains("5% cloud"))
        #expect(first.summary.contains("covers the area"))
        #expect(first.summary.contains("EPSG:32632"))
        #expect(first.assets.first?.publishedChecksum == "1220ab")
        #expect(s.candidates[1].problem?.contains("green") == true)
        #expect(CatalogStac.searchSummary(s) == "2 scenes · 1 usable · 4 matched")
        let label = CatalogSceneRow.accessibilityText(first, position: 0)
        #expect(label.contains("mosaic position 1"))
        // Unknown keys and missing optional ones decode (decodeIfPresent).
        let minimal = try CatalogJSON.decode(CatalogSceneCandidate.self, from: #"{"item_id":"x","extra":1}"#)
        #expect(minimal.assets.isEmpty && minimal.coversArea == false)
    }

    @Test func planRequestEncodesImageryAsServiceOptions() throws {
        var request = CatalogPlanRequest(datasetId: "stac.s2-fixture-01234567", area: .mapExtent)
        request.serviceOptions = CatalogServiceOptions(imagery: CatalogImageryRequest(
            scenes: ["s2-32632", "partial"], priority: .newest, maxCloud: 10,
            stretch: .fixed(min: 0, max: 0.3)))
        let text = try CatalogJSON.encodeText(request)
        #expect(text.contains(#""service_options":{"imagery":{"max_cloud":10,"priority":"newest","scenes":["s2-32632","partial"],"stretch":{"kind":"fixed","max":0.3,"min":0}}}"#))
        // Without imagery a plan request is what it was before #347.
        let plain = try CatalogJSON.encodeText(CatalogPlanRequest(datasetId: "overture.places", area: .mapExtent))
        #expect(!plain.contains("service_options"))
        // The engine accepts the shape (and refuses imagery on a bundled
        // dataset with its reason).
        var bundled = CatalogPlanRequest(datasetId: "overture.places", area: .mapExtent)
        bundled.serviceOptions = CatalogServiceOptions(imagery: CatalogImageryRequest(maxCloud: 5))
        do {
            _ = try Engine().catalogPlan(requestJson: try CatalogJSON.encodeText(bundled))
            Issue.record("imagery options were accepted for a bundled dataset")
        } catch {
            #expect(CatalogText.message(error).contains("STAC"))
        }
        #expect(CatalogDisplayStretch.standard.title == "Percentile 2–98")
        let round = try CatalogJSON.decode(CatalogDisplayStretch.self, from: #"{"kind":"percentile","low":2,"high":98}"#)
        #expect(round == .standard)
    }

    @Test func stacDatasetsAreImageryNotElevation() throws {
        let hit = try CatalogJSON.decode(CatalogSearchHit.self, from: #"""
        {"dataset_id":"stac.s2-fixture-01234567","title":"Fixture Sentinel-2","provider_name":"Fixture",
         "geometry":{"raster":{"bands":4}},"licence_status":"varies","licence_name":null,"credential":"none",
         "release_id":"stac-0123","estimates":{"features":{"value":null,"reason":"x"},
         "download_bytes":{"value":null,"reason":"x"},"disk_bytes":{"value":null,"reason":"x"},
         "requests":{"value":null,"reason":"x"}},"score":0,"matched":[]}
        """#)
        #expect(CatalogCollection.imagery.contains(hit))
        #expect(!CatalogCollection.services.contains(hit))
        #expect(!CatalogCollection.elevation.contains(hit))
        #expect(CatalogStac.isStac(hit.datasetId))
    }

    /// #835: searching the cached descriptors for "sentinel" finds the
    /// bundled Earth Search Sentinel-2 with its licence and an estimate
    /// unknown until scenes are chosen; selecting it describes and plans it
    /// without a scene search (Find Scenes… sends one only when clicked),
    /// and Add stays disabled until scenes are chosen, with the reason.
    /// Choosing a scene plans again and Add is enabled. Landsat is listed
    /// with why it cannot be added and is never addable.
    @Test func bundledSentinel2IsFoundAndAddWaitsForScenes() async throws {
        let document = MapDocument()
        defer { document.close() }
        // A 0.1° Tetons map: small enough for one composite (the pixel cap
        // would block a world map whatever is chosen).
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        try document.engine.setViewExtent(extent: ViewExtent(minX: -110.85, minY: 43.70, maxX: -110.75, maxY: 43.80))
        let client = RecordingCatalogClient(engine: document.engine), launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: client, launcher: launcher)
        model.query = "sentinel"
        model.search()
        // Deliver the two edits' pending UI refresh after submitting the search.
        // The engine already has this revision when it reads the Tetons extent.
        document.changed()
        await model.settle()
        #expect(model.searchError == nil)
        #expect(model.page?.text == "sentinel")
        #expect(client.calls.count == 1)
        let hit = try #require(model.visibleHits.first)
        #expect(hit.datasetId == "stac.sentinel-2-c1-l2a-a7f9cdcd")
        #expect(model.visibleHits.contains { $0.datasetId == "stac.sentinel-2-l2a-01fccd95" })
        #expect(hit.providerName.hasPrefix("Earth Search by Element 84"))
        #expect(hit.licenceStatus == .known && hit.licenceName == "Copernicus Sentinel data terms")
        #expect(hit.unavailable == nil)
        #expect(CatalogResultRow(hit: hit).estimateText == "Unknown · unknown until scenes are chosen")
        #expect(CatalogStac.isStac(hit.datasetId), "the detail view shows the scene picker for it")

        model.select(hit.datasetId)
        await model.settle()
        #expect(model.descriptor?.unavailable == nil)
        #expect(model.descriptor?.licence.attribution == "Contains modified Copernicus Sentinel data")
        #expect(model.plan?.blockers == [.scenesNotChosen])
        #expect(CatalogImagerySection.scenesText(model.imagery, plan: model.plan) == "Choose in Find Scenes")
        #expect(model.addDisabledReason == "scenes not chosen: find this area's scenes and choose at least one")
        #expect(!model.canAdd)
        #expect(!model.canRecordServiceLicence, "its licence is the shipped one, not to be entered")
        #expect(!client.calls.contains { if case .stac = $0 { true } else { false } }, "nothing was searched")

        model.setScenes(["S2B_12TWP_20260605_0_L2A"])
        await model.settle()
        #expect(model.plan?.blockers.isEmpty == true)
        #expect(model.canAdd)

        model.query = "satellite imagery"
        model.search()
        await model.settle()
        let landsat = try #require(model.visibleHits.first { $0.datasetId == "stac.landsat-c2-l2-4f81f7d4" })
        #expect(landsat.unavailable == "bands are requester-pays on s3://usgs-landsat; see #834")
        #expect(CatalogResultRow(hit: landsat).accessibilityValueText.contains("cannot be added"))
        model.select(landsat.datasetId)
        await model.settle()
        #expect(model.descriptor?.unavailable == landsat.unavailable)
        #expect(model.plan?.blockers.contains(.providerUnavailable(owner: try #require(landsat.unavailable))) == true)
        #expect(!model.canAdd)
        #expect(!model.canRecordServiceLicence, "a licence would not make it addable")
        #expect(!client.calls.contains { if case .stac = $0 { true } else { false } })
    }

    /// Selecting a STAC dataset searches nothing; a cancelled search keeps
    /// nothing (the engine refuses before sending).
    @Test func aCancelledSceneSearchSendsNothing() throws {
        let control = ServiceDescribeControl()
        control.cancel()
        #expect(throws: (any Error).self) {
            _ = try Engine().catalogStacSearch(
                requestJson: #"{"dataset_id":"stac.none-00000000","area":{"kind":"map_extent"}}"#,
                control: control)
        }
    }
}

@MainActor
struct CatalogCoverTests {
    @Test func worldCoverKeepsEditionAndPublishedCodes() throws {
        let engine = Engine()
        let before = engine.revision()
        let text = try engine.catalogLandCover(datasetId: "worldcover.map-2021-v200", compareWith: "worldcover.map-2020-v100")
        let result = try CatalogJSON.decode(CatalogCoverReview.self, from: text)
        #expect(result.legend.classes.count == 11)
        #expect(result.legend.classes.first?.id == 10)
        #expect(result.legend.classes.first?.rgb == 0x006400)
        #expect(result.comparable == false)
        #expect(throws: (any Error).self) {
            _ = try engine.catalogLandCover(datasetId: "unknown", compareWith: nil)
        }
        #expect(engine.revision() == before)
    }
}

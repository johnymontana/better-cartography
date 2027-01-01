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
        #expect(CatalogComposerRoute.query(from: "Find hydrographie in Québec") == nil)
        #expect(CatalogComposerRoute.query(from: "Find stations near Québec") == "stations near Québec")
        #expect(CatalogComposerRoute.query(from: "Find “hydrographie Québec”") == "“hydrographie Québec”")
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

    @Test func regionalReviewRequiresTheCurrentIdleDirectory() {
        let document = MapDocument()
        defer { document.close() }
        let model = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: document.engine),
                                       launcher: RecordingLauncher())
        model.openDirectory(terms: "", feeds: true)
        model.directory.control = ServiceDescribeControl()
        model.chooseRegion()
        #expect(model.showingDirectory && !model.showingRegions)
        model.directory.cancel()
        model.chooseRegion()
        #expect(!model.showingDirectory && !model.showingRegions)
        // Another directory opened before the old dismissal callback arrived.
        model.openDirectory(terms: "")
        model.directoryDismissed()
        #expect(model.showingDirectory && !model.showingRegions)
        model.chooseRegion()
        model.directoryDismissed()
        #expect(!model.showingDirectory && model.showingRegions)
        #expect(document.engine.jobList().isEmpty && document.engine.listLayers().isEmpty)
    }

    @Test func linzReviewRejectsServiceURLsBeforeReadingTheirPaths() async throws {
        let document = MapDocument()
        defer { document.close() }
        let item = try CatalogRegionSource.lookup("awa", in: document.engine)
        let revision = document.engine.revision()
        for scheme in ["https", "file"] {
            let url = try #require(URL(string: "\(scheme)://example.invalid/river.geojson"))
            do {
                _ = try await item.addVector(to: document, from: url, control: .init())
                Issue.record("A remote URL was treated as a local export")
            } catch let error as URLError {
                #expect(error.code == .unsupportedURL)
            }
        }
        #expect(document.engine.revision() == revision && document.engine.listLayers().isEmpty)
    }

    @Test func regionalNativeReviewAddsOnlyTheChosenDistribution() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let metadata = root.appendingPathComponent("metadata.geojson")
        try Data("<html>not data</html>".utf8).write(to: metadata)
        let cases = [
            ("hydrographie Québec", "qc.bassins", "Ville de Québec", "NOM = 'Étang du Moulin' AND NIVEAU = 2"),
            ("shorelines", "dea.shorelines", "Geoscience Australia, doi:10.26186/116268",
             #""year" = 1999 AND certainty = 'unstable data' AND tide_datum = '0.0 m AMSL'"#),
            ("awa", "linz.rivers-50327", "LINZ Data Service", "t50_fid = 1")
        ]
        for (term, dataset, publisher, filter) in cases {
            let package = root.appendingPathComponent("\(dataset).bcarto")
            let saved = try saveRegionalVector(term, metadata: metadata, package: package)
            let reopened = Engine()
            try reopened.openPackage(path: package.path)
            #expect(reopened.listLayers().count == 1)
            let source = try reopened.layerSource(layerId: saved.layerId)
            let json = try #require(source)
            let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: json)
            #expect(report.snapshot == saved.snapshot)
            #expect(report.snapshot.datasetId == dataset)
            #expect(report.snapshot.deliveredCount == 1)
            #expect(report.snapshot.credential == .none)
            #expect(report.rights?.printing == .conditional)
            #expect(report.rights?.redistribution == .unknown)
            let credit = try #require(report.snapshot.attribution)
            #expect(credit.contains(publisher))
            #expect(report.snapshot.licence.attribution == credit)
            let query = TableQuery(offset: 0, limit: 1, sort: nil, filter: filter)
            #expect(try reopened.queryTable(layerId: saved.layerId, query: query).total == 1)
            let bounds = try #require(report.snapshot.deliveredArea)
            try await checkRegionalPrint(reopened, bounds: bounds, credit: credit,
                                         output: root.appendingPathComponent("\(dataset).svg"))
        }
    }

    private func saveRegionalVector(_ term: String, metadata: URL, package: URL) throws -> CatalogLayerSourceReport {
        let engine = Engine()
        _ = try engine.setCrs(crs: "EPSG:4326")
        let item = try CatalogRegionSource.lookup(term, in: engine)
        let before = engine.revision()
        for rejected in ["metadata.html", metadata.path] {
            #expect(throws: (any Error).self) {
                _ = try engine.prepareRegion(datasetId: item.datasetId, path: rejected,
                                             control: ServiceDescribeControl())
            }
        }
        var input: URL?
        if item.datasetId == "linz.rivers-50327" {
            #expect(throws: (any Error).self) {
                _ = try engine.prepareRegion(datasetId: item.datasetId, path: nil,
                                             control: ServiceDescribeControl())
            }
            // Synthetic WGS84 line matching the session's LINZ schema fixture.
            let file = package.deletingLastPathComponent().appendingPathComponent("river.geojson")
            let line = """
            {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"t50_fid":1},
             "geometry":{"type":"LineString","coordinates":[[174.71,-41.1],[174.72,-41.11]]}}]}
            """
            try Data(line.utf8).write(to: file)
            input = file
        }
        let review = try engine.prepareRegion(datasetId: item.datasetId, path: input?.path,
                                              control: ServiceDescribeControl())
        #expect(engine.revision() == before)
        #expect(engine.listLayers().isEmpty)
        let layer: String
        do {
            let edit = try engine.documentLifecycleControl().beginNativeEdit()
            defer { edit.finish() }
            layer = try engine.commitRegionNative(admission: edit, review: review)
        }
        let source = try engine.layerSource(layerId: layer)
        let json = try #require(source)
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: json)
        #expect(report.layerId == layer)
        #expect(report.snapshot.datasetId == item.datasetId)
        #expect(report.snapshot.release.id == item.edition)
        #expect(report.snapshot.requestedDetail == item.delivery)
        #expect(report.snapshot.attribution == item.credit)
        #expect(engine.listLayers().count == 1)
        try engine.savePackage(path: package.path)
        if let input { try FileManager.default.removeItem(at: input) }
        return report
    }

    private func checkRegionalPrint(_ engine: Engine, bounds: CatalogGeographicBounds, credit: String,
                                    output: URL) async throws {
        _ = try engine.pageAdd(specJson: #"{"size_pt":[960,500]}"#)
        let page = try #require(engine.resolvePageRange(pages: "1").first)
        let frame = try engine.artAddFrame(pageId: page, specJson: #"{"at_pt":[24,24],"size_pt":[912,392]}"#)
        let id = try JSONDecoder().decode(LayoutArtItem.self, from: Data(frame.utf8)).id
        let patch = try CatalogJSON.encodeText(["fit_extent": [bounds.west, bounds.south, bounds.east, bounds.north]])
        #expect(try engine.artFrameSet(artId: id, patchJson: patch))
        do {
            _ = try engine.preparePageExport(pageId: page, svg: true, dpi: 72, includeBleed: false, svgUnit: .pt)
            Issue.record("An uncredited regional page was accepted for printing")
        } catch {
            let message = CatalogText.message(error)
            #expect(message.contains("printing is conditional") && message.contains("visible attribution block"))
        }
        _ = try engine.pageAttributionAdd(pageId: page,
            specJson: #"{"at_pt":[24,452],"font":{"family":"Helvetica","size_pt":8}}"#)
        let job = try engine.preparePageExport(pageId: page, svg: true, dpi: 72, includeBleed: false, svgUnit: .pt)
        _ = try await Task.detached { try job.run(path: output.path, listener: nil) }.value
        let svg = try String(contentsOf: output, encoding: .utf8)
        #expect(svg.contains(credit))
        let xml = try XMLDocument(xmlString: svg, options: [])
        let paths = try xml.nodes(forXPath: "//*[local-name()='path' and @data-id]")
        #expect(!paths.isEmpty)
    }

    @Test func reviewedSwissSurveySurvivesEarlierBrowse() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let revision = engine.revision()
        let row = try CatalogRegionSource.lookup("Höhenmodell", in: engine)
        #expect(row.datasetId == CatalogSwissSurvey.dataset && row.language == "de")
        // A regional record cannot substitute for the survey or override its terms.
        #expect(throws: (any Error).self) {
            _ = try engine.prepareRegion(datasetId: row.datasetId, path: nil, control: ServiceDescribeControl())
        }
        let replacement = ServiceLicenceRequest(datasetId: row.datasetId, name: "CC0", attribution: "Fixture", url: nil)
        let request = try CatalogJSON.encodeText(replacement)
        do {
            _ = try engine.catalogSetServiceLicence(requestJson: request)
            Issue.record("The Swiss production licence was replaced")
        } catch {
            #expect(CatalogText.message(error).contains("bundled"))
        }
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: engine),
                                       launcher: launcher)
        model.browse(.elevation)
        model.reviewSavedSource(row.datasetId)
        await model.settle()
        #expect(model.selectedDatasetId == row.datasetId)
        #expect(model.descriptor?.id == row.datasetId)
        model.chooseArea(CatalogSwissSurvey.matterhorn)
        model.chooseSurvey(.init(year: 2024, spacing: "2"))
        await model.settle()
        let plan = try #require(model.plan)
        let survey = try #require(plan.serviceOptions?.survey)
        #expect(plan.datasetId == row.datasetId && plan.destination.destinationHost == row.host)
        #expect(plan.credential == .none && plan.licence.attribution == row.credit)
        #expect(plan.rights?.printing == .conditional)
        #expect(!survey.searched && survey.gaps.isEmpty && model.canAdd)
        #expect(survey.choice.spacing == "2" && survey.tiles.map(\.year) == [2024, 2024])
        #expect(survey.tiles.map(\.cell.key) == ["2616-1091", "2617-1091"])
        // The two 2 m COGs in swissalti3d-alps.json, excluding the XYZ and 0.5 m assets.
        #expect(survey.tiles.map(\.checksum) == [
            "12203ff8e8287cf93af1fe2fbf23c26bd48768f2684f19234957e60c442f66d1c63a",
            "1220f8ac2d9bed6596cc386b6d3221f21c9ca4ec18b895836706b6578060ef613eb0"
        ])
        #expect(launcher.planIds.isEmpty && engine.jobList().isEmpty)
        #expect(model.add() == "job-1")
        #expect(launcher.planIds == [plan.planId] && launcher.planJSONs.first == model.planJSON)
        #expect(engine.revision() == revision && engine.listLayers().isEmpty)
    }

    @Test func naipReviewsBothEditionsAndRefusesRenderedNIR() throws {
        #expect(CatalogComposerRoute.query(from: "Find the sharpest aerial imagery from 2023") == nil)
        #expect(CatalogComposerRoute.query(from: "Find NAIP") == "NAIP")
        #expect(CatalogComposerRoute.query(from: "Find “sharpest aerial imagery”") == "“sharpest aerial imagery”")
        let engine = Engine()
        let before = engine.revision()
        for (id, cm) in [("naip.co-2023-30cm", 30), ("naip.co-2021-60cm", 60)] {
            let survey = try CatalogAerialSurvey.read(engine, dataset: id)
            #expect(survey.bands == ["red", "green", "blue", "nir"])
            #expect(survey.priority.count == 2)
            #expect(survey.priority.allSatisfy { $0.gsdCm == cm && $0.epsg == 26913 })
            #expect(survey.deliveryHost != survey.alternateHost)
            let rgb = try engine.catalogNaip(datasetId: id, rendered: true, nir: false)
            let display = try CatalogJSON.decode(CatalogAerialSurvey.self, from: rgb)
            #expect(display.bands == ["red", "green", "blue"] && display.policy.contains("RGB only"))
            #expect(throws: (any Error).self) {
                try engine.catalogNaip(datasetId: id, rendered: true, nir: true)
            }
        }
        #expect(engine.revision() == before)
    }

    @Test func naipApprovalBindsTheSurveyHostAndAreaEvenWhenSwitchingPinnedEditions() async throws {
        #expect(CatalogConnectSheet.requiresPayerApproval("naip-aws"))
        #expect(CatalogConnectSheet.requiresPayerApproval(CatalogStac.landsatProfile))
        #expect(!CatalogConnectSheet.requiresPayerApproval("fixture-stac"))
        let document = MapDocument()
        defer { document.close() }
        let revision = document.engine.revision()
        // Only a profile name enters planning. The launcher records approvals locally.
        let client = RecordingCatalogClient(engine: document.engine, planProfile: "aerial-review")
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: client, launcher: launcher)
        let seam = CatalogGeographicBounds(west: -105.29, south: 39.9965, east: -105.2895, north: 40.0035)
        model.chooseTypedBounds(seam)
        model.reviewSavedSource("naip.co-2021-60cm")
        await model.settle()
        let older = try #require(model.plan)
        #expect(model.canAdd && older.datasetId == "naip.co-2021-60cm")
        #expect(model.add() == nil)
        model.reviewAlternative("naip.co-2023-30cm")
        #expect(!model.canAdd && model.add(approvedPlan: older) == nil)
        await model.settle()
        let current = try #require(model.plan)
        #expect(model.visibleHits.map(\.datasetId) == ["naip.co-2023-30cm"])
        #expect(current.datasetId == "naip.co-2023-30cm" && current.area.bounds == seam)
        #expect(model.canAdd && current.connectionScope?.cost == "aws_requester_pays")
        #expect(current.connectionScope?.providerProfile == "naip-aws")
        #expect(current.connectionScope?.destinationHost == "naip-analytic.s3.us-west-2.amazonaws.com")
        #expect(current.transfer?.unit == "cog_window" && current.transfer?.checkpointBudget == nil)
        #expect(model.add(approvedPlan: older) == nil)
        var wrongHost = current
        wrongHost.connectionScope?.destinationHost = "naipeuwest.blob.core.windows.net"
        #expect(model.add(approvedPlan: wrongHost) == nil)

        model.chooseTypedBounds(.init(west: -105.29, south: 39.997, east: -105.2895, north: 40.003))
        #expect(model.add(approvedPlan: current) == nil)
        await model.settle()
        let smaller = try #require(model.plan)
        #expect(model.canAdd && smaller.planId != current.planId)
        #expect(model.add(approvedPlan: current) == nil && launcher.planIds.isEmpty)
        #expect(model.add(approvedPlan: smaller) == "paid-job")
        #expect(launcher.approvedPayers == ["aerial-review"] && launcher.planIds == [smaller.planId])
        #expect(document.engine.jobList().isEmpty && document.engine.revision() == revision)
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
    /// Choosing a scene plans again. Landsat also requires its own payer.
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
        let sentinel = try #require(model.plan)
        // A payment confirmation must never fall through to a free Add,
        // even if the selection changes while the dialog is visible.
        #expect(model.add(approvedPlan: sentinel) == nil)
        #expect(launcher.planIds.isEmpty)

        model.query = "satellite imagery"
        model.search()
        await model.settle()
        let landsat = try #require(model.visibleHits.first { $0.datasetId == "stac.landsat-c2-l2-4f81f7d4" })
        #expect(landsat.unavailable == nil)
        model.select(landsat.datasetId)
        await model.settle()
        #expect(model.descriptor?.unavailable == landsat.unavailable)
        #expect(model.plan?.blockers.contains(.credentialMissing(providerProfile: CatalogStac.landsatProfile)) == true)
        #expect(model.plan?.blockers.contains(.scenesNotChosen) == true)
        #expect(model.plan?.destination.destinationHost == "usgs-landsat.s3.us-west-2.amazonaws.com")
        #expect(model.add() == nil && launcher.planIds.isEmpty)
        let evidence = try document.engine.catalogLandsatEvidence(offset: 0)
        #expect(evidence.contains("AWS Requester Pays"))
        #expect(evidence.contains(#""scenes":[]"#))
        #expect(!model.canAdd)
        #expect(!model.canRecordServiceLicence, "a licence would not make it addable")
        #expect(!client.calls.contains { if case .stac = $0 { true } else { false } })
    }

    @Test func landsatPayerAndSceneMatchTheOfflinePlan() throws {
        let engine = Engine()
        _ = try engine.setCrs(crs: "EPSG:4326")
        try engine.setViewExtent(extent: ViewExtent(minX: -105.3, minY: 40, maxX: -105.28, maxY: 40.02))
        let revision = engine.revision()
        var request = CatalogPlanRequest(datasetId: CatalogStac.landsatID, area: .mapExtent)
        request.credential = .profile(profileId: "survey")
        let scene = "LC09_L2SP_033032_20261227_02_T1"
        request.serviceOptions = CatalogServiceOptions(imagery: CatalogImageryRequest(scenes: [scene]))
        let json = try engine.catalogPlan(requestJson: try CatalogJSON.encodeText(request))
        let reviewed = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: json)
        #expect(reviewed.connectionScope?.profileId == "survey")
        #expect(reviewed.connectionScope?.cost == "aws_requester_pays")
        #expect(reviewed.serviceOptions?.imagery?.scenes == [scene])
        #expect(!json.contains("aws_payer"))
        // A user-supplied reference alone cannot grant permission.
        #expect(throws: (any Error).self) {
            _ = try engine.catalogAcquisitionRun(planJson: json, idempotencyKey: nil)
        }
        #expect(engine.revision() == revision)
        let candidate = try CatalogJSON.decode(CatalogSceneCandidate.self, from: #"""
        {"item_id":"LC09_L2SP_033032_20261227_02_T1","landsat":{"platform":"landsat-9",
        "product_id":"LC09_L2SP_033032_20261227_20261228_02_T1","level":"L2SP","processed":"2026-12-28T00:00:00Z",
        "footprint":[[-106,39],[-104,39],[-104,41],[-106,41],[-106,39]],"valid_pixels":null}}
        """#)
        #expect(candidate.landsat?.validPixels == nil)
        #expect(CatalogSceneRow.accessibilityText(candidate, position: nil).contains("processed 2026-12-28"))
    }

    @Test func landsatRequiresApprovalOfTheExactPayerScenesAndAreaForEachAdd() async throws {
        let document = MapDocument()
        defer { document.close() }
        let revision = document.engine.revision()
        let reply = #"""
        {"dataset_id":"stac.landsat-c2-l2-4f81f7d4","requests":1,
         "candidates":[{"item_id":"LC09_L2SP_033032_20261227_02_T1"}]}
        """#
        let client = RecordingCatalogClient(engine: document.engine, sceneReply: reply, planProfile: "survey")
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: client, launcher: launcher)
        model.select(CatalogStac.landsatID)
        model.chooseArea(.typedBounds(bounds: .init(west: -105.3, south: 40, east: -105.28, north: 40.02)))
        await model.settle()
        #expect(!model.canAdd && model.sceneSearch == nil)
        model.findScenes()
        await model.settle()
        let scene = try #require(model.sceneSearch?.candidates.first?.itemId)
        model.toggleScene(scene)
        await model.settle()
        let reviewed = try #require(model.plan)
        #expect(model.canAdd && reviewed.connectionScope?.cost == "aws_requester_pays")
        #expect(reviewed.transfer?.checkpointBudget == nil)
        #expect(model.add() == nil)
        var wrongPayer = reviewed
        wrongPayer.connectionScope?.profileId = "different"
        #expect(model.add(approvedPlan: wrongPayer) == nil)
        var wrongScenes = reviewed
        wrongScenes.serviceOptions?.imagery?.scenes = []
        #expect(model.add(approvedPlan: wrongScenes) == nil)
        #expect(launcher.planIds.isEmpty)

        model.findScenes()
        model.cancelSceneSearch()
        await model.settle()
        #expect(!model.canAdd && model.add(approvedPlan: reviewed) == nil)
        #expect(launcher.approvedPayers.isEmpty && client.pixelRequests.isEmpty)

        model.chooseArea(.typedBounds(bounds: .init(west: -105.3, south: 40, east: -105.29, north: 40.01)))
        #expect(model.add(approvedPlan: reviewed) == nil)
        await model.settle()
        model.findScenes()
        await model.settle()
        model.toggleScene(scene)
        await model.settle()
        let current = try #require(model.plan)
        let json = try #require(model.planJSON)
        #expect(model.canAdd && current.planId != reviewed.planId)
        #expect(model.add(approvedPlan: reviewed) == nil)
        #expect(model.add(approvedPlan: current) == "paid-job")
        #expect(model.add() == nil)
        #expect(launcher.approvedPayers == ["survey"] && launcher.planIds == [current.planId])
        #expect(launcher.planJSONs == [json])
        #expect(model.sceneRead == nil && model.scenePreviews.isEmpty)
        #expect(document.engine.jobList().isEmpty && document.engine.revision() == revision)
    }

    @Test func cancelledSceneRefreshRequiresReviewBeforeAdd() async throws {
        let document = MapDocument()
        defer { document.close() }
        let reply = #"""
        {"search_id":"summer","dataset_id":"stac.sentinel-2-c1-l2a-a7f9cdcd","requests":1,
         "candidates":[{"item_id":"first"},{"item_id":"second"},{"item_id":"unusable","problem":"missing red"}]}
        """#
        let client = RecordingCatalogClient(engine: document.engine, sceneReply: reply)
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: client, launcher: launcher)
        model.select(CatalogStac.sentinelC1ID)
        model.chooseTypedBounds(.init(west: -105.3, south: 40, east: -105.28, north: 40.02))
        await model.settle()
        model.findScenes()
        await model.settle()
        model.setScenes(["second", "first"])
        await model.settle()
        let offer = try #require(model.offer())
        #expect(model.isCurrent(offer))

        // The recording client returns a result even after cancellation.
        model.findScenes()
        #expect(model.planJSON == nil && !model.canAdd)
        model.cancelSceneSearch()
        #expect(model.confirm(offer) == nil && model.add() == nil)
        await model.settle()
        #expect(model.sceneSearch == nil && model.planJSON == nil)
        #expect(model.addDisabledReason?.contains("Find Scenes") == true)
        model.setPriority(.newest)
        await model.settle()
        #expect(!model.canAdd && model.add() == nil && model.offer() == nil)

        let other = CatalogSearchModel(document: document, client: client, launcher: RecordingLauncher())
        other.select("natural-earth.ne_110m_admin_0_countries")
        await other.settle()
        let job = try #require(other.add())
        guard case .dataset(let input) = document.studioActivity.review(for: job) else {
            Issue.record("Missing Activity review")
            return
        }
        model.review(input)
        await model.settle()
        model.restoreDraft()
        await model.settle()
        #expect(model.selectedDatasetId == CatalogStac.sentinelC1ID)
        #expect(!model.canAdd && model.add() == nil && model.sceneSearch == nil)

        // A fresh result can restore only usable IDs, in the user's order.
        model.setScenes(["second", "unusable", "missing", "first"])
        model.findScenes()
        await model.settle()
        #expect(model.imagery.scenes == ["second", "first"])
        #expect(model.plan?.serviceOptions?.imagery?.scenes == ["second", "first"])
        #expect(model.canAdd && !model.isCurrent(offer))
        #expect(launcher.planIds.isEmpty && document.engine.jobList().isEmpty)
    }

    @Test func sceneReviewRejectsLateSearchesAndStalePixelApprovals() async throws {
        let document = MapDocument()
        defer { document.close() }
        let reply = #"""
        {"search_id":"summer","dataset_id":"stac.sentinel-2-c1-l2a-a7f9cdcd","requests":1,
         "candidates":[{"item_id":"S2B_12TWP_20260605_0_L2A","thumbnail":"https://example.invalid/thumb.jpg"}]}
        """#
        let client = RecordingCatalogClient(engine: document.engine, sceneReply: reply)
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: client, launcher: launcher)
        model.select(CatalogStac.sentinelC1ID)
        model.chooseArea(.typedBounds(bounds: .init(west: -110.85, south: 43.7, east: -110.75, north: 43.8)))
        await model.settle()
        #expect(!client.calls.contains { if case .stac = $0 { true } else { false } })
        model.findScenes()
        await model.settle()
        let scene = try #require(model.sceneSearch?.candidates.first)
        #expect(model.sceneSearch?.searchId == "summer")
        #expect(model.sceneRead == nil && model.scenePreviews.isEmpty)
        model.readScene(.init(searchId: "retired", itemId: scene.itemId, purpose: .preview, area: model.areaKind))
        #expect(model.sceneRead == nil)
        model.toggleScene(scene.itemId)
        await model.settle()
        #expect(model.canAdd)

        // Invalidate the search before its main-actor callback can run.
        model.findScenes()
        #expect(model.isSearchingScenes && !model.canAdd && model.add() == nil)
        model.setSceneDates("2026-07-01T00:00:00Z/2026-07-31T23:59:59Z")
        #expect(!model.isSearchingScenes && model.imagery.scenes.isEmpty)
        await model.settle()
        #expect(model.sceneSearch == nil && !model.canAdd)
        model.findScenes()
        model.chooseCurrentView()
        await model.settle()
        #expect(model.sceneSearch == nil && model.sceneSearchError == nil)
        #expect(model.sceneRead == nil && model.scenePreviews.isEmpty)
        let searches = client.calls.filter { if case .stac = $0 { true } else { false } }
        #expect(searches.count == 3)
        #expect(launcher.planIds.isEmpty && document.engine.jobList().isEmpty)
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
